//! Updating Lighthouse from its GitHub releases.
//!
//! Each release carries a `latest.json` (see docs/building.md) naming, for each platform, the
//! update file and its signature. Lighthouse fetches it from the latest release a little after
//! starting and then once a day (unless the config's `check_for_updates` is off), and
//! whenever the tray menu or the settings page asks.
//!
//! Installing, which only happens when the user asks:
//! 1. download the file and check its signature against the public key built into the app
//!    (`assets/update-key.pub`), so only updates made with the release key are accepted;
//! 2. stop the daemon cleanly, which releases the Mix Create (main.rs);
//! 3. install it: on Windows, run the installer in passive mode (a progress bar, no
//!    questions), which starts the new version when it's done; on macOS, replace the app
//!    bundle in place and open it again; on Linux, replace the AppImage file and start it
//!    again (a copy installed from a .deb leaves updating to the package manager).
//!
//! The download is the app's own, so it has no "downloaded from the internet" mark, and
//! neither SmartScreen nor Gatekeeper stops it.

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::{Config, Error, Update, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode};
use lighthoused::app::{Shared, UpdateRequest, UpdateState, UpdateStatus};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{error, info, warn};

/// The latest release's update information. `LIGHTHOUSE_UPDATE_URL` replaces it, for testing
/// updates from a local server (they must still be signed with the release key).
const ENDPOINT: &str = "https://github.com/mcumbers/Lighthouse/releases/latest/download/latest.json";

/// The public half of the key releases are signed with, from `assets/update-key.pub` (build.rs).
/// A build without it can't update.
const PUBLIC_KEY: Option<&str> = option_env!("LIGHTHOUSE_UPDATE_KEY");

/// The first automatic check, after starting; then one a day.
const FIRST_CHECK: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// An update, downloaded and verified, ready to install once the daemon has stopped.
pub struct Downloaded {
    update: Update,
    bytes: Vec<u8>,
}

impl Downloaded {
    pub fn version(&self) -> &str {
        &self.update.version
    }
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Start the updater's thread. `ready` is called (once) with a downloaded update; the app
/// then stops the daemon and calls [`install`]. Returns the way to send it requests, or
/// `None` if this build can't update.
pub fn start(shared: Arc<Shared>, ready: impl Fn(Box<Downloaded>) + Send + 'static) -> Option<Sender<UpdateRequest>> {
    let cant_install = cant_install();
    set(&shared, |s| {
        *s = UpdateStatus {
            supported: PUBLIC_KEY.is_some(),
            cant_install: cant_install.clone(),
            current: current_version().into(),
            ..Default::default()
        }
    });
    let Some(key) = PUBLIC_KEY else {
        info!("this build has no update key (assets/update-key.pub), so it doesn't check for updates");
        return None;
    };
    let (tx, rx) = mpsc::channel();
    let result = std::thread::Builder::new().name("updates".into()).spawn(move || {
        let mut next_auto = Instant::now() + FIRST_CHECK;
        let mut found: Option<Update> = None;
        loop {
            let request = match rx.recv_timeout(next_auto.saturating_duration_since(Instant::now())) {
                Ok(r) => Some(r),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            match request {
                None => {
                    next_auto = Instant::now() + EVERY;
                    let automatic = shared.config.read().unwrap().as_ref().is_none_or(|c| c.check_for_updates);
                    if automatic {
                        found = check(&shared, key);
                    }
                }
                Some(UpdateRequest::Check) => found = check(&shared, key),
                Some(UpdateRequest::Install) => {
                    if let Some(why) = &cant_install {
                        set(&shared, |s| s.error = Some(why.clone()));
                        continue;
                    }
                    if found.is_none() {
                        found = check(&shared, key);
                    }
                    let Some(update) = found.take() else { continue };
                    match download(&shared, &update) {
                        Some(bytes) => {
                            set(&shared, |s| s.state = UpdateState::Installing);
                            ready(Box::new(Downloaded { update, bytes }));
                            return;
                        }
                        None => found = Some(update),
                    }
                }
            }
        }
    });
    match result {
        Ok(_) => Some(tx),
        Err(e) => {
            error!("couldn't start the updater: {e}");
            None
        }
    }
}

/// Look for a newer version. Returns it if there is one.
fn check(shared: &Shared, key: &str) -> Option<Update> {
    set(shared, |s| {
        s.state = UpdateState::Checking;
        s.error = None;
    });
    let result = updater_config(key).and_then(|(builder, endpoint)| {
        info!("checking for updates: {endpoint}");
        Ok(builder.build()?.check()?)
    });
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).ok();
    match result {
        Ok(Some(update)) => {
            info!("Lighthouse {} is available", update.version);
            set(shared, |s| {
                s.state = UpdateState::Available;
                s.available = Some(update.version.clone());
                s.notes = update.body.clone().filter(|n| !n.trim().is_empty());
                s.checked_at = now;
            });
            Some(update)
        }
        Ok(None) => {
            info!("Lighthouse is up to date");
            up_to_date(shared, now);
            None
        }
        // The latest release has no update information (a release made by hand, without
        // latest.json): nothing to install.
        Err(e) if matches!(e.downcast_ref::<Error>(), Some(Error::ReleaseNotFound)) => {
            warn!("the latest release has no update information");
            up_to_date(shared, now);
            None
        }
        Err(e) => {
            warn!("couldn't check: {e:#}");
            set(shared, |s| {
                s.state = UpdateState::Failed;
                s.error = Some(format!("Couldn't check for updates: {e}"));
            });
            None
        }
    }
}

fn up_to_date(shared: &Shared, now: Option<u64>) {
    set(shared, |s| {
        s.state = UpdateState::UpToDate;
        s.available = None;
        s.notes = None;
        s.checked_at = now;
    });
}

/// Download the update and check its signature (the updater refuses a file that doesn't
/// match). Progress goes to the status.
fn download(shared: &Shared, update: &Update) -> Option<Vec<u8>> {
    info!("downloading {}", update.download_url);
    set(shared, |s| {
        s.state = UpdateState::Downloading;
        s.progress = None;
        s.error = None;
    });
    let received = std::cell::Cell::new(0u64);
    let result = update.download_extended(
        |chunk, total| {
            received.set(received.get() + chunk as u64);
            if let Some(total) = total.filter(|t| *t > 0) {
                let percent = (received.get() * 100 / total).min(100) as u8;
                let changed = shared.status.read().unwrap().update.progress != Some(percent);
                if changed {
                    set(shared, |s| s.progress = Some(percent));
                }
            }
        },
        || {},
    );
    match result {
        Ok(bytes) => {
            info!("downloaded and verified Lighthouse {} ({} bytes)", update.version, bytes.len());
            Some(bytes)
        }
        Err(e) => {
            warn!("couldn't download: {e}");
            let message = match e {
                Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => {
                    "The update's signature didn't match, so it wasn't installed.".to_string()
                }
                e => format!("Couldn't download the update: {e}"),
            };
            // It's still available: the error says why it isn't installed.
            set(shared, |s| {
                s.state = UpdateState::Available;
                s.progress = None;
                s.error = Some(message);
            });
            None
        }
    }
}

fn updater_config(key: &str) -> anyhow::Result<(UpdaterBuilder, String)> {
    let endpoint = std::env::var("LIGHTHOUSE_UPDATE_URL").unwrap_or_else(|_| ENDPOINT.into());
    let config = Config {
        endpoints: vec![endpoint.parse()?],
        pubkey: key.into(),
        windows: Some(WindowsConfig {
            install_mode: Some(WindowsUpdateInstallMode::Passive),
            installer_args: None,
        }),
    };
    let builder = UpdaterBuilder::new(Version::parse(current_version())?, config)
        .header("User-Agent", format!("Lighthouse/{}", current_version()))?
        .timeout(Duration::from_secs(300));
    Ok((builder, endpoint))
}

/// Why this copy can't replace itself, if it can't.
fn cant_install() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    if exe.components().any(|c| c.as_os_str() == "target") {
        return Some("This is a development build. Install Lighthouse from a release to update it.".into());
    }
    if cfg!(target_os = "macos") {
        let path = exe.to_string_lossy();
        if path.starts_with("/Volumes/") || path.contains("/AppTranslocation/") {
            return Some("Move Lighthouse into your Applications folder first, then open it from there.".into());
        }
        if !path.contains(".app/Contents/MacOS/") {
            return Some("Only the Lighthouse app can update itself.".into());
        }
    }
    // Linux: the AppImage replaces itself; a package (.deb) is updated like any other.
    if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_none() {
        return Some(
            "This copy was installed from a package: download the new .deb from the release, or use your package manager."
                .into(),
        );
    }
    None
}

/// Install a downloaded update, once the daemon has stopped. On Windows this starts the
/// installer and exits; on macOS it replaces the app and opens the new one. If installing
/// fails, this version starts again.
pub fn install(downloaded: Box<Downloaded>) {
    let Downloaded { update, bytes } = *downloaded;
    info!("installing Lighthouse {}", update.version);
    // Windows: `install` exits the process, so write out the log first.
    #[cfg(windows)]
    crate::flush_logs();
    match update.install(bytes) {
        Ok(()) => {
            info!("installed Lighthouse {}; starting it", update.version);
            relaunch(Some(&update.extract_path));
        }
        Err(e) => {
            error!("couldn't install Lighthouse {}: {e}", update.version);
            relaunch(None);
        }
    }
}

/// Start Lighthouse again once this process has exited: `app` (the updated macOS bundle or
/// AppImage), or this program.
fn relaunch(app: Option<&std::path::Path>) {
    #[cfg(unix)]
    {
        // A second copy started now would only bring this one's window forward (main.rs), so
        // wait for this process to end. macOS opens the bundle; Linux runs the AppImage.
        let target = match app {
            Some(app) => app.to_path_buf(),
            None => match crate::autostart::this_program() {
                Ok(exe) => exe,
                Err(_) => return,
            },
        };
        let start = if cfg!(target_os = "macos") { r#"open "$2""# } else { r#"exec "$2""# };
        let script = format!(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; {start}"#);
        let result = std::process::Command::new("/bin/sh")
            .args(["-c", &script, "sh"])
            .arg(std::process::id().to_string())
            .arg(target)
            .spawn();
        if let Err(e) = result {
            error!("couldn't start Lighthouse again: {e}");
        }
    }
    #[cfg(windows)]
    {
        // Windows reaches this only when installing failed: start this version again. (The
        // settings port is free: the daemon has stopped.)
        let _ = app;
        if let Ok(exe) = std::env::current_exe()
            && let Err(e) = std::process::Command::new(exe).spawn()
        {
            error!("couldn't start Lighthouse again: {e}");
        }
    }
}

fn set(shared: &Shared, change: impl FnOnce(&mut UpdateStatus)) {
    change(&mut shared.status.write().unwrap().update);
}
