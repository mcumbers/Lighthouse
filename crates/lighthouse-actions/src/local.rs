//! The `local` module: state that lives in Lighthouse itself, with no outside system.
//!
//! - `local.value` (whole knob or turn): a number from 0 to 100 that a knob moves in
//!   `step`s. Pressing a whole-knob binding resets it to `initial`.
//! - `local.toggle` (button or knob press): flips on and off, reporting `active`, plus
//!   optional `on_text`/`off_text` and `on_colour`/`off_colour` for the button's LED.
//!
//! Useful on its own (virtual faders, mode switches for themes), and as the reference module
//! for the contract: it exercises bindings, turns, presses and feedback with no I/O.
//! State is per binding and isn't saved between runs yet.

use crate::feedback::{Colour, Feedback};
use crate::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use crate::module::{ActionModule, BindingId, HostMsg, ModuleCtx};
use async_trait::async_trait;
use serde_json::{Value as Json, json};
use std::collections::HashMap;

enum Item {
    Value { value: f64, initial: f64, step: f64 },
    Toggle { on: bool, settings: Json },
}

#[derive(Default)]
pub struct LocalModule {
    items: HashMap<BindingId, Item>,
}

impl LocalModule {
    pub fn new() -> Self {
        Self::default()
    }
}

fn num(settings: &Json, key: &str, default: f64) -> f64 {
    settings.get(key).and_then(Json::as_f64).unwrap_or(default)
}

fn toggle_feedback(on: bool, settings: &Json) -> Feedback {
    let pick = |on_key: &str, off_key: &str| {
        settings.get(if on { on_key } else { off_key }).and_then(Json::as_str).map(str::to_string)
    };
    let mut fb = Feedback {
        active: Some(on),
        text: pick("on_text", "off_text"),
        colour: pick("on_colour", "off_colour").and_then(|c| Colour::parse(&c)),
        ..Default::default()
    };
    if settings.get("mute").and_then(Json::as_bool).unwrap_or(false) {
        fb.data.insert("muted".into(), Json::Bool(on));
    }
    fb
}

#[async_trait]
impl ActionModule for LocalModule {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            cards: vec![],
            data: vec![],
            id: "local".into(),
            name: "Lighthouse (local state)".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            settings: vec![],
            actions: vec![
                ActionManifest {
                    id: "value".into(),
                    name: "Value".into(),
                    controls: vec![Slot::Knob, Slot::KnobTurn],
                    settings: vec![
                        json!({ "key": "initial", "label": "Starting value", "type": "number", "default": 50 }),
                        json!({ "key": "step", "label": "Step per tick", "type": "number", "default": 1 }),
                    ],
                    feedback: FeedbackSpec {
                        value: Some(ValueSpec {
                            min: 0.0,
                            max: 100.0,
                            optimistic: true,
                            per_tick: 1.0,
                            per_tick_setting: Some("step".into()),
                        }),
                        ..Default::default()
                    },
                },
                ActionManifest {
                    id: "toggle".into(),
                    name: "Toggle".into(),
                    controls: vec![Slot::Button, Slot::KnobPress],
                    settings: vec![
                        json!({ "key": "initial", "label": "Starts on", "type": "checkbox", "default": false }),
                        json!({ "key": "on_text", "label": "Text when on", "type": "text" }),
                        json!({ "key": "off_text", "label": "Text when off", "type": "text" }),
                        json!({ "key": "on_colour", "label": "Light when on", "type": "colour" }),
                        json!({ "key": "off_colour", "label": "Light when off", "type": "colour" }),
                        json!({ "key": "mute", "label": "Acts as a mute (themes show it as muted when on)", "type": "checkbox", "default": false }),
                    ],
                    feedback: FeedbackSpec { active: true, text: true, colour: true, ..Default::default() },
                },
            ],
        }
    }

    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()> {
        match msg {
            HostMsg::BindingAdded { binding, action, settings, .. } => {
                let item = match action.as_str() {
                    "value" => {
                        let initial = num(&settings, "initial", 50.0).clamp(0.0, 100.0);
                        Item::Value { value: initial, initial, step: num(&settings, "step", 1.0) }
                    }
                    "toggle" => Item::Toggle {
                        on: settings.get("initial").and_then(Json::as_bool).unwrap_or(false),
                        settings,
                    },
                    other => anyhow::bail!("unknown action {other}"),
                };
                report(&binding, &item, ctx);
                self.items.insert(binding, item);
            }
            HostMsg::BindingRemoved { binding } => {
                self.items.remove(&binding);
            }
            HostMsg::Turn { binding, delta } => {
                if let Some(item @ Item::Value { .. }) = self.items.get_mut(&binding) {
                    if let Item::Value { value, step, .. } = item {
                        *value = (*value + delta as f64 * *step).clamp(0.0, 100.0);
                    }
                    report(&binding, item, ctx);
                }
            }
            HostMsg::Press { binding } => match self.items.get_mut(&binding) {
                Some(item @ Item::Toggle { .. }) => {
                    if let Item::Toggle { on, .. } = item {
                        *on = !*on;
                    }
                    report(&binding, item, ctx);
                }
                Some(item @ Item::Value { .. }) => {
                    if let Item::Value { value, initial, .. } = item {
                        *value = *initial;
                    }
                    report(&binding, item, ctx);
                }
                None => {}
            },
            HostMsg::Visible { .. } | HostMsg::Hidden { .. } | HostMsg::Release { .. } | HostMsg::Select { .. } | HostMsg::Shutdown => {}
        }
        Ok(())
    }
}

fn report(binding: &BindingId, item: &Item, ctx: &ModuleCtx) {
    let fb = match item {
        Item::Value { value, .. } => Feedback {
            value: Some(*value),
            text: Some(format_value(*value)),
            ..Default::default()
        },
        Item::Toggle { on, settings } => toggle_feedback(*on, settings),
    };
    ctx.feedback(binding, fb);
}

fn format_value(v: f64) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v:.1}") }
}
