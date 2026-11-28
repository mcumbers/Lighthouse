//! Lighthouse daemon.
//!
//! Loads the bindings config and starts the action modules, serves the settings UI and its
//! API on 127.0.0.1, then connects to a BEACN Mix Create (waiting if it's absent or the BEACN
//! App holds it). Device input goes to the bound actions; their feedback drives the screen
//! (through the theme) and the button LEDs. Configs saved from the settings UI apply
//! immediately. Modules keep running across device reconnects. Ctrl+C shuts down cleanly: the
//! in-flight image finishes, then the device is blanked and released, then modules stop.
//!
//! Usage: lighthoused [--config bindings.json] [--theme index.html]
//!                    [--port 4747] [--no-api] [--no-device] [--exit-after SECONDS]
//!
//! Screen brightness, timeout and picture quality are device settings in the config.
//!
//! - Without `--config`, the config lives in the user's config directory and is created from
//!   `config/default.json` on first run.
//! - `--no-device` runs everything except the device: frames are rendered for the settings
//!   UI's preview and sent nowhere. For UI work without hardware.
//!
//! Logging: RUST_LOG=lighthoused=debug for per-frame details.

mod api;
mod app;
mod display;

use anyhow::Context;
use app::{App, Command, DeviceInfo, Shared};
use lighthouse_actions::DeviceCommand;
use lighthouse_actions::config::Config;
use lighthouse_beacn::{MixCreate, OpenError};
use lighthouse_core::device::{Controller, DeviceEvent};
use lighthouse_core::frame::{DiffSettings, Rect};
use lighthouse_core::input::{Light, Rgb};
use lighthouse_core::theme::Theme;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tracing::{error, info, warn};

struct Args {
    config: Option<PathBuf>,
    theme: PathBuf,
    port: Option<u16>,
    no_device: bool,
    /// Shut down cleanly after this long (for testing without killing the process).
    exit_after: Option<Duration>,
}

fn parse_args() -> Args {
    let mut a = Args {
        config: None,
        theme: repo_file("themes/default/index.html"),
        port: Some(4747),
        no_device: false,
        exit_after: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => a.config = it.next().map(PathBuf::from),
            "--theme" => a.theme = it.next().map(PathBuf::from).unwrap_or(a.theme),
            "--port" => a.port = it.next().and_then(|v| v.parse().ok()),
            "--no-api" => a.port = None,
            "--no-device" => a.no_device = true,
            "--exit-after" => a.exit_after = it.next().and_then(|v| v.parse().ok()).map(Duration::from_secs_f64),
            other => warn!("ignoring unknown argument {other}"),
        }
    }
    a
}

/// A path relative to the working directory, or to the repo when run via cargo.
fn repo_file(rel: &str) -> PathBuf {
    let rel = PathBuf::from(rel);
    if rel.exists() {
        return rel;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

type Shutdown = Pin<Box<dyn Future<Output = ()> + Send>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,enigo=warn".into()),
        )
        .init();

    let args = parse_args();
    let theme = Theme::load(&args.theme).with_context(|| format!("loading theme {}", args.theme.display()))?;
    info!("theme: {}", args.theme.display());

    let config_path = match &args.config {
        Some(p) => p.clone(),
        None => app::user_config_path(&repo_file("config/default.json"))?,
    };
    let config = Config::load(&config_path).with_context(|| format!("loading config {}", config_path.display()))?;
    let shared = Arc::new(Shared::default());
    let mut app = App::start(config, config_path.clone(), shared.clone())?;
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
        let (ui, shared) = (repo_file("ui/settings"), shared.clone());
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
        }
    });

    let session = || Session { theme: theme.clone() };
    if args.no_device {
        info!("--no-device: rendering for the preview only");
        let (dev, events) = NullDevice::new();
        app.set_device(Some(DeviceInfo {
            name: "Preview only".into(),
            serial: String::new(),
            firmware: String::new(),
            preview_only: true,
        }));
        run(dev, events, &mut app, &mut commands, session(), &mut shutdown).await;
    } else {
        loop {
            let Some((dev, events)) = connect(&mut shutdown, &mut app, &mut commands).await else {
                info!("stopped before a device connected");
                break;
            };
            info!("connected: Mix Create serial {} firmware {}", dev.serial(), dev.firmware());
            app.set_device(Some(DeviceInfo {
                name: "BEACN Mix Create".into(),
                serial: dev.serial().into(),
                firmware: dev.firmware().into(),
                preview_only: false,
            }));
            let ended = run(dev, events, &mut app, &mut commands, session(), &mut shutdown).await;
            app.set_device(None);
            match ended {
                Ended::Shutdown => break,
                Ended::DeviceLost => warn!("device disconnected; waiting for it to come back"),
            }
        }
    }
    app.host.shutdown().await;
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

/// Try to open the device until it works or we're told to stop. Config changes from the
/// settings UI are applied meanwhile.
async fn connect(
    shutdown: &mut Shutdown,
    app: &mut App,
    commands: &mut mpsc::Receiver<Command>,
) -> Option<(MixCreate, mpsc::UnboundedReceiver<DeviceEvent>)> {
    let mut last_reason: Option<String> = None;
    loop {
        match MixCreate::open().await {
            Ok(pair) => return Some(pair),
            Err(e) => {
                let reason = e.to_string();
                if last_reason.as_deref() != Some(&reason) {
                    match e {
                        OpenError::NotFound | OpenError::BusyWithBeacnApp => info!("{reason}; retrying"),
                        OpenError::Other(_) => warn!("{reason}; retrying"),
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

struct Session {
    theme: Theme,
}

async fn run<C: Controller>(
    dev: C,
    mut events: mpsc::UnboundedReceiver<DeviceEvent>,
    app: &mut App,
    commands: &mut mpsc::Receiver<Command>,
    session: Session,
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
        session.theme,
        state_rx,
        tokio::runtime::Handle::current(),
        display::Settings { diff: DiffSettings::default(), shared: app.shared.clone() },
    );

    let mut lights: HashMap<Light, Rgb> = HashMap::new();
    sync_lights(&*dev, app, &mut lights).await;
    apply_device_settings(&*dev, app).await;

    let mut keepalive = tokio::time::interval(Duration::from_secs(1));
    let ended = loop {
        let changed = tokio::select! {
            _ = &mut *shutdown => break Ended::Shutdown,
            ev = events.recv() => match ev {
                Some(DeviceEvent::Input(input)) => app.host.input(input),
                Some(DeviceEvent::Disconnected) | None => break Ended::DeviceLost,
            },
            Some(ev) = app.events.recv() => app.host.apply(ev),
            Some(cmd) = commands.recv() => {
                app.handle(cmd).await;
                // A saved config may change device settings (and restarts the host, which
                // turns the screen back on); redraw fully at the new quality.
                apply_device_settings(&*dev, app).await;
                state_tx.send_modify(|_| {});
                true
            }
            _ = keepalive.tick() => {
                if let Err(e) = dev.keep_alive().await {
                    warn!("keep-alive failed: {e:#}");
                }
                false
            }
        };
        if changed {
            for cmd in app.host.take_device_commands() {
                run_device_command(&*dev, app, cmd, &state_tx).await;
            }
            publish(&state_tx, app);
            sync_lights(&*dev, app, &mut lights).await;
            app.sync_status();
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

/// Apply the config's device settings: brightness, dim timeout, and screen on.
async fn apply_device_settings(dev: &impl Controller, app: &mut App) {
    let d = app.device_settings();
    app.host.take_device_commands(); // the host just started from these settings
    app.shared.screen_on.store(true, std::sync::atomic::Ordering::Relaxed);
    for (what, result) in [
        ("screen on", dev.set_screen(true).await),
        ("brightness", dev.set_brightness(d.brightness).await),
        ("screen timeout", dev.set_dim_timeout(Duration::from_secs(d.dim_after_secs as u64)).await),
    ] {
        if let Err(e) = result {
            warn!("setting {what}: {e:#}");
        }
    }
}

/// Carry out a screen action's command.
async fn run_device_command(
    dev: &impl Controller,
    app: &App,
    cmd: DeviceCommand,
    state_tx: &watch::Sender<lighthouse_core::theme::State>,
) {
    let result = match cmd {
        DeviceCommand::Brightness(b) => dev.set_brightness(b).await,
        DeviceCommand::Screen(on) => {
            app.shared.screen_on.store(on, std::sync::atomic::Ordering::Relaxed);
            let r = dev.set_screen(on).await;
            if on {
                // The display loop skipped sending while the screen was off; redraw now.
                state_tx.send_modify(|_| {});
            }
            r
        }
    };
    if let Err(e) = result {
        warn!("{cmd:?}: {e:#}");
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

/// Send only LEDs whose colour changed.
async fn sync_lights(dev: &impl Controller, app: &App, current: &mut HashMap<Light, Rgb>) {
    for (light, colour) in app.host.lights() {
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
    use lighthouse_core::input::{Button, InputEvent};

    /// The shipped config binds cleanly to the built-in modules, and the default theme uses
    /// only state the host provides, on every page.
    #[tokio::test]
    async fn default_config_and_theme_fit_together() {
        let config = Config::load(&repo_file("config/default.json")).unwrap();
        let (mut host, mut rx) = Host::start(&config, app::builtin_modules()).unwrap();
        assert!(host.problems().is_empty(), "{:?}", host.problems());
        while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
            host.apply(ev);
        }
        let theme = Theme::load(&repo_file("themes/default/index.html")).unwrap();
        for page in 0..config.pages.len() {
            let bound = theme.bind(&host.theme_state());
            assert!(bound.missing.is_empty(), "page {}: missing {:?}", page + 1, bound.missing);
            host.input(InputEvent::ButtonDown(Button::PageRight));
        }
        host.shutdown().await;
    }

    #[test]
    fn example_configs_are_valid() {
        for entry in std::fs::read_dir(repo_file("config/examples")).unwrap() {
            let path = entry.unwrap().path();
            Config::load(&path).unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
        }
    }
}
