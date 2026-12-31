//! The module contract and its runtime.
//!
//! Every module, built in or a plugin process behind an adapter ([`crate::plugin`]), implements
//! [`ActionModule`]. The host never calls a module directly: it pushes [`HostMsg`]s onto that
//! module's queue, and a task per module feeds them to [`ActionModule::handle`] one at a time.
//! While a module is busy, consecutive knob turns for the same binding waiting in its queue
//! are added together, so a fast spin becomes one larger turn instead of a backlog.

use crate::feedback::Feedback;
use crate::manifest::{ModuleManifest, Slot};
use async_trait::async_trait;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

/// Identifies one binding: page (or `g` for global), control and slot, e.g. `0.dial1.turn`.
pub type BindingId = String;

/// Messages from the host to a module.
#[derive(Debug, Clone, PartialEq)]
pub enum HostMsg {
    /// A binding to this module's `action` exists (sent for every page at startup).
    BindingAdded { binding: BindingId, action: String, slot: Slot, settings: serde_json::Value },
    BindingRemoved { binding: BindingId },
    /// The binding's page is now on screen (or it is global).
    Visible { binding: BindingId },
    Hidden { binding: BindingId },
    Press { binding: BindingId },
    Release { binding: BindingId },
    /// Knob movement; positive is clockwise. May be several device events added together.
    Turn { binding: BindingId, delta: i32 },
    /// An item of the binding's list was picked: its `value`.
    Select { binding: BindingId, value: String },
    Shutdown,
}

impl HostMsg {
    pub fn binding(&self) -> Option<&BindingId> {
        match self {
            HostMsg::BindingAdded { binding, .. }
            | HostMsg::BindingRemoved { binding }
            | HostMsg::Visible { binding }
            | HostMsg::Hidden { binding }
            | HostMsg::Press { binding }
            | HostMsg::Release { binding }
            | HostMsg::Turn { binding, .. }
            | HostMsg::Select { binding, .. } => Some(binding),
            HostMsg::Shutdown => None,
        }
    }
}

/// Messages from modules to the host.
#[derive(Debug, Clone, PartialEq)]
pub enum ModuleEvent {
    Feedback { binding: BindingId, feedback: Feedback },
    Status { module: String, connected: bool, message: Option<String> },
    /// Wake the device (undim, turn the screen back on) and restart its idle timers.
    Wake { module: String },
    /// Hold (`on: true`) or release a request that keeps the device's screen from turning
    /// off. Requests are keyed per module, so one module can hold several.
    KeepAwake { module: String, reason: String, on: bool },
    /// New values for some of the module's published data (keys without the module id).
    /// `null` means the value is gone, e.g. because the service disconnected.
    Data { module: String, values: BTreeMap<String, serde_json::Value> },
}

/// What a module gets to talk back to the host.
#[derive(Clone)]
pub struct ModuleCtx {
    module: String,
    tx: mpsc::UnboundedSender<ModuleEvent>,
}

impl ModuleCtx {
    pub fn feedback(&self, binding: &BindingId, feedback: Feedback) {
        let _ = self.tx.send(ModuleEvent::Feedback { binding: binding.clone(), feedback });
    }

    pub fn status(&self, connected: bool, message: Option<String>) {
        let _ = self.tx.send(ModuleEvent::Status { module: self.module.clone(), connected, message });
    }

    /// Wake the device from dimming or screen-off, as if the user had touched a control (the
    /// waking doesn't trigger any action). Use for things worth seeing, like a notification.
    pub fn wake(&self) {
        let _ = self.tx.send(ModuleEvent::Wake { module: self.module.clone() });
    }

    /// Keep the device's screen from turning off while `on` is true for any `reason`, like an
    /// OS "keep the display awake" request. It still dims after its dim timeout (beacn-lib
    /// does that, on input alone). Doesn't wake a screen that is already off; call
    /// [`ModuleCtx::wake`] for that. Released automatically when the module stops.
    pub fn keep_awake(&self, reason: &str, on: bool) {
        let _ = self.tx.send(ModuleEvent::KeepAwake { module: self.module.clone(), reason: reason.into(), on });
    }

    /// Publish values declared in the manifest's `data` (only the ones that changed are
    /// needed). `null` clears one.
    pub fn data(&self, values: BTreeMap<String, serde_json::Value>) {
        if !values.is_empty() {
            let _ = self.tx.send(ModuleEvent::Data { module: self.module.clone(), values });
        }
    }
}

#[async_trait]
pub trait ActionModule: Send + 'static {
    fn manifest(&self) -> ModuleManifest;

    /// Called once, before the first message. A module that reports things on its own (such
    /// as a plugin's connection status) keeps a clone of `ctx` from here.
    async fn start(&mut self, _ctx: &ModuleCtx) {}

    /// Handle one message. The next message for this module is delivered only after this
    /// returns, which is what lets the host combine turns that arrive meanwhile.
    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()>;
}

/// A queue that adds consecutive turns for the same binding together.
#[derive(Default)]
pub(crate) struct Queue {
    items: Mutex<VecDeque<HostMsg>>,
    notify: Notify,
}

impl Queue {
    pub(crate) fn push(&self, msg: HostMsg) {
        {
            let mut items = self.items.lock().unwrap();
            if let HostMsg::Turn { binding, delta } = &msg
                && let Some(HostMsg::Turn { binding: last, delta: pending }) = items.back_mut()
                && last == binding
            {
                *pending += delta;
                return;
            }
            items.push_back(msg);
        }
        self.notify.notify_one();
    }

    async fn pop(&self) -> HostMsg {
        loop {
            if let Some(msg) = self.items.lock().unwrap().pop_front() {
                return msg;
            }
            self.notify.notified().await;
        }
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> Vec<HostMsg> {
        self.items.lock().unwrap().iter().cloned().collect()
    }
}

/// A running module: its manifest, its queue, and the task draining it.
pub(crate) struct Running {
    pub manifest: ModuleManifest,
    pub queue: Arc<Queue>,
    pub task: JoinHandle<()>,
}

pub(crate) fn spawn(mut module: Box<dyn ActionModule>, events: mpsc::UnboundedSender<ModuleEvent>) -> Running {
    let manifest = module.manifest();
    let queue = Arc::new(Queue::default());
    let ctx = ModuleCtx { module: manifest.id.clone(), tx: events };
    let task = {
        let queue = queue.clone();
        let id = manifest.id.clone();
        tokio::spawn(async move {
            module.start(&ctx).await;
            loop {
                let msg = queue.pop().await;
                let stop = msg == HostMsg::Shutdown;
                debug!(module = %id, ?msg, "deliver");
                if let Err(e) = module.handle(msg, &ctx).await {
                    warn!(module = %id, "action failed: {e:#}");
                }
                if stop {
                    break;
                }
            }
        })
    };
    Running { manifest, queue, task }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(b: &str, delta: i32) -> HostMsg {
        HostMsg::Turn { binding: b.into(), delta }
    }

    #[test]
    fn consecutive_turns_for_one_binding_add_up() {
        let q = Queue::default();
        q.push(turn("0.dial1.turn", 2));
        q.push(turn("0.dial1.turn", 5));
        q.push(turn("0.dial1.turn", -1));
        assert_eq!(q.snapshot(), vec![turn("0.dial1.turn", 6)]);
    }

    #[test]
    fn turns_are_not_combined_across_bindings_or_presses() {
        let q = Queue::default();
        q.push(turn("0.dial1.turn", 2));
        q.push(turn("0.dial2.turn", 3));
        q.push(turn("0.dial1.turn", 1));
        q.push(HostMsg::Press { binding: "0.dial1.press".into() });
        q.push(turn("0.dial1.turn", 4));
        assert_eq!(
            q.snapshot(),
            vec![
                turn("0.dial1.turn", 2),
                turn("0.dial2.turn", 3),
                turn("0.dial1.turn", 1),
                HostMsg::Press { binding: "0.dial1.press".into() },
                turn("0.dial1.turn", 4),
            ]
        );
    }
}
