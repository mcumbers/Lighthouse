//! Lighthouse daemon.
//!
//! Connects to a BEACN Mix Create (waiting if it's absent or the BEACN App holds it), turns
//! input into app state, and keeps the screen and LEDs in sync with that state through the
//! theme. Reconnects if the device is unplugged. Ctrl+C shuts down cleanly: the in-flight
//! image finishes, then the device is blanked and released.
//!
//! Usage: lighthoused [--theme path/to/index.html] [--quality 1-100] [--exit-after SECONDS]
//! Logging: RUST_LOG=lighthoused=debug for per-frame details.

mod display;
mod state;

use anyhow::Context;
use lighthouse_beacn::{MixCreate, OpenError};
use lighthouse_core::device::{Controller, DeviceEvent};
use lighthouse_core::frame::DiffSettings;
use lighthouse_core::input::{Light, Rgb};
use lighthouse_core::theme::Theme;
use state::AppState;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tracing::{error, info, warn};

struct Args {
    theme: PathBuf,
    quality: u8,
    /// Shut down cleanly after this long (for testing without killing the process).
    exit_after: Option<Duration>,
}

fn parse_args() -> Args {
    let mut theme = None;
    let mut quality = 80;
    let mut exit_after = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--theme" => theme = it.next().map(PathBuf::from),
            "--quality" => quality = it.next().and_then(|v| v.parse().ok()).unwrap_or(80),
            "--exit-after" => exit_after = it.next().and_then(|v| v.parse().ok()).map(Duration::from_secs_f64),
            other => warn!("ignoring unknown argument {other}"),
        }
    }
    let theme = theme.unwrap_or_else(default_theme);
    Args { theme, quality: quality.clamp(1, 100), exit_after }
}

/// `themes/default/index.html` in the working directory, or in the repo when run via cargo.
fn default_theme() -> PathBuf {
    let rel = PathBuf::from("themes/default/index.html");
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
                .unwrap_or_else(|_| "info,lighthoused=info".into()),
        )
        .init();

    let args = parse_args();
    let theme = Theme::load(&args.theme)
        .with_context(|| format!("loading theme {}", args.theme.display()))?;
    info!("theme: {}", args.theme.display());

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
            return Ok(());
        };
        info!("connected: Mix Create serial {} firmware {}", dev.serial(), dev.firmware());

        match run(dev, events, theme.clone(), args.quality, &mut shutdown).await {
            Ended::Shutdown => {
                info!("shut down cleanly");
                return Ok(());
            }
            Ended::DeviceLost => {
                warn!("device disconnected; waiting for it to come back");
            }
        }
    }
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

async fn run(
    dev: MixCreate,
    mut events: mpsc::UnboundedReceiver<DeviceEvent>,
    theme: Theme,
    quality: u8,
    shutdown: &mut Shutdown,
) -> Ended {
    let dev = Arc::new(dev);
    let mut app = AppState::default();
    let (state_tx, state_rx) = watch::channel(app.to_theme_state());
    let display = display::spawn(
        dev.clone(),
        theme,
        state_rx,
        tokio::runtime::Handle::current(),
        display::Settings { quality, diff: DiffSettings::default() },
    );

    let mut lights: HashMap<Light, Rgb> = HashMap::new();
    sync_lights(&*dev, &app, &mut lights).await;

    let mut keepalive = tokio::time::interval(Duration::from_secs(1));
    let ended = loop {
        tokio::select! {
            _ = &mut *shutdown => break Ended::Shutdown,
            ev = events.recv() => match ev {
                Some(DeviceEvent::Input(input)) => {
                    if app.apply(input) {
                        state_tx.send_replace(app.to_theme_state());
                        sync_lights(&*dev, &app, &mut lights).await;
                    }
                }
                Some(DeviceEvent::Disconnected) | None => break Ended::DeviceLost,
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

/// Send only LEDs whose colour changed.
async fn sync_lights(dev: &impl Controller, app: &AppState, current: &mut HashMap<Light, Rgb>) {
    for (light, colour) in app.lights() {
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
