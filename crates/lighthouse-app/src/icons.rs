//! The tray and window icons, made from `assets/icon` (see `examples/make_icons.rs`).

use tray_icon::Icon;

const TRAY_DARK: &[u8] = include_bytes!("../../../assets/icon/tray-dark.png");
const TRAY_LIGHT: &[u8] = include_bytes!("../../../assets/icon/tray-light.png");
const APP: &[u8] = include_bytes!("../../../assets/icon/app-256.png");

fn rgba(png: &[u8]) -> (Vec<u8>, u32, u32) {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).expect("bundled icon").into_rgba8();
    let (w, h) = img.dimensions();
    (img.into_raw(), w, h)
}

/// The tray icon: white on a dark taskbar, black otherwise (macOS recolours it anyway).
pub fn tray(white: bool) -> Icon {
    let (data, w, h) = rgba(if white { TRAY_LIGHT } else { TRAY_DARK });
    Icon::from_rgba(data, w, h).expect("tray icon")
}

pub fn window() -> tao::window::Icon {
    let (data, w, h) = rgba(APP);
    tao::window::Icon::from_rgba(data, w, h).expect("window icon")
}

/// Whether the Windows taskbar is dark (the default), so the tray icon should be white.
#[cfg(windows)]
pub fn taskbar_is_dark() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    // SystemUsesLightTheme: 1 = light taskbar. Missing means dark.
    key.and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme")).map(|v| v == 0).unwrap_or(true)
}

/// Linux: GNOME's top bar is always dark; KDE's panel follows the colour scheme; most other
/// panels are dark by default.
#[cfg(target_os = "linux")]
pub fn taskbar_is_dark() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop.split(':').any(|d| d.eq_ignore_ascii_case("KDE")) {
        let scheme = dirs::config_dir()
            .and_then(|d| std::fs::read_to_string(d.join("kdeglobals")).ok())
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("ColorScheme=").map(str::to_owned)));
        // No setting: Plasma's default, Breeze (light).
        return scheme.is_some_and(|s| s.to_lowercase().contains("dark"));
    }
    true
}

#[cfg(target_os = "macos")]
pub fn taskbar_is_dark() -> bool {
    false
}
