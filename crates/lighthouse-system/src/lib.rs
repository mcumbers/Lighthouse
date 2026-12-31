//! The built-in `system` module (docs/actions-design.md, "Built-in system module").
//!
//! | Action | Controls | What it does |
//! |---|---|---|
//! | `system.volume` | knob, knob_turn | Volume of the output, mic or an app; whole-knob press toggles mute |
//! | `system.mute` | button, knob_press | Toggle mute of the output, mic or an app |
//! | `system.keystroke` | button, knob_press | Send a shortcut such as `Ctrl+Shift+M` |
//! | `system.keystroke_turn` | knob_turn | One shortcut per tick left, another per tick right |
//! | `system.display_brightness` | knob, knob_turn | The computer's display brightness (Windows: laptop panels via WMI and DDC/CI monitors; macOS: built-in display) |
//! | `system.scroll` | knob, knob_turn | Scroll vertically or horizontally; whole-knob press switches direction |
//! | `system.media` | button, knob_press | Play/pause, next, previous |
//! | `system.midi_note` | button, knob_press | Play a MIDI note while held |
//! | `system.midi_note_pitch` | knob, knob_turn | Move that note (same column, or a shared name) by semitones |
//! | `system.midi_note_velocity` | knob, knob_turn | Set that note's velocity |
//! | `system.launch` | button, knob_press | Start a program with arguments |
//! | `system.open` | button, knob_press | Open a URL or file with its default app |
//!
//! Recorded keyboard macros are a module of their own, `macro` ([`macros`]).
//!
//! Volume and mute are offered only where [`audio::SUPPORTED`] (Windows, macOS and Linux). Their
//! bindings get live feedback: a poller reads the level of every visible audio binding four
//! times a second, so the screen follows changes made elsewhere (taskbar, keyboard keys).

pub mod audio;
pub mod display;
pub mod keys;
pub mod macros;
pub mod midi;
pub mod scroll;
#[cfg(target_os = "linux")]
mod uinput;

use async_trait::async_trait;
use audio::{Level, Target};
use keys::Shortcut;
use scroll::Scroll;
use lighthouse_actions::feedback::Colour;
use lighthouse_actions::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use lighthouse_actions::{ActionModule, BindingId, Feedback, HostMsg, ModuleCtx};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;
use tracing::debug;

const POLL: Duration = Duration::from_millis(250);
const MUTED_RED: &str = "#dc141e";

/// An audio binding the poller keeps up to date.
#[derive(Debug, Clone)]
struct AudioBinding {
    target: Target,
    /// `volume` reports value/text; `mute` reports active/colour.
    kind: AudioKind,
    settings: Json,
    visible: bool,
    last: Option<Level>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum AudioKind {
    Volume,
    Mute,
}

#[derive(Debug)]
enum Binding {
    Audio,
    Keystroke(Shortcut),
    KeystrokeTurn { left: Shortcut, right: Shortcut },
    Scroll(Scroll),
    DisplayBrightness { step: f32 },
    Media(Shortcut),
    Launch { program: String, args: Vec<String> },
    Open(String),
}

pub struct SystemModule {
    bindings: HashMap<BindingId, Binding>,
    audio: Arc<Mutex<HashMap<BindingId, AudioBinding>>>,
    poller: Option<JoinHandle<()>>,
    midi: midi::Midi,
}

impl Default for SystemModule {
    fn default() -> Self {
        Self::with_midi(Box::new(midi::MidirSink::default()))
    }
}

impl SystemModule {
    pub fn new() -> Self {
        Self::default()
    }

    /// With a different MIDI output (tests capture what would be sent).
    pub fn with_midi(sink: Box<dyn midi::Sink>) -> Self {
        SystemModule { bindings: HashMap::new(), audio: Default::default(), poller: None, midi: midi::Midi::new(sink) }
    }
}

fn target_fields() -> Vec<Json> {
    let mut options = vec![
        json!({ "value": "output", "label": "System output" }),
        json!({ "value": "input", "label": "Default microphone" }),
    ];
    let mut fields = Vec::new();
    // Per-app volume isn't possible on macOS, so it's never offered there.
    if audio::PER_APP {
        options.push(json!({ "value": "app", "label": "Specific application" }));
    }
    fields.push(json!({ "key": "target", "label": "Control", "type": "select", "options": options }));
    if audio::PER_APP {
        fields.push(json!({ "key": "app", "label": "Application", "type": "text", "placeholder": audio::APP_EXAMPLE, "when": { "target": ["app"] } }));
    }
    fields
}

fn manifest() -> ModuleManifest {
    let press = vec![Slot::Button, Slot::KnobPress];
    let mut actions = Vec::new();
    if audio::SUPPORTED {
        let mut volume_settings = target_fields();
        volume_settings.push(json!({ "key": "step", "label": "Step per tick (%)", "type": "number", "default": 2, "min": 1, "max": 20 }));
        actions.push(ActionManifest {
            id: "volume".into(),
            name: "Volume".into(),
            controls: vec![Slot::Knob, Slot::KnobTurn],
            settings: volume_settings,
            feedback: FeedbackSpec {
                value: Some(ValueSpec { min: 0.0, max: 100.0, optimistic: true, per_tick: 2.0, per_tick_setting: Some("step".into()) }),
                label: true,
                text: true,
                active: true,
                ..Default::default()
            },
        });
        let mut mute_settings = target_fields();
        mute_settings.push(json!({ "key": "on_colour", "label": "Light when muted", "type": "colour", "default": MUTED_RED }));
        mute_settings.push(json!({ "key": "off_colour", "label": "Light when live", "type": "colour" }));
        actions.push(ActionManifest {
            id: "mute".into(),
            name: "Mute".into(),
            controls: press.clone(),
            settings: mute_settings,
            feedback: FeedbackSpec { active: true, text: true, colour: true, label: true, ..Default::default() },
        });
    }
    if display::SUPPORTED {
        actions.push(ActionManifest {
            id: "display_brightness".into(),
            name: "Display brightness".into(),
            controls: vec![Slot::Knob, Slot::KnobTurn],
            settings: vec![json!({ "key": "step", "label": "Step per tick (%)", "type": "number", "default": 5, "min": 1, "max": 25 })],
            feedback: FeedbackSpec {
                value: Some(ValueSpec { min: 0.0, max: 100.0, optimistic: true, per_tick: 5.0, per_tick_setting: Some("step".into()) }),
                label: true,
                text: true,
                ..Default::default()
            },
        });
    }
    actions.extend([
        ActionManifest {
            id: "keystroke".into(),
            name: "Send keystroke".into(),
            controls: press.clone(),
            settings: vec![json!({ "key": "keys", "label": "Keys", "type": "text", "placeholder": "Ctrl+Shift+M" })],
            feedback: FeedbackSpec::default(),
        },
        ActionManifest {
            id: "keystroke_turn".into(),
            name: "Keystrokes (left / right)".into(),
            controls: vec![Slot::KnobTurn],
            settings: vec![
                json!({ "key": "left", "label": "Turn left sends", "type": "text", "placeholder": "Ctrl+Minus" }),
                json!({ "key": "right", "label": "Turn right sends", "type": "text", "placeholder": "Ctrl+Plus" }),
            ],
            feedback: FeedbackSpec::default(),
        },
        ActionManifest {
            id: "scroll".into(),
            name: "Scroll".into(),
            controls: vec![Slot::Knob, Slot::KnobTurn],
            settings: vec![
                json!({ "key": "direction", "label": "Direction", "type": "select", "options": [
                    { "value": "vertical", "label": "Vertical" },
                    { "value": "horizontal", "label": "Horizontal" } ] }),
                json!({ "key": "amount", "label": "Wheel notches per tick", "type": "number", "default": 1, "min": 1, "max": 20 }),
                json!({ "key": "invert", "label": "Invert direction", "type": "checkbox", "default": false }),
            ],
            // As a whole knob, pressing switches direction; the label shows which.
            feedback: FeedbackSpec { label: true, text: true, ..Default::default() },
        },
        ActionManifest {
            id: "media".into(),
            name: "Media key".into(),
            controls: press.clone(),
            settings: vec![json!({ "key": "key", "label": "Key", "type": "select", "options": [
                { "value": "play_pause", "label": "Play / pause" },
                { "value": "next", "label": "Next track" },
                { "value": "previous", "label": "Previous track" } ] })],
            feedback: FeedbackSpec::default(),
        },
        ActionManifest {
            id: "midi_note".into(),
            name: "MIDI note".into(),
            controls: press.clone(),
            settings: vec![
                json!({ "key": "note", "label": "Note (60 = middle C)", "type": "number", "default": 60, "min": 0, "max": 127 }),
                json!({ "key": "velocity", "label": "Velocity", "type": "number", "default": 100, "min": 1, "max": 127 }),
                json!({ "key": "channel", "label": "Channel", "type": "number", "default": 1, "min": 1, "max": 16 }),
                midi_port_field(),
                json!({ "key": "link", "label": "Shared note name (optional)", "type": "text", "placeholder": "Same column" }),
            ],
            feedback: FeedbackSpec { label: true, text: true, active: true, ..Default::default() },
        },
        ActionManifest {
            id: "midi_note_pitch".into(),
            name: "MIDI note pitch".into(),
            controls: vec![Slot::Knob, Slot::KnobTurn],
            settings: vec![
                json!({ "key": "step", "label": "Semitones per tick", "type": "number", "default": 1, "min": 1, "max": 12 }),
                json!({ "key": "link", "label": "Shared note name (optional)", "type": "text", "placeholder": "Same column" }),
            ],
            feedback: FeedbackSpec {
                value: Some(ValueSpec { min: 0.0, max: 127.0, optimistic: false, per_tick: 1.0, per_tick_setting: None }),
                label: true,
                text: true,
                active: true,
                ..Default::default()
            },
        },
        ActionManifest {
            id: "midi_note_velocity".into(),
            name: "MIDI note velocity".into(),
            controls: vec![Slot::Knob, Slot::KnobTurn],
            settings: vec![
                json!({ "key": "step", "label": "Velocity per tick", "type": "number", "default": 8, "min": 1, "max": 32 }),
                json!({ "key": "link", "label": "Shared note name (optional)", "type": "text", "placeholder": "Same column" }),
            ],
            feedback: FeedbackSpec {
                value: Some(ValueSpec { min: 0.0, max: 127.0, optimistic: false, per_tick: 8.0, per_tick_setting: None }),
                label: true,
                text: true,
                active: true,
                ..Default::default()
            },
        },
        ActionManifest {
            id: "launch".into(),
            name: "Launch program".into(),
            controls: press.clone(),
            settings: vec![
                json!({ "key": "program", "label": "Program", "type": "text", "placeholder": "C:\\Program Files\\App\\app.exe" }),
                json!({ "key": "args", "label": "Arguments", "type": "text", "placeholder": "optional" }),
            ],
            feedback: FeedbackSpec::default(),
        },
        ActionManifest {
            id: "open".into(),
            name: "Open URL or file".into(),
            controls: press,
            settings: vec![json!({ "key": "target", "label": "URL or file", "type": "text", "placeholder": "https://" })],
            feedback: FeedbackSpec::default(),
        },
    ]);
    ModuleManifest {
        cards: vec![],
        data: vec![],
        id: "system".into(),
        name: "System".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        settings: vec![],
        actions,
    }
}

/// The MIDI output field, suggesting the ports present when Lighthouse started.
fn midi_port_field() -> Json {
    let placeholder = if cfg!(unix) {
        "Empty: a virtual \"Lighthouse\" port"
    } else {
        "Empty: the first loopback port"
    };
    json!({ "key": "port", "label": "MIDI output", "type": "text", "placeholder": placeholder, "suggestions": midi::output_names() })
}

fn setting<'a>(settings: &'a Json, key: &str) -> Option<&'a str> {
    settings.get(key).and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn shortcut(settings: &Json, key: &str) -> anyhow::Result<Shortcut> {
    Shortcut::parse(setting(settings, key).ok_or_else(|| anyhow::anyhow!("missing \"{key}\" setting"))?)
}

fn feedback_for(b: &AudioBinding, level: Level) -> Feedback {
    let mut fb = Feedback { label: Some(b.target.label()), ..Default::default() };
    fb.data.insert("muted".into(), Json::Bool(level.muted));
    fb.data.insert("available".into(), Json::Bool(level.available));
    match b.kind {
        AudioKind::Volume => {
            let percent = (level.volume * 100.0).round();
            fb.value = Some(percent as f64);
            fb.active = Some(level.available && !level.muted);
            fb.text = Some(if !level.available {
                "Not playing".into()
            } else if level.muted {
                "Muted".into()
            } else {
                format!("{percent}%")
            });
        }
        AudioKind::Mute => {
            fb.active = Some(level.muted);
            fb.text = Some(if !level.available { "Not playing" } else if level.muted { "Muted" } else { "Live" }.into());
            let colour_key = if level.muted { "on_colour" } else { "off_colour" };
            let default = if level.muted { Some(MUTED_RED) } else { None };
            fb.colour = setting(&b.settings, colour_key).or(default).and_then(Colour::parse);
        }
    }
    fb
}

/// A short label saying what a press action does, for screens that list actions (such as
/// the alternate-actions panel): "Play / pause", "Ctrl+Z", "notepad".
fn describe(action: &str, settings: &Json) -> Option<String> {
    Some(match action {
        "keystroke" => setting(settings, "keys")?.to_string(),
        "keystroke_turn" => format!("{} / {}", setting(settings, "left")?, setting(settings, "right")?),
        "media" => match setting(settings, "key").unwrap_or("play_pause") {
            "next" => "Next track",
            "previous" => "Previous track",
            _ => "Play / pause",
        }
        .into(),
        "launch" => {
            let program = setting(settings, "program")?;
            let file = program.rsplit(['\\', '/']).next().unwrap_or(program);
            file.strip_suffix(".exe").unwrap_or(file).to_string()
        }
        "open" => {
            let target = setting(settings, "target")?;
            let short = target.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
            if short.chars().count() > 24 { format!("{}…", short.chars().take(23).collect::<String>()) } else { short.to_string() }
        }
        _ => return None,
    })
}

/// Report the display's brightness, or "Not supported" if it can't be read or set.
fn report_display(binding: &BindingId, level: anyhow::Result<f32>, ctx: &ModuleCtx) {
    let fb = match level {
        Ok(v) => {
            let percent = (v * 100.0).round();
            Feedback { value: Some(percent as f64), text: Some(format!("{percent}%")), label: Some("Display".into()), ..Default::default() }
        }
        Err(e) => {
            debug!("display brightness unavailable: {e:#}");
            Feedback { value: Some(0.0), text: Some("Not supported".into()), label: Some("Display".into()), ..Default::default() }
        }
    };
    ctx.feedback(binding, fb);
}

fn report_scroll(binding: &BindingId, s: &Scroll, ctx: &ModuleCtx) {
    let text = if s.invert { format!("{} (inverted)", s.direction.label()) } else { s.direction.label().to_string() };
    ctx.feedback(binding, Feedback { label: Some("Scroll".into()), text: Some(text), ..Default::default() });
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(f).await?
}

impl SystemModule {
    fn ensure_poller(&mut self, ctx: &ModuleCtx) {
        if self.poller.is_some() {
            return;
        }
        let audio = self.audio.clone();
        let ctx = ctx.clone();
        self.poller = Some(tokio::spawn(async move {
            let mut tick = tokio::time::interval(POLL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let targets: Vec<(BindingId, Target)> = audio
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, b)| b.visible)
                    .map(|(id, b)| (id.clone(), b.target.clone()))
                    .collect();
                if targets.is_empty() {
                    continue;
                }
                // Read each distinct target once.
                let distinct: Vec<Target> = {
                    let mut t: Vec<Target> = targets.iter().map(|(_, t)| t.clone()).collect();
                    t.dedup();
                    t
                };
                let levels = blocking(move || {
                    Ok(distinct.into_iter().map(|t| (audio::level(&t).ok(), t)).collect::<Vec<_>>())
                })
                .await
                .unwrap_or_default();
                let mut map = audio.lock().unwrap();
                for (id, target) in targets {
                    let Some(level) = levels.iter().find(|(_, t)| *t == target).and_then(|(l, _)| *l) else { continue };
                    if let Some(b) = map.get_mut(&id)
                        && b.last != Some(level)
                    {
                        b.last = Some(level);
                        ctx.feedback(&id, feedback_for(b, level));
                    }
                }
            }
        }));
    }

    fn audio_binding(&self, id: &BindingId) -> Option<AudioBinding> {
        self.audio.lock().unwrap().get(id).cloned()
    }

    /// Record a level we just set and report it, so the poller doesn't repeat it.
    fn report(&self, id: &BindingId, level: Level, ctx: &ModuleCtx) {
        let mut map = self.audio.lock().unwrap();
        if let Some(b) = map.get_mut(id) {
            b.last = Some(level);
            ctx.feedback(id, feedback_for(b, level));
        }
    }
}

#[async_trait]
impl ActionModule for SystemModule {
    fn manifest(&self) -> ModuleManifest {
        manifest()
    }

    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()> {
        match msg {
            HostMsg::BindingAdded { binding, action, settings, .. } => {
                let label = describe(&action, &settings);
                let b = match action.as_str() {
                    "volume" | "mute" => {
                        let kind = if action == "volume" { AudioKind::Volume } else { AudioKind::Mute };
                        let target = Target::from_settings(&settings)?;
                        let entry = AudioBinding { target, kind, settings, visible: false, last: None };
                        self.audio.lock().unwrap().insert(binding.clone(), entry);
                        self.ensure_poller(ctx);
                        Binding::Audio
                    }
                    "keystroke" => Binding::Keystroke(shortcut(&settings, "keys")?),
                    "keystroke_turn" => {
                        Binding::KeystrokeTurn { left: shortcut(&settings, "left")?, right: shortcut(&settings, "right")? }
                    }
                    "display_brightness" => {
                        let step = settings.get("step").and_then(Json::as_f64).unwrap_or(5.0).clamp(1.0, 25.0) as f32;
                        report_display(&binding, blocking(display::brightness).await, ctx);
                        Binding::DisplayBrightness { step }
                    }
                    "midi_note" | "midi_note_pitch" | "midi_note_velocity" => {
                        for (id, fb) in self.midi.add(&binding, &action, &settings) {
                            ctx.feedback(&id, fb);
                        }
                        return Ok(());
                    }
                    "scroll" => {
                        let s = Scroll::from_settings(&settings)?;
                        report_scroll(&binding, &s, ctx);
                        Binding::Scroll(s)
                    }
                    "media" => Binding::Media(Shortcut::parse(match setting(&settings, "key").unwrap_or("play_pause") {
                        "next" => "MediaNextTrack",
                        "previous" => "MediaPrevTrack",
                        _ => "MediaPlayPause",
                    })?),
                    "launch" => {
                        let program = setting(&settings, "program")
                            .ok_or_else(|| anyhow::anyhow!("missing \"program\" setting"))?
                            .to_string();
                        let args = shell_words::split(setting(&settings, "args").unwrap_or(""))?;
                        Binding::Launch { program, args }
                    }
                    "open" => Binding::Open(
                        setting(&settings, "target").ok_or_else(|| anyhow::anyhow!("missing \"target\" setting"))?.to_string(),
                    ),
                    other => anyhow::bail!("unknown action {other}"),
                };
                if let Some(label) = label {
                    ctx.feedback(&binding, Feedback { label: Some(label), ..Default::default() });
                }
                self.bindings.insert(binding, b);
            }
            HostMsg::BindingRemoved { binding } => {
                self.midi.remove(&binding);
                self.bindings.remove(&binding);
                self.audio.lock().unwrap().remove(&binding);
            }
            HostMsg::Visible { binding } => {
                if matches!(self.bindings.get(&binding), Some(Binding::DisplayBrightness { .. })) {
                    report_display(&binding, blocking(display::brightness).await, ctx);
                }
                if let Some(b) = self.audio.lock().unwrap().get_mut(&binding) {
                    b.visible = true;
                    b.last = None; // report on the next poll even if unchanged
                }
            }
            HostMsg::Hidden { binding } => {
                if let Some(b) = self.audio.lock().unwrap().get_mut(&binding) {
                    b.visible = false;
                }
            }
            HostMsg::Turn { binding, delta } if self.midi.handles(&binding) => {
                for (id, fb) in self.midi.turn(&binding, delta)? {
                    ctx.feedback(&id, fb);
                }
            }
            HostMsg::Press { binding } if self.midi.handles(&binding) => {
                for (id, fb) in self.midi.press(&binding)? {
                    ctx.feedback(&id, fb);
                }
            }
            HostMsg::Release { binding } if self.midi.handles(&binding) => {
                for (id, fb) in self.midi.release(&binding)? {
                    ctx.feedback(&id, fb);
                }
            }
            HostMsg::Turn { binding, delta } => match self.bindings.get(&binding) {
                Some(Binding::Audio) => {
                    let Some(b) = self.audio_binding(&binding) else { return Ok(()) };
                    if b.kind != AudioKind::Volume {
                        return Ok(());
                    }
                    let step = b.settings.get("step").and_then(Json::as_f64).unwrap_or(2.0) as f32 / 100.0;
                    let target = b.target.clone();
                    let level = blocking(move || {
                        let now = audio::level(&target)?;
                        if !now.available {
                            return Ok(now);
                        }
                        audio::set_volume(&target, now.volume + delta as f32 * step)
                    })
                    .await?;
                    self.report(&binding, level, ctx);
                }
                Some(Binding::Scroll(s)) => {
                    let s = *s;
                    blocking(move || s.send(delta)).await?;
                }
                Some(Binding::DisplayBrightness { step }) => {
                    let change = delta as f32 * *step / 100.0;
                    let result = blocking(move || display::set_brightness(display::brightness()? + change)).await;
                    let failed = result.as_ref().err().map(|e| format!("{e:#}"));
                    report_display(&binding, result, ctx);
                    if let Some(e) = failed {
                        anyhow::bail!(e);
                    }
                }
                Some(Binding::KeystrokeTurn { left, right }) => {
                    let (shortcut, times) = if delta < 0 { (left.clone(), -delta) } else { (right.clone(), delta) };
                    // Fast spins arrive as deltas up to ~15; cap so one flick can't flood an app.
                    let times = times.min(10);
                    blocking(move || (0..times).try_for_each(|_| shortcut.send())).await?;
                }
                _ => {}
            },
            HostMsg::Press { binding } => match self.bindings.get_mut(&binding) {
                Some(Binding::Audio) => {
                    // Whole-knob volume or a mute button: toggle mute.
                    let Some(b) = self.audio_binding(&binding) else { return Ok(()) };
                    let target = b.target.clone();
                    let level = blocking(move || {
                        let now = audio::level(&target)?;
                        if !now.available {
                            return Ok(now);
                        }
                        audio::set_mute(&target, !now.muted)
                    })
                    .await?;
                    self.report(&binding, level, ctx);
                }
                Some(Binding::Scroll(s)) => {
                    s.direction = s.direction.toggled();
                    report_scroll(&binding, s, ctx);
                }
                Some(Binding::Keystroke(s) | Binding::Media(s)) => {
                    let s = s.clone();
                    blocking(move || s.send()).await?;
                }
                Some(Binding::Launch { program, args }) => {
                    debug!("launching {program} {args:?}");
                    std::process::Command::new(program.as_str())
                        .args(args.iter())
                        .spawn()
                        .map_err(|e| anyhow::anyhow!("couldn't launch {program}: {e}"))?;
                }
                Some(Binding::Open(target)) => open::that_detached(target)?,
                _ => {}
            },
            HostMsg::Release { .. } | HostMsg::Select { .. } => {}
            HostMsg::Shutdown => {
                self.midi.all_off();
                if let Some(p) = self.poller.take() {
                    p.abort();
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighthouse_actions::config::Config;
    use lighthouse_actions::Host;

    #[test]
    fn manifest_is_consistent() {
        let m = manifest();
        assert_eq!(m.id, "system");
        assert!(m.action("keystroke").is_some());
        assert_eq!(m.action("volume").is_some(), audio::SUPPORTED);
        // Every action can be bound somewhere.
        assert!(m.actions.iter().all(|a| !a.controls.is_empty()));
    }

    #[test]
    fn volume_feedback_text_and_scale() {
        let b = AudioBinding {
            target: Target::Output,
            kind: AudioKind::Volume,
            settings: json!({}),
            visible: true,
            last: None,
        };
        let fb = feedback_for(&b, Level { volume: 0.456, muted: false, available: true });
        assert_eq!(fb.value, Some(46.0));
        assert_eq!(fb.text.as_deref(), Some("46%"));
        assert_eq!(fb.label.as_deref(), Some("Output"));
        let muted = feedback_for(&b, Level { volume: 0.5, muted: true, available: true });
        assert_eq!(muted.text.as_deref(), Some("Muted"));
        assert_eq!(muted.active, Some(false));
    }

    #[test]
    fn describes_press_actions() {
        assert_eq!(describe("media", &json!({ "key": "previous" })).as_deref(), Some("Previous track"));
        assert_eq!(describe("media", &json!({})).as_deref(), Some("Play / pause"));
        assert_eq!(describe("keystroke", &json!({ "keys": "Ctrl+Z" })).as_deref(), Some("Ctrl+Z"));
        assert_eq!(describe("keystroke_turn", &json!({ "left": "Ctrl+Minus", "right": "Ctrl+Plus" })).as_deref(), Some("Ctrl+Minus / Ctrl+Plus"));
        assert_eq!(describe("launch", &json!({ "program": r"C:\Windows\notepad.exe" })).as_deref(), Some("notepad"));
        assert_eq!(describe("open", &json!({ "target": "https://www.home-assistant.io/docs/" })).as_deref(), Some("www.home-assistant.io/d…"));
        assert_eq!(describe("volume", &json!({})), None);
    }

    #[test]
    fn mute_feedback_colours() {
        let b = AudioBinding {
            target: Target::Input,
            kind: AudioKind::Mute,
            settings: json!({ "off_colour": "#00ff00" }),
            visible: true,
            last: None,
        };
        let on = feedback_for(&b, Level { volume: 1.0, muted: true, available: true });
        assert_eq!(on.active, Some(true));
        assert_eq!(on.colour, Colour::parse(MUTED_RED));
        let off = feedback_for(&b, Level { volume: 1.0, muted: false, available: true });
        assert_eq!(off.colour, Colour::parse("#00ff00"));
    }

    /// Binds every action through the real host (without pressing anything, so nothing is
    /// typed or launched) and checks that a bad setting is reported, not fatal.
    #[tokio::test]
    async fn binds_through_the_host() {
        let mut json = serde_json::json!({ "version": 2, "pages": [{ "controls": {
            "dial2": { "turn": { "action": "system.keystroke_turn", "settings": { "left": "Ctrl+Minus", "right": "Ctrl+Plus" } } },
            "dial3": { "turn": { "action": "system.scroll", "settings": { "direction": "horizontal", "amount": 2 } } },
            "dial4": { "knob": { "action": "system.scroll" } },
            "mute1": { "press": { "action": "system.keystroke", "settings": { "keys": "Ctrl+Shift+M" } } },
            "mute2": { "press": { "action": "system.media", "settings": { "key": "next" } } },
            "mute3": { "press": { "action": "system.launch", "settings": { "program": "notepad.exe", "args": "\"a b.txt\"" } } },
            "mix":   { "press": { "action": "system.open", "settings": { "target": "https://example.com" } } }
        } }] });
        if audio::SUPPORTED {
            json["pages"][0]["controls"]["dial1"] = serde_json::json!({ "knob": { "action": "system.volume" } });
        }
        let config = Config::from_value(json).unwrap();
        let (mut host, mut rx) = Host::start(&config, vec![Box::new(SystemModule::new())]).unwrap();
        assert!(host.problems().is_empty(), "{:?}", host.problems());

        use lighthouse_core::theme::Value;
        // A machine with no sound server (a Linux build container) has no level to report.
        let has_output = audio::SUPPORTED && audio::level(&Target::Output).is_ok();
        let wanted = |host: &Host| {
            let s = host.theme_state();
            let volume_ok = !has_output || s["dial1.label"] == Value::from("Output");
            volume_ok && s["dial3.text"] == Value::from("Horizontal") && s["dial4.text"] == Value::from("Vertical")
        };
        // Scroll bindings report their direction when added; the poller reports the real
        // output level for the visible volume knob.
        let got = tokio::time::timeout(Duration::from_secs(3), async {
            while !wanted(&host) {
                match rx.recv().await {
                    Some(ev) => {
                        host.apply(ev);
                    }
                    None => panic!("module stopped"),
                }
            }
        })
        .await;
        assert!(got.is_ok(), "expected feedback within 3 s; state: {:?}", host.theme_state());

        // Pressing a whole-knob scroll switches its direction (and sends no input events).
        host.input(lighthouse_core::input::InputEvent::ButtonDown(lighthouse_core::input::Button::DialPress(
            lighthouse_core::input::Dial::new(4).unwrap(),
        )));
        let switched = tokio::time::timeout(Duration::from_secs(2), async {
            while host.theme_state()["dial4.text"] != Value::from("Horizontal") {
                if let Some(ev) = rx.recv().await {
                    host.apply(ev);
                }
            }
        })
        .await;
        assert!(switched.is_ok(), "press didn't switch scroll direction");
        host.shutdown().await;
    }
}
