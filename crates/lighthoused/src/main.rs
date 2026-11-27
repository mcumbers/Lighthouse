//! Lighthouse daemon.
//!
//! Loads the bindings config and starts the action modules, then connects to a BEACN Mix
//! Create (waiting if it's absent or the BEACN App holds it). Device input goes to the bound
//! actions; their feedback drives the screen (through the theme) and the button LEDs.
//! Modules keep running across device reconnects. Ctrl+C shuts down cleanly: the in-flight
//! image finishes, then the device is blanked and released, then modules stop.
//!
//! Usage: lighthoused [--config bindings.json] [--theme index.html] [--quality 1-100] [--exit-after SECONDS]
//! Logging: RUST_LOG=lighthoused=debug for per-frame details.

mod display;

use anyhow::Context;
use lighthouse_actions::config::Config;
use lighthouse_actions::local::LocalModule;
use lighthouse_system::SystemModule;
use lighthouse_actions::{ActionModule, Host, ModuleEvent};
use lighthouse_beacn::{MixCreate, OpenError};
use lighthouse_core::device::{Controller, DeviceEvent};
use lighthouse_core::frame::DiffSettings;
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
    config: PathBuf,
    theme: PathBuf,
    quality: u8,
    /// Shut down cleanly after this long (for testing without killing the process).
    exit_after: Option<Duration>,
}

fn parse_args() -> Args {
    let mut config = None;
    let mut theme = None;
    let mut quality = 80;
    let mut exit_after = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--config" => config = it.next().map(PathBuf::from),
            "--theme" => theme = it.next().map(PathBuf::from),
            "--quality" => quality = it.next().and_then(|v| v.parse().ok()).unwrap_or(80),
            "--exit-after" => exit_after = it.next().and_then(|v| v.parse().ok()).map(Duration::from_secs_f64),
            other => warn!("ignoring unknown argument {other}"),
        }
    }
    let config = config.unwrap_or_else(|| repo_file("config/default.json"));
    let theme = theme.unwrap_or_else(|| repo_file("themes/default/index.html"));
    Args { config, theme, quality: quality.clamp(1, 100), exit_after }
}

/// A path relative to the working directory, or to the repo when run via cargo.
fn repo_file(rel: &str) -> PathBuf {
    let rel = PathBuf::from(rel);
    if rel.exists() {
        return rel;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

/// The modules this build ships with.
fn builtin_modules() -> Vec<Box<dyn ActionModule>> {
    vec![Box::new(LocalModule::new()), Box::new(SystemModule::new())]
}

type Shutdown = Pin<Box<dyn Future<Output = ()> + Send>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,lighthoused=info".into()),
        )
        .init();

    let args = parse_args();
    let theme = Theme::load(&args.theme)
        .with_context(|| format!("loading theme {}", args.theme.display()))?;
    info!("theme: {}", args.theme.display());
    let config = Config::load(&args.config)
        .with_context(|| format!("loading config {}", args.config.display()))?;
    let (mut host, mut module_events) = Host::start(&config, builtin_modules())?;
    info!(
        "config: {} ({} pages, modules: {})",
        args.config.display(),
        config.pages.len(),
        host.manifests().iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ")
    );
    if !host.problems().is_empty() {
        warn!("{} binding(s) skipped; see the warnings above", host.problems().len());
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

    loop {
        let Some((dev, events)) = connect(&mut shutdown).await else {
            info!("stopped before a device connected");
            break;
        };
        info!("connected: Mix Create serial {} firmware {}", dev.serial(), dev.firmware());

        let session = Session { theme: theme.clone(), quality: args.quality };
        match run(dev, events, &mut host, &mut module_events, session, &mut shutdown).await {
            Ended::Shutdown => break,
            Ended::DeviceLost => warn!("device disconnected; waiting for it to come back"),
        }
    }
    host.shutdown().await;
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

/// Try to open the device until it works or we're told to stop.
async fn connect(shutdown: &mut Shutdown) -> Option<(MixCreate, mpsc::UnboundedReceiver<DeviceEvent>)> {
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
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = &mut *shutdown => return None,
        }
    }
}

enum Ended {
    Shutdown,
    DeviceLost,
}

struct Session {
    theme: Theme,
    quality: u8,
}

async fn run(
    dev: MixCreate,
    mut events: mpsc::UnboundedReceiver<DeviceEvent>,
    host: &mut Host,
    module_events: &mut mpsc::UnboundedReceiver<ModuleEvent>,
    session: Session,
    shutdown: &mut Shutdown,
) -> Ended {
    let dev = Arc::new(dev);
    // Catch up on feedback that arrived while no device was connected.
    while let Ok(ev) = module_events.try_recv() {
        host.apply(ev);
    }
    let (state_tx, state_rx) = watch::channel(host.theme_state());
    let display = display::spawn(
        dev.clone(),
        session.theme,
        state_rx,
        tokio::runtime::Handle::current(),
        display::Settings { quality: session.quality, diff: DiffSettings::default() },
    );

    let mut lights: HashMap<Light, Rgb> = HashMap::new();
    sync_lights(&*dev, host, &mut lights).await;

    let mut keepalive = tokio::time::interval(Duration::from_secs(1));
    let ended = loop {
        tokio::select! {
            _ = &mut *shutdown => break Ended::Shutdown,
            ev = events.recv() => match ev {
                Some(DeviceEvent::Input(input)) => {
                    if host.input(input) {
                        publish(&state_tx, host);
                        sync_lights(&*dev, host, &mut lights).await;
                    }
                }
                Some(DeviceEvent::Disconnected) | None => break Ended::DeviceLost,
            },
            Some(ev) = module_events.recv() => {
                if host.apply(ev) {
                    publish(&state_tx, host);
                    sync_lights(&*dev, host, &mut lights).await;
                }
            },
            _ = keepalive.tick() => {
                if let Err(e) = dev.keep_alive().await {
                    warn!("keep-alive failed: {e:#}");
                }
            }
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

/// Hand the display loop new state only if it differs. A module confirming the value the
/// host already showed optimistically would otherwise cost a render that changes nothing.
fn publish(tx: &watch::Sender<lighthouse_core::theme::State>, host: &Host) {
    let next = host.theme_state();
    tx.send_if_modified(|current| {
        if *current == next {
            return false;
        }
        *current = next;
        true
    });
}

/// Send only LEDs whose colour changed.
async fn sync_lights(dev: &impl Controller, host: &Host, current: &mut HashMap<Light, Rgb>) {
    for (light, colour) in host.lights() {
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
    use lighthouse_core::input::{Button, InputEvent};

    /// The shipped config binds cleanly to the built-in modules, and the default theme uses
    /// only state the host provides, on every page.
    #[tokio::test]
    async fn default_config_and_theme_fit_together() {
        let config = Config::load(&repo_file("config/default.json")).unwrap();
        let (mut host, mut rx) = Host::start(&config, builtin_modules()).unwrap();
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
}
