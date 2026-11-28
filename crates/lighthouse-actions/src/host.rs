//! The host side of actions: owns the running modules and the bindings from the config,
//! routes device input to the right binding, keeps each binding's feedback, and turns it
//! into theme state and LED colours.
//!
//! Display rules (docs/actions-design.md, "Feedback"):
//! - A knob's value, label and text come from its whole-knob action, else its turn action.
//!   `active` falls back to the press action's.
//! - Each button's LED comes from that button's binding: its `colour` feedback if given,
//!   otherwise accent when active, dim when bound, off when unbound.
//! - Unbound page buttons navigate pages, lit when there is a page in that direction.
//! - A label in the config overrides any label an action reports.
//!
//! **Alternate layer.** The host itself provides one action, `lighthouse.alt` ("Alternate
//! (hold)"), because it changes routing, which modules can't. While any button bound to it is
//! held, input goes to each control's `alt` bindings instead; controls without one do nothing.
//! Releases always go to whichever binding received the press, so letting go of Alt first
//! never leaves a key stuck down. Themes get `alt.held` and `<control>.alt.*` to show what
//! the alternates are.
//!
//! **Screen actions.** The host also provides `lighthouse.screen_brightness` (knob: turn to
//! change the Mix Create's screen brightness; whole-knob press turns the screen on or off) and
//! `lighthouse.screen` (button: screen on or off). The device belongs to the daemon, so these
//! queue [`DeviceCommand`]s that the daemon collects with [`Host::take_device_commands`].

use crate::config::{self, Config, ControlConfig};
use crate::feedback::Feedback;
use crate::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use crate::module::{self, ActionModule, BindingId, HostMsg, ModuleEvent, Running};
use lighthouse_core::input::{Button, Dial, InputEvent, Light, Rgb};
use lighthouse_core::theme::{State, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::warn;

const ACCENT: Rgb = Rgb(255, 140, 26);
const DIM: Rgb = Rgb(50, 45, 70);
const NAV: Rgb = Rgb(180, 170, 220);
const ALT_AVAILABLE: Rgb = Rgb(120, 110, 160);

/// Id of the actions the host implements itself.
pub const HOST_MODULE: &str = "lighthouse";

/// The host's own actions, listed alongside module manifests (e.g. for the settings UI).
pub fn host_manifest() -> ModuleManifest {
    ModuleManifest {
        id: HOST_MODULE.into(),
        name: "Lighthouse".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        settings: vec![],
        actions: vec![
            ActionManifest {
                id: "alt".into(),
                name: "Alternate (hold)".into(),
                controls: vec![Slot::Button, Slot::KnobPress],
                settings: vec![],
                feedback: FeedbackSpec::default(),
            },
            ActionManifest {
                id: "screen_brightness".into(),
                name: "Screen brightness".into(),
                controls: vec![Slot::Knob, Slot::KnobTurn],
                settings: vec![serde_json::json!({
                    "key": "step", "label": "Step per tick (%)", "type": "number", "default": 5, "min": 1, "max": 25
                })],
                feedback: FeedbackSpec {
                    value: Some(ValueSpec { min: 0.0, max: 100.0, optimistic: false, per_tick: 5.0, per_tick_setting: None }),
                    label: true,
                    text: true,
                    active: true,
                    ..Default::default()
                },
            },
            ActionManifest {
                id: "screen".into(),
                name: "Screen on/off".into(),
                controls: vec![Slot::Button, Slot::KnobPress],
                settings: vec![],
                feedback: FeedbackSpec { label: true, text: true, active: true, ..Default::default() },
            },
        ],
    }
}

/// Something the host wants done to the device; the daemon carries these out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceCommand {
    /// Screen brightness, 1-100.
    Brightness(u8),
    Screen(bool),
}

#[derive(Debug, Clone)]
enum Target {
    /// Handled by a module.
    Module { module: String, settings: serde_json::Value, value: Option<ValueSpec>, name: String },
    /// `lighthouse.alt`.
    Alt,
    /// `lighthouse.screen_brightness`.
    ScreenBrightness { step: i32 },
    /// `lighthouse.screen`.
    Screen,
}

/// The effective bindings of one control on one page.
#[derive(Debug, Clone, Default)]
struct ControlLayout {
    label: Option<String>,
    knob: Option<BindingId>,
    turn: Option<BindingId>,
    press: Option<BindingId>,
    alt: Option<Box<ControlLayout>>,
}

impl ControlLayout {
    /// Binding that drives a knob's display and receives turns.
    fn turn_target(&self) -> Option<&BindingId> {
        self.knob.as_ref().or(self.turn.as_ref())
    }
    /// Binding that receives presses.
    fn press_target(&self) -> Option<&BindingId> {
        self.knob.as_ref().or(self.press.as_ref())
    }
    fn own(&self) -> impl Iterator<Item = &BindingId> {
        self.knob.iter().chain(self.turn.iter()).chain(self.press.iter())
    }
    /// This layer's bindings and the alt layer's.
    fn all(&self) -> impl Iterator<Item = &BindingId> {
        self.own().chain(self.alt.iter().flat_map(|a| a.own()))
    }
    fn is_bound(&self) -> bool {
        self.own().next().is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Status {
    connected: bool,
    message: Option<String>,
}

pub struct Host {
    modules: HashMap<String, Running>,
    page_names: Vec<String>,
    /// Per page: control id -> its effective bindings (page's own, else global).
    layouts: Vec<HashMap<String, ControlLayout>>,
    bindings: HashMap<BindingId, Target>,
    feedback: HashMap<BindingId, Feedback>,
    status: BTreeMap<String, Status>,
    page: usize,
    pressed: [bool; 4],
    /// For each control currently held down, the binding that got the press (if any).
    held: HashMap<String, Option<BindingId>>,
    /// How many `lighthouse.alt` buttons are held.
    alt_held: usize,
    /// The Mix Create's screen, as the host has set it.
    screen_brightness: u8,
    screen_on: bool,
    device_commands: Vec<DeviceCommand>,
    /// A module asked to wake the device.
    wake_requested: bool,
    /// Modules' active keep-awake requests: (module, reason).
    keep_awake: std::collections::BTreeSet<(String, String)>,
    problems: Vec<String>,
}

impl Host {
    /// Start the modules and register every binding in the config with them. Bindings that
    /// can't be satisfied are skipped and listed in [`Host::problems`].
    pub fn start(
        config: &Config,
        modules: Vec<Box<dyn ActionModule>>,
    ) -> anyhow::Result<(Self, mpsc::UnboundedReceiver<ModuleEvent>)> {
        config.check()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut running = HashMap::new();
        for m in modules {
            let r = module::spawn(m, tx.clone());
            let id = r.manifest.id.clone();
            anyhow::ensure!(id != HOST_MODULE, "module id {HOST_MODULE:?} is reserved for the host");
            anyhow::ensure!(!running.contains_key(&id), "two modules use the id {id:?}");
            running.insert(id, r);
        }

        let mut host = Host {
            modules: running,
            page_names: config.pages.iter().map(|p| p.name.clone()).collect(),
            layouts: Vec::new(),
            bindings: HashMap::new(),
            feedback: HashMap::new(),
            status: BTreeMap::new(),
            page: 0,
            pressed: [false; 4],
            held: HashMap::new(),
            alt_held: 0,
            screen_brightness: config.device.brightness,
            screen_on: true,
            device_commands: Vec::new(),
            wake_requested: false,
            keep_awake: Default::default(),
            problems: Vec::new(),
        };

        let global = host.register_section("g", &config.global);
        for (i, page) in config.pages.iter().enumerate() {
            let mut layout = global.clone();
            layout.extend(host.register_section(&i.to_string(), &page.controls));
            host.layouts.push(layout);
        }
        for p in &host.problems {
            warn!("config: {p}");
        }
        host.refresh_screen_feedback();

        // Globals are always on screen; then the first page.
        let globals: Vec<BindingId> = host.bindings.keys().filter(|b| b.starts_with("g.")).cloned().collect();
        for b in globals {
            host.send(&b, HostMsg::Visible { binding: b.clone() });
        }
        host.set_visible(0, true);
        Ok((host, rx))
    }

    fn register_section(&mut self, scope: &str, controls: &BTreeMap<String, ControlConfig>) -> HashMap<String, ControlLayout> {
        let mut out = HashMap::new();
        for (control, cfg) in controls {
            let mut layout = self.register_layer(scope, control, "", cfg);
            if let Some(alt) = &cfg.alt {
                layout.alt = Some(Box::new(self.register_layer(scope, control, "alt.", alt)));
            }
            out.insert(control.clone(), layout);
        }
        out
    }

    /// Validate and register one layer (normal or alt) of one control.
    fn register_layer(&mut self, scope: &str, control: &str, prefix: &str, cfg: &ControlConfig) -> ControlLayout {
        let mut layout = ControlLayout { label: cfg.label.clone(), ..Default::default() };
        for (key, slot, b) in cfg.slots(control) {
            let id: BindingId = format!("{scope}.{control}.{prefix}{key}");
            let Some((module_id, action_id)) = b.module_and_action() else { continue };

            let target = if module_id == HOST_MODULE {
                let manifest = host_manifest();
                match manifest.action(action_id) {
                    Some(_) if action_id == "alt" && !prefix.is_empty() => {
                        self.problems.push(format!("{id}: lighthouse.alt can't be an alternate action itself"));
                        continue;
                    }
                    Some(a) if a.controls.contains(&slot) => match action_id {
                        "alt" => Target::Alt,
                        "screen_brightness" => Target::ScreenBrightness {
                            step: b.settings.get("step").and_then(|v| v.as_i64()).unwrap_or(5).clamp(1, 25) as i32,
                        },
                        _ => Target::Screen,
                    },
                    Some(_) => {
                        self.problems.push(format!("{id}: {} can't be bound as {slot:?}", b.action));
                        continue;
                    }
                    None => {
                        self.problems.push(format!("{id}: the host has no action {action_id:?}"));
                        continue;
                    }
                }
            } else {
                let Some(manifest) = self.modules.get(module_id).map(|m| &m.manifest) else {
                    self.problems.push(format!("{id}: no module {module_id:?} (for {})", b.action));
                    continue;
                };
                let Some(action) = manifest.action(action_id) else {
                    self.problems.push(format!("{id}: module {module_id:?} has no action {action_id:?}"));
                    continue;
                };
                if !action.controls.contains(&slot) {
                    self.problems.push(format!("{id}: {} can't be bound as {slot:?}", b.action));
                    continue;
                }
                Target::Module {
                    module: module_id.to_string(),
                    settings: b.settings.clone(),
                    value: action.feedback.value.clone(),
                    name: action.name.clone(),
                }
            };

            if matches!(target, Target::Module { .. }) {
                self.bindings.insert(id.clone(), target);
                self.send(
                    &id,
                    HostMsg::BindingAdded { binding: id.clone(), action: action_id.to_string(), slot, settings: b.settings.clone() },
                );
            } else {
                self.bindings.insert(id.clone(), target);
            }
            match key {
                "knob" => layout.knob = Some(id),
                "turn" => layout.turn = Some(id),
                _ => layout.press = Some(id),
            }
        }
        layout
    }

    /// Bindings that couldn't be registered (unknown module or action, wrong control).
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Every available action: the host's own, then each module's, sorted by id.
    pub fn manifests(&self) -> Vec<ModuleManifest> {
        let mut m: Vec<_> = self.modules.values().map(|r| r.manifest.clone()).collect();
        m.push(host_manifest());
        m.sort_by(|a, b| a.id.cmp(&b.id));
        m
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn alt_held(&self) -> bool {
        self.alt_held > 0
    }

    fn send(&self, binding: &BindingId, msg: HostMsg) {
        if let Some(Target::Module { module, .. }) = self.bindings.get(binding)
            && let Some(m) = self.modules.get(module)
        {
            m.queue.push(msg);
        }
    }

    /// The control's layout in the active layer (alt while held).
    fn active(&self, control: &str) -> Option<&ControlLayout> {
        let layout = self.layouts[self.page].get(control)?;
        if self.alt_held > 0 { layout.alt.as_deref() } else { Some(layout) }
    }

    fn normal(&self, control: &str) -> Option<&ControlLayout> {
        self.layouts[self.page].get(control)
    }

    fn set_visible(&self, page: usize, visible: bool) {
        for layout in self.layouts[page].values() {
            for b in layout.all().filter(|b| !b.starts_with("g.")) {
                let msg = if visible { HostMsg::Visible { binding: b.clone() } } else { HostMsg::Hidden { binding: b.clone() } };
                self.send(b, msg);
            }
        }
    }

    fn go_to_page(&mut self, page: usize) -> bool {
        if page == self.page || page >= self.layouts.len() {
            return false;
        }
        self.set_visible(self.page, false);
        self.page = page;
        self.set_visible(page, true);
        true
    }

    /// Press `control`: route to its press target in the active layer and remember it, so the
    /// release goes to the same place. Returns whether the display changed.
    fn press(&mut self, control: String, target: Option<BindingId>) -> bool {
        let changed = match target.as_ref().and_then(|t| self.bindings.get(t)) {
            Some(Target::Alt) => {
                self.alt_held += 1;
                self.alt_held == 1
            }
            Some(Target::Module { .. }) => {
                let t = target.clone().expect("checked above");
                self.send(&t, HostMsg::Press { binding: t.clone() });
                false
            }
            Some(Target::Screen | Target::ScreenBrightness { .. }) => {
                self.set_screen(!self.screen_on);
                true
            }
            None => false,
        };
        self.held.insert(control, target);
        changed
    }

    fn set_screen(&mut self, on: bool) {
        self.screen_on = on;
        self.device_commands.push(DeviceCommand::Screen(on));
        self.refresh_screen_feedback();
    }

    /// Commands for the device queued by screen actions, oldest first.
    pub fn take_device_commands(&mut self) -> Vec<DeviceCommand> {
        std::mem::take(&mut self.device_commands)
    }

    /// Whether the screen is on as far as screen actions are concerned (the daemon's idle
    /// timers can still turn it off).
    pub fn screen_on(&self) -> bool {
        self.screen_on
    }

    pub fn screen_brightness(&self) -> u8 {
        self.screen_brightness
    }

    /// Whether a module asked to wake the device since the last call.
    pub fn take_wake_request(&mut self) -> bool {
        std::mem::take(&mut self.wake_requested)
    }

    /// Whether any module is keeping the device awake.
    pub fn keep_awake(&self) -> bool {
        !self.keep_awake.is_empty()
    }

    /// Keep every screen binding's feedback in step with the screen state.
    fn refresh_screen_feedback(&mut self) {
        let (b, on) = (self.screen_brightness, self.screen_on);
        let updates: Vec<(BindingId, Feedback)> = self
            .bindings
            .iter()
            .filter_map(|(id, t)| {
                let fb = match t {
                    Target::ScreenBrightness { .. } => Feedback {
                        value: Some(b as f64),
                        label: Some("Screen".into()),
                        text: Some(if on { format!("{b}%") } else { "Off".into() }),
                        active: Some(on),
                        ..Default::default()
                    },
                    Target::Screen => Feedback {
                        label: Some("Screen".into()),
                        text: Some(if on { "On" } else { "Off" }.into()),
                        active: Some(on),
                        ..Default::default()
                    },
                    _ => return None,
                };
                Some((id.clone(), fb))
            })
            .collect();
        for (id, fb) in updates {
            self.feedback.entry(id).or_default().merge(fb);
        }
    }

    fn release(&mut self, control: &str) -> bool {
        let Some(Some(target)) = self.held.remove(control) else { return false };
        match self.bindings.get(&target) {
            Some(Target::Alt) => {
                self.alt_held = self.alt_held.saturating_sub(1);
                self.alt_held == 0
            }
            Some(Target::Module { .. }) => {
                self.send(&target, HostMsg::Release { binding: target.clone() });
                false
            }
            Some(Target::Screen | Target::ScreenBrightness { .. }) | None => false,
        }
    }

    /// Route one device input. Returns whether the display changed immediately (page switch,
    /// knob press highlight, alt layer shown or hidden, or an optimistic value); module
    /// feedback arrives later.
    pub fn input(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::DialTurned { dial, delta } => {
                let Some(target) = self.active(&control_id(dial)).and_then(|l| l.turn_target()).cloned() else {
                    return false;
                };
                if let Some(Target::ScreenBrightness { step }) = self.bindings.get(&target) {
                    let next = (self.screen_brightness as i32 + delta * step).clamp(1, 100) as u8;
                    // Turning brightness up wakes a screen that was turned off.
                    if !self.screen_on && delta > 0 {
                        self.set_screen(true);
                    }
                    if next == self.screen_brightness {
                        return false;
                    }
                    self.screen_brightness = next;
                    self.device_commands.push(DeviceCommand::Brightness(next));
                    self.refresh_screen_feedback();
                    return true;
                }
                self.send(&target, HostMsg::Turn { binding: target.clone(), delta });
                self.optimistic_turn(&target, delta)
            }
            InputEvent::ButtonDown(Button::DialPress(d)) => {
                let control = control_id(d);
                let target = self.active(&control).and_then(|l| l.press_target()).cloned();
                let alt_changed = self.press(control, target);
                let pressed_changed = !std::mem::replace(&mut self.pressed[d.index()], true);
                alt_changed || pressed_changed
            }
            InputEvent::ButtonUp(Button::DialPress(d)) => {
                let alt_changed = self.release(&control_id(d));
                let pressed_changed = std::mem::replace(&mut self.pressed[d.index()], false);
                alt_changed || pressed_changed
            }
            InputEvent::ButtonDown(b) => {
                let control = b.id();
                let target = self.active(&control).and_then(|l| l.press.clone());
                if target.is_some() {
                    return self.press(control, target);
                }
                // Unbound page buttons navigate, but not while the alt layer is up.
                self.held.insert(control, None);
                if self.alt_held > 0 {
                    return false;
                }
                match b {
                    Button::PageLeft => self.go_to_page(self.page.saturating_sub(1)),
                    Button::PageRight => self.go_to_page(self.page + 1),
                    _ => false,
                }
            }
            InputEvent::ButtonUp(b) => self.release(&b.id()),
        }
    }

    /// Move the displayed value ahead of the module, if the action allows it.
    fn optimistic_turn(&mut self, binding: &BindingId, delta: i32) -> bool {
        let Some(Target::Module { value: Some(spec), settings, .. }) = self.bindings.get(binding) else { return false };
        if !spec.optimistic {
            return false;
        }
        let (min, max, step) = (spec.min, spec.max, spec.per_tick_for(settings));
        let fb = self.feedback.entry(binding.clone()).or_default();
        let before = fb.value;
        fb.value = Some((before.unwrap_or(min) + delta as f64 * step).clamp(min, max));
        fb.value != before
    }

    /// Apply a module's report. Returns whether anything on screen or the LEDs may change.
    pub fn apply(&mut self, event: ModuleEvent) -> bool {
        match event {
            ModuleEvent::Feedback { binding, feedback } => {
                if !self.bindings.contains_key(&binding) {
                    return false;
                }
                let entry = self.feedback.entry(binding.clone()).or_default();
                let before = entry.clone();
                entry.merge(feedback);
                *entry != before && self.is_on_screen(&binding)
            }
            ModuleEvent::Status { module, connected, message } => {
                let new = Status { connected, message };
                self.status.insert(module, new.clone()) != Some(new)
            }
            ModuleEvent::Wake { .. } => {
                self.wake_requested = true;
                false
            }
            ModuleEvent::KeepAwake { module, reason, on } => {
                if on {
                    self.keep_awake.insert((module, reason));
                } else {
                    self.keep_awake.remove(&(module, reason));
                }
                false
            }
        }
    }

    fn is_on_screen(&self, binding: &BindingId) -> bool {
        self.layouts[self.page].values().any(|l| l.all().any(|b| b == binding))
    }

    fn fb(&self, binding: Option<&BindingId>) -> Option<&Feedback> {
        binding.and_then(|b| self.feedback.get(b))
    }

    /// A short description of what a binding does, for the alternate-actions panel:
    /// config label, else the action's reported label, else the action's name.
    fn describe(&self, label: Option<&String>, binding: Option<&BindingId>) -> String {
        if let Some(l) = label {
            return l.clone();
        }
        let Some(b) = binding else { return String::new() };
        if let Some(l) = self.feedback.get(b).and_then(|f| f.label.clone()) {
            return l;
        }
        match self.bindings.get(b) {
            Some(Target::Module { name, .. }) => name.clone(),
            Some(Target::Alt) => "Alternate".into(),
            Some(Target::ScreenBrightness { .. }) => "Screen brightness".into(),
            Some(Target::Screen) => "Screen on/off".into(),
            None => String::new(),
        }
    }

    /// Flatten the current page into the key/value state themes bind against.
    pub fn theme_state(&self) -> State {
        let mut s = State::new();
        s.insert("page".into(), Value::from((self.page + 1) as u32));
        s.insert("page.count".into(), Value::from(self.layouts.len() as u32));
        s.insert("page.name".into(), Value::from(self.page_names[self.page].as_str()));
        s.insert("alt.held".into(), Value::from(self.alt_held > 0));

        let empty = ControlLayout::default();
        for control in config::CONTROL_IDS {
            let layout = self.normal(control).unwrap_or(&empty);
            let k = |field: &str| format!("{control}.{field}");
            let knob = config::is_knob(control);
            let (main, press) =
                if knob { (layout.turn_target(), layout.press_target()) } else { (layout.press.as_ref(), layout.press.as_ref()) };
            let main_fb = self.fb(main);
            let press_fb = self.fb(press);

            let default_label = control.strip_prefix("dial").map(|n| format!("Knob {n}")).unwrap_or_default();
            let label = layout
                .label
                .clone()
                .or_else(|| main_fb.and_then(|f| f.label.clone()))
                .or_else(|| press_fb.and_then(|f| f.label.clone()))
                .unwrap_or(default_label);
            s.insert(k("label"), Value::from(label));
            s.insert(k("bound"), Value::from(layout.is_bound()));
            let text = main_fb.and_then(|f| f.text.clone()).or_else(|| press_fb.and_then(|f| f.text.clone()));
            s.insert(k("text"), Value::from(text.unwrap_or_default()));
            let active = main_fb.and_then(|f| f.active).or_else(|| press_fb.and_then(|f| f.active));
            s.insert(k("active"), Value::from(active.unwrap_or(false)));

            let percent = main.and_then(|b| {
                let v = self.feedback.get(b)?.value?;
                Some(match self.bindings.get(b) {
                    Some(Target::Module { value: Some(spec), .. }) => spec.to_percent(v),
                    _ => v.clamp(0.0, 100.0),
                })
            });
            s.insert(k("value"), Value::from(percent.unwrap_or(0.0).round()));

            if let Some(fb) = main_fb {
                for (key, v) in &fb.data {
                    let v = match v {
                        serde_json::Value::Bool(b) => Value::from(*b),
                        serde_json::Value::Number(n) => Value::from(n.as_f64().unwrap_or(0.0)),
                        serde_json::Value::String(t) => Value::from(t.as_str()),
                        other => Value::from(other.to_string()),
                    };
                    s.insert(k(&format!("data.{key}")), v);
                }
            }
            if let Some(n) = control.strip_prefix("dial").and_then(|n| n.parse::<u8>().ok()) {
                s.insert(k("pressed"), Value::from(self.pressed[(n - 1) as usize]));
            }

            // What the alternate layer does with this control.
            let alt = layout.alt.as_deref();
            let (alt_main, alt_press) = match alt {
                Some(a) if knob => (a.turn_target(), a.press.as_ref().filter(|_| a.knob.is_none())),
                Some(a) => (a.press.as_ref(), None),
                None => (None, None),
            };
            let alt_label = alt.and_then(|a| a.label.as_ref());
            s.insert(k("alt.bound"), Value::from(alt.is_some_and(|a| a.is_bound())));
            s.insert(k("alt.label"), Value::from(self.describe(alt_label, alt_main.or(alt_press))));
            if knob {
                // A separate alt press action on a knob, if any (e.g. turn = volume, press = mute).
                s.insert(k("alt.press"), Value::from(alt_press.map(|p| self.describe(None, Some(p))).unwrap_or_default()));
            }
            let is_alt_button = layout.press.as_ref().is_some_and(|p| matches!(self.bindings.get(p), Some(Target::Alt)));
            s.insert(k("is_alt"), Value::from(is_alt_button));
        }
        for (module, st) in &self.status {
            s.insert(format!("module.{module}.connected"), Value::from(st.connected));
            s.insert(format!("module.{module}.message"), Value::from(st.message.clone().unwrap_or_default()));
        }
        s
    }

    /// LED colours for the current page. While Alt is held, the Alt button is lit and the other
    /// buttons show their alternate bindings (unlit if they have none).
    pub fn lights(&self) -> Vec<(Light, Rgb)> {
        let alt = self.alt_held > 0;
        let button_light = |control: &str| -> Rgb {
            let normal_press = self.normal(control).and_then(|l| l.press.as_ref());
            if normal_press.is_some_and(|p| matches!(self.bindings.get(p), Some(Target::Alt))) {
                return if alt { ACCENT } else { DIM };
            }
            let binding = self.active(control).and_then(|l| l.press.as_ref());
            let Some(binding) = binding else { return Rgb::OFF };
            match self.feedback.get(binding) {
                Some(Feedback { colour: Some(c), .. }) => c.0,
                Some(Feedback { active: Some(true), .. }) => ACCENT,
                _ if alt => ALT_AVAILABLE,
                _ => DIM,
            }
        };
        let mut out = Vec::new();
        for d in Dial::ALL {
            out.push((Light::Mute(d), button_light(&format!("mute{}", d.number()))));
        }
        out.push((Light::Mix, button_light("mix")));
        for (light, control, can_go) in [
            (Light::PageLeft, "page_left", self.page > 0),
            (Light::PageRight, "page_right", self.page + 1 < self.layouts.len()),
        ] {
            let bound = self.active(control).is_some_and(|l| l.press.is_some())
                || self.normal(control).and_then(|l| l.press.as_ref()).is_some_and(|p| matches!(self.bindings.get(p), Some(Target::Alt)));
            let colour = if bound {
                button_light(control)
            } else if can_go && !alt {
                NAV
            } else {
                Rgb::OFF
            };
            out.push((light, colour));
        }
        out
    }

    /// Tell every module to stop, and wait briefly for them to finish.
    pub async fn shutdown(self) {
        for m in self.modules.values() {
            m.queue.push(HostMsg::Shutdown);
        }
        for (id, m) in self.modules {
            if tokio::time::timeout(Duration::from_secs(2), m.task).await.is_err() {
                warn!("module {id} did not stop within 2 s");
            }
        }
    }
}

fn control_id(d: Dial) -> String {
    format!("dial{}", d.number())
}
