//! What a binding reports back to the host. Every field is optional; a report updates only
//! the fields it contains, so a module can send just `{ "value": 46 }` after a turn.

use crate::plugin::protocol::OptionItem;
use lighthouse_core::input::Rgb;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Feedback {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// Colour for the LED of the button this binding is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<Colour>,
    /// Things to choose from, for an action that offers a list. Replaces the previous list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<List>,
    /// Anything else, exposed to themes as `<control>.data.<key>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

impl Feedback {
    /// Overlay `update` onto `self`: fields present in `update` replace ours.
    pub fn merge(&mut self, update: Feedback) {
        if update.value.is_some() {
            self.value = update.value;
        }
        if update.label.is_some() {
            self.label = update.label;
        }
        if update.text.is_some() {
            self.text = update.text;
        }
        if update.active.is_some() {
            self.active = update.active;
        }
        if update.colour.is_some() {
            self.colour = update.colour;
        }
        if update.list.is_some() {
            self.list = update.list;
        }
        self.data.extend(update.data);
    }
}

/// What a list action offers. The host owns the highlight that a knob moves through it, and
/// tells the module which item was picked ([`crate::HostMsg::Select`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct List {
    /// In the order shown. Values should be unique: a repeated one is shown once.
    pub items: Vec<OptionItem>,
    /// The `value` of the item in effect now, such as the live scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<String>,
}

impl List {
    pub fn position(&self, value: &str) -> Option<usize> {
        self.items.iter().position(|i| i.value == value)
    }
}

/// An RGB colour written as `"#rrggbb"` in config and feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour(pub Rgb);

impl Colour {
    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        if hex.len() != 6 {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        Some(Colour(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)))
    }
}

impl std::fmt::Display for Colour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Rgb(r, g, b) = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl Serialize for Colour {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Colour {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Colour::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("expected #rrggbb, got {s:?}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_only_replaces_present_fields() {
        let mut fb = Feedback { value: Some(40.0), label: Some("Office".into()), active: Some(true), ..Default::default() };
        fb.merge(Feedback { value: Some(46.0), ..Default::default() });
        assert_eq!(fb.value, Some(46.0));
        assert_eq!(fb.label.as_deref(), Some("Office"));
        assert_eq!(fb.active, Some(true));
    }

    #[test]
    fn colour_round_trips_as_hex() {
        let c: Colour = serde_json::from_str("\"#ff8c1a\"").unwrap();
        assert_eq!(c, Colour(Rgb(255, 140, 26)));
        assert_eq!(serde_json::to_string(&c).unwrap(), "\"#ff8c1a\"");
        assert!(serde_json::from_str::<Colour>("\"red\"").is_err());
    }

    #[test]
    fn parses_partial_feedback() {
        let fb: Feedback = serde_json::from_str(r#"{ "value": 46, "data": { "kelvin": 3000 } }"#).unwrap();
        assert_eq!(fb.value, Some(46.0));
        assert_eq!(fb.label, None);
        assert_eq!(fb.data["kelvin"], 3000);
    }
}
