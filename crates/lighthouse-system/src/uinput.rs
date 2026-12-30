//! Linux, on Wayland: keystrokes, scrolling and media keys from a virtual input device.
//!
//! Wayland doesn't let one app send input to others, so `enigo`'s X11 events only reach apps
//! running through XWayland. A device made with `/dev/uinput` is real input to the kernel,
//! so every compositor (GNOME, KDE, wlroots) and every app gets it, including the media keys
//! the desktop handles itself. Writing to `/dev/uinput` needs the rule in
//! `assets/linux/70-lighthouse.rules` (or membership of a group that has it).
//!
//! The device sends physical key codes, which the compositor turns into characters with the
//! user's keyboard layout. So a letter is looked up in that layout with xkbcommon (on a
//! German layout, `Ctrl+Z` is the key labelled Z, where US keyboards have Y), along with
//! the Shift or AltGr it needs. The layout comes from `LIGHTHOUSE_KEYBOARD_LAYOUT`, then
//! GNOME's or KDE's settings, then the system's (`/etc/default/keyboard`), then `us`; it's
//! read once, so a change takes a restart of Lighthouse.
//!
//! The device is made on first use and kept: a new device takes the compositor a moment to
//! notice.

use enigo::Key;
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, EventType, InputEvent, KeyCode, RelativeAxisCode};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use xkbcommon::xkb;

/// Whether this is a Wayland session, where the virtual device is used instead of X11.
pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t.eq_ignore_ascii_case("wayland"))
}

const NOTCH_HI_RES: i32 = 120;

fn device() -> anyhow::Result<std::sync::MutexGuard<'static, VirtualDevice>> {
    static DEVICE: OnceLock<Mutex<VirtualDevice>> = OnceLock::new();
    if let Some(d) = DEVICE.get() {
        return Ok(d.lock().unwrap());
    }
    let mut keys = AttributeSet::<KeyCode>::new();
    // Every ordinary key, the media and volume keys, and the mouse buttons (so the device also
    // counts as a mouse, which its wheel needs).
    for code in 1..=248u16 {
        keys.insert(KeyCode(code));
    }
    for b in [KeyCode::BTN_LEFT, KeyCode::BTN_RIGHT, KeyCode::BTN_MIDDLE] {
        keys.insert(b);
    }
    let mut axes = AttributeSet::<RelativeAxisCode>::new();
    for a in [
        RelativeAxisCode::REL_X,
        RelativeAxisCode::REL_Y,
        RelativeAxisCode::REL_WHEEL,
        RelativeAxisCode::REL_HWHEEL,
        RelativeAxisCode::REL_WHEEL_HI_RES,
        RelativeAxisCode::REL_HWHEEL_HI_RES,
    ] {
        axes.insert(a);
    }
    let built = VirtualDevice::builder()
        .and_then(|b| b.name("Lighthouse").with_keys(&keys))
        .and_then(|b| b.with_relative_axes(&axes))
        .and_then(|b| b.build());
    let dev = match built {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied || e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!(
                "keystrokes on Wayland need access to /dev/uinput: install Lighthouse's device permissions (see Lighthouse on Linux), then restart the computer"
            )
        }
        Err(e) => anyhow::bail!("couldn't make the virtual keyboard: {e}"),
    };
    // Give the compositor time to pick the new device up, or the first keys are lost.
    std::thread::sleep(Duration::from_millis(300));
    let _ = DEVICE.set(Mutex::new(dev));
    Ok(DEVICE.get().expect("just set").lock().unwrap())
}

fn key_event(code: u16, down: bool) -> InputEvent {
    InputEvent::new(EventType::KEY.0, code, down as i32)
}

/// Press or release one key, by its evdev code.
pub fn send_key(code: u16, down: bool) -> anyhow::Result<()> {
    device()?.emit(&[key_event(code, down)])?;
    Ok(())
}

/// Press the modifiers, tap the key, release them.
pub fn send_shortcut(modifiers: &[Key], key: Key) -> anyhow::Result<()> {
    let (code, extra) = code_for(key)?;
    let mut held: Vec<u16> = modifiers.iter().map(|m| code_for(*m).map(|(c, _)| c)).collect::<anyhow::Result<_>>()?;
    for m in extra {
        if !held.contains(&m) {
            held.push(m);
        }
    }
    let mut dev = device()?;
    let pause = || std::thread::sleep(Duration::from_millis(4));
    for m in &held {
        dev.emit(&[key_event(*m, true)])?;
        pause();
    }
    dev.emit(&[key_event(code, true)])?;
    pause();
    dev.emit(&[key_event(code, false)])?;
    pause();
    for m in held.iter().rev() {
        dev.emit(&[key_event(*m, false)])?;
        pause();
    }
    Ok(())
}

/// Scroll by whole notches: positive is down (vertical) or right (horizontal).
pub fn scroll(vertical: bool, notches: i32) -> anyhow::Result<()> {
    // The wheel counts up as positive; the horizontal wheel counts right as positive.
    let n = if vertical { -notches } else { notches };
    let (wheel, hi_res) = if vertical {
        (RelativeAxisCode::REL_WHEEL, RelativeAxisCode::REL_WHEEL_HI_RES)
    } else {
        (RelativeAxisCode::REL_HWHEEL, RelativeAxisCode::REL_HWHEEL_HI_RES)
    };
    device()?.emit(&[
        InputEvent::new(EventType::RELATIVE.0, hi_res.0, n * NOTCH_HI_RES),
        InputEvent::new(EventType::RELATIVE.0, wheel.0, n),
    ])?;
    Ok(())
}

const SHIFT: u16 = KeyCode::KEY_LEFTSHIFT.0;
const ALTGR: u16 = KeyCode::KEY_RIGHTALT.0;

/// The key code for a key, and the modifiers it needs (a character's Shift or AltGr).
fn code_for(key: Key) -> anyhow::Result<(u16, Vec<u16>)> {
    let fixed = |k: KeyCode| Ok((k.0, Vec::new()));
    match key {
        Key::Control => fixed(KeyCode::KEY_LEFTCTRL),
        Key::Shift => fixed(KeyCode::KEY_LEFTSHIFT),
        Key::Alt => fixed(KeyCode::KEY_LEFTALT),
        Key::Meta => fixed(KeyCode::KEY_LEFTMETA),
        Key::Return => fixed(KeyCode::KEY_ENTER),
        Key::Tab => fixed(KeyCode::KEY_TAB),
        Key::Space => fixed(KeyCode::KEY_SPACE),
        Key::Escape => fixed(KeyCode::KEY_ESC),
        Key::Backspace => fixed(KeyCode::KEY_BACKSPACE),
        Key::Delete => fixed(KeyCode::KEY_DELETE),
        Key::Home => fixed(KeyCode::KEY_HOME),
        Key::End => fixed(KeyCode::KEY_END),
        Key::PageUp => fixed(KeyCode::KEY_PAGEUP),
        Key::PageDown => fixed(KeyCode::KEY_PAGEDOWN),
        Key::UpArrow => fixed(KeyCode::KEY_UP),
        Key::DownArrow => fixed(KeyCode::KEY_DOWN),
        Key::LeftArrow => fixed(KeyCode::KEY_LEFT),
        Key::RightArrow => fixed(KeyCode::KEY_RIGHT),
        Key::MediaPlayPause => fixed(KeyCode::KEY_PLAYPAUSE),
        Key::MediaNextTrack => fixed(KeyCode::KEY_NEXTSONG),
        Key::MediaPrevTrack => fixed(KeyCode::KEY_PREVIOUSSONG),
        Key::VolumeUp => fixed(KeyCode::KEY_VOLUMEUP),
        Key::VolumeDown => fixed(KeyCode::KEY_VOLUMEDOWN),
        Key::VolumeMute => fixed(KeyCode::KEY_MUTE),
        Key::F1 => fixed(KeyCode::KEY_F1),
        Key::F2 => fixed(KeyCode::KEY_F2),
        Key::F3 => fixed(KeyCode::KEY_F3),
        Key::F4 => fixed(KeyCode::KEY_F4),
        Key::F5 => fixed(KeyCode::KEY_F5),
        Key::F6 => fixed(KeyCode::KEY_F6),
        Key::F7 => fixed(KeyCode::KEY_F7),
        Key::F8 => fixed(KeyCode::KEY_F8),
        Key::F9 => fixed(KeyCode::KEY_F9),
        Key::F10 => fixed(KeyCode::KEY_F10),
        Key::F11 => fixed(KeyCode::KEY_F11),
        Key::F12 => fixed(KeyCode::KEY_F12),
        Key::F13 => fixed(KeyCode::KEY_F13),
        Key::F14 => fixed(KeyCode::KEY_F14),
        Key::F15 => fixed(KeyCode::KEY_F15),
        Key::F16 => fixed(KeyCode::KEY_F16),
        Key::F17 => fixed(KeyCode::KEY_F17),
        Key::F18 => fixed(KeyCode::KEY_F18),
        Key::F19 => fixed(KeyCode::KEY_F19),
        Key::F20 => fixed(KeyCode::KEY_F20),
        Key::Unicode(c) => layout()
            .find(c)
            .ok_or_else(|| anyhow::anyhow!("the keyboard layout ({}) has no key for {c:?}", layout().name)),
        other => anyhow::bail!("{other:?} can't be sent on Wayland yet"),
    }
}

/// The user's keyboard layout, compiled, for finding which key types a character.
struct Layout {
    name: String,
    keymap: Option<xkb::Keymap>,
}

// The keymap is only read after it's made, behind the OnceLock.
unsafe impl Send for Layout {}
unsafe impl Sync for Layout {}

fn layout() -> &'static Layout {
    static LAYOUT: OnceLock<Layout> = OnceLock::new();
    LAYOUT.get_or_init(|| {
        let (layout, variant) = current_layout();
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", &layout, &variant, None, xkb::COMPILE_NO_FLAGS)
            .or_else(|| xkb::Keymap::new_from_names(&context, "", "", "us", "", None, xkb::COMPILE_NO_FLAGS));
        let name = if variant.is_empty() { layout } else { format!("{layout}({variant})") };
        tracing::info!("keyboard layout for keystrokes: {name}");
        Layout { name, keymap }
    })
}

impl Layout {
    /// The key that types `c` (as a lowercase letter, if it's one) and the modifiers it needs,
    /// preferring the fewest.
    fn find(&self, c: char) -> Option<(u16, Vec<u16>)> {
        let keymap = self.keymap.as_ref()?;
        let wanted = xkb::utf32_to_keysym(c as u32);
        let shift = 1u32 << keymap.mod_get_index(xkb::MOD_NAME_SHIFT);
        let altgr = 1u32 << keymap.mod_get_index(xkb::MOD_NAME_ISO_LEVEL3_SHIFT);
        let mut best: Option<(u16, Vec<u16>)> = None;
        keymap.key_for_each(|keymap, key| {
            // Evdev codes are xkb's minus 8; the device only has the first 248.
            let Some(code) = key.raw().checked_sub(8).and_then(|c| u16::try_from(c).ok()).filter(|c| (1..=248).contains(c))
            else {
                return;
            };
            for level in 0..keymap.num_levels_for_key(key, 0) {
                if !keymap.key_get_syms_by_level(key, 0, level).contains(&wanted) {
                    continue;
                }
                let mut masks = [0u32; 8];
                let n = keymap.key_get_mods_for_level(key, 0, level, &mut masks);
                for mask in &masks[..n] {
                    // Only Shift and AltGr: other levels (Caps Lock, Num Lock) aren't wanted.
                    if mask & !(shift | altgr) != 0 {
                        continue;
                    }
                    let mut mods = Vec::new();
                    if mask & shift != 0 {
                        mods.push(SHIFT);
                    }
                    if mask & altgr != 0 {
                        mods.push(ALTGR);
                    }
                    if best.as_ref().is_none_or(|(_, b)| mods.len() < b.len()) {
                        best = Some((code, mods));
                    }
                }
            }
        });
        best
    }
}

/// The user's layout and variant, such as ("de", "nodeadkeys").
fn current_layout() -> (String, String) {
    let split = |s: &str| -> (String, String) {
        // GNOME writes "de+nodeadkeys", and the override can be "de(nodeadkeys)".
        let s = s.trim();
        if let Some((l, v)) = s.split_once('+') {
            return (l.into(), v.into());
        }
        if let Some((l, v)) = s.strip_suffix(')').and_then(|s| s.split_once('(')) {
            return (l.into(), v.into());
        }
        (s.into(), String::new())
    };
    if let Ok(v) = std::env::var("LIGHTHOUSE_KEYBOARD_LAYOUT")
        && !v.trim().is_empty()
    {
        return split(&v);
    }
    // GNOME: the input source in use is the first of the most recently used.
    for key in ["mru-sources", "sources"] {
        let out = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.input-sources", key]).output();
        if let Ok(out) = out
            && let Some(layout) = first_gnome_source(&String::from_utf8_lossy(&out.stdout))
        {
            return split(&layout);
        }
    }
    // KDE: the first layout is the default.
    if let Some(cfg) = dirs_config().map(|d| d.join("kxkbrc"))
        && let Ok(text) = std::fs::read_to_string(cfg)
    {
        let first = |key: &str| {
            text.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.split(',').next().unwrap_or("").trim().to_string())
        };
        if let Some(layout) = first("LayoutList=").filter(|l| !l.is_empty()) {
            return (layout, first("VariantList=").unwrap_or_default());
        }
    }
    // The system's (Debian, Ubuntu).
    if let Ok(text) = std::fs::read_to_string("/etc/default/keyboard") {
        let value = |key: &str| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(key))
                .map(|v| v.trim_matches('"').split(',').next().unwrap_or("").trim().to_string())
        };
        if let Some(layout) = value("XKBLAYOUT=").filter(|l| !l.is_empty()) {
            return (layout, value("XKBVARIANT=").unwrap_or_default());
        }
    }
    ("us".into(), String::new())
}

/// From gsettings' `[('xkb', 'us'), ('xkb', 'de+nodeadkeys')]`, the first xkb layout.
fn first_gnome_source(text: &str) -> Option<String> {
    text.split("('xkb', '").nth(1)?.split('\'').next().map(str::to_string).filter(|s| !s.is_empty())
}

fn dirs_config() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gnome_sources() {
        assert_eq!(first_gnome_source("[('xkb', 'de+nodeadkeys'), ('xkb', 'us')]").as_deref(), Some("de+nodeadkeys"));
        assert_eq!(first_gnome_source("[('ibus', 'mozc-jp'), ('xkb', 'jp')]").as_deref(), Some("jp"));
        assert_eq!(first_gnome_source("@a(ss) []"), None);
    }

    /// Needs the xkb data (xkb-data), which every desktop has.
    #[test]
    fn finds_keys_in_layouts() {
        if !std::path::Path::new("/usr/share/X11/xkb").exists() {
            return;
        }
        let compile = |layout: &str| {
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            Layout { name: layout.into(), keymap: xkb::Keymap::new_from_names(&context, "", "", layout, "", None, 0) }
        };
        let us = compile("us");
        assert_eq!(us.find('z'), Some((KeyCode::KEY_Z.0, vec![])));
        assert_eq!(us.find('+'), Some((KeyCode::KEY_EQUAL.0, vec![SHIFT])));
        assert_eq!(us.find('-'), Some((KeyCode::KEY_MINUS.0, vec![])));
        let de = compile("de");
        // German keyboards swap Y and Z, and have + on its own key.
        assert_eq!(de.find('z'), Some((KeyCode::KEY_Y.0, vec![])));
        assert_eq!(de.find('+'), Some((KeyCode::KEY_RIGHTBRACE.0, vec![])));
        assert_eq!(de.find('@'), Some((KeyCode::KEY_Q.0, vec![ALTGR])));
    }
}
