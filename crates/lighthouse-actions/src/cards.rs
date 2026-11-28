//! The card types a column's slots can hold (see [`crate::config::Card`]). The host fills
//! each visible card's state; the theme draws it from a `<template data-card="TYPE">`.

use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardType {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Size when added, in slots (across, down).
    pub default_size: (u8, u8),
    /// Smallest size the theme lays out properly.
    pub min_size: (u8, u8),
    /// The control kind shown when `shows` isn't set (`dial` or `button`); None for cards
    /// that show no control.
    pub shows: Option<&'static str>,
    /// Settings form, in the same field format as action settings.
    pub settings: Vec<Value>,
}

pub fn card_types() -> Vec<CardType> {
    vec![
        CardType {
            id: "ring",
            name: "Ring",
            description: "A knob's value as a ring, with its label and status.",
            default_size: (2, 4),
            min_size: (2, 3),
            shows: Some("dial"),
            settings: vec![],
        },
        CardType {
            id: "knob",
            name: "Compact knob",
            description: "A knob's label, value and a bar.",
            default_size: (2, 2),
            min_size: (2, 1),
            shows: Some("dial"),
            settings: vec![],
        },
        CardType {
            id: "button",
            name: "Button",
            description: "A button's label and state, in its light's colour.",
            default_size: (1, 1),
            min_size: (1, 1),
            shows: Some("button"),
            settings: vec![],
        },
        CardType {
            id: "text",
            name: "Text",
            description: "Text you type, such as a label or a note.",
            default_size: (2, 1),
            min_size: (1, 1),
            shows: None,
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
            id: "clock",
            name: "Clock",
            description: "The time, and optionally the date.",
            default_size: (2, 1),
            min_size: (2, 1),
            shows: None,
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

pub fn card_type(id: &str) -> Option<CardType> {
    card_types().into_iter().find(|t| t.id == id)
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
    fn clock_formats() {
        let t = NaiveDate::from_ymd_opt(2026, 11, 28).unwrap().and_hms_opt(14, 5, 0).unwrap();
        assert_eq!(clock_text(&t, &json!({})), ("14:05".into(), "".into(), "Sat 28 Nov".into()));
        assert_eq!(clock_text(&t, &json!({ "format": "12h", "date": false })), ("2:05".into(), "PM".into(), "".into()));
        let midnight = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(0, 7, 0).unwrap();
        assert_eq!(clock_text(&midnight, &json!({ "format": "12h" })).0, "12:07");
    }
}
