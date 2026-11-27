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
    fn per_tick_setting_overrides_default() {
        let v = ValueSpec { min: 0.0, max: 100.0, optimistic: true, per_tick: 1.0, per_tick_setting: Some("step".into()) };
        assert_eq!(v.per_tick_for(&serde_json::json!({ "step": 5 })), 5.0);
        assert_eq!(v.per_tick_for(&serde_json::json!({})), 1.0);
    }
}
