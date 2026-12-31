//! Conformance tests: the daemon's plugin supervisor driving a plugin written with this SDK,
//! over in-memory pipes, through a real `Host`.

use lighthouse_actions::Host;
use lighthouse_actions::ModuleEvent;
use lighthouse_actions::config::Config;
use lighthouse_actions::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use lighthouse_actions::plugin::{Launcher, PluginHandle, Transport};
use lighthouse_core::input::{Button, Dial, InputEvent};
use lighthouse_core::theme::Value;
use lighthouse_plugin::{Binding, Feedback, Host as PluginHost, List, OptionItem, Plugin, async_trait};
use serde_json::{Value as Json, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::BufReader;
use tokio::sync::mpsc::UnboundedReceiver;

/// Counts turns per binding; shows the count as the value and `start` from the settings.
/// Publishes the number of turns so far as `turns`.
#[derive(Default)]
struct Counter {
    start: i64,
    counts: std::collections::HashMap<String, i64>,
    turns: i64,
}

impl Counter {
    fn list(&self, binding: &str, selected: Option<String>, host: &PluginHost) {
        let items = vec![OptionItem::new("1", "One"), OptionItem::new("2", "Two")];
        host.feedback(binding, Feedback { list: Some(List { items, selected }), ..Default::default() });
    }

    fn report(&self, binding: &str, host: &PluginHost) {
        let n = self.counts.get(binding).copied().unwrap_or(self.start);
        host.feedback(binding, Feedback { value: Some(n as f64), text: Some(format!("{n}")), ..Default::default() });
    }
}

#[async_trait]
impl Plugin for Counter {
    async fn initialize(&mut self, settings: Json, host: &PluginHost) -> anyhow::Result<()> {
        self.start = settings.get("start").and_then(|v| v.as_i64()).unwrap_or(0);
        host.status(true, Some("Counting"));
        host.data([("turns", json!(0))]);
        Ok(())
    }
    async fn binding_added(&mut self, b: Binding, host: &PluginHost) {
        if b.action == "pick" {
            self.list(&b.id, None, host);
        } else {
            self.report(&b.id, host);
        }
    }
    async fn select(&mut self, binding: &str, value: &str, host: &PluginHost) {
        self.list(binding, Some(value.into()), host);
    }
    async fn turn(&mut self, binding: &str, delta: i32, host: &PluginHost) {
        *self.counts.entry(binding.into()).or_insert(self.start) += delta as i64;
        self.report(binding, host);
        self.turns += delta.abs() as i64;
        host.data([("turns", json!(self.turns))]);
    }
    async fn press(&mut self, binding: &str, host: &PluginHost) {
        self.counts.insert(binding.into(), 0);
        self.report(binding, host);
    }
    async fn options(&mut self, action: &str, field: &str, _: &Json, _: &PluginHost) -> anyhow::Result<Vec<OptionItem>> {
        Ok(vec![OptionItem::new("a", format!("{action}/{field}")), "b".into()])
    }
}

fn manifest() -> ModuleManifest {
    ModuleManifest {
        cards: vec![],
        data: vec![serde_json::from_value(json!({ "key": "turns", "label": "Turns", "type": "number" })).unwrap()],
        id: "counter".into(),
        name: "Counter".into(),
        version: "1".into(),
        settings: vec![],
        actions: vec![ActionManifest {
            id: "count".into(),
            name: "Count".into(),
            controls: vec![Slot::Knob],
            settings: vec![],
            feedback: FeedbackSpec {
                value: Some(ValueSpec { min: 0.0, max: 100.0, optimistic: false, per_tick: 1.0, per_tick_setting: None }),
                text: true,
                ..Default::default()
            },
        }, ActionManifest {
            id: "pick".into(),
            name: "Pick".into(),
            controls: vec![Slot::Knob],
            settings: vec![],
            feedback: FeedbackSpec { list: true, ..Default::default() },
        }],
    }
}

/// Runs a fresh `Counter` in-process for each launch. The first `dead_launches` launches
/// produce a plugin that exits at once, like one that crashes on start.
struct InProcess {
    launches: AtomicUsize,
    dead_launches: usize,
}

impl Launcher for InProcess {
    fn launch(&self) -> std::io::Result<Transport> {
        let n = self.launches.fetch_add(1, Ordering::SeqCst);
        let (host_side, plugin_side) = tokio::io::duplex(64 * 1024);
        let (plugin_read, plugin_write) = tokio::io::split(plugin_side);
        let (host_read, host_write) = tokio::io::split(host_side);
        if n >= self.dead_launches {
            tokio::spawn(lighthouse_plugin::serve(Counter::default(), BufReader::new(plugin_read), plugin_write));
        }
        // Otherwise both plugin ends drop here: the host sees its output close.
        Ok(Transport { reader: Box::new(BufReader::new(host_read)), writer: Box::new(host_write), child: None })
    }
}

fn launcher(dead_launches: usize) -> Arc<InProcess> {
    Arc::new(InProcess { launches: AtomicUsize::new(0), dead_launches })
}

fn config() -> Config {
    Config::parse(
        r#"{ "version": 3, "columns": [
              { "dial": { "knob": { "action": "counter.count" } } },
              { "dial": { "knob": { "action": "counter.count" } } } ] }"#,
    )
    .unwrap()
}

/// Apply module events until `done` holds (or give up after a few seconds).
async fn until(host: &mut Host, rx: &mut UnboundedReceiver<ModuleEvent>, done: impl Fn(&Host) -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !done(host) {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(ev)) => {
                host.apply(ev);
            }
            _ => panic!("timed out; state: {:?}", host.theme_state().get("dial1.text")),
        }
    }
}

fn text(host: &Host, control: &str) -> String {
    match host.theme_state().get(&format!("{control}.text")) {
        Some(Value::Text(s)) => s.clone(),
        other => format!("{other:?}"),
    }
}

fn turns(host: &Host) -> Option<Value> {
    host.theme_state().get("data.counter.turns").cloned()
}

fn connected(host: &Host) -> bool {
    matches!(host.theme_state().get("module.counter.connected"), Some(Value::Bool(true)))
}

fn turn(n: u8, delta: i32) -> InputEvent {
    InputEvent::DialTurned { dial: Dial::new(n).unwrap(), delta }
}

#[tokio::test]
async fn bindings_turns_and_feedback_flow_through_a_plugin() {
    let plugin = PluginHandle::with_launcher(manifest(), launcher(0), json!({ "start": 10 }));
    let (mut host, mut rx) = Host::start(&config(), vec![plugin.module()]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());

    // Each binding reports its state as soon as it's added; settings reached initialize.
    until(&mut host, &mut rx, |h| text(h, "dial1") == "10" && text(h, "dial2") == "10" && connected(h)).await;

    host.input(turn(1, 3));
    host.input(turn(1, 2));
    until(&mut host, &mut rx, |h| text(h, "dial1") == "15").await;
    assert_eq!(text(&host, "dial2"), "10");
    until(&mut host, &mut rx, |h| turns(h) == Some(Value::from(5))).await;
    assert_eq!(plugin.state().message.as_deref(), Some("Counting"));

    let options = plugin.options("count", "thing", json!({})).await.unwrap();
    assert_eq!(options, json!([{ "value": "a", "label": "count/thing" }, { "value": "b", "label": "b" }]));

    host.shutdown().await;
    plugin.stop().await;
    assert!(!plugin.state().running);
}

#[tokio::test]
async fn a_plugins_list_is_scrolled_and_picked_from() {
    let plugin = PluginHandle::with_launcher(manifest(), launcher(0), json!({}));
    let cfg = Config::parse(r#"{ "version": 3, "columns": [{ "dial": { "knob": { "action": "counter.pick" } } }] }"#).unwrap();
    let (mut host, mut rx) = Host::start(&cfg, vec![plugin.module()]).unwrap();
    until(&mut host, &mut rx, |h| text(h, "dial1") == "One").await;
    host.input(turn(1, 1));
    assert_eq!(text(&host, "dial1"), "Two");
    let active = |h: &Host| h.theme_state()["dial1.active"] == Value::from(true);
    assert!(!active(&host), "highlighted, not picked");
    host.input(InputEvent::ButtonDown(Button::DialPress(Dial::new(1).unwrap())));
    until(&mut host, &mut rx, active).await;
    host.shutdown().await;
    plugin.stop().await;
}

#[tokio::test]
async fn a_new_host_takes_over_without_restarting_the_plugin() {
    let l = launcher(0);
    let plugin = PluginHandle::with_launcher(manifest(), l.clone(), json!({}));
    let (mut old, mut old_rx) = Host::start(&config(), vec![plugin.module()]).unwrap();
    until(&mut old, &mut old_rx, |h| text(h, "dial1") == "0").await;
    old.input(turn(1, 4));
    until(&mut old, &mut old_rx, |h| text(h, "dial1") == "4").await;

    // As when a config is saved: the new host starts, then the old one shuts down.
    let (mut new, mut new_rx) = Host::start(&config(), vec![plugin.module()]).unwrap();
    old.shutdown().await;
    until(&mut new, &mut new_rx, |h| text(h, "dial1") == "4" && connected(h)).await;
    // Its published values came along too.
    until(&mut new, &mut new_rx, |h| turns(h) == Some(Value::from(4))).await;

    // The old host leaving didn't remove the bindings the new one owns.
    new.input(turn(1, 1));
    until(&mut new, &mut new_rx, |h| text(h, "dial1") == "5").await;
    assert_eq!(l.launches.load(Ordering::SeqCst), 1);

    new.shutdown().await;
    plugin.stop().await;
}

#[tokio::test]
async fn a_crashed_plugin_restarts_and_gets_its_bindings_back() {
    let l = launcher(1);
    let plugin = PluginHandle::with_launcher(manifest(), l.clone(), json!({ "start": 7 }));
    let (mut host, mut rx) = Host::start(&config(), vec![plugin.module()]).unwrap();

    // The first launch dies; after a one-second delay the second one gets the bindings.
    until(&mut host, &mut rx, |h| text(h, "dial1") == "7" && connected(h)).await;
    assert_eq!(l.launches.load(Ordering::SeqCst), 2);

    host.input(turn(1, 3));
    until(&mut host, &mut rx, |h| turns(h) == Some(Value::from(3))).await;

    // New settings restart it at once. The old run's values are cleared, then the new run
    // publishes its own.
    plugin.configure(json!({ "start": 2 }));
    until(&mut host, &mut rx, |h| text(h, "dial1") == "2" && turns(h) == Some(Value::from(0))).await;
    assert_eq!(l.launches.load(Ordering::SeqCst), 3);

    host.shutdown().await;
    plugin.stop().await;
}

#[tokio::test]
async fn requests_fail_cleanly_while_the_plugin_is_down() {
    let plugin = PluginHandle::with_launcher(manifest(), launcher(usize::MAX), json!({}));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let err = plugin.options("count", "x", json!({})).await.unwrap_err();
    assert!(err.contains("isn't running"), "{err}");
    assert!(!plugin.state().running);
    plugin.stop().await;
}
