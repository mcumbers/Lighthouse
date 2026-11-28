//! The bindings file (config version 2). The settings UI will read and write this through
//! the daemon; for now it is a JSON file.
//!
//! ```json
//! {
//!   "version": 2,
//!   "global": { "mix": { "press": { "action": "local.toggle" } } },
//!   "pages": [
//!     { "name": "Main",
//!       "controls": {
//!         "dial1": { "label": "Office", "knob": { "action": "homeassistant.light", "settings": { "entity": "light.office" } } },
//!         "dial2": { "turn": { "action": "system.volume" }, "press": { "action": "system.media" } },
//!         "mute1": { "press": { "action": "system.mic_mute" } } } }
//!   ]
//! }
//! ```
//!
//! `global` controls apply on every page unless that page binds the same control.
//!
//! Any control can also have an `alt` section with the same shape (minus a nested `alt`):
//! those bindings replace the normal ones while a button bound to `lighthouse.alt` is held.
//!
//! ```json
//! "mix":   { "press": { "action": "lighthouse.alt" } },
//! "dial1": { "turn": { "action": "system.volume" },
//!            "alt":  { "label": "Spotify", "turn": { "action": "system.volume", "settings": { "target": "app", "app": "spotify.exe" } } } }
//! ```

use crate::manifest::Slot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    /// Settings for the device itself (screen brightness, timeout, picture quality).
    #[serde(default)]
    pub device: DeviceSettings,
    #[serde(default)]
    pub global: BTreeMap<String, ControlConfig>,
    pub pages: Vec<Page>,
}

/// The Mix Create's own settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    /// Screen brightness, 1-100.
    pub brightness: u8,
    /// Seconds without input before the screen dims; `null` for never.
    pub dim_after_secs: Option<u32>,
    /// Seconds without input before the screen turns off; `null` for never.
    pub off_after_secs: Option<u32>,
    /// Also turn the button lights off when the screen turns off.
    pub lights_off_with_screen: bool,
    /// JPEG quality of what's sent to the screen, 1-100. Lower sends less data but shows
    /// compression artefacts around text.
    pub jpeg_quality: u8,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            brightness: 40,
            dim_after_secs: Some(180),
            off_after_secs: Some(900),
            lights_off_with_screen: true,
            jpeg_quality: 100,
        }
    }
}

/// Longest idle timer: a day.
pub const MAX_IDLE_SECS: u32 = 86_400;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub controls: BTreeMap<String, ControlConfig>,
}

/// One physical control's bindings. Knobs use `knob`, or `turn` and/or `press`; buttons use
/// `press`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlConfig {
    /// Overrides any label the action reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knob: Option<BindingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<BindingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press: Option<BindingConfig>,
    /// Alternate bindings, active while a `lighthouse.alt` button is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<Box<ControlConfig>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindingConfig {
    /// `module.action`, e.g. `system.volume`.
    pub action: String,
    #[serde(default = "empty_object")]
    pub settings: serde_json::Value,
}

fn empty_object() -> serde_json::Value {
    serde_json::Value::Object(Default::default())
}

impl BindingConfig {
    /// Split `module.action` at the first dot.
    pub fn module_and_action(&self) -> Option<(&str, &str)> {
        self.action.split_once('.')
    }
}

/// Every control id on the Mix Create.
pub const CONTROL_IDS: [&str; 11] = [
    "dial1", "dial2", "dial3", "dial4", "mute1", "mute2", "mute3", "mute4", "mix", "page_left", "page_right",
];

pub fn is_knob(control: &str) -> bool {
    control.starts_with("dial")
}

impl ControlConfig {
    /// The bound slots with the manifest slot each one needs. Config key names are kept for
    /// binding ids: `knob`, `turn`, `press`.
    pub fn slots(&self, control: &str) -> Vec<(&'static str, Slot, &BindingConfig)> {
        let mut out = Vec::new();
        if is_knob(control) {
            if let Some(b) = &self.knob {
                out.push(("knob", Slot::Knob, b));
            }
            if let Some(b) = &self.turn {
                out.push(("turn", Slot::KnobTurn, b));
            }
            if let Some(b) = &self.press {
                out.push(("press", Slot::KnobPress, b));
            }
        } else if let Some(b) = &self.press {
            out.push(("press", Slot::Button, b));
        }
        out
    }
}

impl Config {
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let config: Config = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        config.check()?;
        Ok(config)
    }

    /// Structural checks that don't need modules: version, known controls, no conflicting slots.
    pub fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.version == VERSION, "config version {} is not supported (expected {VERSION})", self.version);
        anyhow::ensure!(!self.pages.is_empty(), "config needs at least one page");
        let d = &self.device;
        anyhow::ensure!((1..=100).contains(&d.brightness), "device brightness must be 1-100, got {}", d.brightness);
        for (what, secs) in [("dim", d.dim_after_secs), ("screen-off", d.off_after_secs)] {
            if let Some(s) = secs {
                anyhow::ensure!((10..=MAX_IDLE_SECS).contains(&s), "{what} timer must be 10-{MAX_IDLE_SECS} seconds or never, got {s}");
            }
        }
        anyhow::ensure!((1..=100).contains(&d.jpeg_quality), "picture quality must be 1-100, got {}", d.jpeg_quality);
        let sections = std::iter::once(("global".to_string(), &self.global))
            .chain(self.pages.iter().enumerate().map(|(i, p)| (format!("page {}", i + 1), &p.controls)));
        for (where_, controls) in sections {
            for (id, c) in controls {
                anyhow::ensure!(CONTROL_IDS.contains(&id.as_str()), "{where_}: unknown control {id:?}");
                check_control(&where_, id, c)?;
                if let Some(alt) = &c.alt {
                    anyhow::ensure!(alt.alt.is_none(), "{where_}: {id}: an alt section can't have its own alt");
                    check_control(&where_, &format!("{id} (alt)"), alt)?;
                }
            }
        }
        Ok(())
    }
}

fn check_control(where_: &str, id: &str, c: &ControlConfig) -> anyhow::Result<()> {
    if is_knob(id) {
        anyhow::ensure!(
            c.knob.is_none() || (c.turn.is_none() && c.press.is_none()),
            "{where_}: {id} binds a whole-knob action and also turn/press"
        );
    } else {
        anyhow::ensure!(c.knob.is_none() && c.turn.is_none(), "{where_}: {id} is a button; only \"press\" can be bound");
    }
    for (_, _, b) in c.slots(id) {
        anyhow::ensure!(b.module_and_action().is_some(), "{where_}: {id}: action {:?} should be module.action", b.action);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> anyhow::Result<Config> {
        let c: Config = serde_json::from_str(json)?;
        c.check()?;
        Ok(c)
    }

    #[test]
    fn parses_example() {
        let c = parse(
            r#"{ "version": 2,
                 "global": { "mix": { "press": { "action": "local.toggle" } } },
                 "pages": [{ "name": "Main", "controls": {
                    "dial1": { "label": "Office", "knob": { "action": "homeassistant.light", "settings": { "entity": "light.office" } } },
                    "dial2": { "turn": { "action": "system.volume" }, "press": { "action": "system.media" } } } }] }"#,
        )
        .unwrap();
        let dial1 = &c.pages[0].controls["dial1"];
        assert_eq!(dial1.label.as_deref(), Some("Office"));
        let slots = dial1.slots("dial1");
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].1, Slot::Knob);
        assert_eq!(slots[0].2.module_and_action(), Some(("homeassistant", "light")));
        assert_eq!(c.pages[0].controls["dial2"].slots("dial2").len(), 2);
        assert_eq!(c.global["mix"].slots("mix")[0].1, Slot::Button);
    }

    #[test]
    fn rejects_bad_configs() {
        let page = |controls: &str| format!(r#"{{ "version": 2, "pages": [{{ "controls": {controls} }}] }}"#);
        assert!(parse(r#"{ "version": 1, "pages": [{}] }"#).is_err(), "old version");
        assert!(parse(r#"{ "version": 2, "pages": [] }"#).is_err(), "no pages");
        assert!(parse(&page(r#"{ "dial9": {} }"#)).is_err(), "unknown control");
        let device = |d: &str| format!(r#"{{ "version": 2, "device": {d}, "pages": [{{}}] }}"#);
        assert!(parse(&device(r#"{ "brightness": 0 }"#)).is_err(), "brightness 0");
        assert!(parse(&device(r#"{ "dim_after_secs": 5 }"#)).is_err(), "timeout too short");
        assert!(parse(&device(r#"{ "off_after_secs": 100000 }"#)).is_err(), "timeout too long");
        let never = parse(&device(r#"{ "dim_after_secs": null, "off_after_secs": null }"#)).unwrap();
        assert_eq!((never.device.dim_after_secs, never.device.off_after_secs), (None, None), "null means never");
        let old = parse(&device(r#"{ "dim_after_secs": 180 }"#)).unwrap();
        assert_eq!(old.device.off_after_secs, Some(900), "older configs get the default screen-off timer");
        assert!(parse(&device(r#"{ "jpeg_quality": 101 }"#)).is_err(), "quality > 100");
        let ok = parse(&device(r#"{ "brightness": 70 }"#)).unwrap();
        assert_eq!(ok.device, DeviceSettings { brightness: 70, ..Default::default() }, "missing fields use defaults");
        assert!(parse(&page(r#"{ "dial1": { "knob": { "action": "a.b" }, "turn": { "action": "a.c" } } }"#)).is_err(), "knob + turn");
        assert!(parse(&page(r#"{ "mute1": { "turn": { "action": "a.b" } } }"#)).is_err(), "turn on a button");
        assert!(parse(&page(r#"{ "mute1": { "press": { "action": "nodot" } } }"#)).is_err(), "action without module");
        assert!(parse(&page(r#"{ "mute1": { "alt": { "turn": { "action": "a.b" } } } }"#)).is_err(), "turn on a button's alt");
        assert!(parse(&page(r#"{ "mute1": { "alt": { "alt": {} } } }"#)).is_err(), "nested alt");
        assert!(parse(&page(r#"{ "dial1": { "alt": { "knob": { "action": "a.b" }, "press": { "action": "a.c" } } } }"#)).is_err(), "alt knob + press");
        assert!(parse(&page(r#"{ "dial1": { "turn": { "action": "a.b" }, "alt": { "knob": { "action": "a.c" } } } }"#)).is_ok(), "alt can differ in shape");
    }
}
