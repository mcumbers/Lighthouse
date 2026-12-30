//! Lighthouse daemon, as a library: the `lighthoused` command runs it in a console, and the
//! Lighthouse app (`lighthouse-app`) runs it behind a tray icon.
//!
//! Loads the bindings config and starts the action modules, serves the settings UI and its
//! API on 127.0.0.1, then connects to a BEACN Mix Create or Mix (waiting if it's absent or the BEACN
//! App holds it). Device input goes to the bound actions; their feedback drives the screen
//! (through the theme) and the button LEDs. Configs saved from the settings UI apply
//! immediately. Modules keep running across device reconnects. Ctrl+C shuts down cleanly: the
//! in-flight image finishes, then the device is blanked and released, then modules stop.
//!
//! Usage: lighthoused [--config bindings.json] [--theme index.html] [--plugins FOLDER]...
//!                    [--port 4747] [--no-api] [--no-device [--model mix]] [--exit-after SECONDS]
//!
//! Screen brightness, timeout and picture quality are device settings in the config.
//!
//! - Without `--config`, the config lives in the user's config directory and is created from
//!   `config/default.json` on first run.
//! - Plugins are found in the `plugins` folder shipped with Lighthouse (the repo's, when run
//!   via cargo), then in `plugins` in the user's config directory, then in each `--plugins`
//!   folder; a later folder's copy of a plugin replaces an earlier one.
//! - `--no-device` runs everything except the device: frames are rendered for the settings
//!   UI's preview and sent nowhere. For UI work without hardware.
//!
//! Logging: RUST_LOG=lighthoused=debug for per-frame details.

mod api;
pub mod app;
mod catalog;
mod display;
mod media;
mod power;
mod secrets;
pub mod pictures;
pub mod themes;

use anyhow::Context;
use app::{App, Command, DeviceInfo, Shared};
use lighthouse_actions::config::Config;
use lighthouse_beacn::{Device, Model, OpenError};
use lighthouse_core::device::{Controller, DeviceEvent};
use lighthouse_core::frame::{DiffSettings, Rect};
use lighthouse_core::input::{Light, Rgb};
use power::{Power, PowerState};
use std::collections::HashMap;
use std::time::Instant;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tracing::{error, info, warn};

pub struct Options {
    pub config: Option<PathBuf>,
    /// Always use this theme file, instead of the one the config picks.
    pub theme: Option<PathBuf>,
    pub port: Option<u16>,
    pub no_device: bool,
    /// Shut down cleanly after this long (for testing without killing the process).
    pub exit_after: Option<Duration>,
    /// Extra plugin folders.
    pub plugins: Vec<PathBuf>,
    /// With `no_device`: which device the preview is laid out as (default: the last one).
    pub model: Option<Model>,
    /// What the daemon shares with the API (status, config, ...); the app reads the status
    /// from it for its tray menu.
    pub shared: Arc<Shared>,
}

/// The settings UI's default port.
pub const DEFAULT_PORT: u16 = 4747;

impl Default for Options {
    fn default() -> Self {
        Options {
            config: None,
            theme: None,
            port: Some(DEFAULT_PORT),
            no_device: false,
            exit_after: None,
            plugins: Vec::new(),
            model: None,
            shared: Arc::new(Shared::default()),
        }
    }
}

/// Options from the command line (see the usage above).
pub fn parse_args() -> Options {
    let mut a = Options::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => a.config = it.next().map(PathBuf::from),
            "--theme" => a.theme = it.next().map(PathBuf::from).or(a.theme),
            "--port" => a.port = it.next().and_then(|v| v.parse().ok()),
            "--no-api" => a.port = None,
            "--no-device" => a.no_device = true,
            "--model" => a.model = it.next().as_deref().and_then(Model::from_id),
            "--plugins" => a.plugins.extend(it.next().map(PathBuf::from)),
            "--exit-after" => a.exit_after = it.next().and_then(|v| v.parse().ok()).map(Duration::from_secs_f64),
            // The app's: started at login (Linux), so no window opens.
            "--background" => {}
            other => warn!("ignoring unknown argument {other}"),
        }
    }
    a
}

/// One of the files Lighthouse ships with (`themes/...`, `ui/settings`, `config/...`,
/// `plugins`): next to the executable (installed on Windows), in the app bundle's Resources
/// (macOS), in `/usr/lib/lighthouse` beside `/usr/bin` (Linux packages and the AppImage), or
/// in the repo when run via cargo. Never the working directory: started from a
/// folder someone else filled, Lighthouse would serve their settings page or run their
/// plugins.
pub fn resource(rel: &str) -> PathBuf {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_ref().and_then(|e| e.parent().map(PathBuf::from));
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel);
    // The repo only for a cargo build (run from its target folder): an installed copy has
    // everything beside it, and the build machine's path means nothing elsewhere.
    let from_cargo = exe.is_some_and(|e| e.components().any(|c| c.as_os_str() == "target"));
    let candidates = exe_dir
        .iter()
        .flat_map(|d| [d.join(rel), d.join("../Resources").join(rel), d.join("../lib/lighthouse").join(rel)])
        .chain(from_cargo.then(|| repo.clone()));
    for path in candidates {
        if path.exists() {
            return path;
        }
    }
    // Not found anywhere: report the first place looked.
    exe_dir.map(|d| d.join(rel)).unwrap_or(repo)
}

type Shutdown = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Run the daemon until Ctrl+C, the console closing, `--exit-after`, or `quit` resolving.
/// Logging is the caller's to set up.
pub async fn daemon(args: Options, quit: impl Future<Output = ()> + Send + 'static) -> anyhow::Result<()> {

    let config_path = match &args.config {
        Some(p) => p.clone(),
        None => app::user_config_path(&resource("config/default.json"))?,
    };
    let config = Config::load(&config_path).with_context(|| format!("loading config {}", config_path.display()))?;
    let shared = args.shared.clone();
    // Themes: the shipped ones, then the user's (which can replace a shipped one).
    let mut theme_folders = vec![resource("themes")];
    if let Some(dir) = dirs::config_dir() {
        let user = dir.join("Lighthouse").join("themes");
        let _ = std::fs::create_dir_all(&user); // so it's there to drop themes into
        theme_folders.push(user);
    }
    *shared.themes.lock().unwrap() = themes::Picker::new(theme_folders, args.theme.clone());
    let theme = shared.themes.lock().unwrap().pick(&config)?.context("no theme")?;
    shared.set_theme(theme);
    let mut plugin_folders = vec![resource("plugins")];
    // The user's plugins: next to the config (with the default config, in the Lighthouse
    // config folder).
    if let Some(dir) = config_path.parent() {
        let user = dir.join("plugins");
        let _ = std::fs::create_dir_all(&user); // so it's there to drop plugins into
        // Plugins from the catalog go here too.
        shared.plugins.write().unwrap().install_dir = Some(user.clone());
        plugin_folders.push(user);
    }
    plugin_folders.extend(args.plugins.iter().cloned());
    let mut app = App::start(config, config_path.clone(), plugin_folders, shared.clone())?;
    info!(
        "config: {} ({} modules: {})",
        config_path.display(),
        app.host.manifests().len(),
        app.host.manifests().iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ")
    );
    if !app.host.problems().is_empty() {
        warn!("{} binding(s) skipped; see the warnings above", app.host.problems().len());
    }

    let (cmd_tx, mut commands) = mpsc::channel::<Command>(8);
    if let Some(port) = args.port {
        let (ui, shared) = (resource("ui/settings"), shared.clone());
        tokio::spawn(async move {
            if let Err(e) = api::serve(port, ui, shared, cmd_tx).await {
                error!("settings API stopped: {e:#}");
            }
        });
    }

    let exit_after = args.exit_after;
    let mut shutdown: Shutdown = Box::pin(async move {
        let timer = async {
            match exit_after {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => info!("Ctrl+C: shutting down"),
            _ = console_closed() => info!("console closing: shutting down"),
            _ = timer => info!("--exit-after elapsed: shutting down"),
            _ = quit => info!("quitting"),
        }
    });

    if args.no_device {
        info!("--no-device: rendering for the preview only");
        let (dev, events) = NullDevice::new();
        let model = args.model.map(|m| m.id().to_string()).unwrap_or_else(|| app.shared.status.read().unwrap().model.clone());
        app.set_device(Some(DeviceInfo {
            name: "Preview only".into(),
            model,
            serial: String::new(),
            firmware: String::new(),
            preview_only: true,
        }));
        run(dev, events, &mut app, &mut commands, &mut shutdown).await;
    } else {
        loop {
            let Some((dev, events)) = connect(&mut shutdown, &mut app, &mut commands).await else {
                info!("stopped before a device connected");
                break;
            };
            let model = dev.model();
            info!("connected: {} serial {} firmware {}", model.name(), dev.serial(), dev.firmware());
            app.set_device(Some(DeviceInfo {
                name: model.name(),
                model: model.id().into(),
                serial: dev.serial().into(),
                firmware: dev.firmware().into(),
                preview_only: false,
            }));
            let ended = run(dev, events, &mut app, &mut commands, &mut shutdown).await;
            app.set_device(None);
            match ended {
                Ended::Shutdown => break,
                Ended::DeviceLost => warn!("device disconnected; waiting for it to come back"),
            }
        }
    }
    let shared = app.shared.clone();
    shared.media.stop();
    shared.mackie.lock().unwrap().take();
    app.host.shutdown().await;
    App::stop_plugins(&shared).await;
    info!("shut down cleanly");
    Ok(())
}

/// On Windows, closing the console window gives the process a few seconds before it is killed;
/// use them to release the device cleanly.
async fn console_closed() {
    #[cfg(windows)]
    if let Ok(mut close) = tokio::signal::windows::ctrl_close() {
        close.recv().await;
        return;
    }
    std::future::pending::<()>().await
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Try to open the device until it works or we're told to stop. Config changes from the
/// settings UI are applied meanwhile.
async fn connect(
    shutdown: &mut Shutdown,
    app: &mut App,
    commands: &mut mpsc::Receiver<Command>,
) -> Option<(Device, mpsc::UnboundedReceiver<DeviceEvent>)> {
    let mut last_reason: Option<String> = None;
    loop {
        match Device::open().await {
            Ok(pair) => {
                app.shared.status.write().unwrap().device_problem = None;
                return Some(pair);
            }
            Err(e) => {
                let reason = e.to_string();
                if last_reason.as_deref() != Some(&reason) {
                    app.shared.status.write().unwrap().device_problem = match e {
                        OpenError::NotFound => None,
                        _ => Some(app::DeviceProblem { short: e.short().into(), message: capitalize(&reason) }),
                    };
                    match e {
                        OpenError::NotFound
                        | OpenError::BusyWithBeacnApp(_)
                        | OpenError::BusyWithBeacnUtility(_)
                        | OpenError::Busy(_) => info!("{reason}; retrying"),
                        OpenError::PermissionDenied(_) | OpenError::Other(..) => warn!("{reason}; retrying"),
                    }
                    last_reason = Some(reason);
                }
            }
        }
        let retry = tokio::time::sleep(Duration::from_secs(2));
        tokio::pin!(retry);
        loop {
            tokio::select! {
                _ = &mut retry => break,
                _ = &mut *shutdown => return None,
                Some(cmd) = commands.recv() => app.handle(cmd).await,
                // Keep module events flowing so their state is current when a device arrives.
                Some(ev) = app.events.recv() => { app.host.apply(ev); }
            }
        }
    }
}

/// Stands in for the device with `--no-device`: accepts everything, shows nothing.
struct NullDevice {
    _events: mpsc::UnboundedSender<DeviceEvent>,
}

impl NullDevice {
    fn new() -> (Self, mpsc::UnboundedReceiver<DeviceEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (NullDevice { _events: tx }, rx)
    }
}

impl Controller for NullDevice {
    fn display_size(&self) -> (u32, u32) {
        (800, 480)
    }
    async fn draw_jpeg(&self, _: Rect, _: Vec<u8>) -> anyhow::Result<()> {
        Ok(())
    }
    async fn set_light(&self, _: Light, _: Rgb) -> anyhow::Result<()> {
        Ok(())
    }
    async fn set_brightness(&self, _: u8) -> anyhow::Result<()> {
        Ok(())
    }
    async fn set_dim_timeout(&self, _: Duration) -> anyhow::Result<()> {
        Ok(())
    }
    async fn set_screen(&self, _: bool) -> anyhow::Result<()> {
        Ok(())
    }
    async fn keep_alive(&self) -> anyhow::Result<()> {
        Ok(())
    }
    async fn shutdown(self) -> anyhow::Result<()> {
        Ok(())
    }
}

enum Ended {
    Shutdown,
    DeviceLost,
}

async fn run<C: Controller>(
    dev: C,
    mut events: mpsc::UnboundedReceiver<DeviceEvent>,
    app: &mut App,
    commands: &mut mpsc::Receiver<Command>,
    shutdown: &mut Shutdown,
) -> Ended {
    let dev = Arc::new(dev);
    // Catch up on feedback that arrived while no device was connected.
    while let Ok(ev) = app.events.try_recv() {
        app.host.apply(ev);
    }
    let (state_tx, state_rx) = watch::channel(app.host.theme_state());
    let display = display::spawn(
        dev.clone(),
        state_rx,
        tokio::runtime::Handle::current(),
        display::Settings { diff: DiffSettings::default(), shared: app.shared.clone() },
    );

    let mut lights: HashMap<Light, Rgb> = HashMap::new();
    let mut power = new_power(app);
    let mut screen = Screen::default();
    set_dim_timeout(&*dev, app).await;
    apply_screen(&*dev, app, &power, &mut screen, &state_tx).await;
    sync_lights(&*dev, app, &power, &mut lights).await;

    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let ended = loop {
        // When a card taken over by a card-selecting knob is let go again.
        let deadline = app.host.deadline();
        let changed = tokio::select! {
            _ = &mut *shutdown => break Ended::Shutdown,
            ev = events.recv() => match ev {
                Some(DeviceEvent::Input(input)) => {
                    let was = power.state();
                    // Input that only woke a screen that was off does nothing else.
                    if power.input(Instant::now()) { true } else { app.host.input(input) || was != PowerState::Awake }
                }
                Some(DeviceEvent::Disconnected) | None => break Ended::DeviceLost,
            },
            Some(ev) = app.events.recv() => {
                let changed = app.host.apply(ev);
                if app.host.take_wake_request() {
                    power.wake(Instant::now());
                    // beacn-lib may have dimmed the screen: setting the brightness again
                    // brings it back and restarts its dim timer.
                    screen.brightness = None;
                    true
                } else {
                    changed
                }
            }
            Some(cmd) = commands.recv() => {
                app.handle(cmd).await;
                // A saved config may change the timers and quality, and restarts the host
                // (screen back on at the configured brightness). Redraw fully.
                power = new_power(app);
                screen = Screen::default();
                set_dim_timeout(&*dev, app).await;
                state_tx.send_modify(|_| {});
                true
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => app.host.expire(),
            _ = tick.tick() => {
                if let Err(e) = dev.keep_alive().await {
                    warn!("keep-alive failed: {e:#}");
                }
                // Clock cards change on the minute; this renders only when something did.
                publish(&state_tx, app);
                match power.tick(Instant::now(), app.host.keep_awake()) {
                    Some(state) => {
                        tracing::debug!("idle: {state:?}");
                        true
                    }
                    None => false,
                }
            }
        };
        if changed {
            app.host.take_device_commands(); // applied below from the host's state
            apply_screen(&*dev, app, &power, &mut screen, &state_tx).await;
            publish(&state_tx, app);
            sync_lights(&*dev, app, &power, &mut lights).await;
            app.sync_status();
            app.shared.status.write().unwrap().power = Some(power.state());
        }
    };

    // Stop the display loop: it finishes the frame it's sending, then exits.
    drop(state_tx);
    if tokio::task::spawn_blocking(move || display.join()).await.is_err() {
        error!("display thread panicked");
    }

    match Arc::try_unwrap(dev) {
        Ok(dev) if matches!(ended, Ended::Shutdown) => {
            if let Err(e) = dev.shutdown().await {
                warn!("device shutdown: {e:#}");
            }
        }
        Ok(dev) => drop(dev),
        Err(_) => error!("device still in use at shutdown; it may not be blanked"),
    }
    ended
}

fn new_power(app: &App) -> Power {
    let off_after = app.device_settings().off_after_secs.map(|s| Duration::from_secs(s as u64));
    Power::new(off_after, Instant::now())
}

/// beacn-lib dims the screen itself; tell it when, from the config (set when the device is
/// opened and when the config changes).
async fn set_dim_timeout(dev: &impl Controller, app: &App) {
    let after = Duration::from_secs(app.device_settings().dim_after_secs as u64);
    if let Err(e) = dev.set_dim_timeout(after).await {
        warn!("setting the dim timer: {e:#}");
    }
}

/// What the screen was last set to, so only changes are sent.
#[derive(Default)]
struct Screen {
    on: Option<bool>,
    brightness: Option<u8>,
}

/// Bring the screen in line with the screen actions (on/off, brightness) and the idle state.
async fn apply_screen(
    dev: &impl Controller,
    app: &App,
    power: &Power,
    applied: &mut Screen,
    state_tx: &watch::Sender<lighthouse_core::theme::State>,
) {
    let on = app.host.screen_on() && power.state() != PowerState::Asleep;
    let brightness = app.host.screen_brightness();

    if applied.on != Some(on) {
        // The display loop skips sending while the screen is off (drawing would turn it back on).
        app.shared.screen_on.store(on, std::sync::atomic::Ordering::Relaxed);
        match dev.set_screen(on).await {
            Ok(()) => applied.on = Some(on),
            Err(e) => warn!("turning the screen {}: {e:#}", if on { "on" } else { "off" }),
        }
        if on {
            // Redraw fully: nothing was sent while it was off.
            state_tx.send_modify(|_| {});
        }
    }
    if on && applied.brightness != Some(brightness) {
        match dev.set_brightness(brightness).await {
            Ok(()) => applied.brightness = Some(brightness),
            Err(e) => warn!("setting brightness: {e:#}"),
        }
    }
}

/// Hand the display loop new state only if it differs. A module confirming the value the
/// host already showed optimistically would otherwise cost a render that changes nothing.
fn publish(tx: &watch::Sender<lighthouse_core::theme::State>, app: &App) {
    let next = app.host.theme_state();
    tx.send_if_modified(|current| {
        if *current == next {
            return false;
        }
        *current = next;
        true
    });
}

/// Send only LEDs whose colour changed. While the screen is off from idling (and the config
/// says so), every LED is off.
async fn sync_lights(dev: &impl Controller, app: &App, power: &Power, current: &mut HashMap<Light, Rgb>) {
    let dark = power.state() == PowerState::Asleep && app.device_settings().lights_off_with_screen;
    for (light, colour) in app.host.lights() {
        let colour = if dark { Rgb::OFF } else { colour };
        if current.get(&light) == Some(&colour) {
            continue;
        }
        match dev.set_light(light, colour).await {
            Ok(()) => {
                current.insert(light, colour);
            }
            Err(e) => warn!("setting {light:?}: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighthouse_actions::Host;
    use lighthouse_core::theme::Theme;
    use lighthouse_core::input::{Button, InputEvent};

    /// Stands in for a shipped plugin: its manifest, without running it.
    struct PluginStandIn(lighthouse_actions::manifest::ModuleManifest);

    #[async_trait::async_trait]
    impl lighthouse_actions::ActionModule for PluginStandIn {
        fn manifest(&self) -> lighthouse_actions::manifest::ModuleManifest {
            self.0.clone()
        }
        async fn handle(&mut self, _: lighthouse_actions::HostMsg, _: &lighthouse_actions::ModuleCtx) -> anyhow::Result<()> {
            Ok(())
        }
    }

    /// The shipped config binds cleanly to the built-in modules and the shipped plugins (OBS's
    /// published values), and the default theme uses only state the host provides, at every
    /// window position.
    #[tokio::test]
    async fn default_config_and_theme_fit_together() {
        let config = Config::load(&resource("config/default.json")).unwrap();
        let mut modules = app::builtin_modules(&config);
        let (plugins, problems) = lighthouse_actions::plugin::discover(&[resource("plugins")]);
        assert!(problems.is_empty(), "{problems:?}");
        modules.extend(plugins.into_iter().map(|p| Box::new(PluginStandIn(p.manifest)) as Box<dyn lighthouse_actions::ActionModule>));
        let (mut host, mut rx) = Host::start(&config, modules).unwrap();
        assert!(host.problems().is_empty(), "{:?}", host.problems());
        while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
            host.apply(ev);
        }
        // Every shipped theme: all the state it uses exists, and it has every card type.
        let shipped = themes::discover(&[resource("themes")]);
        assert!(shipped.iter().any(|t| t.id == themes::DEFAULT) && shipped.len() >= 2, "{shipped:?}");
        for info in &shipped {
            let theme = Theme::load(&info.path).unwrap();
            for offset in 0..=lighthouse_actions::config::Strip::new(&config.columns).0.max_offset() {
                host.scroll_to(offset);
                let bound = theme.bind(&host.theme_state());
                assert!(bound.missing.is_empty(), "{}, offset {offset}: missing {:?}", info.id, bound.missing);
            }
            let types: Vec<&str> = theme.card_types().collect();
            for t in lighthouse_actions::cards::card_types() {
                assert!(types.contains(&&*t.id), "{}: no template for card type {}", info.id, t.id);
            }
        }
        let _ = (Button::PageRight, InputEvent::ButtonDown(Button::PageRight));
        host.shutdown().await;
    }

    /// Mackie Control mode with a simulated DAW: the theme has everything the channel cards
    /// use. With LIGHTHOUSE_PREVIEW_PNG set, the rendered screen is saved there to look at.
    #[tokio::test]
    async fn mackie_mode_renders_with_the_default_theme() {
        use lighthouse_core::render::Renderer;
        let mut base = Config::load(&resource("config/default.json")).unwrap();
        base.mode = lighthouse_actions::config::Mode::Mackie;
        let (link, daw) = lighthouse_mackie::Link::simulated();
        let (mut host, mut rx) = Host::start(&lighthouse_mackie::mackie_config(&base), vec![link.module()]).unwrap();
        let lcd = |offset: u8, text: &str| {
            let mut m = vec![0xF0, 0, 0, 0x66, 0x14, 0x12, offset];
            m.extend_from_slice(text.as_bytes());
            m.push(0xF7);
            m
        };
        for msg in [
            lcd(0, "Kick   LeadVoxGuitar "),
            lcd(56, "-2.5dB -6.0dB  0.0dB"),
            vec![0xE0, 0x00, 0x58],
            vec![0xE1, 0x00, 0x70],
            vec![0xE2, 0x00, 0x40],
            vec![0xD0, 0x08],
            vec![0xD0, 0x1C],
            vec![0xD0, 0x1E],
            vec![0xD0, 0x24],
            vec![0x90, 0x01, 0x7F],
            vec![0x90, 0x09, 0x7F],
            vec![0x90, 0x12, 0x7F],
            vec![0xF0, 0, 0, 0x66, 0x14, 0x72, 1, 4, 2, 0, 0, 0, 0, 0, 0xF7],
        ] {
            daw.send(&msg);
        }
        while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
            host.apply(ev);
        }
        for info in themes::discover(&[resource("themes")]) {
            let bound = Theme::load(&info.path).unwrap().bind(&host.theme_state());
            assert!(bound.missing.is_empty(), "{}: missing {:?}", info.id, bound.missing);
        }
        let theme = Theme::load(&resource("themes/default/index.html")).unwrap();
        let bound = theme.bind(&host.theme_state());
        if let Ok(path) = std::env::var("LIGHTHOUSE_PREVIEW_PNG") {
            let f = lighthouse_render_blitz::BlitzRenderer::new().render(&bound.html, 800, 480).unwrap();
            image::RgbImage::from_raw(f.width, f.height, f.rgb.clone()).unwrap().save(path).unwrap();
        }
        host.shutdown().await;
    }

    /// Themes are found by folder, named by their titles; the user's replace shipped ones,
    /// and the config picks one (falling back to the default).
    #[test]
    fn themes_are_found_and_picked() {
        let dir = std::env::temp_dir().join(format!("lighthouse-themes-{}", std::process::id()));
        let user = dir.join("user");
        for (folder, id, html) in [
            (&dir, "default", "<title>Dark</title>{{view.first}}"),
            (&dir, "light", "<title>Light</title>"),
            (&user, "light", "<title>My light</title>"),
            (&user, "untitled", ""),
        ] {
            std::fs::create_dir_all(folder.join(id)).unwrap();
            std::fs::write(folder.join(id).join("index.html"), html).unwrap();
        }
        std::fs::create_dir_all(dir.join("not-a-theme")).unwrap();

        let folders = vec![dir.clone(), user.clone()];
        let found = themes::discover(&folders);
        let names: Vec<_> = found.iter().map(|t| (t.id.as_str(), t.name.as_str(), t.user)).collect();
        assert_eq!(names, [("default", "Dark", false), ("light", "My light", true), ("untitled", "untitled", true)]);

        let mut picker = themes::Picker::new(folders, None);
        let mut config = Config::load(&resource("config/default.json")).unwrap();
        assert!(picker.pick(&config).unwrap().is_some());
        assert_eq!(picker.current(), Some("default"));
        assert!(picker.pick(&config).unwrap().is_none(), "unchanged: not reloaded");
        config.theme = Some("light".into());
        assert!(picker.pick(&config).unwrap().is_some());
        assert_eq!(picker.current(), Some("light"));
        config.theme = Some("gone".into());
        picker.pick(&config).unwrap();
        assert_eq!(picker.current(), Some("default"), "a missing theme falls back to the default");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
