//! MIDI notes from buttons and knobs.
//!
//! - `midi_note` (button or knob press) plays a note while held: note-on on press, note-off
//!   on release.
//! - `midi_note_pitch` (knob) moves that note up or down in semitones. If the note is sounding,
//!   it moves immediately (note-off old pitch, note-on new).
//! - `midi_note_velocity` (knob) sets how hard the next press plays (MIDI 1.0 can't change a
//!   sounding note's velocity).
//!
//! **Which note a knob controls.** Notes are shared by a link key. By default the key is the
//! control's column, so a pitch knob above a note button just works. A "shared note name"
//! setting links controls anywhere instead. Pressing a whole-knob pitch or velocity binding
//! plays the note itself.
//!
//! **Ports.** Output goes through `midir`: CoreMIDI on macOS, ALSA on Linux, and Windows' MIDI API
//! (including ports from Windows MIDI Services loopbacks, loopMIDI, or hardware). An empty
//! port setting means: on macOS and Linux, a virtual "Lighthouse" port any DAW can see; on Windows,
//! the first output with "loopback" in its name, else the first output there is. A port
//! setting otherwise matches the first output whose name contains it (case-insensitive).

use lighthouse_actions::{BindingId, Feedback};
use serde_json::Value as Json;
use std::collections::HashMap;

/// Somewhere to send MIDI bytes. The real one uses `midir`; tests capture what's sent.
pub trait Sink: Send {
    fn send(&mut self, port: &str, message: &[u8]) -> anyhow::Result<()>;
}

/// Names of the MIDI outputs available right now.
pub fn output_names() -> Vec<String> {
    let Ok(out) = midir::MidiOutput::new("Lighthouse") else { return Vec::new() };
    out.ports().iter().filter_map(|p| out.port_name(p).ok()).collect()
}

/// Pick an output name for a port setting (see the module docs).
pub fn choose_port<'a>(setting: &str, available: &'a [String]) -> Option<&'a String> {
    let wanted = setting.trim().to_lowercase();
    if wanted.is_empty() {
        return available.iter().find(|n| n.to_lowercase().contains("loopback")).or(available.first());
    }
    available.iter().find(|n| n.to_lowercase().contains(&wanted))
}

/// The real output: one `midir` connection per port, opened when first used.
#[derive(Default)]
pub struct MidirSink {
    connections: HashMap<String, midir::MidiOutputConnection>,
}

impl MidirSink {
    fn connect(&mut self, port: &str) -> anyhow::Result<&mut midir::MidiOutputConnection> {
        if !self.connections.contains_key(port) {
            let out = midir::MidiOutput::new("Lighthouse")?;
            #[cfg(unix)]
            if port.trim().is_empty() {
                use midir::os::unix::VirtualOutput;
                let conn = out.create_virtual("Lighthouse").map_err(|e| anyhow::anyhow!("creating the Lighthouse MIDI port: {e}"))?;
                self.connections.insert(port.to_string(), conn);
                return Ok(self.connections.get_mut(port).expect("just inserted"));
            }
            let ports = out.ports();
            let names: Vec<String> = ports.iter().map(|p| out.port_name(p).unwrap_or_default()).collect();
            let Some(name) = choose_port(port, &names) else {
                anyhow::bail!(
                    "no MIDI output matches {:?} (available: {})",
                    port,
                    if names.is_empty() { "none".to_string() } else { names.join(", ") }
                );
            };
            let index = names.iter().position(|n| n == name).expect("chosen from names");
            let conn = out.connect(&ports[index], "Lighthouse").map_err(|e| anyhow::anyhow!("opening MIDI output {name:?}: {e}"))?;
            self.connections.insert(port.to_string(), conn);
        }
        Ok(self.connections.get_mut(port).expect("present"))
    }
}

impl Sink for MidirSink {
    fn send(&mut self, port: &str, message: &[u8]) -> anyhow::Result<()> {
        let result = self.connect(port)?.send(message);
        if let Err(e) = result {
            // The port may have gone away (device unplugged, loopback removed): reconnect next time.
            self.connections.remove(port);
            anyhow::bail!("sending MIDI: {e}");
        }
        Ok(())
    }
}

/// "C4" for 60 (middle C).
pub fn note_name(pitch: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[(pitch % 12) as usize], pitch as i32 / 12 - 1)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Play,
    Pitch { step: i32 },
    Velocity { step: i32 },
}

#[derive(Debug, Clone)]
struct Note {
    pitch: u8,
    velocity: u8,
    /// 0-15.
    channel: u8,
    port: String,
    /// The pitch actually sounding, while held.
    sounding: Option<u8>,
}

impl Default for Note {
    fn default() -> Self {
        Note { pitch: 60, velocity: 100, channel: 0, port: String::new(), sounding: None }
    }
}

pub struct Midi {
    sink: Box<dyn Sink>,
    notes: HashMap<String, Note>,
    /// Binding -> (link key, role).
    bindings: HashMap<BindingId, (String, Role)>,
}

fn int(settings: &Json, key: &str, default: i64, min: i64, max: i64) -> i64 {
    settings.get(key).and_then(Json::as_i64).unwrap_or(default).clamp(min, max)
}

/// The note a binding shares: its "link" setting, else its column ("c3" from "c3.dial.turn";
/// global buttons get their own, e.g. "g.mix").
fn link_key(binding: &BindingId, settings: &Json) -> String {
    if let Some(name) = settings.get("link").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return format!("name:{}", name.to_lowercase());
    }
    let mut parts = binding.split('.');
    match (parts.next(), parts.next()) {
        (Some("g"), Some(control)) => format!("g.{control}"),
        (Some(scope), _) => format!("col:{scope}"),
        _ => binding.clone(),
    }
}

impl Midi {
    pub fn new(sink: Box<dyn Sink>) -> Self {
        Midi { sink, notes: HashMap::new(), bindings: HashMap::new() }
    }

    pub fn handles(&self, binding: &BindingId) -> bool {
        self.bindings.contains_key(binding)
    }

    /// Register a binding; returns feedback for everything sharing its note.
    pub fn add(&mut self, binding: &BindingId, action: &str, settings: &Json) -> Vec<(BindingId, Feedback)> {
        let key = link_key(binding, settings);
        let role = match action {
            "midi_note" => Role::Play,
            "midi_note_pitch" => Role::Pitch { step: int(settings, "step", 1, 1, 12) as i32 },
            _ => Role::Velocity { step: int(settings, "step", 8, 1, 32) as i32 },
        };
        let note = self.notes.entry(key.clone()).or_default();
        // The note button's settings define the note; knobs only adjust it.
        if role == Role::Play {
            note.pitch = int(settings, "note", 60, 0, 127) as u8;
            note.velocity = int(settings, "velocity", 100, 1, 127) as u8;
            note.channel = (int(settings, "channel", 1, 1, 16) - 1) as u8;
            note.port = settings.get("port").and_then(Json::as_str).unwrap_or("").trim().to_string();
        }
        self.bindings.insert(binding.clone(), (key.clone(), role));
        self.feedback(&key)
    }

    pub fn remove(&mut self, binding: &BindingId) {
        self.bindings.remove(binding);
    }

    fn send(&mut self, key: &str, message: [u8; 3]) -> anyhow::Result<()> {
        let port = self.notes.get(key).map(|n| n.port.clone()).unwrap_or_default();
        self.sink.send(&port, &message)
    }

    /// Press: note-on (for a note button, or a whole-knob pitch/velocity binding).
    pub fn press(&mut self, binding: &BindingId) -> anyhow::Result<Vec<(BindingId, Feedback)>> {
        let Some((key, _)) = self.bindings.get(binding).cloned() else { return Ok(Vec::new()) };
        let note = self.notes.get(&key).cloned().unwrap_or_default();
        if let Some(old) = note.sounding {
            self.send(&key, [0x80 | note.channel, old, 0])?;
        }
        self.send(&key, [0x90 | note.channel, note.pitch, note.velocity])?;
        self.notes.entry(key.clone()).or_default().sounding = Some(note.pitch);
        Ok(self.feedback(&key))
    }

    /// Release: note-off for whatever is sounding.
    pub fn release(&mut self, binding: &BindingId) -> anyhow::Result<Vec<(BindingId, Feedback)>> {
        let Some((key, _)) = self.bindings.get(binding).cloned() else { return Ok(Vec::new()) };
        let note = self.notes.get(&key).cloned().unwrap_or_default();
        if let Some(p) = note.sounding {
            self.notes.entry(key.clone()).or_default().sounding = None;
            self.send(&key, [0x80 | note.channel, p, 0])?;
        }
        Ok(self.feedback(&key))
    }

    /// Turn: change pitch (moving a sounding note) or velocity.
    pub fn turn(&mut self, binding: &BindingId, delta: i32) -> anyhow::Result<Vec<(BindingId, Feedback)>> {
        let Some((key, role)) = self.bindings.get(binding).cloned() else { return Ok(Vec::new()) };
        let note = self.notes.entry(key.clone()).or_default();
        match role {
            Role::Pitch { step } => {
                let next = (note.pitch as i32 + delta * step).clamp(0, 127) as u8;
                if next == note.pitch {
                    return Ok(Vec::new());
                }
                note.pitch = next;
                if let Some(old) = note.sounding {
                    let (ch, vel) = (note.channel, note.velocity);
                    note.sounding = Some(next);
                    self.send(&key, [0x80 | ch, old, 0])?;
                    self.send(&key, [0x90 | ch, next, vel])?;
                }
            }
            Role::Velocity { step } => {
                note.velocity = (note.velocity as i32 + delta * step).clamp(1, 127) as u8;
            }
            Role::Play => return Ok(Vec::new()),
        }
        Ok(self.feedback(&key))
    }

    /// Note-off for everything sounding (on shutdown).
    pub fn all_off(&mut self) {
        let sounding: Vec<(String, u8, u8)> =
            self.notes.iter_mut().filter_map(|(k, n)| n.sounding.take().map(|p| (k.clone(), n.channel, p))).collect();
        for (key, ch, p) in sounding {
            let _ = self.send(&key, [0x80 | ch, p, 0]);
        }
    }

    /// Feedback for every binding sharing `key`.
    fn feedback(&self, key: &str) -> Vec<(BindingId, Feedback)> {
        let note = self.notes.get(key).cloned().unwrap_or_default();
        self.bindings
            .iter()
            .filter(|(_, (k, _))| k == key)
            .map(|(id, (_, role))| {
                let fb = match role {
                    Role::Play => Feedback {
                        label: Some(note_name(note.pitch)),
                        text: Some(format!("{} · {}", note_name(note.pitch), note.velocity)),
                        active: Some(note.sounding.is_some()),
                        ..Default::default()
                    },
                    Role::Pitch { .. } => Feedback {
                        label: Some("Note".into()),
                        value: Some(note.pitch as f64),
                        text: Some(note_name(note.pitch)),
                        active: Some(note.sounding.is_some()),
                        ..Default::default()
                    },
                    Role::Velocity { .. } => Feedback {
                        label: Some("Velocity".into()),
                        value: Some(note.velocity as f64),
                        text: Some(format!("{}", note.velocity)),
                        active: Some(note.sounding.is_some()),
                        ..Default::default()
                    },
                };
                (id.clone(), fb)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<(String, Vec<u8>)>>>);
    impl Sink for Capture {
        fn send(&mut self, port: &str, message: &[u8]) -> anyhow::Result<()> {
            self.0.lock().unwrap().push((port.to_string(), message.to_vec()));
            Ok(())
        }
    }

    fn midi() -> (Midi, Capture) {
        let cap = Capture::default();
        (Midi::new(Box::new(cap.clone())), cap)
    }

    fn sent(cap: &Capture) -> Vec<Vec<u8>> {
        cap.0.lock().unwrap().drain(..).map(|(_, m)| m).collect()
    }

    /// Sends one short, quiet note to a real output: `LIGHTHOUSE_MIDI_PORT`, else the GS
    /// Wavetable Synth (Windows) or the virtual port (macOS, Linux). Manual only, since it makes a sound:
    /// `cargo test -p lighthouse-system plays_a_real_note -- --ignored`
    #[test]
    #[ignore]
    fn plays_a_real_note() {
        let port = std::env::var("LIGHTHOUSE_MIDI_PORT")
            .unwrap_or_else(|_| if cfg!(windows) { "wavetable".into() } else { String::new() });
        println!("outputs: {:?}", output_names());
        let mut sink = MidirSink::default();
        sink.send(&port, &[0x90, 60, 64]).expect("note on");
        std::thread::sleep(std::time::Duration::from_millis(500));
        sink.send(&port, &[0x80, 60, 0]).expect("note off");
    }

    #[test]
    fn names_notes() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(61), "C#4");
        assert_eq!(note_name(0), "C-1");
        assert_eq!(note_name(127), "G9");
    }

    #[test]
    fn chooses_ports() {
        let ports = vec!["Microsoft GS Wavetable Synth".to_string(), "Lighthouse Loopback (A)".to_string()];
        assert_eq!(choose_port("", &ports).unwrap(), "Lighthouse Loopback (A)", "empty prefers a loopback");
        assert_eq!(choose_port("wavetable", &ports).unwrap(), "Microsoft GS Wavetable Synth");
        assert_eq!(choose_port("", &ports[..1]).unwrap(), "Microsoft GS Wavetable Synth", "else the first");
        assert!(choose_port("nope", &ports).is_none());
    }

    #[test]
    fn button_plays_while_held() {
        let (mut m, cap) = midi();
        let b = "c0.button.press".to_string();
        let fb = m.add(&b, "midi_note", &json!({ "note": 64, "velocity": 90, "channel": 2, "port": "synth" }));
        assert_eq!(fb[0].1.text.as_deref(), Some("E4 · 90"));
        let fb = m.press(&b).unwrap();
        assert_eq!(fb[0].1.active, Some(true));
        m.release(&b).unwrap();
        assert_eq!(sent(&cap), vec![vec![0x91, 64, 90], vec![0x81, 64, 0]], "channel 2 is status nibble 1");
        assert_eq!(cap.0.lock().unwrap().len(), 0);
    }

    #[test]
    fn knob_in_the_same_column_changes_the_note_and_moves_a_sounding_one() {
        let (mut m, cap) = midi();
        let button = "c3.button.press".to_string();
        let knob = "c3.dial.turn".to_string();
        let other = "c4.button.press".to_string();
        m.add(&knob, "midi_note_pitch", &json!({}));
        m.add(&button, "midi_note", &json!({ "note": 60 }));
        m.add(&other, "midi_note", &json!({ "note": 72 }));

        let fb = m.turn(&knob, 2).unwrap();
        assert!(fb.iter().any(|(id, f)| id == &button && f.text.as_deref() == Some("D4 · 100")));
        assert!(fb.iter().all(|(id, _)| id != &other), "column 4's note is separate");

        m.press(&button).unwrap();
        m.turn(&knob, 1).unwrap(); // while held: moves the sounding note
        m.release(&button).unwrap();
        assert_eq!(sent(&cap), vec![vec![0x90, 62, 100], vec![0x80, 62, 0], vec![0x90, 63, 100], vec![0x80, 63, 0]]);
    }

    #[test]
    fn shared_name_links_across_columns_and_velocity_applies_to_the_next_press() {
        let (mut m, cap) = midi();
        let button = "c0.button.press".to_string();
        let vel = "c5.dial.turn".to_string();
        m.add(&button, "midi_note", &json!({ "link": "Lead" }));
        m.add(&vel, "midi_note_velocity", &json!({ "link": "lead", "step": 10 }));
        m.turn(&vel, -3).unwrap();
        m.turn(&vel, -100).unwrap();
        m.press(&button).unwrap();
        assert_eq!(sent(&cap), vec![vec![0x90, 60, 1]], "velocity clamps to 1, never 0 (which means note-off)");
    }

    #[test]
    fn whole_knob_press_plays_and_shutdown_silences() {
        let (mut m, cap) = midi();
        let knob = "c2.dial.knob".to_string();
        m.add(&knob, "midi_note_pitch", &json!({ "step": 12 }));
        m.turn(&knob, 1).unwrap(); // up an octave: C5
        m.press(&knob).unwrap();
        m.all_off();
        assert_eq!(sent(&cap), vec![vec![0x90, 72, 100], vec![0x80, 72, 0]]);
    }
}
