//! Lighthouse, the app: runs the daemon behind a tray (menu bar) icon, with the settings UI in
//! its own window (the system webview: WebView2 on Windows, WKWebView on macOS).
//!
//! - The tray menu opens the settings, shows whether the Mix Create is connected, switches
//!   starting at login, opens the log folder, and quits. On Windows, clicking the icon opens
//!   the settings too.
//! - Starting a second copy brings up the first one's settings window instead.
//! - Logs go to the user's local data folder (`Lighthouse/logs`).
//! - Takes the same options as `lighthoused` (`--no-device`, `--port`, ...).
//!
//! The window, the tray and the event loop live on the main thread (macOS requires it); the
//! daemon runs on a Tokio runtime on another thread. Quitting stops the daemon cleanly (the
//! device is blanked and released) before the app exits.

// No console window on Windows (debug builds keep it, for the logs).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod icons;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tracing::{error, info, warn};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{WebContext, WebView, WebViewBuilder};

enum UserEvent {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    /// A second copy of the app asked for the settings window.
    ShowWindow,
    /// The daemon stopped: after quitting, or with an error.
    DaemonStopped(Option<String>),
}

/// How often the tray menu's status line and (on Windows) the icon's colour are refreshed.
const REFRESH: Duration = Duration::from_secs(2);

fn main() {
    let _log_guard = init_logging();
    let options = lighthoused::parse_args();
    let port = options.port.unwrap_or(lighthoused::DEFAULT_PORT);

    if another_copy_running(port) {
        info!("Lighthouse is already running: asked it to show its settings window");
        return;
    }
    extend_path_for_tools();
    autostart::enable_on_first_run();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let mut event_loop = event_loop;
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        // A menu bar app: no Dock icon until the settings window opens.
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some({
        let proxy = proxy.clone();
        move |e| {
            let _ = proxy.send_event(UserEvent::Menu(e));
        }
    }));
    TrayIconEvent::set_event_handler(Some({
        let proxy = proxy.clone();
        move |e| {
            let _ = proxy.send_event(UserEvent::Tray(e));
        }
    }));

    let shared = options.shared.clone();
    // The settings page's address, with the session key the API wants.
    let settings_url = shared.settings_url(port);
    *shared.show_window.lock().unwrap() = Some(Box::new({
        let proxy = Mutex::new(proxy.clone());
        move || {
            let _ = proxy.lock().unwrap().send_event(UserEvent::ShowWindow);
        }
    }));

    // The daemon, on its own runtime. It stops when `quit` is sent (or on its own, on error).
    let (quit_tx, quit_rx) = tokio::sync::oneshot::channel::<()>();
    let daemon = std::thread::Builder::new()
        .name("daemon".into())
        .spawn({
            let proxy = proxy.clone();
            move || {
                let result = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| {
                        rt.block_on(lighthoused::daemon(options, async {
                            let _ = quit_rx.await;
                        }))
                    });
                let error = result.err().map(|e| format!("{e:#}"));
                if let Some(e) = &error {
                    error!("Lighthouse stopped: {e}");
                }
                let _ = proxy.send_event(UserEvent::DaemonStopped(error));
            }
        })
        .expect("start the daemon thread");

    let menu = Menu::new();
    let open = MenuItem::new("Open Lighthouse Settings…", true, None);
    let status = MenuItem::new("Starting…", false, None);
    let login = CheckMenuItem::new("Start at Login", true, autostart::is_enabled(), None);
    let logs = MenuItem::new("Open Log Folder", true, None);
    let quit = MenuItem::new("Quit Lighthouse", true, None);
    menu.append_items(&[
        &open,
        &PredefinedMenuItem::separator(),
        &status,
        &PredefinedMenuItem::separator(),
        &login,
        &logs,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .expect("build the tray menu");

    #[cfg(target_os = "macos")]
    let _app_menu = mac_app_menu();

    let mut tray: Option<TrayIcon> = None;
    let mut tray_light = None;
    let mut settings: Option<(Window, WebView)> = None;
    // WebView2 would keep its profile next to the app, which isn't writable once installed.
    let mut web_context = WebContext::new(dirs::data_local_dir().map(|d| d.join("Lighthouse").join("webview")));
    let mut quit_tx = Some(quit_tx);
    let mut daemon = Some(daemon);

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + REFRESH);
        match event {
            Event::NewEvents(StartCause::Init) => {
                // macOS needs the event loop running before the tray icon is made.
                let light = icons::taskbar_is_dark();
                let icon = TrayIconBuilder::new()
                    .with_menu(Box::new(menu.clone()))
                    .with_tooltip("Lighthouse")
                    .with_icon(icons::tray(light))
                    // macOS recolours it to suit the menu bar.
                    .with_icon_as_template(true)
                    // Windows: left click opens the settings; the menu is on right click.
                    .with_menu_on_left_click(cfg!(not(windows)))
                    .build();
                match icon {
                    Ok(icon) => tray = Some(icon),
                    Err(e) => error!("couldn't make the tray icon: {e}"),
                }
                tray_light = Some(light);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if quit_tx.is_some() {
                    status.set_text(status_text(&shared));
                }
                // Follow the taskbar's light/dark setting (Windows).
                let light = icons::taskbar_is_dark();
                if tray_light != Some(light) {
                    tray_light = Some(light);
                    if let Some(t) = &tray {
                        let _ = t.set_icon(Some(icons::tray(light)));
                    }
                }
            }
            Event::UserEvent(UserEvent::Menu(e)) => {
                if e.id == open.id() {
                    show_settings(target, &mut settings, &mut web_context, &settings_url);
                } else if e.id == login.id() {
                    let on = login.is_checked();
                    if let Err(e) = autostart::set(on) {
                        warn!("couldn't change starting at login: {e:#}");
                        login.set_checked(!on);
                    }
                } else if e.id == logs.id() {
                    open_folder(&log_dir());
                } else if e.id == quit.id() {
                    // Stop the daemon; the loop exits once it has (DaemonStopped).
                    if let Some(tx) = quit_tx.take() {
                        status.set_text("Quitting…");
                        settings = None;
                        let _ = tx.send(());
                    }
                }
            }
            Event::UserEvent(UserEvent::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            })) if cfg!(windows) => show_settings(target, &mut settings, &mut web_context, &settings_url),
            Event::UserEvent(UserEvent::Tray(_)) => {}
            Event::UserEvent(UserEvent::ShowWindow) => show_settings(target, &mut settings, &mut web_context, &settings_url),
            Event::UserEvent(UserEvent::DaemonStopped(error)) => {
                if let Some(d) = daemon.take() {
                    let _ = d.join();
                }
                match error {
                    // It stopped by itself: keep the tray up so the reason can be seen.
                    Some(e) if quit_tx.is_some() => {
                        quit_tx = None;
                        status.set_text(format!("Stopped: {}", first_line(&e)));
                        open.set_enabled(false);
                        settings = None;
                    }
                    _ => {
                        tray = None;
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. } => {
                if settings.as_ref().is_some_and(|(w, _)| w.id() == window_id) {
                    settings = None;
                    #[cfg(target_os = "macos")]
                    {
                        use tao::platform::macos::{ActivationPolicy, EventLoopWindowTargetExtMacOS};
                        target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
                    }
                }
            }
            _ => {}
        }
    });
}

/// Bring up the settings window, making it if it's closed.
fn show_settings(
    target: &EventLoopWindowTarget<UserEvent>,
    settings: &mut Option<(Window, WebView)>,
    web_context: &mut WebContext,
    url: &str,
) {
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopWindowTargetExtMacOS};
        // While the window is open: in the Dock and the app switcher, like any window.
        target.set_activation_policy_at_runtime(ActivationPolicy::Regular);
        target.show_application();
    }
    if let Some((window, _)) = settings {
        window.set_minimized(false);
        window.set_visible(true);
        window.set_focus();
        return;
    }
    let window = WindowBuilder::new()
        .with_title("Lighthouse")
        .with_inner_size(LogicalSize::new(1280.0, 880.0))
        .with_min_inner_size(LogicalSize::new(900.0, 600.0))
        .with_window_icon(Some(icons::window()))
        .build(target);
    let window = match window {
        Ok(w) => w,
        Err(e) => return error!("couldn't open the settings window: {e}"),
    };
    let builder = WebViewBuilder::new_with_web_context(web_context).with_url(url);
    // Windows: keep WebView2's own shortcuts (zoom, reload, find) out of the way.
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_browser_accelerator_keys(false)
    };
    let webview = builder.build(&window);
    match webview {
        Ok(webview) => {
            window.set_focus();
            *settings = Some((window, webview));
        }
        Err(e) => error!("couldn't open the settings page (is WebView2 installed?): {e}"),
    }
}

/// The tray menu's status line.
fn status_text(shared: &lighthoused::app::Shared) -> String {
    let status = shared.status.read().unwrap();
    match &status.device {
        Some(d) if d.preview_only => "Preview only (no device)".into(),
        Some(_) => "Mix Create connected".into(),
        None => "Waiting for the Mix Create…".into(),
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s)
}

/// If Lighthouse is already running on `port`, ask it to show its settings window.
fn another_copy_running(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    // The API only takes changes from its own page: a matching Host, and JSON.
    let request = format!(
        "POST /api/show-window HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut reply = [0u8; 32];
    let n = stream.read(&mut reply).unwrap_or(0);
    // Anything else on the port (another program, or a `lighthoused` with no window): start;
    // the settings API will report that the port is taken.
    String::from_utf8_lossy(&reply[..n]).starts_with("HTTP/1.1 200")
}

/// Apps started from Finder get a bare PATH, without Homebrew's folders, where ffmpeg and
/// yt-dlp (for media cards) usually are.
fn extend_path_for_tools() {
    #[cfg(target_os = "macos")]
    {
        let mut paths: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        for extra in ["/opt/homebrew/bin", "/usr/local/bin"] {
            if !paths.iter().any(|p| p == std::path::Path::new(extra)) {
                paths.push(extra.into());
            }
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            // SAFETY: called at startup, before any other thread exists.
            unsafe { std::env::set_var("PATH", joined) };
        }
    }
}

fn log_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("Lighthouse").join("logs")
}

/// Log to a file (a new one each day, the last week kept), and to the console in debug builds.
fn init_logging() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::{EnvFilter, Layer, fmt};

    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,enigo=warn".into());
    let _ = std::fs::create_dir_all(log_dir());
    let file = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("lighthouse")
        .filename_suffix("log")
        .max_log_files(7)
        .build(log_dir());
    let (file_layer, guard) = match file {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            (Some(fmt::layer().with_writer(writer).with_ansi(false).with_filter(filter())), Some(guard))
        }
        Err(_) => (None, None),
    };
    let console = cfg!(debug_assertions).then(|| fmt::layer().with_filter(filter()));
    tracing_subscriber::registry().with(file_layer).with(console).init();
    guard
}

fn open_folder(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    if let Err(e) = std::process::Command::new(program).arg(dir).spawn() {
        warn!("couldn't open {}: {e}", dir.display());
    }
}

/// macOS: an app menu with Edit, so copy, paste, undo and select all work in the settings
/// window (WKWebView only gets those shortcuts through the menu bar).
#[cfg(target_os = "macos")]
fn mac_app_menu() -> Menu {
    use tray_icon::menu::Submenu;
    let menu = Menu::new();
    let app = Submenu::with_items(
        "Lighthouse",
        true,
        &[
            &PredefinedMenuItem::about(None, None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::close_window(Some("Close Window")),
        ],
    )
    .expect("app menu");
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )
    .expect("edit menu");
    menu.append_items(&[&app, &edit]).expect("menu bar");
    menu.init_for_nsapp();
    menu
}
