//! Keystrokes and media keys, written as text like `Ctrl+Shift+M`, `Alt+F4`, `Cmd+Space`,
//! `MediaPlayPause` or `Plus`.
//!
//! Sent with `enigo`: `SendInput` on Windows (can't reach apps running as administrator unless
//! Lighthouse is too), `CGEvent` on macOS (needs the Accessibility permission), X11 on Linux.
//! On Wayland, a virtual keyboard instead ([`crate::uinput`]).

use enigo::{Direction, Enigo, Key, Keyboard, Settings};

/// A parsed shortcut: modifiers held while one key is pressed.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    pub modifiers: Vec<Key>,
    pub key: Key,
}

fn named_key(name: &str) -> Option<Key> {
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "ctrl" | "control" => Key::Control,
        "shift" => Key::Shift,
        "alt" | "option" | "opt" => Key::Alt,
        "win" | "windows" | "cmd" | "command" | "meta" | "super" => Key::Meta,
        "enter" | "return" => Key::Return,
        "tab" => Key::Tab,
        "space" => Key::Space,
        "esc" | "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "up" => Key::UpArrow,
        "down" => Key::DownArrow,
        "left" => Key::LeftArrow,
        "right" => Key::RightArrow,
        "plus" => Key::Unicode('+'),
        "minus" => Key::Unicode('-'),
        "mediaplaypause" | "playpause" => Key::MediaPlayPause,
        "medianext" | "medianexttrack" | "nexttrack" => Key::MediaNextTrack,
        "mediaprev" | "mediaprevtrack" | "previoustrack" | "prevtrack" => Key::MediaPrevTrack,
        "volumeup" => Key::VolumeUp,
        "volumedown" => Key::VolumeDown,
        "volumemute" => Key::VolumeMute,
        f if f.starts_with('f') && f.len() > 1 && f[1..].chars().all(|c| c.is_ascii_digit()) => {
            function_key(f[1..].parse().ok()?)?
        }
        _ => {
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            Key::Unicode(c.to_ascii_lowercase())
        }
    })
}

fn function_key(n: u8) -> Option<Key> {
    Some(match n {
        1 => Key::F1,
        2 => Key::F2,
        3 => Key::F3,
        4 => Key::F4,
        5 => Key::F5,
        6 => Key::F6,
        7 => Key::F7,
        8 => Key::F8,
        9 => Key::F9,
        10 => Key::F10,
        11 => Key::F11,
        12 => Key::F12,
        13 => Key::F13,
        14 => Key::F14,
        15 => Key::F15,
        16 => Key::F16,
        17 => Key::F17,
        18 => Key::F18,
        19 => Key::F19,
        20 => Key::F20,
        _ => return None,
    })
}

fn is_modifier(k: &Key) -> bool {
    matches!(k, Key::Control | Key::Shift | Key::Alt | Key::Meta)
}

impl Shortcut {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        anyhow::ensure!(parts.iter().all(|p| !p.is_empty()), "empty key in {text:?} (write + as \"Plus\")");
        let mut keys = parts
            .iter()
            .map(|p| named_key(p).ok_or_else(|| anyhow::anyhow!("unknown key {p:?} in {text:?}")))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let key = keys.pop().expect("split yields at least one part");
        anyhow::ensure!(keys.iter().all(is_modifier), "only the last key in {text:?} can be a non-modifier");
        Ok(Shortcut { modifiers: keys, key })
    }

    /// Press the modifiers, tap the key, release the modifiers. Blocking; call off the async
    /// runtime.
    pub fn send(&self) -> anyhow::Result<()> {
        #[cfg(target_os = "linux")]
        if crate::uinput::wayland() {
            return crate::uinput::send_shortcut(&self.modifiers, self.key);
        }
        let mut enigo = Enigo::new(&Settings::default())?;
        for m in &self.modifiers {
            enigo.key(*m, Direction::Press)?;
        }
        let tapped = enigo.key(self.key, Direction::Click);
        for m in self.modifiers.iter().rev() {
            enigo.key(*m, Direction::Release)?;
        }
        Ok(tapped?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shortcuts() {
        assert_eq!(
            Shortcut::parse("Ctrl+Shift+M").unwrap(),
            Shortcut { modifiers: vec![Key::Control, Key::Shift], key: Key::Unicode('m') }
        );
        assert_eq!(Shortcut::parse("alt + F4").unwrap(), Shortcut { modifiers: vec![Key::Alt], key: Key::F4 });
        assert_eq!(Shortcut::parse("Cmd+Space").unwrap().modifiers, vec![Key::Meta]);
        assert_eq!(Shortcut::parse("MediaPlayPause").unwrap().key, Key::MediaPlayPause);
        assert_eq!(Shortcut::parse("Ctrl+Plus").unwrap().key, Key::Unicode('+'));
        assert_eq!(Shortcut::parse("F13").unwrap().key, Key::F13);
    }

    #[test]
    fn rejects_bad_shortcuts() {
        assert!(Shortcut::parse("Ctrl++").is_err(), "empty part");
        assert!(Shortcut::parse("Ctrl+Banana").is_err(), "unknown key");
        assert!(Shortcut::parse("M+Ctrl").is_err(), "modifier must come first");
        assert!(Shortcut::parse("F99").is_err());
    }
}
