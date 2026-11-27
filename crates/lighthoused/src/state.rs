//! App state for generic mode, and how input changes it.
//!
//! This is a stand-in until mappings come from the config file and actions exist: three
//! pages of four channels, knobs change values, mute buttons toggle mute, the page buttons
//! switch pages, and Mix toggles the audience-mix flag. It exists to drive the full loop
//! (input -> state -> theme -> render -> diff -> device) end to end.

use lighthouse_core::input::{Button, Dial, InputEvent, Light, Rgb};
use lighthouse_core::theme::{State, Value};

/// Matches the per-column colours in the default theme.
const CHANNEL_COLOURS: [Rgb; 4] = [Rgb(0, 200, 255), Rgb(120, 255, 120), Rgb(255, 200, 0), Rgb(255, 80, 160)];
const MUTED_RED: Rgb = Rgb(220, 20, 30);

#[derive(Debug, Clone, PartialEq)]
struct Channel {
    label: String,
    value: i32,
    muted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppState {
    pages: Vec<[Channel; 4]>,
    page: usize,
    mix: bool,
    pressed: [bool; 4],
}

impl Default for AppState {
    fn default() -> Self {
        let page = |labels: [&str; 4]| {
            labels.map(|l| Channel { label: l.to_string(), value: 50, muted: false })
        };
        Self {
            pages: vec![
                page(["Music", "Game", "Chat", "Mic"]),
                page(["Browser", "System", "Aux 1", "Aux 2"]),
                page(["Channel 9", "Channel 10", "Channel 11", "Channel 12"]),
            ],
            page: 0,
            mix: false,
            pressed: [false; 4],
        }
    }
}

impl AppState {
    /// Apply one input event. Returns whether anything visible changed.
    pub fn apply(&mut self, event: InputEvent) -> bool {
        let before = self.clone();
        match event {
            InputEvent::DialTurned { dial, delta } => {
                let ch = &mut self.pages[self.page][dial.index()];
                ch.value = (ch.value + delta).clamp(0, 100);
            }
            InputEvent::ButtonDown(b) => match b {
                Button::Mute(d) => {
                    let ch = &mut self.pages[self.page][d.index()];
                    ch.muted = !ch.muted;
                }
                Button::DialPress(d) => self.pressed[d.index()] = true,
                Button::Mix => self.mix = !self.mix,
                Button::PageLeft => self.page = self.page.saturating_sub(1),
                Button::PageRight => self.page = (self.page + 1).min(self.pages.len() - 1),
            },
            InputEvent::ButtonUp(Button::DialPress(d)) => self.pressed[d.index()] = false,
            InputEvent::ButtonUp(_) => {}
        }
        *self != before
    }

    /// Flatten into the key/value state the theme binds against.
    pub fn to_theme_state(&self) -> State {
        let mut s = State::new();
        s.insert("page".into(), Value::from((self.page + 1) as u32));
        s.insert("page.count".into(), Value::from(self.pages.len() as u32));
        s.insert("mix".into(), Value::from(self.mix));
        s.insert(
            "mix.label".into(),
            Value::from(if self.mix { "Audience mix" } else { "Personal mix" }),
        );
        for dial in Dial::ALL {
            let ch = &self.pages[self.page][dial.index()];
            let k = |field: &str| format!("dial{}.{}", dial.number(), field);
            s.insert(k("label"), Value::from(ch.label.as_str()));
            s.insert(k("value"), Value::from(ch.value));
            s.insert(k("muted"), Value::from(ch.muted));
            s.insert(k("pressed"), Value::from(self.pressed[dial.index()]));
        }
        s
    }

    /// LED colours that reflect the state. Mute buttons glow red when muted and in their
    /// channel's colour otherwise.
    pub fn lights(&self) -> Vec<(Light, Rgb)> {
        let mut out = Vec::new();
        for dial in Dial::ALL {
            let ch = &self.pages[self.page][dial.index()];
            let colour = if ch.muted { MUTED_RED } else { CHANNEL_COLOURS[dial.index()] };
            out.push((Light::Mute(dial), colour));
        }
        out.push((Light::Mix, if self.mix { Rgb(255, 140, 26) } else { Rgb(40, 30, 60) }));
        let page_light = |more: bool| if more { Rgb(180, 170, 220) } else { Rgb::OFF };
        out.push((Light::PageLeft, page_light(self.page > 0)));
        out.push((Light::PageRight, page_light(self.page + 1 < self.pages.len())));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighthouse_core::theme::Value;

    fn d(n: u8) -> Dial {
        Dial::new(n).unwrap()
    }

    #[test]
    fn dial_turn_clamps_to_range() {
        let mut s = AppState::default();
        assert!(s.apply(InputEvent::DialTurned { dial: d(1), delta: 80 }));
        assert_eq!(s.to_theme_state()["dial1.value"], Value::from(100));
        assert!(!s.apply(InputEvent::DialTurned { dial: d(1), delta: 5 }), "already at max");
        s.apply(InputEvent::DialTurned { dial: d(1), delta: -500 });
        assert_eq!(s.to_theme_state()["dial1.value"], Value::from(0));
    }

    #[test]
    fn mute_toggles_on_press_only() {
        let mut s = AppState::default();
        s.apply(InputEvent::ButtonDown(Button::Mute(d(2))));
        assert_eq!(s.to_theme_state()["dial2.muted"], Value::from(true));
        assert!(!s.apply(InputEvent::ButtonUp(Button::Mute(d(2)))));
        s.apply(InputEvent::ButtonDown(Button::Mute(d(2))));
        assert_eq!(s.to_theme_state()["dial2.muted"], Value::from(false));
    }

    #[test]
    fn pages_keep_their_own_values_and_stop_at_ends() {
        let mut s = AppState::default();
        s.apply(InputEvent::DialTurned { dial: d(1), delta: 10 });
        assert!(!s.apply(InputEvent::ButtonDown(Button::PageLeft)), "already on first page");
        s.apply(InputEvent::ButtonDown(Button::PageRight));
        let st = s.to_theme_state();
        assert_eq!(st["page"], Value::from(2));
        assert_eq!(st["dial1.label"], Value::from("Browser"));
        assert_eq!(st["dial1.value"], Value::from(50));
        s.apply(InputEvent::ButtonDown(Button::PageRight));
        assert!(!s.apply(InputEvent::ButtonDown(Button::PageRight)), "already on last page");
        s.apply(InputEvent::ButtonDown(Button::PageLeft));
        s.apply(InputEvent::ButtonDown(Button::PageLeft));
        assert_eq!(s.to_theme_state()["dial1.value"], Value::from(60));
    }

    #[test]
    fn dial_press_is_held_state() {
        let mut s = AppState::default();
        s.apply(InputEvent::ButtonDown(Button::DialPress(d(4))));
        assert_eq!(s.to_theme_state()["dial4.pressed"], Value::from(true));
        s.apply(InputEvent::ButtonUp(Button::DialPress(d(4))));
        assert_eq!(s.to_theme_state()["dial4.pressed"], Value::from(false));
    }

    #[test]
    fn mute_button_glows_red_when_muted() {
        let mut s = AppState::default();
        assert!(s.lights().contains(&(Light::Mute(d(3)), CHANNEL_COLOURS[2])));
        s.apply(InputEvent::ButtonDown(Button::Mute(d(3))));
        assert!(s.lights().contains(&(Light::Mute(d(3)), MUTED_RED)));
        // Mute is per page: the same button on the next page isn't muted.
        s.apply(InputEvent::ButtonDown(Button::PageRight));
        assert!(s.lights().contains(&(Light::Mute(d(3)), CHANNEL_COLOURS[2])));
    }

    #[test]
    fn page_lights_show_where_you_can_go() {
        let s = AppState::default();
        let lights = s.lights();
        assert!(lights.contains(&(Light::PageLeft, Rgb::OFF)));
        assert!(lights.iter().any(|&(l, c)| l == Light::PageRight && c != Rgb::OFF));
    }

    #[test]
    fn default_theme_has_no_missing_keys() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/default/index.html");
        let theme = lighthouse_core::theme::Theme::load(&path).unwrap();
        let bound = theme.bind(&AppState::default().to_theme_state());
        assert!(bound.missing.is_empty(), "missing: {:?}", bound.missing);
    }
}
