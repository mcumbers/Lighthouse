//! Recorded keyboard macros: the `macro` module, whose `macro.play` action (button, knob_press)
//! plays one of the config's `macros`.
//!
//! Playing happens on a thread of its own, so nothing else Lighthouse does delays the keys.
//! Whatever the speed, two things always hold (see [`play`]):
//! - events go out in the macro's order, one at a time;
//! - each waits at least [`MIN_GAP`] after the one before it, so apps that check the keyboard
//!   now and then don't miss any. Speeding a macro up stops shortening a gap there.
//!
//! One macro plays at a time: two at once would mix up their keys. Pressing the button of the
//! one that's playing stops it, and other macros' buttons do nothing until it's done. Stopping,
//! for any reason, releases the keys that are down.
//!
//! Macros hold physical keys, so they play the same whatever the keyboard layout. On Windows
//! they're sent as scan codes, which games read too.

use async_trait::async_trait;
use lighthouse_actions::config::Macro;
use lighthouse_actions::feedback::Colour;
use lighthouse_actions::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use lighthouse_actions::plugin::protocol::OptionItem;
use lighthouse_actions::{ActionModule, BindingId, Feedback, HostMsg, List, ModuleCtx};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tracing::{debug, warn};

/// The least time between two key events.
pub const MIN_GAP: Duration = Duration::from_millis(1);
/// The longest a macro can be, in milliseconds.
pub const MAX_LENGTH_MS: u32 = 600_000;
/// The longest sleep while playing, so that stopping takes effect at once.
const NAP: Duration = Duration::from_millis(10);
/// How often to report how far along a macro is.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

const PLAYING_COLOUR: &str = "#3ddc84";
/// As other bound buttons look when they're not active.
const IDLE_COLOUR: &str = "#322d46";

/// The playback speeds offered.
const SPEEDS: [(&str, &str); 10] = [
    ("0.25", "0.25× (slower)"),
    ("0.5", "0.5×"),
    ("0.75", "0.75×"),
    ("1", "1× (as recorded)"),
    ("1.25", "1.25×"),
    ("1.5", "1.5×"),
    ("2", "2×"),
    ("3", "3×"),
    ("5", "5×"),
    ("10", "10× (faster)"),
];

// ---------- keys ----------

/// A physical key, and its code on each system.
#[derive(Debug, PartialEq, Eq)]
pub struct KeyCodes {
    /// As browsers name it (`KeyboardEvent.code`).
    pub name: &'static str,
    /// Linux; X11's codes are these plus 8.
    evdev: u16,
    /// Windows scan code, with 0xE0 in the high byte for extended keys.
    scan: u16,
    /// macOS virtual key code.
    mac: u16,
}

/// The system has no such key.
const NONE: u16 = u16::MAX;

const fn key(name: &'static str, evdev: u16, scan: u16, mac: u16) -> KeyCodes {
    KeyCodes { name, evdev, scan, mac }
}

/// Every key a macro can hold. The recorder (ui/settings/macros.js) has the same ones.
#[rustfmt::skip]
const KEYS: &[KeyCodes] = &[
    key("KeyA", 30, 0x1E, 0x00),
    key("KeyB", 48, 0x30, 0x0B),
    key("KeyC", 46, 0x2E, 0x08),
    key("KeyD", 32, 0x20, 0x02),
    key("KeyE", 18, 0x12, 0x0E),
    key("KeyF", 33, 0x21, 0x03),
    key("KeyG", 34, 0x22, 0x05),
    key("KeyH", 35, 0x23, 0x04),
    key("KeyI", 23, 0x17, 0x22),
    key("KeyJ", 36, 0x24, 0x26),
    key("KeyK", 37, 0x25, 0x28),
    key("KeyL", 38, 0x26, 0x25),
    key("KeyM", 50, 0x32, 0x2E),
    key("KeyN", 49, 0x31, 0x2D),
    key("KeyO", 24, 0x18, 0x1F),
    key("KeyP", 25, 0x19, 0x23),
    key("KeyQ", 16, 0x10, 0x0C),
    key("KeyR", 19, 0x13, 0x0F),
    key("KeyS", 31, 0x1F, 0x01),
    key("KeyT", 20, 0x14, 0x11),
    key("KeyU", 22, 0x16, 0x20),
    key("KeyV", 47, 0x2F, 0x09),
    key("KeyW", 17, 0x11, 0x0D),
    key("KeyX", 45, 0x2D, 0x07),
    key("KeyY", 21, 0x15, 0x10),
    key("KeyZ", 44, 0x2C, 0x06),
    key("Digit0", 11, 0x0B, 0x1D),
    key("Digit1", 2, 0x02, 0x12),
    key("Digit2", 3, 0x03, 0x13),
    key("Digit3", 4, 0x04, 0x14),
    key("Digit4", 5, 0x05, 0x15),
    key("Digit5", 6, 0x06, 0x17),
    key("Digit6", 7, 0x07, 0x16),
    key("Digit7", 8, 0x08, 0x1A),
    key("Digit8", 9, 0x09, 0x1C),
    key("Digit9", 10, 0x0A, 0x19),
    key("Minus", 12, 0x0C, 0x1B),
    key("Equal", 13, 0x0D, 0x18),
    key("BracketLeft", 26, 0x1A, 0x21),
    key("BracketRight", 27, 0x1B, 0x1E),
    key("Semicolon", 39, 0x27, 0x29),
    key("Quote", 40, 0x28, 0x27),
    key("Backquote", 41, 0x29, 0x32),
    key("Backslash", 43, 0x2B, 0x2A),
    key("Comma", 51, 0x33, 0x2B),
    key("Period", 52, 0x34, 0x2F),
    key("Slash", 53, 0x35, 0x2C),
    key("IntlBackslash", 86, 0x56, 0x0A),
    key("Escape", 1, 0x01, 0x35),
    key("Backspace", 14, 0x0E, 0x33),
    key("Tab", 15, 0x0F, 0x30),
    key("Enter", 28, 0x1C, 0x24),
    key("Space", 57, 0x39, 0x31),
    key("CapsLock", 58, 0x3A, 0x39),
    key("ShiftLeft", 42, 0x2A, 0x38),
    key("ShiftRight", 54, 0x36, 0x3C),
    key("ControlLeft", 29, 0x1D, 0x3B),
    key("AltLeft", 56, 0x38, 0x3A),
    key("IntlRo", 89, 0x73, 0x5E),
    key("IntlYen", 124, 0x7D, 0x5D),
    key("ControlRight", 97, 0xE01D, 0x3E),
    key("AltRight", 100, 0xE038, 0x3D),
    key("MetaLeft", 125, 0xE05B, 0x37),
    key("MetaRight", 126, 0xE05C, 0x36),
    key("ContextMenu", 127, 0xE05D, 0x6E),
    key("PrintScreen", 99, 0xE037, NONE),
    key("Insert", 110, 0xE052, 0x72),
    key("Delete", 111, 0xE053, 0x75),
    key("Home", 102, 0xE047, 0x73),
    key("End", 107, 0xE04F, 0x77),
    key("PageUp", 104, 0xE049, 0x74),
    key("PageDown", 109, 0xE051, 0x79),
    key("ArrowUp", 103, 0xE048, 0x7E),
    key("ArrowDown", 108, 0xE050, 0x7D),
    key("ArrowLeft", 105, 0xE04B, 0x7B),
    key("ArrowRight", 106, 0xE04D, 0x7C),
    key("ScrollLock", 70, 0x46, NONE),
    key("F1", 59, 0x3B, 0x7A),
    key("F2", 60, 0x3C, 0x78),
    key("F3", 61, 0x3D, 0x63),
    key("F4", 62, 0x3E, 0x76),
    key("F5", 63, 0x3F, 0x60),
    key("F6", 64, 0x40, 0x61),
    key("F7", 65, 0x41, 0x62),
    key("F8", 66, 0x42, 0x64),
    key("F9", 67, 0x43, 0x65),
    key("F10", 68, 0x44, 0x6D),
    key("F11", 87, 0x57, 0x67),
    key("F12", 88, 0x58, 0x6F),
    key("F13", 183, 0x64, 0x69),
    key("F14", 184, 0x65, 0x6B),
    key("F15", 185, 0x66, 0x71),
    key("F16", 186, 0x67, 0x6A),
    key("F17", 187, 0x68, 0x40),
    key("F18", 188, 0x69, 0x4F),
    key("F19", 189, 0x6A, 0x50),
    key("F20", 190, 0x6B, 0x5A),
    key("F21", 191, 0x6C, NONE),
    key("F22", 192, 0x6D, NONE),
    key("F23", 193, 0x6E, NONE),
    key("F24", 194, 0x76, NONE),
    key("Numpad0", 82, 0x52, 0x52),
    key("Numpad1", 79, 0x4F, 0x53),
    key("Numpad2", 80, 0x50, 0x54),
    key("Numpad3", 81, 0x51, 0x55),
    key("Numpad4", 75, 0x4B, 0x56),
    key("Numpad5", 76, 0x4C, 0x57),
    key("Numpad6", 77, 0x4D, 0x58),
    key("Numpad7", 71, 0x47, 0x59),
    key("Numpad8", 72, 0x48, 0x5B),
    key("Numpad9", 73, 0x49, 0x5C),
    key("NumLock", 69, 0x45, 0x47),
    key("NumpadDecimal", 83, 0x53, 0x41),
    key("NumpadMultiply", 55, 0x37, 0x43),
    key("NumpadAdd", 78, 0x4E, 0x45),
    key("NumpadSubtract", 74, 0x4A, 0x4E),
    key("NumpadEqual", 117, 0x59, 0x51),
    key("NumpadDivide", 98, 0xE035, 0x4B),
    key("NumpadEnter", 96, 0xE01C, 0x4C),
    key("AudioVolumeMute", 113, 0xE020, 0x4A),
    key("AudioVolumeDown", 114, 0xE02E, 0x49),
    key("AudioVolumeUp", 115, 0xE030, 0x48),
    key("MediaTrackNext", 163, 0xE019, NONE),
    key("MediaTrackPrevious", 165, 0xE010, NONE),
    key("MediaPlayPause", 164, 0xE022, NONE),
    key("MediaStop", 166, 0xE024, NONE),
];

impl KeyCodes {
    /// This system's code for the key.
    fn code(&self) -> Option<u16> {
        let code = if cfg!(windows) {
            self.scan
        } else if cfg!(target_os = "macos") {
            self.mac
        } else {
            self.evdev
        };
        (code != NONE).then_some(code)
    }
}

/// Where key events go: the system, or a test.
trait Keyboard {
    fn send(&mut self, key: &'static KeyCodes, down: bool) -> anyhow::Result<()>;
}

/// The system's keyboard input.
struct SystemKeyboard {
    #[cfg(not(windows))]
    enigo: Option<enigo::Enigo>,
}

impl SystemKeyboard {
    #[cfg(windows)]
    fn open() -> anyhow::Result<Self> {
        Ok(SystemKeyboard {})
    }

    #[cfg(not(windows))]
    fn open() -> anyhow::Result<Self> {
        #[cfg(target_os = "linux")]
        if crate::uinput::wayland() {
            return Ok(SystemKeyboard { enigo: None });
        }
        Ok(SystemKeyboard { enigo: Some(enigo::Enigo::new(&enigo::Settings::default())?) })
    }
}

impl Keyboard for SystemKeyboard {
    /// Straight to `SendInput`: `enigo` can't tell extended keys such as the numpad's Enter
    /// from their twins.
    #[cfg(windows)]
    fn send(&mut self, key: &'static KeyCodes, down: bool) -> anyhow::Result<()> {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let mut flags = KEYEVENTF_SCANCODE;
        if key.scan >> 8 == 0xE0 {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: key.scan & 0xFF, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        };
        // SAFETY: one fully initialised INPUT, with its size.
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        anyhow::ensure!(sent == 1, "Windows didn't accept the key {}", key.name);
        Ok(())
    }

    #[cfg(not(windows))]
    fn send(&mut self, key: &'static KeyCodes, down: bool) -> anyhow::Result<()> {
        use enigo::{Direction, Keyboard as _};
        let code = key.code().ok_or_else(|| anyhow::anyhow!("this system has no {} key", key.name))?;
        let Some(enigo) = &mut self.enigo else {
            #[cfg(target_os = "linux")]
            return crate::uinput::send_key(code, down);
            #[cfg(not(target_os = "linux"))]
            unreachable!("only Wayland goes without enigo");
        };
        // X11's codes are evdev's plus 8.
        let code = if cfg!(target_os = "linux") { code + 8 } else { code };
        enigo.raw(code, if down { Direction::Press } else { Direction::Release })?;
        Ok(())
    }
}

// ---------- playing ----------

/// One key event of a macro, at a time from the start of playing.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    at: Duration,
    key: &'static KeyCodes,
    down: bool,
}

/// A macro's events in order, at `speed` times its recorded speed.
fn steps(m: &Macro, speed: f64) -> anyhow::Result<Vec<Step>> {
    let mut keys: Vec<_> = m.keys.iter().collect();
    keys.sort_by_key(|k| k.down);
    let mut events = Vec::with_capacity(keys.len() * 2);
    let mut ends: BTreeMap<&str, u32> = BTreeMap::new();
    for k in keys {
        let codes = KEYS.iter().find(|c| c.name == k.key).ok_or_else(|| anyhow::anyhow!("unknown key {:?}", k.key))?;
        anyhow::ensure!(codes.code().is_some(), "this system has no {} key", k.key);
        anyhow::ensure!(k.up > k.down, "{} is released before it's pressed", k.key);
        anyhow::ensure!(k.up <= MAX_LENGTH_MS, "it's longer than {} minutes", MAX_LENGTH_MS / 60_000);
        if let Some(end) = ends.insert(&k.key, k.up) {
            anyhow::ensure!(k.down >= end, "{} is pressed again before it's released", k.key);
        }
        events.push((k.down, codes, true));
        events.push((k.up, codes, false));
    }
    // Stable, so events at the same moment stay in the order their keys were pressed. The order
    // is settled here, before the speed comes into it.
    events.sort_by_key(|(ms, ..)| *ms);
    let at = |ms: u32| Duration::from_secs_f64(ms as f64 / 1000.0 / speed);
    Ok(events.into_iter().map(|(ms, key, down)| Step { at: at(ms), key, down }).collect())
}

/// Sleep until `due`. Returns false, early, if told to stop.
fn wait(due: Instant, stop: &AtomicBool, mut meanwhile: impl FnMut()) -> bool {
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let left = due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        meanwhile();
        std::thread::sleep(left.min(NAP));
    }
}

/// Play the steps, in order and at least [`MIN_GAP`] apart, until done or told to stop. Keys
/// still down at the end are released. `progress` is called often, with the percentage done.
fn play(steps: &[Step], keyboard: &mut dyn Keyboard, stop: &AtomicBool, mut progress: impl FnMut(f64)) -> anyhow::Result<()> {
    let total = steps.last().map_or(0.0, |s| s.at.as_secs_f64()).max(0.001);
    let start = Instant::now();
    let mut last: Option<Instant> = None;
    let mut held: Vec<&'static KeyCodes> = Vec::new();
    let mut result = Ok(());
    for step in steps {
        // Measured from when the last event had been sent, so running late can't close the gap.
        let earliest = last.map_or(start, |l| l + MIN_GAP);
        let due = (start + step.at).max(earliest);
        if !wait(due, stop, || progress((start.elapsed().as_secs_f64() / total * 100.0).min(100.0))) {
            break;
        }
        if let Err(e) = keyboard.send(step.key, step.down) {
            result = Err(e);
            break;
        }
        last = Some(Instant::now());
        held.retain(|k| *k != step.key);
        if step.down {
            held.push(step.key);
        }
    }
    for key in held.into_iter().rev() {
        std::thread::sleep(MIN_GAP);
        if let Err(e) = keyboard.send(key, false) {
            warn!("couldn't release {}: {e:#}", key.name);
        }
    }
    result
}

// ---------- the module ----------

struct Binding {
    /// What to play; empty for a list, where it's picked.
    macro_id: String,
    list: bool,
    speed: f64,
    playing: Option<Colour>,
    idle: Option<Colour>,
}

struct Playing {
    macro_id: String,
    stop: Arc<AtomicBool>,
    /// Set just before the binding's feedback goes back to idle.
    done: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

pub struct MacroModule {
    macros: Vec<Macro>,
    bindings: BTreeMap<BindingId, Binding>,
    playing: Option<Playing>,
    keyboard: OpenKeyboard,
}

/// A binding that shows a macro playing.
struct Shown {
    id: BindingId,
    playing: Option<Colour>,
    idle: Option<Colour>,
    /// For a list, every macro in it.
    list: Option<Vec<OptionItem>>,
}

impl Shown {
    fn feedback(&self, text: &str, playing: Option<&str>) -> Feedback {
        let colour = if playing.is_some() { self.playing } else { self.idle };
        match &self.list {
            // The one that's playing is marked. A list shows its items instead of `text`, so
            // trouble goes in its heading.
            Some(items) => Feedback {
                label: Some(if text == FAILED { FAILED } else { LIST_LABEL }.into()),
                active: Some(playing.is_some()),
                colour,
                list: Some(List { items: items.clone(), selected: playing.map(String::from) }),
                ..Default::default()
            },
            None => state(text, playing.is_some(), colour),
        }
    }
}

const LIST_LABEL: &str = "Macros";
const FAILED: &str = "Couldn't play";

type OpenKeyboard = Arc<dyn Fn() -> anyhow::Result<Box<dyn Keyboard>> + Send + Sync>;

impl MacroModule {
    /// A module that plays `macros` (the config's; a changed config makes a new module).
    pub fn new(macros: Vec<Macro>) -> Self {
        Self::with_keyboard(macros, Arc::new(|| Ok(Box::new(SystemKeyboard::open()?))))
    }

    fn with_keyboard(macros: Vec<Macro>, keyboard: OpenKeyboard) -> Self {
        MacroModule { macros, bindings: BTreeMap::new(), playing: None, keyboard }
    }

    fn find(&self, id: &str) -> Option<&Macro> {
        self.macros.iter().find(|m| m.id == id)
    }

    /// The macros a list offers: those with something to play.
    fn items(&self) -> Vec<OptionItem> {
        let playable = self.macros.iter().filter(|m| steps(m, 1.0).is_ok_and(|s| !s.is_empty()));
        playable.map(|m| OptionItem { value: m.id.clone(), label: if m.name.is_empty() { "Unnamed".into() } else { m.name.clone() } }).collect()
    }

    /// Stop what's playing, and wait until its keys are released.
    async fn stop(&mut self) {
        if let Some(p) = self.playing.take() {
            p.stop.store(true, Ordering::Relaxed);
            let _ = tokio::task::spawn_blocking(move || p.thread.join()).await;
        }
    }

    /// Play a binding's macro, or the one `picked` from its list; or stop it, if it's playing.
    async fn press(&mut self, binding: &BindingId, picked: Option<String>, ctx: &ModuleCtx) -> anyhow::Result<()> {
        let Some(b) = self.bindings.get(binding) else { return Ok(()) };
        let id = picked.unwrap_or_else(|| b.macro_id.clone());
        if let Some(p) = self.playing.as_ref().filter(|p| !p.done.load(Ordering::Acquire)) {
            if p.macro_id == id {
                self.stop().await;
            } else {
                debug!("a macro is already playing");
            }
            return Ok(());
        }
        let Some(m) = self.find(&id) else { return Ok(()) };
        let steps = steps(m, b.speed)?;
        if steps.is_empty() {
            return Ok(());
        }
        // Every control bound to this macro shows it playing, and so does every list.
        let shown: Vec<Shown> = self
            .bindings
            .iter()
            .filter(|(_, b)| b.list || b.macro_id == id)
            .map(|(id, b)| Shown { id: id.clone(), playing: b.playing, idle: b.idle, list: b.list.then(|| self.items()) })
            .collect();
        let playing = id.clone();
        let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let thread = {
            let (stop, done, ctx, open) = (stop.clone(), done.clone(), ctx.clone(), self.keyboard.clone());
            std::thread::Builder::new().name("macro".into()).spawn(move || {
                for s in &shown {
                    ctx.feedback(&s.id, s.feedback("Playing", Some(&playing)));
                }
                let mut reported = Instant::now();
                let progress = |percent: f64| {
                    if reported.elapsed() >= PROGRESS_EVERY {
                        reported = Instant::now();
                        for s in shown.iter().filter(|s| s.list.is_none()) {
                            ctx.feedback(&s.id, Feedback { value: Some(percent.round()), ..Default::default() });
                        }
                    }
                };
                let result = open().and_then(|mut k| play(&steps, &mut *k, &stop, progress));
                if let Err(e) = &result {
                    warn!("playing a macro: {e:#}");
                }
                done.store(true, Ordering::Release);
                for s in &shown {
                    ctx.feedback(&s.id, s.feedback(if result.is_ok() { "Ready" } else { FAILED }, None));
                }
            })?
        };
        self.playing = Some(Playing { macro_id: id, stop, done, thread });
        Ok(())
    }
}

fn state(text: &str, active: bool, colour: Option<Colour>) -> Feedback {
    Feedback { text: Some(text.into()), active: Some(active), value: Some(0.0), colour, ..Default::default() }
}

#[async_trait]
impl ActionModule for MacroModule {
    fn manifest(&self) -> ModuleManifest {
        let speeds: Vec<Json> = SPEEDS.iter().map(|(value, label)| json!({ "value": value, "label": label })).collect();
        let speed = json!({ "key": "speed", "label": "Speed", "type": "select", "default": "1", "options": speeds });
        ModuleManifest {
            cards: vec![],
            id: "macro".into(),
            name: "Macros".into(),
            actions: vec![
            ActionManifest {
                id: "play".into(),
                name: "Play macro".into(),
                controls: vec![Slot::Button, Slot::KnobPress],
                settings: vec![
                    // The settings page fills in the config's macros.
                    json!({ "key": "macro", "label": "Macro", "type": "select", "options": "macros" }),
                    speed.clone(),
                    json!({ "key": "playing_colour", "label": "Light while playing", "type": "colour", "default": PLAYING_COLOUR }),
                    json!({ "key": "idle_colour", "label": "Light when idle", "type": "colour", "default": IDLE_COLOUR }),
                ],
                feedback: FeedbackSpec {
                    value: Some(ValueSpec { min: 0.0, max: 100.0, optimistic: false, per_tick: 1.0, per_tick_setting: None }),
                    active: true,
                    label: true,
                    text: true,
                    colour: true,
                    ..Default::default()
                },
            },
            ActionManifest {
                id: "list".into(),
                name: "Macro list".into(),
                controls: vec![Slot::Knob],
                settings: vec![speed],
                feedback: FeedbackSpec { active: true, label: true, colour: true, list: true, ..Default::default() },
            }],
            version: env!("CARGO_PKG_VERSION").into(),
            settings: Vec::new(),
            data: Vec::new(),
        }
    }

    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()> {
        match msg {
            HostMsg::BindingAdded { binding, action, settings, .. } => {
                let text = |key: &str| settings.get(key).and_then(Json::as_str);
                let colour = |key: &str, default: &str| Colour::parse(text(key).unwrap_or(default));
                let b = Binding {
                    macro_id: text("macro").unwrap_or_default().into(),
                    list: action == "list",
                    speed: text("speed")
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|s| s.is_finite())
                        .unwrap_or(1.0)
                        .clamp(0.1, 20.0),
                    playing: colour("playing_colour", PLAYING_COLOUR),
                    idle: colour("idle_colour", IDLE_COLOUR),
                };
                if b.list {
                    let feedback = Shown { id: binding.clone(), playing: b.playing, idle: b.idle, list: Some(self.items()) }.feedback("", None);
                    ctx.feedback(&binding, Feedback { text: Some("No macros yet".into()), ..feedback });
                    self.bindings.insert(binding, b);
                    return Ok(());
                }
                let (label, text) = match self.find(&b.macro_id) {
                    None if b.macro_id.is_empty() => ("Macro".into(), "Choose a macro"),
                    None => ("Macro".into(), "Deleted"),
                    Some(m) => {
                        let text = match steps(m, b.speed) {
                            Ok(s) if s.is_empty() => "Nothing recorded",
                            Ok(_) => "Ready",
                            Err(e) => {
                                warn!("macro {:?}: {e:#}", m.name);
                                "Can't play"
                            }
                        };
                        (m.name.clone(), text)
                    }
                };
                ctx.feedback(&binding, Feedback { label: Some(label), ..state(text, false, b.idle) });
                self.bindings.insert(binding, b);
            }
            HostMsg::BindingRemoved { binding } => {
                self.bindings.remove(&binding);
            }
            HostMsg::Press { binding } => self.press(&binding, None, ctx).await?,
            HostMsg::Select { binding, value } => self.press(&binding, Some(value), ctx).await?,
            HostMsg::Shutdown => self.stop().await,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighthouse_actions::Host;
    use lighthouse_actions::config::{Config, MacroKey};
    use lighthouse_core::input::{Button, Dial, InputEvent};
    use lighthouse_core::theme::Value;
    use std::sync::Mutex;

    type Log = Arc<Mutex<Vec<(Instant, &'static str, bool)>>>;

    /// Writes down what it's sent, and when; sending takes a while, as it can on a busy system.
    struct Recorder(Log, Duration);

    impl Keyboard for Recorder {
        fn send(&mut self, key: &'static KeyCodes, down: bool) -> anyhow::Result<()> {
            self.0.lock().unwrap().push((Instant::now(), key.name, down));
            std::thread::sleep(self.1);
            Ok(())
        }
    }

    fn of(keys: &[(&str, u32, u32)]) -> Macro {
        let keys = keys.iter().map(|(k, down, up)| MacroKey { key: k.to_string(), label: None, down: *down, up: *up }).collect();
        Macro { id: "m".into(), name: "Test".into(), keys }
    }

    fn played(m: &Macro, speed: f64, slow: Duration) -> Vec<(Instant, &'static str, bool)> {
        let log = Log::default();
        play(&steps(m, speed).unwrap(), &mut Recorder(log.clone(), slow), &AtomicBool::new(false), |_| {}).unwrap();
        Arc::try_unwrap(log).unwrap().into_inner().unwrap()
    }

    /// Overlapping keys, some events a millisecond apart, and some at the same moment.
    fn busy() -> Macro {
        of(&[
            ("ShiftLeft", 0, 40),
            ("KeyA", 1, 12),
            ("KeyB", 2, 12),
            ("KeyA", 12, 30),
            ("KeyC", 13, 14),
            ("Enter", 200, 201),
        ])
    }

    #[test]
    fn keeps_the_order_and_the_gap_at_every_speed() {
        let expected: Vec<(&str, bool)> = steps(&busy(), 1.0).unwrap().iter().map(|s| (s.key.name, s.down)).collect();
        assert_eq!(expected[..6], [
            ("ShiftLeft", true), ("KeyA", true), ("KeyB", true), ("KeyA", false), ("KeyB", false), ("KeyA", true),
        ]);
        for speed in SPEEDS.iter().map(|(s, _)| s.parse().unwrap()).chain([20.0]) {
            for slow in [Duration::ZERO, Duration::from_micros(700)] {
                let log = played(&busy(), speed, slow);
                assert_eq!(log.iter().map(|(_, k, d)| (*k, *d)).collect::<Vec<_>>(), expected, "{speed}×");
                for w in log.windows(2) {
                    let gap = w[1].0 - w[0].0;
                    assert!(gap >= MIN_GAP + slow, "{speed}×: {gap:?} between {} and {}", w[0].1, w[1].1);
                }
            }
        }
    }

    #[test]
    fn speed_scales_the_timing() {
        for (speed, ms) in [(0.5, 400.0), (1.0, 200.0), (4.0, 50.0)] {
            let log = played(&of(&[("KeyA", 0, 200)]), speed, Duration::ZERO);
            let took = (log[1].0 - log[0].0).as_secs_f64() * 1000.0;
            // Never early; how late depends on how busy the computer is.
            assert!((ms - 0.5..ms + 60.0).contains(&took), "{speed}×: {took} ms");
        }
    }

    #[test]
    fn rejects_what_it_cant_play() {
        let error = |keys: &[(&str, u32, u32)]| steps(&of(keys), 1.0).unwrap_err().to_string();
        assert!(error(&[("Banana", 0, 1)]).contains("unknown key"));
        assert!(error(&[("KeyA", 5, 5)]).contains("before it's pressed"));
        assert!(error(&[("KeyA", 0, 50), ("KeyA", 20, 80)]).contains("pressed again"));
        assert!(error(&[("KeyA", 0, MAX_LENGTH_MS + 1)]).contains("longer"));
    }

    #[test]
    fn key_table_has_no_repeats_and_matches_the_recorder() {
        for (i, a) in KEYS.iter().enumerate() {
            for b in &KEYS[i + 1..] {
                assert!(a.name != b.name && a.evdev != b.evdev && a.scan != b.scan, "{a:?} and {b:?}");
                assert!(a.mac != b.mac || a.mac == NONE, "{a:?} and {b:?}");
            }
        }
        let js = include_str!("../../../ui/settings/macros.js");
        let list = js.split("const KEYS = {").nth(1).unwrap().split("};").next().unwrap();
        let mut theirs: Vec<&str> = list.split(',').filter_map(|e| e.split_once(':')).map(|(k, _)| k.trim()).collect();
        let mut ours: Vec<&str> = KEYS.iter().map(|k| k.name).collect();
        theirs.sort();
        ours.sort();
        assert_eq!(theirs, ours);
    }

    /// Windows agrees on which key each scan code is (this only asks; it presses nothing).
    #[cfg(windows)]
    #[test]
    fn scan_codes_are_the_right_keys() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let vk = |name: &str| {
            let scan = KEYS.iter().find(|k| k.name == name).unwrap().scan;
            unsafe { MapVirtualKeyW(scan as u32, MAPVK_VSC_TO_VK_EX) as u16 }
        };
        for (name, want) in [
            ("Escape", VK_ESCAPE), ("Enter", VK_RETURN), ("NumpadEnter", VK_RETURN), ("Space", VK_SPACE), ("Tab", VK_TAB),
            ("ShiftLeft", VK_LSHIFT), ("ShiftRight", VK_RSHIFT), ("ControlLeft", VK_LCONTROL), ("ControlRight", VK_RCONTROL),
            ("AltLeft", VK_LMENU), ("AltRight", VK_RMENU), ("MetaLeft", VK_LWIN), ("MetaRight", VK_RWIN),
            ("ArrowUp", VK_UP), ("ArrowLeft", VK_LEFT), ("Delete", VK_DELETE), ("Home", VK_HOME), ("PageDown", VK_NEXT),
            ("F1", VK_F1), ("F10", VK_F10), ("F11", VK_F11), ("F12", VK_F12), ("F13", VK_F13), ("F23", VK_F23), ("F24", VK_F24),
            ("NumLock", VK_NUMLOCK), ("NumpadDivide", VK_DIVIDE), ("NumpadMultiply", VK_MULTIPLY), ("ContextMenu", VK_APPS),
            ("PrintScreen", VK_SNAPSHOT), ("ScrollLock", VK_SCROLL), ("CapsLock", VK_CAPITAL),
            ("AudioVolumeMute", VK_VOLUME_MUTE), ("AudioVolumeUp", VK_VOLUME_UP), ("AudioVolumeDown", VK_VOLUME_DOWN),
            ("MediaPlayPause", VK_MEDIA_PLAY_PAUSE), ("MediaTrackNext", VK_MEDIA_NEXT_TRACK),
            ("MediaTrackPrevious", VK_MEDIA_PREV_TRACK), ("MediaStop", VK_MEDIA_STOP),
        ] {
            assert_eq!(vk(name), want.0, "{name}");
        }
    }

    #[tokio::test]
    async fn a_button_plays_shows_it_and_stops() {
        let config = Config::parse(
            r#"{ "version": 3,
                 "macros": [{ "id": "a", "name": "Hold W", "keys": [{ "key": "KeyW", "down": 0, "up": 60000 }] },
                            { "id": "e", "name": "Empty" },
                            { "id": "b", "name": "Quick", "keys": [{ "key": "KeyQ", "down": 0, "up": 5 }] }],
                 "columns": [
                   { "button": { "press": { "action": "macro.play", "settings": { "macro": "a" } } } },
                   { "button": { "press": { "action": "macro.play", "settings": { "macro": "b", "speed": "2" } } } },
                   { "button": { "press": { "action": "macro.play", "settings": { "macro": "gone" } } } },
                   { "dial": { "knob": { "action": "macro.list" } }, "cards": [{ "type": "list", "x": 0, "y": 0, "w": 2, "h": 4 }] } ] }"#,
        )
        .unwrap();
        let log = Log::default();
        let keyboard = log.clone();
        let module = MacroModule::with_keyboard(
            config.macros.clone(),
            Arc::new(move || Ok(Box::new(Recorder(keyboard.clone(), Duration::ZERO)))),
        );
        let (mut host, mut rx) = Host::start(&config, vec![Box::new(module)]).unwrap();
        assert!(host.problems().is_empty(), "{:?}", host.problems());
        async fn until(host: &mut Host, rx: &mut tokio::sync::mpsc::UnboundedReceiver<lighthouse_actions::ModuleEvent>, key: &str, want: &str) {
            let reached = tokio::time::timeout(Duration::from_secs(5), async {
                while host.theme_state()[key] != Value::from(want) {
                    host.apply(rx.recv().await.unwrap());
                }
            });
            assert!(reached.await.is_ok(), "{key} is {:?}, not {want}", host.theme_state()[key]);
        }
        let keys = |log: &Log| log.lock().unwrap().iter().map(|(_, k, d)| (*k, *d)).collect::<Vec<_>>();
        let press = |host: &mut Host, n| {
            host.input(InputEvent::ButtonDown(Button::Mute(Dial::new(n).unwrap())));
            host.input(InputEvent::ButtonUp(Button::Mute(Dial::new(n).unwrap())));
        };
        until(&mut host, &mut rx, "mute3.text", "Deleted").await;
        until(&mut host, &mut rx, "mute1.text", "Ready").await;
        assert_eq!(host.theme_state()["mute1.label"], Value::from("Hold W"));

        press(&mut host, 1);
        until(&mut host, &mut rx, "mute1.text", "Playing").await;
        assert_eq!(host.theme_state()["mute1.active"], Value::from(true));
        // Another macro does nothing meanwhile; pressing the playing one again stops it, letting go of W.
        press(&mut host, 2);
        press(&mut host, 1);
        until(&mut host, &mut rx, "mute1.text", "Ready").await;
        assert_eq!(host.theme_state()["mute1.active"], Value::from(false));
        assert!(matches!(keys(&log)[..], [] | [("KeyW", true), ("KeyW", false)]), "{:?}", keys(&log));

        log.lock().unwrap().clear();
        press(&mut host, 2);
        until(&mut host, &mut rx, "mute2.text", "Playing").await;
        until(&mut host, &mut rx, "mute2.text", "Ready").await;
        assert_eq!(keys(&log), [("KeyQ", true), ("KeyQ", false)]);

        // A list offers what can be played. Pressing plays the highlighted one, marked while it does,
        // on its button too.
        log.lock().unwrap().clear();
        let turn = |host: &mut Host, delta| host.input(InputEvent::DialTurned { dial: Dial::new(4).unwrap(), delta });
        let pick = |host: &mut Host| {
            host.input(InputEvent::ButtonDown(Button::DialPress(Dial::new(4).unwrap())));
            host.input(InputEvent::ButtonUp(Button::DialPress(Dial::new(4).unwrap())));
        };
        let list = |host: &Host| {
            let s = host.theme_state();
            let n = (1..=4).find(|n| s[&format!("card{n}.type")] == Value::from("list")).unwrap();
            let Value::Rows(rows) = s[&format!("card{n}.rows")].clone() else { panic!() };
            let mark = |r: &lighthouse_core::theme::State, k: &str, m: &'static str| if r[k] == Value::from(true) { m } else { "" };
            rows.iter().map(|r| format!("{}{}{}", mark(r, "highlighted", ">"), mark(r, "selected", "*"), r["label"].display())).collect::<Vec<_>>()
        };
        macro_rules! until_list {
            ($want:expr) => {
                let reached = tokio::time::timeout(Duration::from_secs(5), async {
                    while list(&host) != $want {
                        host.apply(rx.recv().await.unwrap());
                    }
                });
                assert!(reached.await.is_ok(), "the list is {:?}", list(&host));
            };
        }
        until_list!([">Hold W", "Quick"]);
        assert_eq!(host.theme_state()["dial4.label"], Value::from("Macros"));
        turn(&mut host, 1);
        pick(&mut host);
        until(&mut host, &mut rx, "mute2.text", "Playing").await;
        until(&mut host, &mut rx, "mute2.text", "Ready").await;
        until_list!(["Hold W", ">Quick"]);
        assert_eq!(keys(&log), [("KeyQ", true), ("KeyQ", false)]);
        turn(&mut host, -1);
        pick(&mut host);
        until(&mut host, &mut rx, "mute1.text", "Playing").await;
        until_list!([">*Hold W", "Quick"]);
        pick(&mut host);
        until(&mut host, &mut rx, "mute1.text", "Ready").await;
        until_list!([">Hold W", "Quick"]);

        // Shutting down mid-macro (a saved config does this too) doesn't leave a key down.
        log.lock().unwrap().clear();
        press(&mut host, 1);
        until(&mut host, &mut rx, "mute1.text", "Playing").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        host.shutdown().await;
        assert_eq!(keys(&log), [("KeyW", true), ("KeyW", false)]);
    }
}
