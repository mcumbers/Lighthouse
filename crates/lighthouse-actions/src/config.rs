//! The bindings file (config version 3): a list of **columns**, plus the global buttons.
//!
//! A column is what sits in one of the device's four slots: the knob, the button under it,
//! and the screen area above them. The device shows a window of four consecutive columns;
//! the page buttons scroll it (by four, or by one with the navigation actions). Columns can
//! have a `group`, which the theme draws as a heading over neighbouring columns of the same
//! group; ungrouped columns get no heading.
//!
//! ```json
//! {
//!   "version": 3,
//!   "global": { "mix": { "press": { "action": "lighthouse.alt" } } },
//!   "columns": [
//!     { "group": "Desk",
//!       "dial":   { "label": "Office", "knob": { "action": "homeassistant.light", "settings": { "entity": "light.office" } } },
//!       "button": { "press": { "action": "system.mute" } } },
//!     { "dial": { "turn": { "action": "system.volume" }, "press": { "action": "system.media" } } }
//!   ]
//! }
//! ```
//!
//! `global` holds the controls outside the columns: `mix`, `page_left` and `page_right`.
//! Any control (a column's dial or button, or a global one) can also have an `alt` section
//! with the same shape, minus a nested `alt`: those bindings replace the normal ones while a
//! button bound to `lighthouse.alt` is held.
//!
//! **Cards.** The screen area above each column is a grid of slots, two wide and four high,
//! and a column's `cards` place widgets on it: `x` (0-1) and `y` (0-3) are the top-left slot,
//! `w` and `h` the size in slots. A card can be wider than its column and run on into the
//! columns after it. `shows` picks what a card displays: a `control` (a `dial` or `button`, of
//! this column or another by its 1-based `column`, or a global button), or a value a module
//! publishes, as `data` (`obs.stream.duration`). Without it a card shows its own column's
//! control of the kind its type expects. A column without `cards` gets one ring
//! card filling it, showing its knob; `"cards": []` leaves it empty. See [`crate::cards`].
//!
//! **Mode.** `"mode": "mackie"` turns the device into a Mackie Control surface for a DAW
//! (the `lighthouse-mackie` crate), with a fixed layout; `columns` and `global` are kept, unused,
//! for switching back. `mackie` names the MIDI ports for it. Without `mode`, it's `generic`.
//!
//! **Macros.** `macros` holds recorded keyboard macros, which `macro.play` bindings play by `id`.
//! Each has its key presses, with when the key goes down and up, in milliseconds from the start:
//! `{ "id": "m1", "name": "Copy", "keys": [{ "key": "KeyC", "down": 0, "up": 80 }] }`. `key` is a
//! physical key, by its web name (`KeyboardEvent.code`), and `label` what it types if that differs.
//!
//! Version 2 configs (pages of controls) are upgraded when read: each page becomes four
//! columns grouped under the page's name.

use crate::manifest::Slot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VERSION: u32 = 3;

/// Columns shown at once.
pub const WINDOW: usize = 4;

/// Controls that aren't part of a column.
pub const GLOBAL_CONTROLS: [&str; 3] = ["mix", "page_left", "page_right"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    /// Generic (your own columns) or Mackie Control.
    #[serde(default, skip_serializing_if = "Mode::is_generic")]
    pub mode: Mode,
    /// The MIDI ports Mackie Control mode uses.
    #[serde(default, skip_serializing_if = "MackieSettings::is_empty")]
    pub mackie: MackieSettings,
    /// Settings for the device itself (screen brightness, timers, picture quality).
    #[serde(default)]
    pub device: DeviceSettings,
    /// The screen's theme: a folder name in Lighthouse's `themes` folder or the user's
    /// (`default` when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Check for new versions of Lighthouse once a day (the app only; on unless turned off).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub check_for_updates: bool,
    /// `mix`, `page_left`, `page_right`.
    #[serde(default)]
    pub global: BTreeMap<String, ControlConfig>,
    #[serde(default)]
    pub columns: Vec<Column>,
    /// Recorded keyboard macros.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub macros: Vec<Macro>,
    /// Module-wide settings, by module id (e.g. `"obs": { "url": "ws://127.0.0.1:4455" }`).
    /// Fields of type `secret` are kept in the OS keychain instead, never here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modules: BTreeMap<String, serde_json::Value>,
    /// Plugins (by id) that are installed but switched off: not started, so they use nothing.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub disabled_plugins: std::collections::BTreeSet<String>,
}

/// A recorded keyboard macro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    /// What bindings refer to it by, so it can be renamed.
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub keys: Vec<MacroKey>,
}

/// One press of a key in a macro. Times are in milliseconds from the macro's start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroKey {
    /// The physical key, as browsers name it (`KeyboardEvent.code`), e.g. `KeyA`.
    pub key: String,
    /// What the key types on the layout it was recorded with, where that isn't its usual name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub down: u32,
    pub up: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The config's own columns and cards.
    #[default]
    Generic,
    /// A Mackie Control surface for a DAW, with a fixed layout.
    Mackie,
}

impl Mode {
    pub fn is_generic(&self) -> bool {
        *self == Mode::Generic
    }
}

/// MIDI ports for Mackie Control mode, each matched by part of its name. Empty on macOS and Linux: a
/// virtual "Lighthouse MCU" port; on Windows they have to be chosen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MackieSettings {
    /// Lighthouse's output: the DAW's Mackie Control input.
    pub to_daw: String,
    /// Lighthouse's input: the DAW's Mackie Control output.
    pub from_daw: String,
}

impl MackieSettings {
    pub fn is_empty(&self) -> bool {
        self.to_daw.trim().is_empty() && self.from_daw.trim().is_empty()
    }
}

/// One column: the knob, the button under it, and the screen area above them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Column {
    /// Heading shared with neighbouring columns of the same group. None: no heading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dial: Option<ControlConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<ControlConfig>,
    /// The cards drawn from this column's slots. None: one ring card filling the column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<Card>>,
}

/// Slots per column, across and down.
pub const SLOT_COLUMNS: u8 = 2;
pub const SLOT_ROWS: u8 = 4;
/// The widest a card can be: the whole screen.
pub const MAX_CARD_WIDTH: u8 = SLOT_COLUMNS * WINDOW as u8;

/// Controls a card can show: a column's knob or button, or a global button.
pub const CARD_CONTROLS: [&str; 5] = ["dial", "button", "mix", "page_left", "page_right"];

/// One card on a column's slot grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// The card type, e.g. `ring` (see [`crate::cards::card_types`]).
    #[serde(rename = "type")]
    pub kind: String,
    /// Top-left slot: 0-1 across, 0-3 down.
    #[serde(default)]
    pub x: u8,
    #[serde(default)]
    pub y: u8,
    /// Size in slots. `w` can run past the column into the next ones.
    pub w: u8,
    pub h: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shows: Option<CardSource>,
    #[serde(default = "empty_object", skip_serializing_if = "is_empty_object")]
    pub settings: serde_json::Value,
}

/// What a card displays: a control, or a value a module publishes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardSource {
    /// `dial`, `button`, or a global control (`mix`, `page_left`, `page_right`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
    /// A published value, `<module>.<key>`, e.g. `obs.scene.current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// For `dial` and `button`: which column, 1-based. None: the card's own column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
}

impl Card {
    /// What a column without `cards` shows: a ring filling it, for its knob.
    pub fn column_default() -> Self {
        Card { kind: "ring".into(), x: 0, y: 0, w: SLOT_COLUMNS, h: SLOT_ROWS, shows: None, settings: empty_object() }
    }
}

impl Column {
    /// The column's cards, with the default when it has none configured.
    pub fn cards(&self) -> Vec<Card> {
        self.cards.clone().unwrap_or_else(|| vec![Card::column_default()])
    }
}

fn is_empty_object(v: &serde_json::Value) -> bool {
    v.as_object().is_some_and(|o| o.is_empty())
}

/// The Mix Create's own settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    /// Screen brightness, 1-100.
    pub brightness: u8,
    /// Seconds without input before the screen dims, [`DIM_SECS`]. beacn-lib does the
    /// dimming, and accepts only that range; older configs' `null` (never) and other values
    /// are brought into it when read.
    #[serde(deserialize_with = "dim_secs")]
    pub dim_after_secs: u32,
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
            dim_after_secs: 180,
            off_after_secs: Some(900),
            lights_off_with_screen: true,
            jpeg_quality: 100,
        }
    }
}

/// Longest idle timer: a day.
pub const MAX_IDLE_SECS: u32 = 86_400;

/// The dim timers beacn-lib supports, in seconds.
pub const DIM_SECS: std::ops::RangeInclusive<u32> = 30..=300;

/// `dim_after_secs` as written, brought into [`DIM_SECS`]: never (`null`) becomes the
/// longest, and numbers are clamped.
fn dim_secs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let secs = Option::<u32>::deserialize(d)?.unwrap_or(*DIM_SECS.end());
    Ok(secs.clamp(*DIM_SECS.start(), *DIM_SECS.end()))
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

/// The device's control ids, as used in theme state: `dialN`/`muteN` are the knob and button
/// of the Nth visible column.
pub const CONTROL_IDS: [&str; 11] = [
    "dial1", "dial2", "dial3", "dial4", "mute1", "mute2", "mute3", "mute4", "mix", "page_left", "page_right",
];

/// Whether a control id (`dial1`, or a column part `dial`) is a knob.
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

    fn is_empty(&self) -> bool {
        self.label.is_none() && self.knob.is_none() && self.turn.is_none() && self.press.is_none() && self.alt.is_none()
    }
}

impl Config {
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    /// Parse and check a config, upgrading older versions.
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        Self::from_value(serde_json::from_str(json)?)
    }

    pub fn from_value(value: serde_json::Value) -> anyhow::Result<Self> {
        let version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
        let config = match version {
            2 => upgrade_v2(serde_json::from_value(value)?),
            3 => serde_json::from_value(value)?,
            v => anyhow::bail!("config version {v} is not supported (expected {VERSION})"),
        };
        config.check()?;
        Ok(config)
    }

    /// The highest window offset: windows start at multiples of four, so the last one may be
    /// partly empty.
    pub fn max_offset(column_count: usize) -> usize {
        column_count.div_ceil(WINDOW).max(1) * WINDOW - WINDOW
    }

    /// Structural checks that don't need modules: version, known controls, no conflicting slots.
    pub fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.version == VERSION, "config version {} is not supported (expected {VERSION})", self.version);
        let d = &self.device;
        anyhow::ensure!((1..=100).contains(&d.brightness), "device brightness must be 1-100, got {}", d.brightness);
        anyhow::ensure!(
            DIM_SECS.contains(&d.dim_after_secs),
            "dim timer must be {}-{} seconds, got {}",
            DIM_SECS.start(),
            DIM_SECS.end(),
            d.dim_after_secs
        );
        if let Some(s) = d.off_after_secs {
            anyhow::ensure!((10..=MAX_IDLE_SECS).contains(&s), "screen-off timer must be 10-{MAX_IDLE_SECS} seconds or never, got {s}");
        }
        anyhow::ensure!((1..=100).contains(&d.jpeg_quality), "picture quality must be 1-100, got {}", d.jpeg_quality);

        let mut ids = std::collections::BTreeSet::new();
        for m in &self.macros {
            anyhow::ensure!(!m.id.trim().is_empty(), "macro {:?} has no id", m.name);
            anyhow::ensure!(ids.insert(&m.id), "two macros have the id {:?}", m.id);
        }
        for (id, c) in &self.global {
            anyhow::ensure!(GLOBAL_CONTROLS.contains(&id.as_str()), "global: unknown control {id:?} (columns hold the knobs and their buttons)");
            check_with_alt("global", id, c)?;
        }
        for (i, col) in self.columns.iter().enumerate() {
            let where_ = format!("column {}", i + 1);
            if let Some(dial) = &col.dial {
                check_with_alt(&where_, "dial", dial)?;
            }
            if let Some(button) = &col.button {
                check_with_alt(&where_, "button", button)?;
            }
            for (n, card) in col.cards.iter().flatten().enumerate() {
                check_card(&format!("{where_}, card {}", n + 1), card)?;
            }
        }
        Ok(())
    }
}

/// Shape only: whether cards overlap or fit depends on the columns around them, so the host
/// checks that and skips the ones that don't.
fn check_card(where_: &str, c: &Card) -> anyhow::Result<()> {
    anyhow::ensure!(!c.kind.trim().is_empty(), "{where_}: no card type");
    anyhow::ensure!(c.x < SLOT_COLUMNS, "{where_}: x must be 0-{}, got {}", SLOT_COLUMNS - 1, c.x);
    anyhow::ensure!(c.y < SLOT_ROWS, "{where_}: y must be 0-{}, got {}", SLOT_ROWS - 1, c.y);
    anyhow::ensure!((1..=MAX_CARD_WIDTH).contains(&c.w), "{where_}: w must be 1-{MAX_CARD_WIDTH}, got {}", c.w);
    anyhow::ensure!(c.h >= 1 && c.y + c.h <= SLOT_ROWS, "{where_}: h must fit in {SLOT_ROWS} rows (y {} + h {})", c.y, c.h);
    if let Some(s) = &c.shows {
        match (&s.control, &s.data) {
            (Some(control), None) => {
                anyhow::ensure!(CARD_CONTROLS.contains(&control.as_str()), "{where_}: shows unknown control {control:?}")
            }
            (None, Some(data)) => {
                anyhow::ensure!(data.split_once('.').is_some_and(|(m, k)| !m.is_empty() && !k.is_empty()), "{where_}: data {data:?} should be module.key")
            }
            _ => anyhow::bail!("{where_}: shows needs one of control or data"),
        }
        anyhow::ensure!(s.column != Some(0), "{where_}: columns are numbered from 1");
    }
    anyhow::ensure!(c.settings.is_object(), "{where_}: settings must be an object");
    Ok(())
}

fn check_with_alt(where_: &str, id: &str, c: &ControlConfig) -> anyhow::Result<()> {
    check_control(where_, id, c)?;
    if let Some(alt) = &c.alt {
        anyhow::ensure!(alt.alt.is_none(), "{where_}: {id}: an alt section can't have its own alt");
        check_control(where_, &format!("{id} (alt)"), alt)?;
    }
    Ok(())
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

// ---------- version 2 (pages) ----------

#[derive(Deserialize)]
struct V2 {
    #[serde(default)]
    device: DeviceSettings,
    #[serde(default)]
    global: BTreeMap<String, ControlConfig>,
    #[serde(default)]
    pages: Vec<V2Page>,
}

#[derive(Deserialize)]
struct V2Page {
    #[serde(default)]
    name: String,
    #[serde(default)]
    controls: BTreeMap<String, ControlConfig>,
}

/// Each page becomes four columns grouped under the page's name, using the page's own knob
/// and button bindings or else the global ones. Mix and the page buttons keep their global
/// bindings (per-page overrides of those can't be represented and are dropped). The old
/// default "audience mix" toggle on Mix is removed: Lighthouse doesn't mix audio.
fn upgrade_v2(v2: V2) -> Config {
    let pick = |page: &V2Page, id: &str| -> Option<ControlConfig> {
        page.controls.get(id).or_else(|| v2.global.get(id)).cloned().filter(|c| !c.is_empty())
    };
    let columns = v2
        .pages
        .iter()
        .flat_map(|page| {
            let group = (!page.name.trim().is_empty()).then(|| page.name.trim().to_string());
            (1..=WINDOW).map(move |n| (page, group.clone(), n))
        })
        .map(|(page, group, n)| Column {
            group,
            dial: pick(page, &format!("dial{n}")),
            button: pick(page, &format!("mute{n}")),
            cards: None,
        })
        .collect();

    let mut global: BTreeMap<String, ControlConfig> =
        v2.global.iter().filter(|(id, _)| GLOBAL_CONTROLS.contains(&id.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let is_audience_mix = global.get("mix").and_then(|m| m.press.as_ref()).is_some_and(|p| {
        p.action == "local.toggle" && p.settings.get("on_text").and_then(|t| t.as_str()) == Some("Audience mix")
    });
    if is_audience_mix {
        global.remove("mix");
    }
    Config {
        version: VERSION,
        mode: Mode::Generic,
        mackie: MackieSettings::default(),
        device: v2.device,
        theme: None,
        check_for_updates: true,
        disabled_plugins: Default::default(),
        global,
        columns,
        macros: Vec::new(),
        modules: BTreeMap::new(),
    }
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_columns() {
        let c = Config::parse(
            r#"{ "version": 3,
                 "global": { "mix": { "press": { "action": "lighthouse.alt" } } },
                 "columns": [
                   { "group": "Desk", "dial": { "label": "Office", "knob": { "action": "homeassistant.light" } },
                     "button": { "press": { "action": "system.mute" } } },
                   { "dial": { "turn": { "action": "system.volume" }, "press": { "action": "system.media" } } },
                   {} ] }"#,
        )
        .unwrap();
        assert_eq!(c.columns.len(), 3);
        assert_eq!(c.columns[0].group.as_deref(), Some("Desk"));
        let dial = c.columns[0].dial.as_ref().unwrap();
        assert_eq!(dial.slots("dial")[0].1, Slot::Knob);
        assert_eq!(c.columns[0].button.as_ref().unwrap().slots("button")[0].1, Slot::Button);
        assert_eq!(c.columns[1].dial.as_ref().unwrap().slots("dial").len(), 2);
        assert_eq!(c.columns[2], Column::default(), "empty columns are allowed");
    }

    #[test]
    fn window_offsets_align_to_fours() {
        assert_eq!(Config::max_offset(0), 0);
        assert_eq!(Config::max_offset(4), 0);
        assert_eq!(Config::max_offset(5), 4);
        assert_eq!(Config::max_offset(12), 8);
    }

    #[test]
    fn rejects_bad_configs() {
        let cols = |c: &str| format!(r#"{{ "version": 3, "columns": [{c}] }}"#);
        assert!(Config::parse(r#"{ "version": 1 }"#).is_err(), "old version");
        assert!(Config::parse(r#"{ "version": 3, "global": { "dial1": {} } }"#).is_err(), "knobs live in columns");
        let device = |d: &str| format!(r#"{{ "version": 3, "device": {d} }}"#);
        assert!(Config::parse(&device(r#"{ "brightness": 0 }"#)).is_err(), "brightness 0");
        assert!(Config::parse(&device(r#"{ "off_after_secs": 5 }"#)).is_err(), "timeout too short");
        assert!(Config::parse(&device(r#"{ "off_after_secs": 100000 }"#)).is_err(), "timeout too long");
        let never = Config::parse(&device(r#"{ "dim_after_secs": null, "off_after_secs": null }"#)).unwrap();
        assert_eq!(never.device.off_after_secs, None, "null means never");
        // beacn-lib only dims after 30-300 s: older configs are brought into that range.
        assert_eq!(never.device.dim_after_secs, 300, "never dimming becomes the longest");
        let dim = |s: &str| Config::parse(&device(&format!(r#"{{ "dim_after_secs": {s} }}"#))).unwrap().device.dim_after_secs;
        assert_eq!((dim("5"), dim("120"), dim("600")), (30, 120, 300));
        assert!(Config::parse(&device(r#"{ "jpeg_quality": 101 }"#)).is_err(), "quality > 100");
        assert!(Config::parse(&cols(r#"{ "dial": { "knob": { "action": "a.b" }, "turn": { "action": "a.c" } } }"#)).is_err(), "knob + turn");
        assert!(Config::parse(&cols(r#"{ "button": { "turn": { "action": "a.b" } } }"#)).is_err(), "turn on a button");
        assert!(Config::parse(&cols(r#"{ "button": { "press": { "action": "nodot" } } }"#)).is_err(), "action without module");
        assert!(Config::parse(&cols(r#"{ "button": { "alt": { "alt": {} } } }"#)).is_err(), "nested alt");
        assert!(Config::parse(&cols(r#"{ "dial": { "turn": { "action": "a.b" }, "alt": { "knob": { "action": "a.c" } } } }"#)).is_ok());
    }

    #[test]
    fn mode_defaults_to_generic_and_is_saved_only_when_not() {
        let c = Config::parse(r#"{ "version": 3 }"#).unwrap();
        assert_eq!(c.mode, Mode::Generic);
        let saved = serde_json::to_value(&c).unwrap();
        assert!(saved.get("mode").is_none() && saved.get("mackie").is_none());
        let m = Config::parse(r#"{ "version": 3, "mode": "mackie", "mackie": { "to_daw": "MCU in" } }"#).unwrap();
        assert_eq!((m.mode, m.mackie.to_daw.as_str(), m.mackie.from_daw.as_str()), (Mode::Mackie, "MCU in", ""));
        assert!(Config::parse(r#"{ "version": 3, "mode": "other" }"#).is_err());
    }

    #[test]
    fn parses_and_checks_cards() {
        let cols = |c: &str| format!(r#"{{ "version": 3, "columns": [{c}] }}"#);
        let c = Config::parse(&cols(
            r#"{ "cards": [ { "type": "knob", "w": 2, "h": 2 },
                            { "type": "button", "x": 1, "y": 2, "w": 3, "h": 1, "shows": { "control": "button", "column": 2 } } ] },
               { "cards": [] }, {}"#,
        ))
        .unwrap();
        let cards = c.columns[0].cards();
        assert_eq!((cards[0].x, cards[0].y, cards[0].w, cards[0].h), (0, 0, 2, 2), "x and y default to 0");
        assert_eq!(cards[1].shows.as_ref().unwrap().column, Some(2));
        assert!(c.columns[1].cards().is_empty(), "an empty list stays empty");
        assert_eq!(c.columns[2].cards(), vec![Card::column_default()], "no list: one ring");
        let saved = serde_json::to_value(&c.columns[0]).unwrap();
        assert!(saved["cards"][0].get("settings").is_none(), "empty settings aren't saved");

        for (bad, why) in [
            (r#"{ "type": "ring", "x": 2, "w": 1, "h": 1 }"#, "x past the column"),
            (r#"{ "type": "ring", "y": 3, "w": 1, "h": 2 }"#, "taller than the grid"),
            (r#"{ "type": "ring", "w": 0, "h": 1 }"#, "zero width"),
            (r#"{ "type": "ring", "w": 9, "h": 1 }"#, "wider than the screen"),
            (r#"{ "type": "", "w": 1, "h": 1 }"#, "no type"),
            (r#"{ "type": "ring", "w": 1, "h": 1, "shows": { "control": "dial3" } }"#, "unknown control"),
            (r#"{ "type": "ring", "w": 1, "h": 1, "shows": { "control": "dial", "column": 0 } }"#, "column 0"),
            (r#"{ "type": "value", "w": 1, "h": 1, "shows": { "data": "nodot" } }"#, "data without a module"),
            (r#"{ "type": "value", "w": 1, "h": 1, "shows": { "data": "obs.x", "control": "dial" } }"#, "both"),
            (r#"{ "type": "value", "w": 1, "h": 1, "shows": {} }"#, "neither"),
        ] {
            assert!(Config::parse(&cols(&format!(r#"{{ "cards": [{bad}] }}"#))).is_err(), "{why}");
        }
    }

    #[test]
    fn upgrades_pages_to_grouped_columns() {
        let c = Config::parse(
            r#"{ "version": 2,
                 "device": { "brightness": 70 },
                 "global": {
                   "mix": { "press": { "action": "local.toggle", "settings": { "on_text": "Audience mix" } } },
                   "page_left": { "press": { "action": "lighthouse.alt" } },
                   "mute4": { "press": { "action": "system.media" } } },
                 "pages": [
                   { "name": "Desk", "controls": {
                       "dial1": { "label": "Out", "knob": { "action": "system.volume" } },
                       "mute1": { "press": { "action": "system.mute" } } } },
                   { "name": "", "controls": { "mute4": { "press": { "action": "local.toggle" } } } } ] }"#,
        )
        .unwrap();
        assert_eq!(c.version, 3);
        assert_eq!(c.device.brightness, 70);
        assert_eq!(c.columns.len(), 8, "four columns per page");
        assert_eq!(c.columns[0].group.as_deref(), Some("Desk"));
        assert_eq!(c.columns[0].dial.as_ref().unwrap().label.as_deref(), Some("Out"));
        assert_eq!(c.columns[0].button.as_ref().unwrap().press.as_ref().unwrap().action, "system.mute");
        assert!(c.columns[1].dial.is_none());
        assert_eq!(c.columns[3].button.as_ref().unwrap().press.as_ref().unwrap().action, "system.media", "global mute4 fills in");
        assert_eq!(c.columns[4].group, None, "unnamed page: no group");
        assert_eq!(c.columns[7].button.as_ref().unwrap().press.as_ref().unwrap().action, "local.toggle", "page beats global");
        assert!(!c.global.contains_key("mix"), "old audience-mix default removed");
        assert!(!c.global.contains_key("mute4"), "only mix and page buttons stay global");
        assert!(c.global.contains_key("page_left"));
        // Saved again, it's a version 3 config.
        let saved = serde_json::to_value(&c).unwrap();
        assert_eq!(saved["version"], 3);
        assert!(saved.get("pages").is_none());
    }
}
