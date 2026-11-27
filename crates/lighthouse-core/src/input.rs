//! Physical controls and input events, independent of any device library.
//!
//! Control ids match the settings UI and config (`dial1`, `mute1`, `mix`, `page_left`, ...).

use std::fmt;

/// One of the four knobs, numbered 1-4 from the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Dial(u8);

impl Dial {
    pub const ALL: [Dial; 4] = [Dial(1), Dial(2), Dial(3), Dial(4)];

    /// `n` is 1-based. Returns `None` outside 1..=4.
    pub fn new(n: u8) -> Option<Self> {
        (1..=4).contains(&n).then_some(Dial(n))
    }

    pub fn number(self) -> u8 {
        self.0
    }

    /// 0-based index, for arrays.
    pub fn index(self) -> usize {
        (self.0 - 1) as usize
    }
}

/// Every pressable control on the Mix Create.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Button {
    /// Pressing a knob down.
    DialPress(Dial),
    /// The mute button under a knob.
    Mute(Dial),
    /// The audience-mix switch.
    Mix,
    PageLeft,
    PageRight,
}

impl Button {
    /// Stable id shared with the settings UI and config files.
    pub fn id(self) -> String {
        match self {
            Button::DialPress(d) => format!("dial{}", d.number()),
            Button::Mute(d) => format!("mute{}", d.number()),
            Button::Mix => "mix".into(),
            Button::PageLeft => "page_left".into(),
            Button::PageRight => "page_right".into(),
        }
    }
}

impl fmt::Display for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    ButtonDown(Button),
    ButtonUp(Button),
    /// Relative movement since the last event. Positive is clockwise. The device accelerates,
    /// so fast spins arrive as larger deltas (seen up to about +/-15 per event).
    DialTurned { dial: Dial, delta: i32 },
}

/// LEDs that can be lit. The knobs have no LEDs; every button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Light {
    /// The mute button under a knob.
    Mute(Dial),
    Mix,
    PageLeft,
    PageRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const OFF: Rgb = Rgb(0, 0, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dial_range() {
        assert!(Dial::new(0).is_none());
        assert!(Dial::new(5).is_none());
        assert_eq!(Dial::new(3).unwrap().index(), 2);
    }

    #[test]
    fn ids_match_settings_ui() {
        let d2 = Dial::new(2).unwrap();
        assert_eq!(Button::DialPress(d2).id(), "dial2");
        assert_eq!(Button::Mute(d2).id(), "mute2");
        assert_eq!(Button::Mix.id(), "mix");
        assert_eq!(Button::PageLeft.id(), "page_left");
        assert_eq!(Button::PageRight.id(), "page_right");
    }
}
