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

use crate::config::{self, Config, ControlConfig};
use crate::feedback::Feedback;
use crate::manifest::{ModuleManifest, ValueSpec};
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

#[derive(Debug, Clone)]
struct Binding {
    module: String,
    settings: serde_json::Value,
    value: Option<ValueSpec>,
}

/// The effective bindings of one control on one page.
#[derive(Debug, Clone, Default)]
struct ControlLayout {
    label: Option<String>,
    knob: Option<BindingId>,
    turn: Option<BindingId>,
    press: Option<BindingId>,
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
    fn all(&self) -> impl Iterator<Item = &BindingId> {
        self.knob.iter().chain(self.turn.iter()).chain(self.press.iter())
    }
    fn is_bound(&self) -> bool {
        self.all().next().is_some()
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
    bindings: HashMap<BindingId, Binding>,
    feedback: HashMap<BindingId, Feedback>,
    status: BTreeMap<String, Status>,
    page: usize,
    pressed: [bool; 4],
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
            problems: Vec::new(),
        };

        let global = host.register("g", &config.global);
        for (i, page) in config.pages.iter().enumerate() {
            let mut layout = global.clone();
            layout.extend(host.register(&i.to_string(), &page.controls));
            host.layouts.push(layout);
        }
        for p in &host.problems {
            warn!("config: {p}");
        }

        // Globals are always on screen; then the first page.
        let globals: Vec<BindingId> = host.bindings.keys().filter(|b| b.starts_with("g.")).cloned().collect();
        for b in globals {
            host.send(&b, HostMsg::Visible { binding: b.clone() });
        }
        host.set_visible(0, true);
        Ok((host, rx))
    }

    /// Validate and register one section's bindings, returning their layouts.
    fn register(&mut self, scope: &str, controls: &BTreeMap<String, ControlConfig>) -> HashMap<String, ControlLayout> {
        let mut out = HashMap::new();
        for (control, cfg) in controls {
            let mut layout = ControlLayout { label: cfg.label.clone(), ..Default::default() };
            for (key, slot, b) in cfg.slots(control) {
                let id: BindingId = format!("{scope}.{control}.{key}");
                let Some((module_id, action_id)) = b.module_and_action() else { continue };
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
                self.bindings.insert(
                    id.clone(),
                    Binding { module: module_id.to_string(), settings: b.settings.clone(), value: action.feedback.value.clone() },
                );
                self.send(
                    &id,
                    HostMsg::BindingAdded { binding: id.clone(), action: action_id.to_string(), slot, settings: b.settings.clone() },
                );
                match key {
                    "knob" => layout.knob = Some(id),
                    "turn" => layout.turn = Some(id),
                    _ => layout.press = Some(id),
                }
            }
            out.insert(control.clone(), layout);
        }
        out
    }

    /// Bindings that couldn't be registered (unknown module or action, wrong control).
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn manifests(&self) -> Vec<&ModuleManifest> {
        let mut m: Vec<_> = self.modules.values().map(|r| &r.manifest).collect();
        m.sort_by(|a, b| a.id.cmp(&b.id));
        m
    }

    pub fn page(&self) -> usize {
        self.page
    }

    fn send(&self, binding: &BindingId, msg: HostMsg) {
        if let Some(m) = self.bindings.get(binding).and_then(|b| self.modules.get(&b.module)) {
            m.queue.push(msg);
        }
    }

    fn layout(&self, control: &str) -> Option<&ControlLayout> {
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

    /// Route one device input. Returns whether the display changed immediately (page switch,
    /// knob press highlight, or an optimistic value); module feedback arrives later.
    pub fn input(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::DialTurned { dial, delta } => {
                let Some(target) = self.layout(&control_id(dial)).and_then(|l| l.turn_target()).cloned() else {
                    return false;
                };
                self.send(&target, HostMsg::Turn { binding: target.clone(), delta });
                self.optimistic_turn(&target, delta)
            }
            InputEvent::ButtonDown(Button::DialPress(d)) => {
                if let Some(t) = self.layout(&control_id(d)).and_then(|l| l.press_target()).cloned() {
                    self.send(&t, HostMsg::Press { binding: t.clone() });
                }
                !std::mem::replace(&mut self.pressed[d.index()], true)
            }
            InputEvent::ButtonUp(Button::DialPress(d)) => {
                if let Some(t) = self.layout(&control_id(d)).and_then(|l| l.press_target()).cloned() {
                    self.send(&t, HostMsg::Release { binding: t.clone() });
                }
                std::mem::replace(&mut self.pressed[d.index()], false)
            }
            InputEvent::ButtonDown(b) => {
                if let Some(t) = self.layout(&b.id()).and_then(|l| l.press.clone()) {
                    self.send(&t, HostMsg::Press { binding: t.clone() });
                    return false;
                }
                match b {
                    Button::PageLeft => self.go_to_page(self.page.saturating_sub(1)),
                    Button::PageRight => self.go_to_page(self.page + 1),
                    _ => false,
                }
            }
            InputEvent::ButtonUp(b) => {
                if let Some(t) = self.layout(&b.id()).and_then(|l| l.press.clone()) {
                    self.send(&t, HostMsg::Release { binding: t.clone() });
                }
                false
            }
        }
    }

    /// Move the displayed value ahead of the module, if the action allows it.
    fn optimistic_turn(&mut self, binding: &BindingId, delta: i32) -> bool {
        let Some(b) = self.bindings.get(binding) else { return false };
        let Some(spec) = b.value.as_ref().filter(|v| v.optimistic) else { return false };
        let step = spec.per_tick_for(&b.settings);
        let fb = self.feedback.entry(binding.clone()).or_default();
        let before = fb.value;
        let current = before.unwrap_or(spec.min);
        fb.value = Some((current + delta as f64 * step).clamp(spec.min, spec.max));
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
        }
    }

    fn is_on_screen(&self, binding: &BindingId) -> bool {
        self.layouts[self.page].values().any(|l| l.all().any(|b| b == binding))
    }

    fn fb(&self, binding: Option<&BindingId>) -> Option<&Feedback> {
        binding.and_then(|b| self.feedback.get(b))
    }

    /// Flatten the current page into the key/value state themes bind against.
    pub fn theme_state(&self) -> State {
        let mut s = State::new();
        s.insert("page".into(), Value::from((self.page + 1) as u32));
        s.insert("page.count".into(), Value::from(self.layouts.len() as u32));
        s.insert("page.name".into(), Value::from(self.page_names[self.page].as_str()));

        let empty = ControlLayout::default();
        for control in config::CONTROL_IDS {
            let layout = self.layout(control).unwrap_or(&empty);
            let k = |field: &str| format!("{control}.{field}");
            let (main, press) = if config::is_knob(control) {
                (layout.turn_target(), layout.press_target())
            } else {
                (layout.press.as_ref(), layout.press.as_ref())
            };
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
                Some(match self.bindings.get(b).and_then(|b| b.value.as_ref()) {
                    Some(spec) => spec.to_percent(v),
                    None => v.clamp(0.0, 100.0),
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
        }
        for (module, st) in &self.status {
            s.insert(format!("module.{module}.connected"), Value::from(st.connected));
            s.insert(format!("module.{module}.message"), Value::from(st.message.clone().unwrap_or_default()));
        }
        s
    }

    /// LED colours for the current page.
    pub fn lights(&self) -> Vec<(Light, Rgb)> {
        let button_light = |control: &str| -> Rgb {
            let Some(binding) = self.layout(control).and_then(|l| l.press.as_ref()) else { return Rgb::OFF };
            match self.feedback.get(binding) {
                Some(Feedback { colour: Some(c), .. }) => c.0,
                Some(Feedback { active: Some(true), .. }) => ACCENT,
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
            let bound = self.layout(control).is_some_and(|l| l.press.is_some());
            out.push((light, if bound { button_light(control) } else if can_go { NAV } else { Rgb::OFF }));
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
