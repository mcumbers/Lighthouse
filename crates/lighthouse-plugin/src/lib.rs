//! Write a Lighthouse plugin in Rust.
//!
//! Implement [`Plugin`] and hand it to [`run`] from `main`. The loop reads the host's
//! messages from stdin one at a time, calls your methods, and writes replies and whatever you
//! report through [`Host`] to stdout. Log with `eprintln!`: stderr ends up in Lighthouse's log.
//! The loop ends when the host asks the plugin to shut down or closes stdin.
//!
//! ```no_run
//! use lighthouse_plugin::{Binding, Feedback, Host, Plugin, async_trait};
//!
//! #[derive(Default)]
//! struct Counter { count: i64 }
//!
//! #[async_trait]
//! impl Plugin for Counter {
//!     async fn binding_added(&mut self, b: Binding, host: &Host) {
//!         host.feedback(&b.id, Feedback { value: Some(self.count as f64), ..Default::default() });
//!     }
//!     async fn turn(&mut self, binding: &str, delta: i32, host: &Host) {
//!         self.count += delta as i64;
//!         host.feedback(binding, Feedback { value: Some(self.count as f64), ..Default::default() });
//!     }
//! }
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     lighthouse_plugin::run(Counter::default()).await
//! }
//! ```
//!
//! Methods run one at a time, so a slow one delays the next message (and knob turns add up
//! meanwhile, which is what you want for a network call). Work that happens on its own, like
//! events from a server, belongs in a task holding a clone of the [`Host`].

pub use async_trait::async_trait;
pub use lighthouse_actions::manifest::Slot;
pub use lighthouse_actions::plugin::protocol::{self, OptionItem};
pub use lighthouse_actions::{Colour, Feedback, List};

use protocol::{Message, RpcError, code, method};
use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// One control bound to one of your actions.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// Stable for as long as the control keeps this binding; use it to report feedback.
    pub id: String,
    /// Your action's id (without the module prefix).
    pub action: String,
    /// Where it's bound: a whole knob, a knob's turn or press, or a button.
    pub control: Slot,
    /// The binding's settings, from your action's settings form.
    pub settings: Json,
}

/// Reports back to Lighthouse. Cheap to clone; keep one in background tasks.
#[derive(Clone)]
pub struct Host {
    tx: mpsc::UnboundedSender<String>,
}

impl Host {
    fn send(&self, msg: Message) {
        let _ = self.tx.send(msg.to_line());
    }

    fn notify(&self, method: &str, params: Json) {
        self.send(Message::notification(method, params));
    }

    /// Update what a binding shows. Only the fields you set change.
    pub fn feedback(&self, binding: &str, feedback: Feedback) {
        let mut params = serde_json::to_value(feedback).unwrap_or_else(|_| json!({}));
        params["binding"] = json!(binding);
        self.notify(method::FEEDBACK, params);
    }

    /// Whether the plugin is connected to its service, with a short message for the settings
    /// UI (e.g. "Connected to OBS 31.0" or "Wrong password").
    pub fn status(&self, connected: bool, message: Option<&str>) {
        self.notify(method::STATUS, json!({ "connected": connected, "message": message }));
    }

    /// Wake the device from dimming or screen-off.
    pub fn wake(&self) {
        self.notify(method::WAKE, json!({}));
    }

    /// Keep the device's screen from turning off while `on` (it still dims after a while).
    pub fn keep_awake(&self, reason: &str, on: bool) {
        self.notify(method::KEEP_AWAKE, json!({ "reason": reason, "on": on }));
    }

    /// Publish values declared under `data` in your `plugin.json`, such as
    /// `[("scene.current", json!("Gaming"))]`. Send only what changed; `null` clears a value
    /// (do that when your service disconnects). The screen shows the latest value, so there's
    /// no point sending more than about 15 updates a second.
    pub fn data<K: Into<String>>(&self, values: impl IntoIterator<Item = (K, Json)>) {
        let values: serde_json::Map<String, Json> = values.into_iter().map(|(k, v)| (k.into(), v)).collect();
        if !values.is_empty() {
            self.notify(method::DATA, json!({ "values": values }));
        }
    }
}

/// A plugin. Every method has a default that does nothing, so implement only what you need.
#[async_trait]
pub trait Plugin: Send + 'static {
    /// The first message: the module-wide settings from your `plugin.json` settings form
    /// (secrets included). An error stops the plugin, so prefer reporting problems with
    /// [`Host::status`] and carrying on.
    async fn initialize(&mut self, _settings: Json, _host: &Host) -> anyhow::Result<()> {
        Ok(())
    }

    /// A control was bound to one of your actions. Report its current state right away.
    /// The same id may be added again (when the config is saved); treat that as a replace.
    async fn binding_added(&mut self, _binding: Binding, _host: &Host) {}
    async fn binding_removed(&mut self, _binding: &str, _host: &Host) {}
    /// The binding's column scrolled onto the screen.
    async fn visible(&mut self, _binding: &str, _host: &Host) {}
    async fn hidden(&mut self, _binding: &str, _host: &Host) {}
    async fn press(&mut self, _binding: &str, _host: &Host) {}
    async fn release(&mut self, _binding: &str, _host: &Host) {}
    /// The knob turned; positive is clockwise. Turns made while you were busy arrive added
    /// together.
    async fn turn(&mut self, _binding: &str, _delta: i32, _host: &Host) {}

    /// An item was picked from the list one of your list actions reports (`"list": true` in its
    /// `feedback`, and [`Feedback::list`]). Report the list again with the new `selected` once
    /// it's in effect. List actions get this instead of `press`, `release` and `turn`.
    async fn select(&mut self, _binding: &str, _value: &str, _host: &Host) {}

    /// Choices for one of your `"options": "dynamic"` select fields. `settings` holds the
    /// binding's other fields as currently entered.
    async fn options(&mut self, _action: &str, _field: &str, _settings: &Json, _host: &Host) -> anyhow::Result<Vec<OptionItem>> {
        Ok(Vec::new())
    }

    /// Lighthouse is stopping this plugin. Close connections; the process exits after this.
    async fn shutdown(&mut self, _host: &Host) {}
}

/// Run a plugin on stdin and stdout until the host stops it.
pub async fn run<P: Plugin>(plugin: P) -> anyhow::Result<()> {
    serve(plugin, BufReader::new(tokio::io::stdin()), tokio::io::stdout()).await
}

/// Run a plugin on any pair of pipes (tests use in-memory ones).
pub async fn serve<P, R, W>(mut plugin: P, reader: R, mut writer: W) -> anyhow::Result<()>
where
    P: Plugin,
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let host = Host { tx };
    let out = tokio::spawn(async move {
        while let Some(mut line) = rx.recv().await {
            line.push('\n');
            if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut lines = reader.lines();
    let mut shut_down = false;
    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg = match Message::parse(line) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("lighthouse-plugin: ignoring a bad message ({e})");
                continue;
            }
        };
        match msg {
            Message::Request { id, method, params } => {
                let stop = method == method::SHUTDOWN;
                let result = request(&mut plugin, &host, &method, params).await;
                host.send(Message::Response { id, result });
                if stop {
                    shut_down = true;
                    break;
                }
            }
            Message::Notification { method, params } => notification(&mut plugin, &host, &method, params).await,
            Message::Response { .. } => {}
        }
    }
    // Lighthouse closed our input without asking (it was killed): clean up all the same.
    if !shut_down {
        plugin.shutdown(&host).await;
    }
    drop(host);
    // Background tasks may still hold a `Host`, so don't wait for every sender to go: give
    // what's queued a moment to be written, then stop. Returning lets `main` end the process.
    let _ = tokio::time::timeout(std::time::Duration::from_millis(500), out).await;
    Ok(())
}

fn invalid(e: serde_json::Error) -> RpcError {
    RpcError { code: code::INVALID_PARAMS, message: e.to_string() }
}

async fn request<P: Plugin>(plugin: &mut P, host: &Host, method: &str, params: Json) -> Result<Json, RpcError> {
    match method {
        method::INITIALIZE => {
            let p: protocol::InitializeParams = serde_json::from_value(params).map_err(invalid)?;
            plugin
                .initialize(p.settings, host)
                .await
                .map(|()| json!({}))
                .map_err(|e| RpcError { code: code::FAILED, message: format!("{e:#}") })
        }
        method::TURN => {
            let p: protocol::TurnParams = serde_json::from_value(params).map_err(invalid)?;
            plugin.turn(&p.binding, p.delta, host).await;
            Ok(json!({}))
        }
        method::OPTIONS => {
            let p: protocol::OptionsParams = serde_json::from_value(params).map_err(invalid)?;
            let items = plugin
                .options(&p.action, &p.field, &p.settings, host)
                .await
                .map_err(|e| RpcError { code: code::FAILED, message: format!("{e:#}") })?;
            Ok(serde_json::to_value(items).unwrap_or_else(|_| json!([])))
        }
        method::SHUTDOWN => {
            plugin.shutdown(host).await;
            Ok(json!({}))
        }
        other => Err(RpcError { code: code::METHOD_NOT_FOUND, message: format!("no method {other:?}") }),
    }
}

async fn notification<P: Plugin>(plugin: &mut P, host: &Host, method: &str, params: Json) {
    if method == method::BINDING_ADDED {
        match serde_json::from_value::<protocol::BindingAddedParams>(params) {
            Ok(p) => {
                let b = Binding { id: p.binding, action: p.action, control: p.control, settings: p.settings };
                plugin.binding_added(b, host).await;
            }
            Err(e) => eprintln!("lighthouse-plugin: bad binding.added: {e}"),
        }
        return;
    }
    if method == method::SELECT {
        match serde_json::from_value::<protocol::SelectParams>(params) {
            Ok(p) => plugin.select(&p.binding, &p.value, host).await,
            Err(e) => eprintln!("lighthouse-plugin: bad select: {e}"),
        }
        return;
    }
    let known = [method::BINDING_REMOVED, method::BINDING_VISIBLE, method::BINDING_HIDDEN, method::PRESS, method::RELEASE];
    if !known.contains(&method) {
        return; // newer hosts may send more
    }
    let binding = match serde_json::from_value::<protocol::BindingParams>(params) {
        Ok(p) => p.binding,
        Err(e) => {
            eprintln!("lighthouse-plugin: bad {method}: {e}");
            return;
        }
    };
    match method {
        method::BINDING_REMOVED => plugin.binding_removed(&binding, host).await,
        method::BINDING_VISIBLE => plugin.visible(&binding, host).await,
        method::BINDING_HIDDEN => plugin.hidden(&binding, host).await,
        method::PRESS => plugin.press(&binding, host).await,
        method::RELEASE => plugin.release(&binding, host).await,
        _ => {}
    }
}
