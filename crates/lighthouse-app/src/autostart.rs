//! Starting Lighthouse at login: a `Run` registry entry on Windows, a LaunchAgent on macOS.
//! It's switched on the first time the app runs (from an install, not from a cargo build),
//! and from then on only by the tray menu's "Start at Login".

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use tracing::{info, warn};

fn launcher() -> anyhow::Result<AutoLaunch> {
    let exe = std::env::current_exe()?.to_string_lossy().into_owned();
    // Windows runs the Run entry as a command line: quote the path, or one with a space in it
    // (C:\Users\Jane Doe\...) would start the wrong program, or none.
    #[cfg(windows)]
    let exe = format!("\"{exe}\"");
    Ok(AutoLaunchBuilder::new()
        .set_app_name("Lighthouse")
        .set_app_path(&exe)
        .set_use_launch_agent(true)
        .build()?)
}

pub fn is_enabled() -> bool {
    launcher().and_then(|l| Ok(l.is_enabled()?)).unwrap_or(false)
}

pub fn set(on: bool) -> anyhow::Result<()> {
    let l = launcher()?;
    if on { l.enable()? } else { l.disable()? }
    info!("start at login: {}", if on { "on" } else { "off" });
    Ok(())
}

/// Switch it on the first time an installed copy runs (and keep it pointing at this copy).
pub fn enable_on_first_run() {
    let Ok(exe) = std::env::current_exe() else { return };
    // A development build (target/debug or target/release): leave the login items alone.
    if exe.components().any(|c| c.as_os_str() == "target") {
        return;
    }
    // macOS: not yet in Applications (run from the disk image, or from the temporary copy macOS
    // makes of a downloaded app): that path won't be there at the next login.
    let path = exe.to_string_lossy();
    if path.starts_with("/Volumes/") || path.contains("/AppTranslocation/") {
        return;
    }
    let Some(marker) = dirs::config_dir().map(|d| d.join("Lighthouse").join("start-at-login-set")) else { return };
    if marker.exists() {
        // Already on: write it again, so it points at this copy (quoted, which earlier
        // versions didn't do on Windows).
        if is_enabled() && let Err(e) = set(true) {
            warn!("couldn't refresh starting at login: {e:#}");
        }
        return;
    }
    if let Err(e) = set(true) {
        warn!("couldn't switch on starting at login: {e:#}");
        return;
    }
    let _ = std::fs::create_dir_all(marker.parent().unwrap());
    let _ = std::fs::write(&marker, "Lighthouse switched on starting at login once, on its first run.\n");
}
