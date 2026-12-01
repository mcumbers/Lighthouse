//! Starting Lighthouse at login: a `Run` registry entry on Windows, a LaunchAgent on macOS, an
//! XDG autostart entry (`~/.config/autostart/Lighthouse.desktop`) on Linux. It's switched on
//! the first time the app runs (from an install, not from a cargo build), and from then on
//! only by the tray menu's "Start at Login".

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use std::path::PathBuf;
use tracing::{info, warn};

/// Passed by the Linux autostart entry, so the settings window stays closed (main.rs).
pub const BACKGROUND: &str = "--background";

/// The program to start: the AppImage file itself on Linux (the running program is inside it,
/// in a temporary folder that's gone once it quits), or this program.
pub fn this_program() -> std::io::Result<PathBuf> {
    if cfg!(target_os = "linux")
        && let Some(appimage) = std::env::var_os("APPIMAGE")
    {
        return Ok(appimage.into());
    }
    std::env::current_exe()
}

fn launcher() -> anyhow::Result<AutoLaunch> {
    let exe = this_program()?.to_string_lossy().into_owned();
    // Windows runs the Run entry as a command line: quote the path, or one with a space in it
    // (C:\Users\Jane Doe\...) would start the wrong program, or none.
    #[cfg(windows)]
    let exe = format!("\"{exe}\"");
    // Linux: the entry's Exec line, quoted as the desktop entry spec says.
    #[cfg(target_os = "linux")]
    let exe = desktop_quote(&exe);
    let mut builder = AutoLaunchBuilder::new();
    builder.set_app_name("Lighthouse").set_app_path(&exe).set_use_launch_agent(true);
    if cfg!(target_os = "linux") {
        builder.set_args(&[BACKGROUND]);
    }
    Ok(builder.build()?)
}

/// A path as one argument of a desktop entry's Exec line: in double quotes, with `"`, `` ` ``,
/// `$` and `\` escaped, and `%` doubled (the spec's field codes). The file's own string
/// escaping comes first, so each escaping backslash is written twice (`\\"`, and `\\\\` for
/// a backslash).
#[cfg(any(target_os = "linux", test))]
fn desktop_quote(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn is_enabled() -> bool {
    launcher().and_then(|l| Ok(l.is_enabled()?)).unwrap_or(false)
}

pub fn set(on: bool) -> anyhow::Result<()> {
    let l = launcher()?;
    // Linux: auto-launch makes `autostart` but not `~/.config`, which a new account may not
    // have yet.
    if on
        && cfg!(target_os = "linux")
        && let Some(dir) = dirs::config_dir()
    {
        std::fs::create_dir_all(dir.join("autostart"))?;
    }
    if on { l.enable()? } else { l.disable()? }
    info!("start at login: {}", if on { "on" } else { "off" });
    Ok(())
}

/// Switch it on the first time an installed copy runs (and keep it pointing at this copy).
pub fn enable_on_first_run() {
    let Ok(exe) = this_program() else { return };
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
        // versions didn't do on Windows; an AppImage that was moved).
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

#[cfg(test)]
mod tests {
    use super::desktop_quote;

    #[test]
    fn quotes_exec_paths() {
        assert_eq!(desktop_quote("/home/jo/Apps/Lighthouse.AppImage"), r#""/home/jo/Apps/Lighthouse.AppImage""#);
        assert_eq!(desktop_quote(r#"/home/jo/My "Apps"/a$b\c 100%"#), r#""/home/jo/My \\"Apps\\"/a\\$b\\\\c 100%%""#);
    }
}
