//! End-to-end tests of the host with real modules running on the tokio runtime.

use async_trait::async_trait;
use lighthouse_actions::config::Config;
use lighthouse_actions::local::LocalModule;
use lighthouse_actions::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use lighthouse_actions::{ActionModule, Feedback, Host, HostMsg, ModuleCtx, ModuleEvent};
use lighthouse_core::input::{Button, Dial, InputEvent, Light, Rgb};
use lighthouse_core::theme::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

fn d(n: u8) -> Dial {
    Dial::new(n).unwrap()
}

/// Tests mostly use version 2 (pages) configs, which also exercises the upgrade to columns:
/// each page becomes four columns, so binding ids are `c<column>.dial.*` / `c<column>.button.*`.
fn config(json: &str) -> Config {
    Config::parse(json).expect("valid config")
}

/// Apply module events until none arrive for a moment.
async fn settle(host: &mut Host, rx: &mut UnboundedReceiver<ModuleEvent>) {
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
        host.apply(ev);
    }
}

/// A module that records every message, optionally taking a while to handle turns, and
/// reports a value of its own on each turn (like a real integration would).
struct Recorder {
    log: Arc<Mutex<Vec<HostMsg>>>,
    turn_delay: Duration,
}

#[async_trait]
impl ActionModule for Recorder {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            cards: vec![],
            data: vec![],
            id: "rec".into(),
            name: "Recorder".into(),
            version: String::new(),
            settings: vec![],
            actions: vec![
                ActionManifest {
                    id: "dimmer".into(),
                    name: "Dimmer".into(),
                    controls: vec![Slot::Knob],
                    settings: vec![],
                    feedback: FeedbackSpec {
                        value: Some(ValueSpec { min: 0.0, max: 255.0, optimistic: true, per_tick: 5.0, per_tick_setting: None }),
                        label: true,
                        ..Default::default()
                    },
                },
                ActionManifest {
                    id: "button".into(),
                    name: "Button".into(),
                    controls: vec![Slot::Button],
                    settings: vec![],
                    feedback: FeedbackSpec::default(),
                },
            ],
        }
    }

    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()> {
        if let HostMsg::BindingAdded { binding, .. } = &msg {
            ctx.feedback(binding, Feedback { value: Some(100.0), label: Some("Office".into()), ..Default::default() });
        }
        if matches!(msg, HostMsg::Turn { .. }) {
            tokio::time::sleep(self.turn_delay).await;
        }
        self.log.lock().unwrap().push(msg);
        Ok(())
    }
}

fn recorder(turn_delay: Duration) -> (Box<dyn ActionModule>, Arc<Mutex<Vec<HostMsg>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    (Box::new(Recorder { log: log.clone(), turn_delay }), log)
}

#[tokio::test]
async fn local_value_and_toggle_drive_theme_state_and_lights() {
    let cfg = config(
        r##"{ "version": 2, "pages": [{ "name": "Main", "controls": {
            "dial1": { "label": "Music", "turn": { "action": "local.value", "settings": { "initial": 40, "step": 2 } } },
            "mute1": { "press": { "action": "local.toggle", "settings": { "on_colour": "#dc141e", "off_colour": "#00c8ff", "on_text": "MUTED" } } }
        } }] }"##,
    );
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(LocalModule::new())]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    settle(&mut host, &mut rx).await;

    let s = host.theme_state();
    assert_eq!(s["dial1.label"], Value::from("Music"));
    assert_eq!(s["dial1.value"], Value::from(40));
    assert_eq!(s["mute1.active"], Value::from(false));
    assert!(host.lights().contains(&(Light::Mute(d(1)), Rgb(0, 200, 255))));

    // Turn: the host moves the value immediately (optimistic), the module confirms.
    assert!(host.input(InputEvent::DialTurned { dial: d(1), delta: 3 }));
    assert_eq!(host.theme_state()["dial1.value"], Value::from(46));
    settle(&mut host, &mut rx).await;
    assert_eq!(host.theme_state()["dial1.value"], Value::from(46));
    assert_eq!(host.theme_state()["dial1.text"], Value::from("46"));

    // Press mute: no immediate change; the module's feedback lights it red.
    assert!(!host.input(InputEvent::ButtonDown(Button::Mute(d(1)))));
    settle(&mut host, &mut rx).await;
    assert_eq!(host.theme_state()["mute1.active"], Value::from(true));
    assert_eq!(host.theme_state()["mute1.text"], Value::from("MUTED"));
    assert!(host.lights().contains(&(Light::Mute(d(1)), Rgb(220, 20, 30))));

    host.shutdown().await;
}

#[tokio::test]
async fn whole_knob_action_gets_turns_and_presses_and_scales_its_value() {
    let cfg = config(r#"{ "version": 2, "pages": [{ "controls": { "dial2": { "knob": { "action": "rec.dimmer" } } } }] }"#);
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;

    // 100 of 0-255 is 39%; the label comes from feedback when the config has none.
    assert_eq!(host.theme_state()["dial2.value"], Value::from(39));
    assert_eq!(host.theme_state()["dial2.label"], Value::from("Office"));

    host.input(InputEvent::DialTurned { dial: d(2), delta: 2 }); // optimistic: 100 + 2*5 = 110
    assert_eq!(host.theme_state()["dial2.value"], Value::from(43));
    host.input(InputEvent::ButtonDown(Button::DialPress(d(2))));
    assert_eq!(host.theme_state()["dial2.pressed"], Value::from(true));
    host.input(InputEvent::ButtonUp(Button::DialPress(d(2))));
    settle(&mut host, &mut rx).await;

    let log = log.lock().unwrap().clone();
    let b = "c1.dial.knob".to_string();
    assert!(log.contains(&HostMsg::Turn { binding: b.clone(), delta: 2 }));
    assert!(log.contains(&HostMsg::Press { binding: b.clone() }));
    assert!(log.contains(&HostMsg::Release { binding: b.clone() }));
    host.shutdown().await;
}

#[tokio::test]
async fn turns_combine_while_a_module_is_busy() {
    let cfg = config(r#"{ "version": 2, "pages": [{ "controls": { "dial1": { "knob": { "action": "rec.dimmer" } } } }] }"#);
    let (rec, log) = recorder(Duration::from_millis(100));
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;

    // Ten quick ticks while the module takes 100 ms per turn.
    for _ in 0..10 {
        host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;

    let turns: Vec<i32> = log
        .lock()
        .unwrap()
        .iter()
        .filter_map(|m| if let HostMsg::Turn { delta, .. } = m { Some(*delta) } else { None })
        .collect();
    assert_eq!(turns.iter().sum::<i32>(), 10, "no movement lost: {turns:?}");
    assert!(turns.len() <= 3, "turns should have been combined, got {turns:?}");
    host.shutdown().await;
}

#[tokio::test]
async fn globals_apply_on_every_page_unless_overridden_and_page_buttons_navigate() {
    let cfg = config(
        r#"{ "version": 2,
             "global": { "mix": { "press": { "action": "local.toggle" } }, "mute4": { "press": { "action": "rec.button" } } },
             "pages": [
               { "name": "One", "controls": {} },
               { "name": "Two", "controls": { "mute4": { "press": { "action": "local.toggle" } } } }
             ] }"#,
    );
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(LocalModule::new()), rec]).unwrap();
    settle(&mut host, &mut rx).await;

    assert_eq!(host.theme_state()["col1.group"], Value::from("One"));
    assert!(host.lights().contains(&(Light::PageLeft, Rgb::OFF)), "can't go left from page 1");
    assert!(host.lights().iter().any(|&(l, c)| l == Light::PageRight && c != Rgb::OFF));

    host.input(InputEvent::ButtonDown(Button::Mute(d(4)))); // global rec.button on page 1
    assert!(host.input(InputEvent::ButtonDown(Button::PageRight)));
    assert_eq!(host.theme_state()["col1.group"], Value::from("Two"));
    assert!(!host.input(InputEvent::ButtonDown(Button::PageRight)), "already on the last page");

    host.input(InputEvent::ButtonDown(Button::Mute(d(4)))); // page 2 overrides with local.toggle
    host.input(InputEvent::ButtonDown(Button::Mix)); // global local.toggle on page 2
    settle(&mut host, &mut rx).await;
    assert_eq!(host.theme_state()["mute4.active"], Value::from(true));
    assert_eq!(host.theme_state()["mix.active"], Value::from(true));

    let presses = log.lock().unwrap().iter().filter(|m| matches!(m, HostMsg::Press { .. })).count();
    assert_eq!(presses, 1, "rec.button only received the page-1 press");

    // Mix is global, so its state carries back to page 1.
    host.input(InputEvent::ButtonDown(Button::PageLeft));
    assert_eq!(host.theme_state()["mix.active"], Value::from(true));
    host.shutdown().await;
}

#[tokio::test]
async fn bad_bindings_are_reported_and_skipped() {
    let cfg = config(
        r#"{ "version": 2, "pages": [{ "controls": {
            "dial1": { "turn": { "action": "nope.thing" } },
            "dial2": { "turn": { "action": "local.missing" } },
            "dial3": { "turn": { "action": "local.toggle" } },
            "dial4": { "turn": { "action": "local.value" } } } }] }"#,
    );
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(LocalModule::new())]).unwrap();
    settle(&mut host, &mut rx).await;
    let problems = host.problems().join("\n");
    assert!(problems.contains("c0.dial.turn: no module \"nope\""), "{problems}");
    assert!(problems.contains("c1.dial.turn: module \"local\" has no action \"missing\""), "{problems}");
    assert!(problems.contains("c2.dial.turn: local.toggle can't be bound as KnobTurn"), "{problems}");
    assert_eq!(host.problems().len(), 3);
    assert_eq!(host.theme_state()["dial4.value"], Value::from(50), "the good binding still works");
    assert_eq!(host.theme_state()["dial1.bound"], Value::from(false));
    host.shutdown().await;
}

#[tokio::test]
async fn visibility_follows_pages() {
    let cfg = config(
        r#"{ "version": 2, "pages": [
            { "controls": { "dial1": { "knob": { "action": "rec.dimmer" } } } },
            { "controls": {} } ] }"#,
    );
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    host.input(InputEvent::ButtonDown(Button::PageRight));
    settle(&mut host, &mut rx).await;
    let b = "c0.dial.knob".to_string();
    let log = log.lock().unwrap().clone();
    let visible = log.iter().position(|m| *m == HostMsg::Visible { binding: b.clone() });
    let hidden = log.iter().position(|m| *m == HostMsg::Hidden { binding: b.clone() });
    assert!(visible.is_some() && hidden.is_some() && visible < hidden, "{log:?}");
    host.shutdown().await;
}

// ---------- alternate layer (lighthouse.alt) ----------

fn alt_config() -> Config {
    config(
        r##"{ "version": 2,
             "global": { "mix": { "press": { "action": "lighthouse.alt" } } },
             "pages": [
               { "name": "One", "controls": {
                   "dial1": { "knob": { "action": "rec.dimmer" },
                              "alt": { "label": "Desk lamp", "knob": { "action": "rec.dimmer" } } },
                   "dial2": { "turn": { "action": "local.value" } },
                   "mute1": { "press": { "action": "rec.button" },
                              "alt": { "press": { "action": "local.toggle", "settings": { "on_colour": "#00ff00" } } } } } },
               { "name": "Two", "controls": {} }
             ] }"##,
    )
}

fn turns_for(log: &Arc<Mutex<Vec<HostMsg>>>, binding: &str) -> i32 {
    log.lock()
        .unwrap()
        .iter()
        .filter_map(|m| match m {
            HostMsg::Turn { binding: b, delta } if b == binding => Some(*delta),
            _ => None,
        })
        .sum()
}

#[tokio::test]
async fn holding_alt_routes_to_alternate_bindings() {
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&alt_config(), vec![Box::new(LocalModule::new()), rec]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    settle(&mut host, &mut rx).await;

    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
    assert!(host.input(InputEvent::ButtonDown(Button::Mix)), "showing the alt layer changes the display");
    assert!(host.alt_held());
    host.input(InputEvent::DialTurned { dial: d(1), delta: 2 });
    host.input(InputEvent::DialTurned { dial: d(2), delta: 5 }); // no alt for dial2: nothing happens
    host.input(InputEvent::ButtonDown(Button::PageRight)); // no navigation while alt is held
    assert_eq!(host.offset(), 0);
    assert!(host.input(InputEvent::ButtonUp(Button::Mix)), "hiding the alt layer changes the display");
    assert!(!host.alt_held());
    host.input(InputEvent::DialTurned { dial: d(1), delta: 3 });
    settle(&mut host, &mut rx).await;

    assert_eq!(turns_for(&log, "c0.dial.knob"), 4, "normal layer got the turns outside alt");
    assert_eq!(turns_for(&log, "c0.dial.alt.knob"), 2, "alt layer got the turn while held");
    assert_eq!(host.theme_state()["dial2.value"], Value::from(50), "dial2 ignored the turn during alt");
    host.shutdown().await;
}

#[tokio::test]
async fn release_goes_to_the_binding_that_got_the_press() {
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&alt_config(), vec![Box::new(LocalModule::new()), rec]).unwrap();

    // Press mute1 normally, then hold Alt, then release mute1: the release must go to the
    // normal binding (rec.button), not the alt one.
    host.input(InputEvent::ButtonDown(Button::Mute(d(1))));
    host.input(InputEvent::ButtonDown(Button::Mix));
    host.input(InputEvent::ButtonUp(Button::Mute(d(1))));
    // And the reverse: press during alt, let go of Alt first, then release.
    host.input(InputEvent::ButtonDown(Button::DialPress(d(1))));
    host.input(InputEvent::ButtonUp(Button::Mix));
    host.input(InputEvent::ButtonUp(Button::DialPress(d(1))));
    settle(&mut host, &mut rx).await;

    let log = log.lock().unwrap().clone();
    let presses: Vec<_> = log.iter().filter(|m| matches!(m, HostMsg::Press { .. } | HostMsg::Release { .. })).cloned().collect();
    assert_eq!(
        presses,
        vec![
            HostMsg::Press { binding: "c0.button.press".into() },
            HostMsg::Release { binding: "c0.button.press".into() },
            HostMsg::Press { binding: "c0.dial.alt.knob".into() },
            HostMsg::Release { binding: "c0.dial.alt.knob".into() },
        ]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn alt_layer_is_described_for_themes_and_lights() {
    let (rec, _log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&alt_config(), vec![Box::new(LocalModule::new()), rec]).unwrap();
    settle(&mut host, &mut rx).await;

    let s = host.theme_state();
    assert_eq!(s["alt.held"], Value::from(false));
    assert_eq!(s["mix.is_alt"], Value::from(true));
    assert_eq!(s["dial1.alt.bound"], Value::from(true));
    assert_eq!(s["dial1.alt.label"], Value::from("Desk lamp"), "config label wins");
    assert_eq!(s["mute1.alt.label"], Value::from("Toggle"), "falls back to the action's name");
    assert_eq!(s["dial2.alt.bound"], Value::from(false));
    assert_eq!(s["dial2.alt.label"], Value::from(""));
    assert!(host.lights().contains(&(Light::Mix, Rgb(50, 45, 70))), "alt button is dim until held");

    host.input(InputEvent::ButtonDown(Button::Mix));
    settle(&mut host, &mut rx).await;
    assert_eq!(host.theme_state()["alt.held"], Value::from(true));
    let lights = host.lights();
    assert!(lights.contains(&(Light::Mix, Rgb(255, 140, 26))), "alt button lit while held");
    assert!(lights.contains(&(Light::Mute(d(1)), Rgb(120, 110, 160))), "mute1 has an alternate available");
    assert!(lights.contains(&(Light::Mute(d(2)), Rgb::OFF)), "no alternate: unlit");
    assert!(lights.contains(&(Light::PageRight, Rgb::OFF)), "no page navigation during alt");

    // Pressing mute1 during alt toggles its alternate on, which reports its on colour.
    host.input(InputEvent::ButtonDown(Button::Mute(d(1))));
    host.input(InputEvent::ButtonUp(Button::Mute(d(1))));
    settle(&mut host, &mut rx).await;
    assert!(host.lights().contains(&(Light::Mute(d(1)), Rgb(0, 255, 0))), "alt binding's own colour once on");
    host.input(InputEvent::ButtonUp(Button::Mix));
    assert!(host.lights().contains(&(Light::Mute(d(1)), Rgb(50, 45, 70))), "back to the normal binding after alt");
    host.shutdown().await;
}

#[tokio::test]
async fn alt_cannot_be_its_own_alternate() {
    let cfg = config(
        r#"{ "version": 2, "pages": [{ "controls": {
            "mute1": { "alt": { "press": { "action": "lighthouse.alt" } } },
            "dial1": { "turn": { "action": "lighthouse.alt" } },
            "mute2": { "press": { "action": "lighthouse.nope" } } } }] }"#,
    );
    let (host, _rx) = Host::start(&cfg, vec![]).unwrap();
    let p = host.problems().join("\n");
    assert!(p.contains("c0.button.alt.press: lighthouse.alt can't be an alternate action itself"), "{p}");
    assert!(p.contains("c0.dial.turn: lighthouse.alt can't be bound as KnobTurn"), "{p}");
    assert!(p.contains("c1.button.press: the host has no action \"nope\""), "{p}");
    assert_eq!(host.problems().len(), 3);
    assert!(host.manifests().iter().any(|m| m.id == "lighthouse" && m.action("alt").is_some()));
    host.shutdown().await;
}

// ---------- screen actions (lighthouse.screen_brightness / lighthouse.screen) ----------

#[tokio::test]
async fn screen_actions_queue_device_commands_and_report_state() {
    use lighthouse_actions::DeviceCommand;
    let cfg = config(
        r#"{ "version": 3, "device": { "brightness": 40 },
             "global": { "mix": { "press": { "action": "lighthouse.alt" } } },
             "columns": [
               { "dial": { "knob": { "action": "lighthouse.screen_brightness", "settings": { "step": 10 } } },
                 "button": { "press": { "action": "lighthouse.screen" } } },
               { "button": { "alt": { "press": { "action": "lighthouse.screen" } } } } ] }"#,
    );
    let (mut host, _rx) = Host::start(&cfg, vec![]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    let s = host.theme_state();
    assert_eq!(s["dial1.value"], Value::from(40));
    assert_eq!(s["dial1.text"], Value::from("40%"));
    assert_eq!(s["mute1.active"], Value::from(true), "screen starts on");

    assert!(host.input(InputEvent::DialTurned { dial: d(1), delta: 2 }));
    assert_eq!(host.take_device_commands(), vec![DeviceCommand::Brightness(60)]);
    assert_eq!(host.theme_state()["dial1.value"], Value::from(60));
    host.input(InputEvent::DialTurned { dial: d(1), delta: -20 });
    assert_eq!(host.take_device_commands(), vec![DeviceCommand::Brightness(1)], "clamped to 1, never 0");

    // Whole-knob press turns the screen off; the button binding shows it too.
    host.input(InputEvent::ButtonDown(Button::DialPress(d(1))));
    host.input(InputEvent::ButtonUp(Button::DialPress(d(1))));
    assert_eq!(host.take_device_commands(), vec![DeviceCommand::Screen(false)]);
    assert!(!host.screen_on());
    assert_eq!(host.theme_state()["dial1.text"], Value::from("Off"));
    assert_eq!(host.theme_state()["mute1.text"], Value::from("Off"));

    // While it's off, any input only turns it back on, like waking from the idle timer.
    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
    assert_eq!(host.take_device_commands(), vec![DeviceCommand::Screen(true)]);
    assert_eq!(host.theme_state()["dial1.text"], Value::from("1%"), "the turn that woke it changed nothing");

    // The button toggles; a page button while it's off wakes it without turning the page.
    host.input(InputEvent::ButtonDown(Button::Mute(d(1))));
    host.input(InputEvent::ButtonUp(Button::Mute(d(1))));
    assert!(host.input(InputEvent::ButtonDown(Button::PageRight)));
    host.input(InputEvent::ButtonUp(Button::PageRight));
    assert_eq!(host.take_device_commands(), vec![DeviceCommand::Screen(false), DeviceCommand::Screen(true)]);
    assert_eq!(host.offset(), 0, "the press that woke it didn't navigate");

    // It works as an alternate too.
    host.input(InputEvent::ButtonDown(Button::Mix));
    host.input(InputEvent::ButtonDown(Button::Mute(d(2))));
    host.input(InputEvent::ButtonUp(Button::Mute(d(2))));
    host.input(InputEvent::ButtonUp(Button::Mix));
    assert_eq!(host.take_device_commands(), vec![DeviceCommand::Screen(false)]);
    assert_eq!(host.theme_state()["mute2.alt.label"], Value::from("Screen"));
    host.shutdown().await;
}

// ---------- power requests from modules (wake / keep_awake) ----------

/// Pressing its button toggles a keep-awake request; releasing it asks to wake the device.
struct Caffeine {
    held: bool,
}

#[async_trait]
impl ActionModule for Caffeine {
    fn manifest(&self) -> ModuleManifest {
        ModuleManifest {
            cards: vec![],
            data: vec![],
            id: "caffeine".into(),
            name: "Caffeine".into(),
            version: String::new(),
            settings: vec![],
            actions: vec![ActionManifest {
                id: "hold".into(),
                name: "Hold".into(),
                controls: vec![Slot::Button],
                settings: vec![],
                feedback: FeedbackSpec::default(),
            }],
        }
    }

    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()> {
        match msg {
            HostMsg::Press { .. } => {
                self.held = !self.held;
                ctx.keep_awake("watching", self.held);
            }
            HostMsg::Release { .. } => ctx.wake(),
            _ => {}
        }
        Ok(())
    }
}

#[tokio::test]
async fn modules_can_keep_the_device_awake_and_wake_it() {
    let cfg = config(r#"{ "version": 2, "pages": [{ "controls": { "mute1": { "press": { "action": "caffeine.hold" } } } }] }"#);
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(Caffeine { held: false })]).unwrap();
    assert!(!host.keep_awake());
    assert!(!host.take_wake_request());

    host.input(InputEvent::ButtonDown(Button::Mute(d(1))));
    host.input(InputEvent::ButtonUp(Button::Mute(d(1))));
    settle(&mut host, &mut rx).await;
    assert!(host.keep_awake(), "held after the first press");
    assert!(host.take_wake_request(), "release asked to wake");
    assert!(!host.take_wake_request(), "a wake request is taken once");

    host.input(InputEvent::ButtonDown(Button::Mute(d(1))));
    settle(&mut host, &mut rx).await;
    assert!(!host.keep_awake(), "released after the second press");
    host.shutdown().await;
}

// ---------- columns: window, scrolling, groups ----------

#[tokio::test]
async fn columns_scroll_by_page_or_by_one_and_report_groups() {
    let cfg = config(
        r#"{ "version": 3,
             "global": { "page_left":  { "alt": { "press": { "action": "lighthouse.column_prev" } } },
                         "page_right": { "alt": { "press": { "action": "lighthouse.column_next" } } },
                         "mix": { "press": { "action": "lighthouse.alt" } } },
             "columns": [
               { "group": "Desk", "dial": { "label": "A" } },
               { "group": "Desk", "dial": { "label": "B" } },
               { "group": "Media", "dial": { "label": "C" } },
               { "dial": { "label": "D", "turn": { "action": "lighthouse.scroll_columns" } } },
               { "dial": { "label": "E" } },
               { "group": "Media", "dial": { "label": "F" } } ] }"#,
    );
    let (mut host, _rx) = Host::start(&cfg, vec![]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    let s = host.theme_state();
    assert_eq!(s["view.count"], Value::from(6));
    assert_eq!((s["view.first"].clone(), s["view.last"].clone()), (Value::from(1), Value::from(4)));
    assert_eq!(s["dial1.label"], Value::from("A"));
    assert_eq!(s["col1.group"], Value::from("Desk"));
    assert_eq!((s["col1.group_start"].clone(), s["col1.group_end"].clone()), (Value::from(true), Value::from(false)));
    assert_eq!((s["col2.group_start"].clone(), s["col2.group_end"].clone()), (Value::from(false), Value::from(true)), "Desk spans 1-2");
    assert_eq!((s["col3.group_start"].clone(), s["col3.group_end"].clone()), (Value::from(true), Value::from(true)));
    assert_eq!(s["col4.grouped"], Value::from(false), "ungrouped: no heading");
    assert!(host.lights().contains(&(Light::PageLeft, Rgb::OFF)));

    // Unbound page buttons move by four; the last window may be partly empty.
    assert!(host.input(InputEvent::ButtonDown(Button::PageRight)));
    host.input(InputEvent::ButtonUp(Button::PageRight));
    let s = host.theme_state();
    assert_eq!(host.offset(), 4);
    assert_eq!(s["dial1.label"], Value::from("E"));
    assert_eq!(s["col3.exists"], Value::from(false));
    assert_eq!(s["dial3.label"], Value::from("Knob 3"), "empty slot shows the default");
    assert!(!host.input(InputEvent::ButtonDown(Button::PageRight)), "already at the end");
    host.input(InputEvent::ButtonUp(Button::PageRight));

    // Alt + page button nudges by one.
    host.input(InputEvent::ButtonDown(Button::Mix));
    assert!(host.input(InputEvent::ButtonDown(Button::PageLeft)));
    host.input(InputEvent::ButtonUp(Button::PageLeft));
    host.input(InputEvent::ButtonUp(Button::Mix));
    assert_eq!(host.offset(), 3);
    let s = host.theme_state();
    assert_eq!(s["dial1.label"], Value::from("D"));
    assert_eq!(s["col1.group_start"], Value::from(false), "D is ungrouped");
    assert_eq!((s["col3.group_start"].clone(), s["col3.group_end"].clone()), (Value::from(true), Value::from(true)), "F's run starts in view");

    // The scroll knob (on column D, now in slot 1) scrolls by its delta, clamped.
    host.input(InputEvent::DialTurned { dial: d(1), delta: -2 });
    assert_eq!(host.offset(), 1);
    assert!(host.scroll_to(99));
    assert_eq!(host.offset(), 4, "clamped to the last page");
    host.shutdown().await;
}

/// The labels in the four places.
fn labels(host: &Host) -> [String; 4] {
    let s = host.theme_state();
    [1, 2, 3, 4].map(|n| s[&format!("dial{n}.label")].display())
}

fn click(host: &mut Host, b: Button) {
    host.input(InputEvent::ButtonDown(b));
    host.input(InputEvent::ButtonUp(b));
}

#[tokio::test]
async fn a_pinned_column_stays_while_the_others_scroll() {
    let cfg = config(
        r#"{ "version": 3, "columns": [
            { "group": "X", "dial": { "label": "A" } }, { "dial": { "label": "B" } }, { "dial": { "label": "C" } },
            { "dial": { "label": "D" } }, { "dial": { "label": "E" } },
            { "pin": 2, "group": "X", "dial": { "label": "P", "knob": { "action": "rec.dimmer" } } },
            { "dial": { "label": "G" } } ] }"#,
    );
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    assert_eq!(labels(&host), ["A", "P", "B", "C"]);
    let s = host.theme_state();
    assert_eq!((&s["col1.pinned"], &s["col2.pinned"], &s["col2.index"]), (&Value::from(false), &Value::from(true), &Value::from(6)));
    assert_eq!((&s["col1.group_start"], &s["col1.group_end"], &s["col2.group_end"]), (&Value::from(true), &Value::from(false), &Value::from(true)));
    assert_eq!((&s["view.first"], &s["view.last"], &s["view.pages"]), (&Value::from(1), &Value::from(3), &Value::from(2)));

    // A page is now three columns.
    click(&mut host, Button::PageRight);
    assert_eq!((host.offset(), labels(&host)), (3, ["D", "P", "E", "G"].map(String::from)));
    assert_eq!(host.theme_state()["view.last"], Value::from(7));
    assert!(host.lights().contains(&(Light::PageRight, Rgb::OFF)), "nothing further");
    host.input(InputEvent::DialTurned { dial: d(2), delta: 3 });
    settle(&mut host, &mut rx).await;
    assert_eq!(turns_for(&log, "c5.dial.knob"), 3);
    assert!(!log.lock().unwrap().iter().any(|m| matches!(m, HostMsg::Hidden { .. })), "it never left the screen");
    host.shutdown().await;
}

#[tokio::test]
async fn cards_dont_run_under_a_pinned_column() {
    let text = |w: u8| format!(r#"{{ "type": "text", "w": {w}, "h": 1 }}"#);
    let cfg = config(&format!(
        r#"{{ "version": 3, "columns": [
            {{ "cards": [{}] }}, {{ "cards": [] }}, {{ "cards": [] }},
            {{ "pin": 2, "cards": [{}] }}, {{ "cards": [] }}, {{ "cards": [] }} ] }}"#,
        text(6),
        text(4)
    ));
    let (mut host, _rx) = Host::start(&cfg, vec![]).unwrap();
    assert_eq!(host.problems(), ["column 4, card 1: runs on past a pinned column; cut to fit"]);
    let spans = |host: &Host| {
        let s = host.theme_state();
        let n = match s["cards.count"] { Value::Number(n) => n as usize, _ => 0 };
        (1..=n).map(|i| (s[&format!("card{i}.x")].display(), s[&format!("card{i}.w")].display())).collect::<Vec<_>>()
    };
    let at = |x: &str, w: &str| (x.to_string(), w.to_string());
    // Columns 1, pinned, 2, 3: the card shows over 2 and 3, its widest part.
    assert_eq!(spans(&host), [at("4", "4"), at("2", "2")]);
    // 2, pinned, 3, 5: one column on either side; it takes the first, and may start off the screen.
    host.scroll_to(1);
    assert_eq!(spans(&host), [at("-2", "4"), at("2", "2")]);
    // 3, pinned, 5, 6.
    host.scroll_to(2);
    assert_eq!(spans(&host), [at("-4", "6"), at("2", "2")]);
    host.scroll_to(3);
    assert_eq!(spans(&host), [at("2", "2")]);
    host.shutdown().await;
}

#[tokio::test]
async fn pinned_alternates_stay_on_their_control() {
    let cfg = config(
        r#"{ "version": 3,
            "global": { "mix": { "press": { "action": "lighthouse.alt" } } },
            "pinned_alt": { "dial1": { "label": "Same", "knob": { "action": "rec.dimmer" } }, "dial4": { "knob": { "action": "rec.dimmer" } },
                            "button2": { "press": { "action": "rec.button" } } },
            "columns": [
              { "dial": { "alt": { "knob": { "action": "rec.dimmer" } } } },
              { "button": { "press": { "action": "lighthouse.alt" } } }, {}, {},
              { "dial": { "knob": { "action": "rec.dimmer" }, "alt": { "knob": { "action": "rec.dimmer" } } } },
              { "dial": { "alt": { "knob": { "action": "rec.dimmer" } } } } ] }"#,
    );
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    assert_eq!(host.theme_state()["dial1.alt.label"], Value::from("Same"));
    assert_eq!(host.theme_state()["mute2.alt.bound"], Value::from(false), "the hold button has no alternate");

    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 }); // column 1 has no normal binding
    host.input(InputEvent::ButtonDown(Button::Mix));
    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
    host.scroll_to(4);
    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
    host.input(InputEvent::DialTurned { dial: d(2), delta: 5 }); // not pinned: the column's own
    host.input(InputEvent::DialTurned { dial: d(4), delta: 7 }); // no column there at all
    click(&mut host, Button::Mute(d(2)));
    host.input(InputEvent::ButtonUp(Button::Mix));
    host.input(InputEvent::DialTurned { dial: d(1), delta: 9 });
    settle(&mut host, &mut rx).await;
    assert_eq!(turns_for(&log, "p0.dial.alt.knob"), 2);
    assert_eq!(turns_for(&log, "p3.dial.alt.knob"), 7);
    assert_eq!(turns_for(&log, "c5.dial.alt.knob"), 5);
    assert_eq!(turns_for(&log, "c4.dial.knob"), 9);
    assert_eq!(turns_for(&log, "c0.dial.alt.knob") + turns_for(&log, "c4.dial.alt.knob"), 0, "covered by the pinned one");
    assert!(log.lock().unwrap().contains(&HostMsg::Press { binding: "p1.button.alt.press".into() }));
    host.shutdown().await;
}

// ---------- cards ----------

#[tokio::test]
async fn cards_are_placed_across_columns_and_show_their_controls() {
    let cfg = config(
        r##"{ "version": 3, "columns": [
            { "group": "Desk",
              "dial": { "label": "Music", "turn": { "action": "local.value", "settings": { "initial": 40 } } },
              "button": { "press": { "action": "local.toggle", "settings": { "on_colour": "#dc141e" } } },
              "cards": [
                { "type": "knob", "w": 2, "h": 2 },
                { "type": "button", "y": 2, "w": 1, "h": 1 },
                { "type": "text", "x": 1, "y": 2, "w": 3, "h": 2, "settings": { "text": "Hi" } } ] },
            { "cards": [ { "type": "clock", "x": 0, "y": 0, "w": 2, "h": 1 },
                         { "type": "ring", "x": 1, "y": 2, "w": 1, "h": 1 },
                         { "type": "nope", "y": 1, "w": 1, "h": 1 } ] },
            {},
            { "cards": [ { "type": "ring", "w": 2, "h": 4, "shows": { "control": "dial", "column": 1 } } ] },
            { "cards": [ { "type": "knob", "x": 1, "w": 4, "h": 1 } ] }
        ] }"##,
    );
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(LocalModule::new())]).unwrap();
    settle(&mut host, &mut rx).await;
    let problems = host.problems().join("\n");
    assert!(problems.contains("column 2, card 2: overlaps"), "{problems}");
    assert!(problems.contains("column 2, card 3: unknown card type"), "{problems}");
    assert!(problems.contains("column 5, card 1: runs past the last column"), "{problems}");
    assert_eq!(host.problems().len(), 3, "{problems}");

    let s = host.theme_state();
    // Column 1's knob, button and text card, column 2's clock, column 3's default ring, and
    // column 4's ring showing column 1's knob. Column 5 is off screen.
    assert_eq!(s["cards.count"], Value::from(6));
    assert_eq!(s["card1.type"], Value::from("knob"));
    assert_eq!(s["card1.label"], Value::from("Music"));
    assert_eq!(s["card1.value"], Value::from(40));
    assert_eq!(s["card1.tall"], Value::from(false), "column 1 is grouped");
    assert_eq!(s["card2.type"], Value::from("button"));
    assert_eq!(s["card2.label"], Value::from("Button 1"));
    let text = (3, "text");
    assert_eq!(s[&format!("card{}.type", text.0)], Value::from(text.1));
    assert_eq!(s["card3.settings.text"], Value::from("Hi"));
    assert_eq!(s["card3.settings.size"], Value::from("medium"), "type defaults fill in");
    assert_eq!((&s["card3.col0"], &s["card3.half0"], &s["card3.col1"], &s["card3.half1"]),
        (&Value::from(0), &Value::from(1), &Value::from(1), &Value::from(1)));
    assert_eq!(s["card3.has_control"], Value::from(false));
    assert_eq!(s["card4.type"], Value::from("clock"));
    assert!(matches!(&s["card4.time"], Value::Text(t) if t.len() == 5), "{:?}", s["card4.time"]);
    assert_eq!(s["card4.tall"], Value::from(true));
    assert_eq!(s["card5.type"], Value::from("ring"), "column 3 gets the default");
    assert_eq!(s["card5.label"], Value::from("Knob 3"));
    assert_eq!(s["card6.label"], Value::from("Music"), "shows column 1's knob");
    assert_eq!(s["card6.tone"], Value::from(1), "in column 1's colour");

    // The toggle lights column 1's button: its card shows the light's colour, and the
    // knob cards for column 1 aren't muted (a toggle isn't a mute).
    host.input(InputEvent::ButtonDown(Button::Mute(d(1))));
    settle(&mut host, &mut rx).await;
    let s = host.theme_state();
    assert_eq!(s["card2.colour"], Value::from("#dc141e"));
    assert_eq!(s["card2.active"], Value::from(true));

    // Scrolled one column right: column 1's cards are gone, the text card starts off the
    // left edge, and column 5's card appears, cut to fit.
    host.scroll_to(1);
    let s = host.theme_state();
    assert_eq!(s["cards.count"], Value::from(5));
    assert_eq!(s["card1.type"], Value::from("text"));
    assert_eq!((&s["card1.x"], &s["card1.col0"], &s["card1.half0"]), (&Value::from(-1), &Value::from(-1), &Value::from(1)));
    assert_eq!(s["card5.type"], Value::from("knob"));
    assert_eq!(s["card5.w"], Value::from(1));
    host.shutdown().await;
}

#[tokio::test]
async fn a_card_keeps_the_control_it_shows_visible() {
    let cfg = config(
        r#"{ "version": 3, "columns": [
            { "dial": { "knob": { "action": "rec.dimmer" } }, "cards": [] },
            {}, {}, {},
            { "cards": [ { "type": "ring", "w": 2, "h": 4, "shows": { "control": "dial", "column": 1 } } ] },
            {}, {}, { "cards": [] } ] }"#,
    );
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;
    let b = "c0.dial.knob".to_string();
    // Page 2's card shows column 1's knob, so it stays visible, and its feedback still
    // reaches the screen.
    host.scroll_to(4);
    settle(&mut host, &mut rx).await;
    assert!(!log.lock().unwrap().contains(&HostMsg::Hidden { binding: b.clone() }));
    assert_eq!(host.theme_state()["card1.label"], Value::from("Office"));
    assert!(host.apply(ModuleEvent::Feedback { binding: b.clone(), feedback: Feedback { value: Some(0.0), ..Default::default() } }));
    host.shutdown().await;
}

#[tokio::test]
async fn media_cards_name_their_frames_and_redraw_on_new_ones() {
    let cfg = config(
        r#"{ "version": 3, "columns": [ { "cards": [
            { "type": "media", "w": 2, "h": 2, "settings": { "source": " \"C:\\clips\\cat.gif\" " } },
            { "type": "media", "y": 2, "w": 2, "h": 2 } ] } ] }"#,
    );
    let (mut host, mut rx) = Host::start(&cfg, vec![]).unwrap();
    settle(&mut host, &mut rx).await;
    assert_eq!(host.media_sources(), vec!["\"C:\\clips\\cat.gif\"".to_string()]);
    let key = lighthouse_actions::cards::media_key("C:\\clips\\cat.gif");
    let s = host.theme_state();
    assert_eq!(s["card1.media"], Value::from(format!("lh-media://{key}")));
    assert_eq!(s["card1.media_status"], Value::from("Loading\u{2026}"));
    assert_eq!(s["card2.media"], Value::from(""));
    assert_eq!(s["card2.media_status"], Value::from("Choose a picture or video"));

    // The player announces frames through the host's own channel.
    let frame = |n: u64| ModuleEvent::Data {
        module: "media".into(),
        values: [(format!("{key}.frame"), serde_json::json!(n)), (format!("{key}.status"), serde_json::json!(""))].into_iter().collect(),
    };
    host.event_sender().send(frame(7)).unwrap();
    settle(&mut host, &mut rx).await;
    let s = host.theme_state();
    assert_eq!((&s["card1.frame"], &s["card1.media_status"]), (&Value::from(7), &Value::from("")));
    assert!(!s.contains_key(&format!("data.media.{key}.frame")), "frames stay out of the shared values");
    host.shutdown().await;
}

/// A plugin with a card of its own.
struct Weather;

#[async_trait]
impl ActionModule for Weather {
    fn manifest(&self) -> ModuleManifest {
        serde_json::from_value(serde_json::json!({
            "id": "wx", "name": "Weather", "actions": [],
            "data": [{ "key": "temp", "label": "Temperature", "type": "number" }, { "key": "place", "label": "Place" },
                { "key": "days", "label": "Days", "type": "list" }, { "key": "hours", "label": "Hours", "type": "list" }],
            "cards": [{ "id": "now", "name": "Now", "settings": [{ "key": "wind", "label": "Wind", "type": "checkbox", "default": true }] }]
        }))
        .unwrap()
    }
    async fn start(&mut self, ctx: &ModuleCtx) {
        let values = serde_json::json!({ "temp": 18, "place": null, "hours": null, "days": [{ "name": "Mon", "high": 20 }, { "name": "Tue" }] });
        ctx.data(serde_json::from_value(values).unwrap());
    }
    async fn handle(&mut self, _msg: HostMsg, _ctx: &ModuleCtx) -> anyhow::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn plugins_can_bring_card_types() {
    let cfg = config(
        r#"{ "version": 3, "columns": [ { "cards": [
            { "type": "wx.now", "w": 2, "h": 2 },
            { "type": "wx.other", "y": 2, "w": 1, "h": 1 },
            { "type": "gone.now", "y": 3, "w": 1, "h": 1 } ] } ] }"#,
    );
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(Weather)]).unwrap();
    settle(&mut host, &mut rx).await;
    let s = host.theme_state();
    assert_eq!((&s["cards.count"], &s["card1.type"]), (&Value::from(1), &Value::from("wx.now")));
    assert_eq!(s["card1.settings.wind"], Value::from(true), "defaults from the plugin's form");
    assert_eq!(s["data.wx.temp"], Value::from(18));
    assert_eq!(s["data.wx.place"], Value::from(""), "declared, but there's none");
    assert_eq!(s["data.wx.hours"], Value::Rows(vec![]));
    let Value::Rows(days) = &s["data.wx.days"] else { panic!("{:?}", s["data.wx.days"]) };
    assert_eq!((&days[0]["high"], &days[1]["name"], &days[1]["number"]), (&Value::from(20), &Value::from("Tue"), &Value::from(2)));
    let problems = host.problems().join("\n");
    assert!(problems.contains("unknown card type \"wx.other\"") && problems.contains("\"gone\" isn't installed"), "{problems}");
    let types: Vec<_> = lighthouse_actions::cards::plugin_card_types(&Weather.manifest()).collect();
    assert_eq!((&*types[0].id, types[0].plugin.as_deref()), ("wx.now", Some("Weather")));
    host.shutdown().await;
}

/// A module that publishes values on its own, like a plugin's stats.
struct Publisher;

#[async_trait]
impl ActionModule for Publisher {
    fn manifest(&self) -> ModuleManifest {
        serde_json::from_value(serde_json::json!({
            "id": "pub", "name": "Publisher", "actions": [],
            "data": [
                { "key": "scene", "label": "Scene" },
                { "key": "live", "label": "Live", "type": "bool" },
                { "key": "time", "label": "Time", "type": "duration" },
                { "key": "cpu", "label": "CPU", "type": "number", "unit": "%", "max": 50, "decimals": 1 }
            ]
        }))
        .unwrap()
    }

    async fn start(&mut self, ctx: &ModuleCtx) {
        ctx.data(
            [("scene", serde_json::json!("Gaming")), ("live", serde_json::json!(true)), ("time", serde_json::json!(3725)), ("cpu", serde_json::json!(12.34))]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        );
    }

    async fn handle(&mut self, _msg: HostMsg, _ctx: &ModuleCtx) -> anyhow::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn cards_show_values_modules_publish() {
    let cfg = config(
        r#"{ "version": 3, "columns": [
            { "cards": [
                { "type": "value", "w": 2, "h": 1, "shows": { "data": "pub.scene" } },
                { "type": "meter", "y": 1, "w": 2, "h": 2, "shows": { "data": "pub.cpu" }, "settings": { "label": "Load" } },
                { "type": "status", "y": 3, "w": 1, "h": 1, "shows": { "data": "pub.live" } },
                { "type": "value", "x": 1, "y": 3, "w": 1, "h": 1, "shows": { "data": "pub.time" } } ] },
            { "cards": [
                { "type": "value", "w": 2, "h": 1, "shows": { "data": "pub.nope" } },
                { "type": "value", "y": 1, "w": 2, "h": 1, "shows": { "data": "gone.x" } },
                { "type": "value", "y": 2, "w": 2, "h": 1 } ] }
        ] }"#,
    );
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(Publisher)]).unwrap();
    settle(&mut host, &mut rx).await;
    let problems = host.problems().join("\n");
    assert!(problems.contains("shows pub.nope, which pub doesn't publish"), "{problems}");
    assert!(problems.contains("shows gone.x, but there's no module \"gone\""), "{problems}");

    let s = host.theme_state();
    assert_eq!(s["data.pub.scene"], Value::from("Gaming"), "themes get every value");
    assert_eq!((&s["card1.label"], &s["card1.display"]), (&Value::from("Scene"), &Value::from("Gaming")));
    assert_eq!(s["card1.has_data"], Value::from(true));
    assert_eq!(s["card2.label"], Value::from("Load"), "the label setting wins");
    assert_eq!((&s["card2.display"], &s["card2.unit"], &s["card2.value"]), (&Value::from("12.3"), &Value::from("%"), &Value::from(25)));
    assert_eq!(s["card3.on"], Value::from(true));
    assert_eq!(s["card3.settings.on_text"], Value::from("On"), "status defaults");
    assert_eq!(s["card4.display"], Value::from("1:02:05"));
    assert_eq!((&s["card4.display_chars"], &s["card4.display_fit"]), (&Value::from(7), &Value::from(7)), "one word");
    assert_eq!(s["card2.display_chars"], Value::from(5), "the unit counts: 12.3%");
    assert_eq!(s["card5.available"], Value::from(false));
    assert_eq!(s["card5.display"], Value::from("\u{2013}"), "a dash when there's no value");
    assert_eq!(s["card7.available"], Value::from(false), "nothing chosen yet");

    // A cleared value goes away, and the change redraws.
    let clear = ModuleEvent::Data { module: "pub".into(), values: [("live".to_string(), serde_json::Value::Null)].into_iter().collect() };
    assert!(host.apply(clear.clone()));
    assert!(!host.apply(clear), "no change the second time");
    let s = host.theme_state();
    assert_eq!((&s["card3.on"], &s["card3.available"]), (&Value::from(false), &Value::from(false)));
    host.shutdown().await;
}

#[tokio::test]
async fn the_hold_button_has_no_alternate_actions() {
    let cfg = config(
        r#"{ "version": 2,
            "global": { "mix": { "press": { "action": "lighthouse.alt" },
                                 "alt": { "press": { "action": "local.toggle" } } } },
            "pages": [{ "controls": {} }] }"#,
    );
    let (mut host, _rx) = Host::start(&cfg, vec![Box::new(LocalModule::new())]).unwrap();
    let p = host.problems().join("\n");
    assert!(p.contains("g.mix.alt: the Alternate (hold) button can't have alternate actions"), "{p}");
    // Holding and letting go still works as Alternate.
    host.input(InputEvent::ButtonDown(Button::Mix));
    assert!(host.alt_held());
    host.input(InputEvent::ButtonUp(Button::Mix));
    assert!(!host.alt_held());
    host.shutdown().await;
}

// ---------- lists ----------

/// Offers three scenes; picking one puts it into effect.
struct Scenes {
    log: Arc<Mutex<Vec<HostMsg>>>,
}

fn scenes(selected: &str) -> Feedback {
    serde_json::from_value(serde_json::json!({ "label": "Scenes", "list": {
        "items": [
            { "value": "a", "label": "Starting" }, { "value": "b", "label": "Game" },
            { "value": "b", "label": "Repeated" }, { "value": "c", "label": "Ending" },
        ],
        "selected": selected,
    } }))
    .unwrap()
}

#[async_trait]
impl ActionModule for Scenes {
    fn manifest(&self) -> ModuleManifest {
        serde_json::from_value(serde_json::json!({ "id": "scenes", "name": "Scenes", "actions": [
            { "id": "list", "name": "Scene list", "controls": ["knob"], "feedback": { "list": true } }
        ] }))
        .unwrap()
    }

    async fn handle(&mut self, msg: HostMsg, ctx: &ModuleCtx) -> anyhow::Result<()> {
        match &msg {
            HostMsg::BindingAdded { binding, .. } => ctx.feedback(binding, scenes("a")),
            HostMsg::Select { binding, value } => ctx.feedback(binding, scenes(value)),
            _ => {}
        }
        self.log.lock().unwrap().push(msg);
        Ok(())
    }
}

/// The list card's rows as text: `>` marks the highlight and `*` the item in effect.
fn rows(host: &Host) -> Vec<String> {
    let s = host.theme_state();
    let Value::Rows(rows) = &s["card1.rows"] else { panic!("{:?}", s["card1.rows"]) };
    let mark = |r: &lighthouse_core::theme::State, k: &str, m: &'static str| if r[k] == Value::from(true) { m } else { "" };
    rows.iter().map(|r| format!("{}{}{}", mark(r, "highlighted", ">"), mark(r, "selected", "*"), r["label"].display())).collect()
}

#[tokio::test(start_paused = true)]
async fn lists_scroll_in_the_host_and_send_the_picked_item() {
    let cfg = config(
        r#"{ "version": 3, "columns": [
             { "dial": { "knob": { "action": "scenes.list" } }, "cards": [{ "type": "list", "x": 0, "y": 0, "w": 2, "h": 4 }] },
             { "cards": [{ "type": "list", "x": 0, "y": 0, "w": 2, "h": 4 }] } ] }"#,
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(Scenes { log: log.clone() })]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    assert_eq!(host.theme_state()["card1.message"], Value::from("Nothing to choose from"));
    assert_eq!(host.theme_state()["card2.message"], Value::from("Bind its knob to a list"));
    settle(&mut host, &mut rx).await;
    assert_eq!(rows(&host), [">*Starting", "Game", "Ending"], "starts on the one in effect; repeats are dropped");
    assert_eq!(host.theme_state()["card1.label"], Value::from("Scenes"));

    // Turning moves the highlight at once, and stops at the ends.
    let turn = |delta| InputEvent::DialTurned { dial: d(1), delta };
    let (down, up) = (InputEvent::ButtonDown(Button::DialPress(d(1))), InputEvent::ButtonUp(Button::DialPress(d(1))));
    assert!(host.input(turn(1)));
    assert_eq!(rows(&host), ["*Starting", ">Game", "Ending"]);
    assert_eq!(host.theme_state()["dial1.text"], Value::from("Game"), "other cards show the highlighted item");
    assert_eq!(host.theme_state()["dial1.value"], Value::from(50));
    assert!(host.input(turn(9)));
    assert!(!host.input(turn(1)), "already at the end");

    // Pressing picks it.
    host.input(down);
    host.input(up);
    settle(&mut host, &mut rx).await;
    assert_eq!(rows(&host), ["Starting", "Game", ">*Ending"]);

    // Left alone, the highlight goes back, so a later press can't pick a forgotten item.
    host.input(turn(-2));
    assert_eq!(rows(&host), [">Starting", "Game", "*Ending"]);
    tokio::time::advance(lighthouse_actions::host::HIGHLIGHT_HOLDS).await;
    assert_eq!(rows(&host), ["Starting", "Game", ">*Ending"]);

    // The module heard only what was picked, not the turns or the press.
    let sent: Vec<HostMsg> = log.lock().unwrap().iter().filter(|m| !matches!(m, HostMsg::BindingAdded { .. } | HostMsg::Visible { .. })).cloned().collect();
    assert_eq!(sent, [HostMsg::Select { binding: "c0.dial.knob".into(), value: "c".into() }]);
    host.shutdown().await;
}

// ---------- pressing knobs from their buttons (lighthouse.knob_press) ----------

#[tokio::test(start_paused = true)]
async fn a_button_can_press_its_knobs_action_instead_of_the_knob() {
    let press_knob = r#""button": { "press": { "action": "lighthouse.knob_press" } }"#;
    let cfg = config(&format!(
        r#"{{ "version": 3, "columns": [
             {{ "dial": {{ "label": "Pick", "knob": {{ "action": "scenes.list" }}, "press": {{ "action": "lighthouse.nothing" }} }}, {press_knob} }},
             {{ "dial": {{ "knob": {{ "action": "rec.dimmer" }}, "press": {{ "action": "lighthouse.screen" }} }}, {press_knob} }},
             {{ "dial": {{ "knob": {{ "action": "rec.dimmer" }}, "press": {{ "action": "gone.away" }} }}, {press_knob} }},
             {{ {press_knob} }},
             {{ }},
             {{ "cards": [{{ "type": "button", "x": 0, "y": 0, "w": 2, "h": 1, "shows": {{ "control": "button", "column": 1 }} }}] }} ] }}"#
    ));
    let log = Arc::new(Mutex::new(Vec::new()));
    let (rec, rec_log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![Box::new(Scenes { log: log.clone() }), rec]).unwrap();
    assert_eq!(host.problems().len(), 1, "{:?}", host.problems());
    settle(&mut host, &mut rx).await;
    let text = |host: &Host, k: &str| host.theme_state()[k].display();
    let picked = |log: &Arc<Mutex<Vec<HostMsg>>>| log.lock().unwrap().iter().filter(|m| matches!(m, HostMsg::Select { .. })).count();

    // The knob only scrolls, and pressing it does nothing, so its card doesn't light up either.
    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
    host.input(knob(true));
    assert_eq!(text(&host, "card1.pressed"), "false");
    host.input(knob(false));
    settle(&mut host, &mut rx).await;
    assert_eq!(picked(&log), 0);
    // The button shows what it would pick, under the knob's label, and picks it.
    assert_eq!((text(&host, "mute1.label"), text(&host, "mute1.text"), text(&host, "mute1.active")), ("Pick".into(), "Game".into(), "false".into()));
    click(&mut host, Button::Mute(d(1)));
    settle(&mut host, &mut rx).await;
    assert_eq!((picked(&log), text(&host, "mute1.active")), (1, "true".into()));

    // The knob has another press action; the button still does the whole-knob action's own.
    sent(&rec_log);
    click(&mut host, Button::Mute(d(2)));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&rec_log), ["press c1.dial.knob", "release c1.dial.knob"]);
    click(&mut host, Button::DialPress(d(2)));
    assert!(!host.screen_on());
    click(&mut host, Button::DialPress(d(2)));
    assert!(host.screen_on(), "that press only woke it");

    // A press action that can't be bound does nothing, rather than the whole-knob action's.
    click(&mut host, Button::DialPress(d(3)));
    // Nor does a button do anything under an unbound knob.
    click(&mut host, Button::Mute(d(4)));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&rec_log), Vec::<String>::new());

    // A card showing the button elsewhere shows the knob's action too, and keeps it visible.
    host.scroll_to(2);
    settle(&mut host, &mut rx).await;
    let hidden = |log: &Arc<Mutex<Vec<HostMsg>>>| log.lock().unwrap().iter().any(|m| matches!(m, HostMsg::Hidden { .. }));
    assert!(!hidden(&log));
    assert!((1..=4).any(|n| text(&host, &format!("card{n}.text")) == "Game"));
    host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn pressing_the_knob_from_the_alternate_layer_uses_its_alternate_action() {
    let press_knob = r#"{ "press": { "action": "lighthouse.knob_press" } }"#;
    let cfg = config(&format!(
        r#"{{ "version": 3,
             "global": {{ "mix": {{ "press": {{ "action": "lighthouse.alt" }} }}, "page_left": {press_knob} }},
             "pinned_alt": {{ "dial2": {{ "knob": {{ "action": "rec.dimmer" }} }}, "button2": {press_knob}, "dial3": {{ "knob": {{ "action": "rec.dimmer" }} }} }},
             "columns": [
               {{ "dial": {{ "knob": {{ "action": "rec.dimmer" }}, "alt": {{ "knob": {{ "action": "rec.dimmer" }} }} }}, "button": {{ "press": {{ "action": "lighthouse.knob_press" }}, "alt": {press_knob} }} }},
               {{ }},
               {{ "dial": {{ "alt": {{ "knob": {{ "action": "rec.dimmer" }} }} }}, "button": {{ "alt": {press_knob} }} }} ] }}"#
    ));
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    assert_eq!(host.problems(), ["g.page_left.press: there's no knob above this button to press"]);
    settle(&mut host, &mut rx).await;
    click(&mut host, Button::Mute(d(1)));
    host.input(InputEvent::ButtonDown(Button::Mix));
    for n in 1..=3 {
        click(&mut host, Button::Mute(d(n)));
    }
    settle(&mut host, &mut rx).await;
    let presses: Vec<String> = sent(&log).into_iter().filter(|m| m.starts_with("press")).collect();
    let expected = ["press c0.dial.knob", "press c0.dial.alt.knob", "press p1.dial.alt.knob", "press p2.dial.alt.knob"];
    assert_eq!(presses, expected, "a pinned alternate on the knob comes before its column's own");
    host.shutdown().await;
}

// ---------- selecting cards (lighthouse.card_select) ----------

/// Column 1: the selecting knob's own card and a clock, with nothing to operate. Column 2: a
/// dimmer above its button. Column 3: a knob that only presses. Column 4: unbound. Column 5 is on the next page.
fn card_select_config(alt: bool) -> Config {
    let select = r#"{ "knob": { "action": "lighthouse.card_select", "settings": { "timeout": 5 } } }"#;
    let dial = if alt { format!(r#"{{ "alt": {select} }}"#) } else { select.to_string() };
    config(&format!(
        r#"{{ "version": 3, "global": {{ "mix": {{ "press": {{ "action": "lighthouse.alt" }} }} }}, "columns": [
             {{ "dial": {dial}, "cards": [{{ "type": "ring", "x": 0, "y": 0, "w": 2, "h": 2 }}, {{ "type": "clock", "x": 0, "y": 2, "w": 2, "h": 1 }}] }},
             {{ "dial": {{ "knob": {{ "action": "rec.dimmer" }} }}, "button": {{ "label": "Go", "press": {{ "action": "rec.button" }} }},
                "cards": [{{ "type": "button", "x": 0, "y": 2, "w": 2, "h": 1 }}, {{ "type": "knob", "x": 0, "y": 0, "w": 2, "h": 2 }}] }},
             {{ "dial": {{ "press": {{ "action": "lighthouse.screen" }} }} }},
             {{ }},
             {{ "button": {{ "press": {{ "action": "rec.button" }} }}, "cards": [{{ "type": "button", "x": 0, "y": 0, "w": 1, "h": 1 }}] }} ] }}"#
    ))
}

/// The highlighted card, as `column:type`, with `!` while it's controlled.
fn marked(host: &Host) -> String {
    let s = host.theme_state();
    let Value::Number(n) = s["cards.count"] else { panic!() };
    let is = |i: usize, f: &str| s[&format!("card{i}.{f}")] == Value::from(true);
    let show = |i: usize| {
        let get = |f: &str| s[&format!("card{i}.{f}")].display();
        format!("{}:{}{}", get("column"), get("type"), if is(i, "controlled") { "!" } else { "" })
    };
    (1..=n as usize).filter(|i| is(*i, "highlighted")).map(show).collect::<Vec<_>>().join(" ")
}

fn knob(down: bool) -> InputEvent {
    let b = Button::DialPress(d(1));
    if down { InputEvent::ButtonDown(b) } else { InputEvent::ButtonUp(b) }
}

/// What the module got since the last call, without the setup messages.
fn sent(log: &Arc<Mutex<Vec<HostMsg>>>) -> Vec<String> {
    let name = |m: HostMsg| match m {
        HostMsg::Press { binding } => Some(format!("press {binding}")),
        HostMsg::Release { binding } => Some(format!("release {binding}")),
        HostMsg::Turn { binding, delta } => Some(format!("turn {binding} {delta}")),
        _ => None,
    };
    std::mem::take(&mut *log.lock().unwrap()).into_iter().filter_map(name).collect()
}

const DIMMER: &str = "c1.dial.knob";
const GO: &str = "c1.button.press";

#[tokio::test(start_paused = true)]
async fn a_knob_selects_cards_and_controls_the_one_it_picks() {
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&card_select_config(false), vec![rec]).unwrap();
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    settle(&mut host, &mut rx).await;
    let turn = |delta| InputEvent::DialTurned { dial: d(1), delta };

    // Top to bottom, then the next column, and round again, through every card.
    assert_eq!(marked(&host), "1:ring");
    let around: Vec<String> = (0..6).map(|_| { assert!(host.input(turn(1))); marked(&host) }).collect();
    assert_eq!(around, ["1:clock", "2:knob", "2:button", "3:ring", "4:ring", "1:ring"]);

    // Pressing on a card with nothing to operate does nothing, and turning goes on selecting.
    for (card, name) in [("1:ring", "Select cards"), ("1:clock", "Clock")] {
        assert_eq!((marked(&host).as_str(), &host.theme_state()["dial1.text"]), (card, &Value::from(name)));
        host.input(knob(true));
        assert_eq!((marked(&host).as_str(), host.deadline()), (card, None));
        host.input(knob(false));
        host.input(turn(1));
    }
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), Vec::<String>::new());
    host.input(turn(1));
    assert_eq!(marked(&host), "2:button");
    assert_eq!(host.theme_state()["dial1.text"], Value::from("Go"));

    // A button's card is pressed for as long as the knob is, and stays just selected.
    host.input(knob(true));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), [format!("press {GO}")]);
    host.input(knob(false));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), [format!("release {GO}")]);
    assert_eq!((marked(&host).as_str(), host.deadline()), ("2:button", None));

    // A knob's card is taken over: the press that does it isn't passed on, later input is.
    host.input(turn(-1));
    assert!(host.input(knob(true)));
    host.input(knob(false));
    assert_eq!(marked(&host), "2:knob!");
    host.input(turn(3));
    host.input(knob(true));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), [format!("turn {DIMMER} 3")], "the press waits, in case it's a hold");
    host.input(knob(false));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), [format!("press {DIMMER}"), format!("release {DIMMER}")]);

    // Input keeps it; without any, it ends after the binding's timeout.
    tokio::time::advance(Duration::from_millis(4500)).await;
    host.input(turn(1));
    tokio::time::advance(Duration::from_millis(4500)).await;
    assert!(!host.expire());
    tokio::time::sleep_until(host.deadline().unwrap()).await;
    assert!(host.expire());
    assert_eq!((marked(&host).as_str(), host.deadline()), ("2:knob", None));
    settle(&mut host, &mut rx).await;
    sent(&log);

    // Holding the knob leaves it after a second, without pressing the control.
    host.input(knob(true));
    host.input(knob(false));
    host.input(knob(true));
    tokio::time::advance(Duration::from_millis(900)).await;
    assert!(!host.expire());
    tokio::time::advance(Duration::from_millis(100)).await;
    assert!(host.expire());
    assert_eq!(marked(&host), "2:knob", "while it's still held down");
    host.input(knob(false));
    host.input(turn(1));
    assert_eq!(marked(&host), "2:button", "turning selects again");
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), Vec::<String>::new());

    // Scrolling the knob away leaves it too, though the card is still on screen.
    host.input(turn(-1));
    host.input(knob(true));
    host.input(knob(false));
    host.scroll_to(1);
    assert_eq!((marked(&host).as_str(), host.deadline()), ("", None));
    host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_button_can_press_the_knob_that_selects_cards() {
    let cfg = config(
        r#"{ "version": 3, "columns": [
             { "dial": { "knob": { "action": "lighthouse.card_select" }, "press": { "action": "lighthouse.nothing" } },
               "button": { "press": { "action": "lighthouse.knob_press" } },
               "cards": [{ "type": "button", "x": 0, "y": 0, "w": 2, "h": 1 }] },
             { "dial": { "knob": { "action": "rec.dimmer" } } } ] }"#,
    );
    let (rec, log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&cfg, vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;
    let button = |down| if down { InputEvent::ButtonDown(Button::Mute(d(1))) } else { InputEvent::ButtonUp(Button::Mute(d(1))) };

    // On its own button's card, there's nothing to do (it would press itself).
    assert_eq!(marked(&host), "1:button");
    click(&mut host, Button::Mute(d(1)));
    assert_eq!(marked(&host), "1:button");

    host.input(InputEvent::DialTurned { dial: d(1), delta: 1 });
    host.input(knob(true));
    host.input(knob(false));
    assert_eq!(marked(&host), "2:ring", "the knob's own press does nothing");
    click(&mut host, Button::Mute(d(1)));
    assert_eq!(marked(&host), "2:ring!");
    settle(&mut host, &mut rx).await;
    sent(&log);
    click(&mut host, Button::Mute(d(1)));
    settle(&mut host, &mut rx).await;
    assert_eq!(sent(&log), [format!("press {DIMMER}"), format!("release {DIMMER}")]);

    // Holding the button leaves the card, as holding the knob would.
    host.input(button(true));
    tokio::time::advance(lighthouse_actions::host::CARD_EXIT_HOLD).await;
    assert!(host.expire());
    host.input(button(false));
    settle(&mut host, &mut rx).await;
    assert_eq!((marked(&host).as_str(), sent(&log)), ("2:ring", vec![]));
    host.shutdown().await;
}

#[tokio::test]
async fn a_card_isnt_pressed_by_its_knobs_alternate_action() {
    let (rec, _log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&card_select_config(true), vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;
    // Whether each layer's press shows on the knob's card, and the knob itself.
    let pressed = |host: &Host| {
        let s = host.theme_state();
        let is = |k: &str| s.get(k) == Some(&Value::from(true));
        let cards = s.iter().filter(|(k, v)| k.starts_with("card") && k.ends_with(".pressed") && **v == Value::from(true)).count();
        (cards, is("dial1.pressed"))
    };
    let alt = |down| if down { InputEvent::ButtonDown(Button::Mix) } else { InputEvent::ButtonUp(Button::Mix) };

    host.input(knob(true));
    assert_eq!(pressed(&host), (1, true));
    host.input(alt(true));
    assert_eq!(pressed(&host), (1, true), "the normal control still has the press");
    host.input(knob(false));
    assert_eq!(pressed(&host), (0, false));

    host.input(knob(true));
    assert_eq!(pressed(&host), (0, true));
    host.input(alt(false));
    assert_eq!(pressed(&host), (0, true), "the alternate action still has the press");
    host.input(knob(false));
    host.input(knob(true));
    assert_eq!(pressed(&host), (1, true));
    host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn cards_are_highlighted_only_while_a_knob_can_select_them() {
    let (rec, _log) = recorder(Duration::ZERO);
    let (mut host, mut rx) = Host::start(&card_select_config(true), vec![rec]).unwrap();
    settle(&mut host, &mut rx).await;
    assert_eq!(marked(&host), "");
    host.input(InputEvent::ButtonDown(Button::Mix));
    assert_eq!(marked(&host), "1:ring", "it's this knob's alternate action");
    host.input(InputEvent::ButtonUp(Button::Mix));
    assert_eq!(marked(&host), "");
    host.shutdown().await;
}
