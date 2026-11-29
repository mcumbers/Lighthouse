//! The Mackie Control (MCU) protocol, as far as Lighthouse speaks it: a surface with eight
//! channel strips, talking MIDI to a DAW. See the crate docs for what's used.
//!
//! **From the DAW:**
//! - System exclusive, `F0 00 00 66 14 <command> ... F7`: `00` device query (we answer `01`
//!   with a serial and challenge), `02` connection reply (we confirm with `03`), `13` version
//!   request (we answer `14`), `12` display text (two rows of 56 characters, seven per strip),
//!   and `72` strip colours (the Behringer X-Touch extension, as is `F0 00 20 32 dd 4C ...`).
//! - Note on/off for lights: `00-07` record arm, `08-0F` solo, `10-17` mute, `18-1F` select.
//!   Velocity `7F` is on, `01` blinking (treated as on), `00` (or note off) off.
//! - Pitch bend on channels 1-8 (`E0-E7`): fader positions, 14 bits.
//! - Channel pressure `D0 sl`: meter for strip `s`, level `l` 0-12; `E` sets the clip
//!   light, `F` clears it.
//!
//! **To the DAW:** buttons as note on (velocity `7F`) and off (velocity `00`), and faders as
//! pitch bend, wrapped in fader touch notes (`68-6F`).

/// Strips on one Mackie Control surface.
pub const STRIPS: usize = 8;
/// Characters per display row, and per strip.
pub const ROW: usize = 56;
pub const CELL: usize = 7;
/// Highest meter level (100%).
pub const METER_MAX: u8 = 12;
/// The fader's range (pitch bend is 14 bits).
pub const FADER_MAX: u16 = 0x3FFF;

/// Our serial number, for the handshake (7 ASCII characters).
pub const SERIAL: &[u8; 7] = b"LHMC001";

const HEADER: [u8; 5] = [0xF0, 0x00, 0x00, 0x66, 0x14];

/// Notes for the buttons and lights, by strip (add the strip number, 0-7).
pub mod note {
    pub const REC: u8 = 0x00;
    pub const SOLO: u8 = 0x08;
    pub const MUTE: u8 = 0x10;
    pub const SELECT: u8 = 0x18;
    pub const VPOT_PUSH: u8 = 0x20;
    pub const FADER_TOUCH: u8 = 0x68;
    /// Move the DAW's strips by eight, or by one.
    pub const BANK_LEFT: u8 = 0x2E;
    pub const BANK_RIGHT: u8 = 0x2F;
    pub const CHANNEL_LEFT: u8 = 0x30;
    pub const CHANNEL_RIGHT: u8 = 0x31;
}

/// A message from the DAW, as far as it matters here.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// Display text from `offset` (0-111: the top row, then the bottom row).
    Display { offset: usize, text: Vec<u8> },
    Fader { strip: usize, value: u16 },
    /// Meter level 0-12, or the clip light.
    Meter { strip: usize, level: u8 },
    Clip { strip: usize, on: bool },
    /// A light: its note and whether it's on.
    Light { note: u8, on: bool },
    /// Strip colours, 0-7 each: off, red, green, yellow, blue, magenta, cyan, white.
    Colours(Vec<u8>),
    DeviceQuery,
    ConnectionReply,
    VersionRequest,
    /// Anything else (transport lights, timecode, V-Pot rings, ...).
    Other,
}

pub fn parse(msg: &[u8]) -> Incoming {
    match msg {
        [0xF0, rest @ ..] => parse_sysex(msg, rest),
        [status, n, v] if status & 0xF0 == 0x90 => Incoming::Light { note: *n, on: *v != 0 },
        [status, n, _] if status & 0xF0 == 0x80 => Incoming::Light { note: *n, on: false },
        [status, lsb, msb] if status & 0xF0 == 0xE0 && (status & 0x0F) < STRIPS as u8 => {
            Incoming::Fader { strip: (status & 0x0F) as usize, value: ((*msb as u16) << 7 | *lsb as u16) & FADER_MAX }
        }
        [0xD0, v] => {
            let (strip, level) = ((v >> 4) as usize, v & 0x0F);
            match level {
                _ if strip >= STRIPS => Incoming::Other,
                0x0E => Incoming::Clip { strip, on: true },
                0x0F => Incoming::Clip { strip, on: false },
                l => Incoming::Meter { strip, level: l.min(METER_MAX) },
            }
        }
        _ => Incoming::Other,
    }
}

fn parse_sysex(msg: &[u8], _rest: &[u8]) -> Incoming {
    let body = msg.strip_suffix(&[0xF7]).unwrap_or(msg);
    // Behringer's own colour message: F0 00 20 32 <device> 4C <8 colours> F7.
    if let [0xF0, 0x00, 0x20, 0x32, _, 0x4C, colours @ ..] = body {
        return Incoming::Colours(colours.iter().take(STRIPS).map(|c| c & 0x07).collect());
    }
    // Mackie Control or its extender (14 or 15).
    let Some(rest) = body.strip_prefix(&HEADER[..4]) else { return Incoming::Other };
    let [device, command, data @ ..] = rest else { return Incoming::Other };
    if *device != 0x14 && *device != 0x15 {
        return Incoming::Other;
    }
    match command {
        0x00 => Incoming::DeviceQuery,
        0x02 => Incoming::ConnectionReply,
        0x13 => Incoming::VersionRequest,
        0x12 => match data {
            [offset, text @ ..] => Incoming::Display { offset: *offset as usize, text: text.to_vec() },
            _ => Incoming::Other,
        },
        0x72 => Incoming::Colours(data.iter().take(STRIPS).map(|c| c & 0x07).collect()),
        _ => Incoming::Other,
    }
}

fn sysex(command: u8, data: &[u8]) -> Vec<u8> {
    let mut out = HEADER.to_vec();
    out.push(command);
    out.extend_from_slice(data);
    out.push(0xF7);
    out
}

/// Our answer to the DAW's device query: serial number and a challenge (which we don't check).
pub fn connection_query() -> Vec<u8> {
    let mut data = SERIAL.to_vec();
    data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
    sysex(0x01, &data)
}

/// The handshake's last step: we accept the DAW's reply.
pub fn connection_confirmation() -> Vec<u8> {
    sysex(0x03, SERIAL)
}

pub fn version_reply() -> Vec<u8> {
    sysex(0x14, b"V1.00")
}

/// A button going down (`on`) or up.
pub fn button(note: u8, on: bool) -> [u8; 3] {
    [0x90, note & 0x7F, if on { 0x7F } else { 0x00 }]
}

/// A fader moving to `value` (0-16383).
pub fn fader(strip: usize, value: u16) -> [u8; 3] {
    let v = value.min(FADER_MAX);
    [0xE0 | (strip as u8 & 0x0F), (v & 0x7F) as u8, (v >> 7) as u8]
}

/// RGB for a strip colour index (0-7).
pub fn colour_rgb(index: u8) -> Option<(u8, u8, u8)> {
    Some(match index & 0x07 {
        0 => return None,
        1 => (230, 57, 70),
        2 => (90, 220, 110),
        3 => (255, 200, 0),
        4 => (70, 130, 255),
        5 => (230, 80, 220),
        6 => (0, 200, 255),
        _ => (235, 235, 235),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_daws_send() {
        assert_eq!(parse(&[0x90, 0x09, 0x7F]), Incoming::Light { note: 0x09, on: true });
        assert_eq!(parse(&[0x90, 0x09, 0x01]), Incoming::Light { note: 0x09, on: true }, "blinking counts as on");
        assert_eq!(parse(&[0x80, 0x09, 0x40]), Incoming::Light { note: 0x09, on: false });
        assert_eq!(parse(&[0xE2, 0x7F, 0x7F]), Incoming::Fader { strip: 2, value: FADER_MAX });
        assert_eq!(parse(&[0xE8, 0x00, 0x40]), Incoming::Other, "the master fader isn't shown");
        assert_eq!(parse(&[0xD0, 0x3C]), Incoming::Meter { strip: 3, level: 12 });
        assert_eq!(parse(&[0xD0, 0x1E]), Incoming::Clip { strip: 1, on: true });
        assert_eq!(parse(&[0xD0, 0x1F]), Incoming::Clip { strip: 1, on: false });
        assert_eq!(parse(&[0xF0, 0, 0, 0x66, 0x14, 0x00, 0xF7]), Incoming::DeviceQuery);
        assert_eq!(parse(&[0xF0, 0, 0, 0x66, 0x14, 0x12, 7, b'B', b'a', b's', b's', 0xF7]), Incoming::Display { offset: 7, text: b"Bass".to_vec() });
        assert_eq!(parse(&[0xF0, 0, 0, 0x66, 0x14, 0x72, 1, 2, 0x43, 0, 0, 0, 0, 0, 0xF7]), Incoming::Colours(vec![1, 2, 3, 0, 0, 0, 0, 0]));
        assert_eq!(parse(&[0xF0, 0, 0x20, 0x32, 0x14, 0x4C, 4, 5, 0xF7]), Incoming::Colours(vec![4, 5]));
        assert_eq!(parse(&[0xF0, 0, 0, 0x66, 0x10, 0x00, 0xF7]), Incoming::Other, "another device's query");
    }

    #[test]
    fn encodes_buttons_faders_and_replies() {
        assert_eq!(button(note::MUTE + 2, true), [0x90, 0x12, 0x7F]);
        assert_eq!(button(note::MUTE + 2, false), [0x90, 0x12, 0x00]);
        assert_eq!(fader(1, 0x2000), [0xE1, 0x00, 0x40]);
        assert_eq!(fader(1, 0xFFFF), [0xE1, 0x7F, 0x7F], "clamped to 14 bits");
        let q = connection_query();
        assert_eq!((&q[..6], q.len()), (&[0xF0, 0, 0, 0x66, 0x14, 0x01][..], 6 + 7 + 4 + 1));
        assert_eq!(*connection_confirmation().last().unwrap(), 0xF7);
    }
}
