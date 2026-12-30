//! What a module declares about itself. Built-in modules return this from code; plugins
//! will send the same structure as JSON in their `initialize` result.

use serde::{Deserialize, Serialize};

/// Where an action can be bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    /// A whole knob: turn, press and display together.
    Knob,
    /// Only a knob's rotation.
    KnobTurn,
    /// Only pressing a knob down.
    KnobPress,
    /// A mute, Mix or page button.
    Button,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// Module-wide settings form (e.g. a server URL). Same field format as the settings UI.
    #[serde(default)]
    pub settings: Vec<serde_json::Value>,
    pub actions: Vec<ActionManifest>,
    /// Values the module publishes on its own (not tied to a binding), which cards can show:
    /// OBS's current scene, a stream's duration, a sensor reading.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<DataSpec>,
    /// Card types a plugin draws itself, from its `assets/cards.html`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<CardSpec>,
}

/// A card type from a plugin. Its full type is `<module>.<id>`, e.g. `weather.current`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardSpec {
    /// Letters, digits, `_` and `-`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Size when added, in slots (across, down).
    #[serde(default = "two_by_two")]
    pub default_size: (u8, u8),
    /// Smallest size it lays out properly.
    #[serde(default = "one_by_one")]
    pub min_size: (u8, u8),
    /// Each card's own settings form, as for actions: `{{card.settings.KEY}}` in its markup.
    #[serde(default)]
    pub settings: Vec<serde_json::Value>,
}

fn two_by_two() -> (u8, u8) {
    (2, 2)
}

fn one_by_one() -> (u8, u8) {
    (1, 1)
}

impl CardSpec {
    pub fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.id.is_empty() && self.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "card id {:?} should be letters, digits, - and _",
            self.id
        );
        let ((w, h), (mw, mh)) = (self.default_size, self.min_size);
        let rows = crate::config::SLOT_ROWS;
        anyhow::ensure!(
            (1..=w).contains(&mw) && (1..=h).contains(&mh) && h <= rows,
            "card {:?}: sizes should be at least 1 by 1 and at most {rows} down, with min_size no bigger than default_size",
            self.id
        );
        Ok(())
    }
}

/// One value a module publishes. Its full key is `<module>.<key>`, e.g. `obs.stream.duration`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataSpec {
    /// Letters, digits, `.`, `_` and `-`, e.g. `stream.duration`.
    pub key: String,
    pub label: String,
    #[serde(rename = "type", default)]
    pub kind: DataKind,
    /// Shown after numbers, e.g. `%` or `fps`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// The range of a number, for meters. Without it a meter shows 0-100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Decimal places shown for numbers (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataKind {
    #[default]
    Text,
    Number,
    /// On or off.
    Bool,
    /// A number of seconds, shown as 1:23:45 or 4:05.
    Duration,
    /// An array of objects, for the plugin's own cards to repeat something for each.
    List,
}

impl DataSpec {
    /// A value as text, the way cards show it.
    pub fn format(&self, v: &serde_json::Value) -> String {
        match (self.kind, v) {
            (_, serde_json::Value::Null) | (DataKind::List, _) => String::new(),
            (DataKind::Duration, v) => v.as_f64().map(format_duration).unwrap_or_default(),
            (DataKind::Number, v) => v
                .as_f64()
                .map(|n| format!("{n:.*}", self.decimals.unwrap_or(0) as usize))
                .unwrap_or_else(|| text_of(v)),
            (DataKind::Bool, serde_json::Value::Bool(b)) => if *b { "On" } else { "Off" }.into(),
            (_, v) => text_of(v),
        }
    }

    /// A number as a percentage of the value's range (0-100 by default), for meters.
    pub fn percent(&self, v: &serde_json::Value) -> Option<f64> {
        let n = match v {
            serde_json::Value::Bool(b) => return Some(if *b { 100.0 } else { 0.0 }),
            v => v.as_f64()?,
        };
        let (min, max) = (self.min.unwrap_or(0.0), self.max.unwrap_or(100.0));
        if max <= min {
            return None;
        }
        Some(((n - min) / (max - min) * 100.0).clamp(0.0, 100.0))
    }
}

fn text_of(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Seconds as `h:mm:ss`, or `m:ss` under an hour.
pub fn format_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionManifest {
    pub id: String,
    pub name: String,
    pub controls: Vec<Slot>,
    /// Per-binding settings form. Same field format as `ui/settings/actions.js`.
    #[serde(default)]
    pub settings: Vec<serde_json::Value>,
    #[serde(default)]
    pub feedback: FeedbackSpec,
}

/// Which feedback fields an action provides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FeedbackSpec {
    #[serde(default)]
    pub value: Option<ValueSpec>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub label: bool,
    #[serde(default)]
    pub text: bool,
    #[serde(default)]
    pub colour: bool,
    /// Offers a list ([`crate::feedback::List`]): the host scrolls it when the knob turns, and
    /// sends the module the highlighted item when it's pressed, instead of turns and presses.
    #[serde(default)]
    pub list: bool,
}

/// The range of an action's `value` feedback, and whether the host may move it ahead of the
/// module (optimistic display) when the knob turns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValueSpec {
    pub min: f64,
    pub max: f64,
    #[serde(default)]
    pub optimistic: bool,
    /// How far one knob tick moves the value, for optimistic display.
    #[serde(default = "one")]
    pub per_tick: f64,
    /// A binding setting that overrides `per_tick` (e.g. "step").
    #[serde(default)]
    pub per_tick_setting: Option<String>,
}

fn one() -> f64 {
    1.0
}

impl ValueSpec {
    /// Map a value in this range to 0-100 for themes.
    pub fn to_percent(&self, v: f64) -> f64 {
        if self.max <= self.min {
            return 0.0;
        }
        ((v - self.min) / (self.max - self.min) * 100.0).clamp(0.0, 100.0)
    }

    pub fn per_tick_for(&self, settings: &serde_json::Value) -> f64 {
        self.per_tick_setting
            .as_ref()
            .and_then(|k| settings.get(k))
            .and_then(|v| v.as_f64())
            .unwrap_or(self.per_tick)
    }
}

impl ModuleManifest {
    pub fn action(&self, id: &str) -> Option<&ActionManifest> {
        self.actions.iter().find(|a| a.id == id)
    }

    pub fn data_spec(&self, key: &str) -> Option<&DataSpec> {
        self.data.iter().find(|d| d.key == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest_json() {
        let m: ModuleManifest = serde_json::from_str(
            r#"{ "id": "homeassistant", "name": "Home Assistant",
                 "actions": [{ "id": "light", "name": "Light", "controls": ["knob"],
                   "feedback": { "value": { "min": 0, "max": 255, "optimistic": true }, "active": true } }] }"#,
        )
        .unwrap();
        let light = m.action("light").unwrap();
        assert_eq!(light.controls, vec![Slot::Knob]);
        let v = light.feedback.value.as_ref().unwrap();
        assert_eq!(v.to_percent(127.5), 50.0);
        assert_eq!(v.per_tick, 1.0);
    }

    #[test]
    fn formats_data_values() {
        let spec = |json: serde_json::Value| -> DataSpec { serde_json::from_value(json).unwrap() };
        let duration = spec(serde_json::json!({ "key": "d", "label": "D", "type": "duration" }));
        assert_eq!(duration.format(&serde_json::json!(65)), "1:05");
        assert_eq!(duration.format(&serde_json::json!(3725.9)), "1:02:05");
        let cpu = spec(serde_json::json!({ "key": "cpu", "label": "CPU", "type": "number", "decimals": 1, "max": 50 }));
        assert_eq!(cpu.format(&serde_json::json!(12.345)), "12.3");
        assert_eq!(cpu.percent(&serde_json::json!(25)), Some(50.0));
        assert_eq!(cpu.format(&serde_json::Value::Null), "", "null: no value");
        let text = spec(serde_json::json!({ "key": "scene", "label": "Scene" }));
        assert_eq!(text.kind, DataKind::Text, "text by default");
        assert_eq!(text.format(&serde_json::json!("Gaming")), "Gaming");
        assert_eq!(text.percent(&serde_json::json!("Gaming")), None);
    }

    #[test]
    fn per_tick_setting_overrides_default() {
        let v = ValueSpec { min: 0.0, max: 100.0, optimistic: true, per_tick: 1.0, per_tick_setting: Some("step".into()) };
        assert_eq!(v.per_tick_for(&serde_json::json!({ "step": 5 })), 5.0);
        assert_eq!(v.per_tick_for(&serde_json::json!({})), 1.0);
    }
}
