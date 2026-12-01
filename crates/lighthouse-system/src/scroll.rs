//! Scroll-wheel events from a knob.
//!
//! Clockwise scrolls down (vertical) or right (horizontal); `invert` flips that. Amounts are
//! in wheel notches: one notch is what one click of a mouse wheel does (usually three lines).

use enigo::{Axis, Enigo, Mouse, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Vertical,
    Horizontal,
}

impl Direction {
    pub fn toggled(self) -> Self {
        match self {
            Direction::Vertical => Direction::Horizontal,
            Direction::Horizontal => Direction::Vertical,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Direction::Vertical => "Vertical",
            Direction::Horizontal => "Horizontal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scroll {
    pub direction: Direction,
    /// Notches per knob tick.
    pub per_tick: i32,
    pub invert: bool,
}

/// One knob event can carry up to ~15 ticks on a fast spin; cap the notches sent at once so a
/// flick can't fling a page thousands of lines.
const MAX_NOTCHES: i32 = 40;

impl Scroll {
    /// From binding settings: `{ "direction": "vertical" | "horizontal", "amount": 1, "invert": false }`.
    pub fn from_settings(settings: &serde_json::Value) -> anyhow::Result<Self> {
        let direction = match settings.get("direction").and_then(|v| v.as_str()).unwrap_or("vertical") {
            "vertical" | "v" => Direction::Vertical,
            "horizontal" | "h" => Direction::Horizontal,
            other => anyhow::bail!("unknown scroll direction {other:?} (use vertical or horizontal)"),
        };
        let per_tick = settings.get("amount").and_then(|v| v.as_i64()).unwrap_or(1);
        anyhow::ensure!((1..=20).contains(&per_tick), "scroll amount must be 1-20 notches per tick, got {per_tick}");
        let invert = settings.get("invert").and_then(|v| v.as_bool()).unwrap_or(false);
        Ok(Scroll { direction, per_tick: per_tick as i32, invert })
    }

    /// Signed notches for a knob delta (positive = down/right).
    pub fn notches(&self, delta: i32) -> i32 {
        let n = (delta * self.per_tick).clamp(-MAX_NOTCHES, MAX_NOTCHES);
        if self.invert { -n } else { n }
    }

    /// Blocking; call off the async runtime.
    pub fn send(&self, delta: i32) -> anyhow::Result<()> {
        let notches = self.notches(delta);
        if notches == 0 {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if crate::uinput::wayland() {
            return crate::uinput::scroll(self.direction == Direction::Vertical, notches);
        }
        let axis = match self.direction {
            Direction::Vertical => Axis::Vertical,
            Direction::Horizontal => Axis::Horizontal,
        };
        Enigo::new(&Settings::default())?.scroll(notches, axis)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_to_vertical_one_notch() {
        let s = Scroll::from_settings(&json!({})).unwrap();
        assert_eq!(s, Scroll { direction: Direction::Vertical, per_tick: 1, invert: false });
    }

    #[test]
    fn parses_settings() {
        let s = Scroll::from_settings(&json!({ "direction": "horizontal", "amount": 3, "invert": true })).unwrap();
        assert_eq!(s, Scroll { direction: Direction::Horizontal, per_tick: 3, invert: true });
        assert!(Scroll::from_settings(&json!({ "direction": "diagonal" })).is_err());
        assert!(Scroll::from_settings(&json!({ "amount": 0 })).is_err());
        assert!(Scroll::from_settings(&json!({ "amount": 50 })).is_err());
    }

    #[test]
    fn clockwise_is_down_unless_inverted_and_flicks_are_capped() {
        let s = Scroll { direction: Direction::Vertical, per_tick: 3, invert: false };
        assert_eq!(s.notches(2), 6);
        assert_eq!(s.notches(-1), -3);
        assert_eq!(s.notches(15), MAX_NOTCHES);
        let inv = Scroll { invert: true, ..s };
        assert_eq!(inv.notches(2), -6);
    }

    #[test]
    fn press_toggles_direction() {
        assert_eq!(Direction::Vertical.toggled(), Direction::Horizontal);
        assert_eq!(Direction::Horizontal.toggled().label(), "Vertical");
    }
}
