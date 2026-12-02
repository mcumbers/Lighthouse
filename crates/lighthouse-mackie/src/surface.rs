//! What the DAW has told the surface: eight strips' names, faders, meters and lights.

use crate::protocol::{self, CELL, FADER_MAX, Incoming, ROW, STRIPS, note};
use std::time::{Duration, Instant};

/// Meters fall one level this often when the DAW stops sending (as on real hardware).
pub const METER_DECAY: Duration = Duration::from_millis(300);

/// How fast the meter shown on screen follows the DAW's level, per second: quickly as it
/// rises, more slowly as it falls. The DAW sends 13 coarse levels every so often; easing
/// between them makes the bars move smoothly (the Beacn Utility's approach and values).
pub const METER_ATTACK: f32 = 10.0;
pub const METER_RELEASE: f32 = 3.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Strip {
    /// The top display row's cell for this strip: the track name.
    pub name: String,
    /// The bottom row's cell: whatever the DAW shows there (often a value while it changes).
    pub text: String,
    /// 0-16383.
    pub fader: u16,
    /// 0-12.
    pub meter: u8,
    pub clip: bool,
    pub rec: bool,
    pub solo: bool,
    pub mute: bool,
    pub select: bool,
    /// The DAW's colour for the strip, as RGB, if it sends colours.
    pub colour: Option<(u8, u8, u8)>,
    meter_at: Option<Instant>,
    /// The meter on screen, 0-100: eased towards [`Strip::meter_percent`] by
    /// [`Surface::animate`].
    shown: f32,
}

impl Default for Strip {
    fn default() -> Self {
        Strip {
            name: String::new(),
            text: String::new(),
            fader: 0,
            meter: 0,
            clip: false,
            rec: false,
            solo: false,
            mute: false,
            select: false,
            colour: None,
            meter_at: None,
            shown: 0.0,
        }
    }
}

impl Strip {
    /// The fader as a percentage.
    pub fn fader_percent(&self) -> f64 {
        self.fader as f64 / FADER_MAX as f64 * 100.0
    }

    pub fn meter_percent(&self) -> f64 {
        self.meter as f64 / protocol::METER_MAX as f64 * 100.0
    }

    /// The meter as the screen shows it (eased), a whole percentage.
    pub fn meter_shown(&self) -> f64 {
        self.shown.round() as f64
    }

    /// Whether the shown meter still has to move.
    pub fn meter_moving(&self) -> bool {
        self.shown != self.meter_percent() as f32
    }
}

pub struct Surface {
    pub strips: [Strip; STRIPS],
    display: [u8; 2 * ROW],
    /// Whether the DAW has sent anything yet.
    pub talking: bool,
    /// Keep the display as it is (while a fader is being turned): the names of every strip,
    /// and the value text of every strip but the ones in `live`.
    held: bool,
    /// Strips being turned: their value text keeps updating while the display is held.
    live: u8,
}

impl Default for Surface {
    fn default() -> Self {
        Surface { strips: Default::default(), display: [b' '; 2 * ROW], talking: false, held: false, live: 0 }
    }
}

/// What a message changed.
#[derive(Debug, Default, PartialEq)]
pub struct Received {
    /// Bit `n` set: strip `n` changed.
    pub changed: u8,
    /// Messages to send back (the handshake).
    pub reply: Vec<Vec<u8>>,
    /// The DAW just started talking.
    pub first: bool,
}

impl Surface {
    /// Take in one message from the DAW.
    pub fn receive(&mut self, msg: &[u8], now: Instant) -> Received {
        let mut r = Received { first: !self.talking, ..Default::default() };
        self.talking = true;
        match protocol::parse(msg) {
            Incoming::Display { offset, text } => {
                tracing::debug!("display at {offset}: {:?}", String::from_utf8_lossy(&text));
                for (i, b) in text.into_iter().enumerate() {
                    if let Some(slot) = self.display.get_mut(offset + i) {
                        *slot = if (0x20..0x7F).contains(&b) { b } else { b' ' };
                    }
                }
                r.changed |= self.take_cells();
            }
            Incoming::Fader { strip, value } => {
                if self.strips[strip].fader != value {
                    self.strips[strip].fader = value;
                    r.changed |= 1 << strip;
                }
            }
            Incoming::Meter { strip, level } => {
                let s = &mut self.strips[strip];
                s.meter_at = Some(now);
                if s.meter != level {
                    s.meter = level;
                    r.changed |= 1 << strip;
                }
            }
            Incoming::Clip { strip, on } => {
                if self.strips[strip].clip != on {
                    self.strips[strip].clip = on;
                    r.changed |= 1 << strip;
                }
            }
            Incoming::Light { note: n, on } if n < note::VPOT_PUSH => {
                let strip = (n % 8) as usize;
                let s = &mut self.strips[strip];
                let light = match n / 8 {
                    0 => &mut s.rec,
                    1 => &mut s.solo,
                    2 => &mut s.mute,
                    _ => &mut s.select,
                };
                if *light != on {
                    *light = on;
                    r.changed |= 1 << strip;
                }
            }
            Incoming::Colours(colours) => {
                for (strip, c) in colours.into_iter().enumerate() {
                    let rgb = protocol::colour_rgb(c);
                    if self.strips[strip].colour != rgb {
                        self.strips[strip].colour = rgb;
                        r.changed |= 1 << strip;
                    }
                }
            }
            Incoming::DeviceQuery => r.reply.push(protocol::connection_query()),
            Incoming::ConnectionReply => r.reply.push(protocol::connection_confirmation()),
            Incoming::VersionRequest => r.reply.push(protocol::version_reply()),
            Incoming::Light { .. } | Incoming::Other => {}
        }
        r
    }

    /// Let meters fall that the DAW hasn't refreshed. Returns the strips that changed.
    pub fn decay(&mut self, now: Instant) -> u8 {
        let mut changed = 0;
        for (i, s) in self.strips.iter_mut().enumerate() {
            let Some(mut at) = s.meter_at else { continue };
            while s.meter > 0 && now.duration_since(at) >= METER_DECAY {
                s.meter -= 1;
                at += METER_DECAY;
                changed |= 1 << i;
            }
            s.meter_at = if s.meter > 0 { Some(at) } else { None };
        }
        changed
    }

    /// Ease each shown meter towards its level, `dt` seconds on. Returns the strips whose shown
    /// meter changed by a whole percent (the screen only needs those).
    pub fn animate(&mut self, dt: f32) -> u8 {
        let mut changed = 0;
        for (i, s) in self.strips.iter_mut().enumerate() {
            let target = s.meter_percent() as f32;
            if s.shown == target {
                continue;
            }
            let rate = if target > s.shown { METER_ATTACK } else { METER_RELEASE };
            let mut next = s.shown + (target - s.shown) * (1.0 - (-rate * dt).exp());
            // An exponential never quite arrives: close the last sliver.
            if (target - next).abs() < 0.5 {
                next = target;
            }
            if next.round() != s.shown.round() {
                changed |= 1 << i;
            }
            s.shown = next;
        }
        changed
    }

    /// Copy the display into the strips' names and value texts, except what's held. Returns
    /// the strips that changed.
    fn take_cells(&mut self) -> u8 {
        let mut changed = 0;
        for s in 0..STRIPS {
            let name = if self.held { self.strips[s].name.clone() } else { self.cell(0, s) };
            let text = if self.held && self.live & (1 << s) == 0 { self.strips[s].text.clone() } else { self.cell(1, s) };
            let strip = &mut self.strips[s];
            if strip.name != name || strip.text != text {
                strip.name = name;
                strip.text = text;
                changed |= 1 << s;
            }
        }
        changed
    }

    /// Hold the display while `strip`'s fader is being turned: DAWs write the value over the
    /// track names and the neighbours' value text then. The turned strips' own value text
    /// keeps updating.
    pub fn hold(&mut self, strip: usize) {
        self.held = true;
        self.live |= 1 << strip;
    }

    /// Stop holding: take in what the DAW sent meanwhile. Returns the strips that changed.
    pub fn release(&mut self) -> u8 {
        if !std::mem::take(&mut self.held) {
            return 0;
        }
        self.live = 0;
        self.take_cells()
    }

    /// Our own fader move (the DAW doesn't echo faders back while they're touched).
    pub fn set_fader(&mut self, strip: usize, value: u16) {
        self.strips[strip].fader = value.min(FADER_MAX);
    }

    /// Forget everything (the DAW went away or the ports changed).
    pub fn reset(&mut self) {
        *self = Surface::default();
    }

    fn cell(&self, row: usize, strip: usize) -> String {
        let start = row * ROW + strip * CELL;
        let raw = String::from_utf8_lossy(&self.display[start..start + CELL]).to_string();
        raw.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcd(offset: u8, text: &str) -> Vec<u8> {
        let mut m = vec![0xF0, 0, 0, 0x66, 0x14, 0x12, offset];
        m.extend_from_slice(text.as_bytes());
        m.push(0xF7);
        m
    }

    #[test]
    fn follows_names_lights_faders_and_meters() {
        let mut s = Surface::default();
        let t0 = Instant::now();
        let r = s.receive(&lcd(0, "Kick   Snare  Bass   "), t0);
        assert!(r.first);
        assert_eq!(r.changed, 0b111);
        assert_eq!((s.strips[0].name.as_str(), s.strips[1].name.as_str(), s.strips[2].name.as_str()), ("Kick", "Snare", "Bass"));
        s.receive(&lcd(56 + 7, " -3.2dB"), t0);
        assert_eq!(s.strips[1].text, "-3.2dB");

        assert_eq!(s.receive(&[0x90, 0x01, 0x7F], t0).changed, 0b10, "strip 2 armed");
        assert!(s.strips[1].rec);
        s.receive(&[0x90, 0x0A, 0x7F], t0);
        s.receive(&[0x90, 0x12, 0x7F], t0);
        assert!(s.strips[2].solo && s.strips[2].mute);
        s.receive(&[0x90, 0x12, 0x00], t0);
        assert!(!s.strips[2].mute);
        assert_eq!(s.receive(&[0x90, 0x5E, 0x7F], t0).changed, 0, "transport lights aren't strips");

        s.receive(&[0xE0, 0x7F, 0x7F], t0);
        assert_eq!(s.strips[0].fader_percent(), 100.0);
        assert_eq!(s.receive(&[0xE0, 0x7F, 0x7F], t0).changed, 0, "no change, no redraw");

        s.receive(&[0xD0, 0x0C], t0);
        assert_eq!(s.strips[0].meter_percent(), 100.0);
        assert_eq!(s.decay(t0 + Duration::from_millis(100)), 0, "not yet");
        assert_eq!(s.decay(t0 + Duration::from_millis(650)), 0b1);
        assert_eq!(s.strips[0].meter, 10, "two steps after 600 ms");
        s.decay(t0 + Duration::from_secs(10));
        assert_eq!(s.strips[0].meter, 0);
    }

    #[test]
    fn meters_ease_towards_the_level() {
        let mut s = Surface::default();
        let t0 = Instant::now();
        s.receive(&[0xD0, 0x0C], t0);
        assert_eq!(s.strips[0].meter_shown(), 0.0, "starts where it was");
        assert_eq!(s.animate(1.0 / 30.0), 0b1);
        let first = s.strips[0].meter_shown();
        assert!(first > 20.0 && first < 40.0, "a quick rise: {first}");
        for _ in 0..30 {
            s.animate(1.0 / 30.0);
        }
        assert_eq!(s.strips[0].meter_shown(), 100.0, "arrives within a second");
        assert!(!s.strips[0].meter_moving());
        assert_eq!(s.animate(1.0 / 30.0), 0, "nothing to redraw once it's there");

        // Falling is slower than rising.
        s.receive(&[0xD0, 0x00], t0);
        s.animate(1.0 / 30.0);
        let fell = 100.0 - s.strips[0].meter_shown();
        assert!(fell > 0.0 && fell < first, "fell {fell}, rose {first}");
    }

    #[test]
    fn holds_the_display_while_a_fader_is_turned() {
        let mut s = Surface::default();
        let now = Instant::now();
        s.receive(&lcd(0, "Kick   Snare  "), now);
        s.receive(&lcd(56, " 0.0dB -6.0dB"), now);
        s.hold(0);
        // Logic-style: the value written across the top row, and over the neighbour's
        // value text; the turned strip's own value text still updates.
        s.receive(&lcd(0, "Volume        "), now);
        s.receive(&lcd(56, "-1.5dB        "), now);
        assert_eq!((s.strips[0].name.as_str(), s.strips[1].name.as_str()), ("Kick", "Snare"));
        assert_eq!((s.strips[0].text.as_str(), s.strips[1].text.as_str()), ("-1.5dB", "-6.0dB"));
        // The display comes back; anything real that changed meanwhile is taken in on release.
        s.receive(&lcd(0, "Kick   Snare2 "), now);
        s.receive(&lcd(56, "-1.5dB -6.0dB"), now);
        assert_eq!(s.release(), 0b10);
        assert_eq!(s.strips[1].name, "Snare2");
        assert_eq!(s.release(), 0, "nothing held any more");
    }

    #[test]
    fn answers_the_handshake() {
        let mut s = Surface::default();
        let r = s.receive(&[0xF0, 0, 0, 0x66, 0x14, 0x00, 0xF7], Instant::now());
        assert_eq!(r.reply, vec![protocol::connection_query()]);
        let mut reply = vec![0xF0, 0, 0, 0x66, 0x14, 0x02];
        reply.extend_from_slice(protocol::SERIAL);
        reply.extend_from_slice(&[1, 2, 3, 4, 0xF7]);
        assert_eq!(s.receive(&reply, Instant::now()).reply, vec![protocol::connection_confirmation()]);
    }

    #[test]
    fn takes_colours() {
        let mut s = Surface::default();
        s.receive(&[0xF0, 0, 0, 0x66, 0x14, 0x72, 1, 0, 0, 0, 0, 0, 0, 0, 0xF7], Instant::now());
        assert_eq!(s.strips[0].colour, Some((230, 57, 70)));
        assert_eq!(s.strips[1].colour, None, "0 is no colour");
    }
}
