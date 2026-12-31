//! The card types a column's slots can hold (see [`crate::config::Card`]). The host fills
//! each visible card's state; the theme draws it from a `<template data-card="TYPE">`. Plugins
//! add their own types ([`crate::manifest::CardSpec`]), named `<plugin>.<card>`.

use crate::manifest::ModuleManifest;
use serde::Serialize;
use std::borrow::Cow;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardType {
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub description: Cow<'static, str>,
    /// The name of the plugin it comes from, if one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// Size when added, in slots (across, down).
    pub default_size: (u8, u8),
    /// Smallest size the theme lays out properly.
    pub min_size: (u8, u8),
    /// The control kind shown when `shows` isn't set (`dial` or `button`).
    pub shows: Option<&'static str>,
    /// What `shows` may pick.
    pub picks: Picks,
    /// Used by a fixed layout (Mackie Control mode), not offered in the editor.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
    /// Settings form, in the same field format as action settings.
    pub settings: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Picks {
    /// The card shows nothing (text, clock).
    Nothing,
    /// A knob or button.
    Controls,
    /// A knob, a button, or a value a module publishes.
    Anything,
}

fn label_field() -> Value {
    json!({ "key": "label", "label": "Label", "type": "text", "placeholder": "From what it shows" })
}

pub fn card_types() -> Vec<CardType> {
    vec![
        CardType {
            id: "channel".into(),
            name: "Mackie channel".into(),
            description: "A DAW channel in Mackie Control mode: name, meter, fader, record arm, solo and mute.".into(),
            plugin: None,
            default_size: (2, 4),
            min_size: (2, 4),
            shows: Some("dial"),
            internal: true,
            picks: Picks::Controls,
            settings: vec![],
        },
        CardType {
            id: "ring".into(),
            name: "Ring".into(),
            description: "A knob's value as a ring, with its label, and its text in the middle.".into(),
            plugin: None,
            default_size: (2, 4),
            min_size: (2, 2),
            shows: Some("dial"),
            internal: false,
            picks: Picks::Controls,
            settings: vec![],
        },
        CardType {
            id: "knob".into(),
            name: "Compact knob".into(),
            description: "A knob's label, value and a bar.".into(),
            plugin: None,
            default_size: (2, 2),
            min_size: (2, 1),
            shows: Some("dial"),
            internal: false,
            picks: Picks::Controls,
            settings: vec![],
        },
        CardType {
            id: "list".into(),
            name: "List".into(),
            description: "A list to choose from, such as OBS's scenes: turn its knob to scroll, press to pick.".into(),
            plugin: None,
            default_size: (2, 4),
            min_size: (2, 1),
            shows: Some("dial"),
            internal: false,
            picks: Picks::Controls,
            settings: vec![label_field()],
        },
        CardType {
            id: "button".into(),
            name: "Button".into(),
            description: "A button's label and state, in its light's colour.".into(),
            plugin: None,
            default_size: (1, 1),
            min_size: (1, 1),
            shows: Some("button"),
            internal: false,
            picks: Picks::Controls,
            settings: vec![],
        },
        CardType {
            id: "value".into(),
            name: "Value".into(),
            description: "A value as text with its label, such as a scene name or a stream's time.".into(),
            plugin: None,
            default_size: (2, 1),
            min_size: (1, 1),
            shows: None,
            internal: false,
            picks: Picks::Anything,
            settings: vec![label_field()],
        },
        CardType {
            id: "meter".into(),
            name: "Meter".into(),
            description: "A number as a ring or a bar, such as CPU use or a level.".into(),
            plugin: None,
            default_size: (2, 2),
            min_size: (1, 1),
            shows: None,
            internal: false,
            picks: Picks::Anything,
            settings: vec![
                label_field(),
                json!({ "key": "style", "label": "Style", "type": "select", "default": "ring", "options": [
                    { "value": "ring", "label": "Ring" },
                    { "value": "bar", "label": "Bar" },
                ] }),
            ],
        },
        CardType {
            id: "status".into(),
            name: "Status".into(),
            description: "On or off, in a colour of your choice, such as LIVE or REC.".into(),
            plugin: None,
            default_size: (1, 1),
            min_size: (1, 1),
            shows: None,
            internal: false,
            picks: Picks::Anything,
            settings: vec![
                label_field(),
                json!({ "key": "on_text", "label": "Text when on", "type": "text", "default": "On" }),
                json!({ "key": "off_text", "label": "Text when off", "type": "text", "default": "Off" }),
                json!({ "key": "on_colour", "label": "Colour when on", "type": "colour", "default": "#e5394f" }),
                json!({ "key": "off_colour", "label": "Colour when off", "type": "colour", "default": "#2a2638" }),
            ],
        },
        CardType {
            id: "media".into(),
            name: "Media".into(),
            description: "A picture or animated GIF, a video (needs ffmpeg) or a YouTube link (needs yt-dlp and ffmpeg), looping.".into(),
            plugin: None,
            default_size: (2, 2),
            min_size: (1, 1),
            shows: None,
            internal: false,
            picks: Picks::Nothing,
            settings: vec![
                json!({ "key": "source", "label": "Picture, video or link", "type": "text",
                        "placeholder": "C:\\Pictures\\cat.gif, a video file, or a YouTube link" }),
                json!({ "key": "fit", "label": "Fit", "type": "select", "default": "cover", "options": [
                    { "value": "cover", "label": "Fill the card (crops the edges)" },
                    { "value": "contain", "label": "Show all of it" },
                ] }),
            ],
        },
        CardType {
            id: "text".into(),
            name: "Text".into(),
            description: "Text you type, such as a label or a note.".into(),
            plugin: None,
            default_size: (2, 1),
            min_size: (1, 1),
            shows: None,
            internal: false,
            picks: Picks::Nothing,
            settings: vec![
                json!({ "key": "text", "label": "Text", "type": "text", "placeholder": "e.g. Stream" }),
                json!({ "key": "size", "label": "Size", "type": "select", "default": "medium", "options": [
                    { "value": "small", "label": "Small" },
                    { "value": "medium", "label": "Medium" },
                    { "value": "large", "label": "Large" },
                ] }),
            ],
        },
        CardType {
            id: "clock".into(),
            name: "Clock".into(),
            description: "The time, and optionally the date.".into(),
            plugin: None,
            default_size: (2, 1),
            min_size: (2, 1),
            shows: None,
            internal: false,
            picks: Picks::Nothing,
            settings: vec![
                json!({ "key": "format", "label": "Format", "type": "select", "default": "24h", "options": [
                    { "value": "24h", "label": "24-hour (14:05)" },
                    { "value": "12h", "label": "12-hour (2:05 PM)" },
                ] }),
                json!({ "key": "date", "label": "Show the date", "type": "checkbox", "default": true }),
            ],
        },
    ]
}

/// The short, stable name a media card's source plays under: the renderer loads its current
/// frame as `lh-media://<key>`. Quotes and spaces around the source don't change it.
pub fn media_key(source: &str) -> String {
    let clean = source.trim().trim_matches('"').trim();
    // FNV-1a: stable across runs and builds, unlike std's hasher.
    let hash = clean.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    format!("{hash:016x}")
}

pub fn card_type(id: &str) -> Option<CardType> {
    card_types().into_iter().find(|t| t.id == id)
}

/// The card types a plugin adds.
pub fn plugin_card_types(m: &ModuleManifest) -> impl Iterator<Item = CardType> {
    m.cards.iter().map(|c| CardType {
        id: format!("{}.{}", m.id, c.id).into(),
        name: c.name.clone().into(),
        description: c.description.clone().into(),
        plugin: Some(m.name.clone()),
        default_size: c.default_size,
        min_size: c.min_size,
        shows: None,
        picks: Picks::Nothing,
        internal: false,
        settings: c.settings.clone(),
    })
}

/// A clock card's text for `now`: (time, AM/PM or empty, date).
pub fn clock_text<T: chrono::Datelike + chrono::Timelike>(now: &T, settings: &Value) -> (String, String, String) {
    let twelve = settings.get("format").and_then(|f| f.as_str()) == Some("12h");
    let (time, ampm) = if twelve {
        let (pm, h) = now.hour12();
        (format!("{h}:{:02}", now.minute()), if pm { "PM" } else { "AM" }.to_string())
    } else {
        (format!("{:02}:{:02}", now.hour(), now.minute()), String::new())
    };
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let show_date = settings.get("date").and_then(|d| d.as_bool()).unwrap_or(true);
    let date = if show_date {
        format!("{} {} {}", DAYS[now.weekday().num_days_from_monday() as usize], now.day(), MONTHS[now.month0() as usize])
    } else {
        String::new()
    };
    (time, ampm, date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn types_fit_the_grid() {
        for t in card_types() {
            let ((w, h), (mw, mh)) = (t.default_size, t.min_size);
            assert!(mw <= w && mh <= h && h <= crate::config::SLOT_ROWS, "{}", t.id);
        }
        assert_eq!(card_type("ring").unwrap().default_size, (2, 4), "the column default fills a column");
    }

    #[test]
    fn media_keys_ignore_quotes_and_spaces() {
        assert_eq!(media_key(" \"C:\\a.gif\" "), media_key("C:\\a.gif"));
        assert_ne!(media_key("a.gif"), media_key("b.gif"));
        assert_eq!(media_key("a.gif").len(), 16);
    }

    #[test]
    fn clock_formats() {
        let t = NaiveDate::from_ymd_opt(2026, 11, 28).unwrap().and_hms_opt(14, 5, 0).unwrap();
        assert_eq!(clock_text(&t, &json!({})), ("14:05".into(), "".into(), "Sat 28 Nov".into()));
        assert_eq!(clock_text(&t, &json!({ "format": "12h", "date": false })), ("2:05".into(), "PM".into(), "".into()));
        let midnight = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(0, 7, 0).unwrap();
        assert_eq!(clock_text(&midnight, &json!({ "format": "12h" })).0, "12:07");
    }
}
