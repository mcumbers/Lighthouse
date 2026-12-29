//! Lighthouse plugin for OBS Studio, over obs-websocket 5 (built into OBS 28 and later).
//!
//! Actions (see plugin.json):
//! - `scene`: switch the program scene; lit while that scene is live.
//! - `scenes`: every scene as a list; turning scrolls it, pressing makes the highlighted one live.
//! - `record`, `stream`: start or stop; red while recording or live.
//! - `volume`: an audio source's fader, like OBS's own mixer; as a whole knob, pressing
//!   mutes. The knob shows the fader position and the level in dB.
//! - `mute`: mute or unmute an audio source; red while muted.
//!
//! Everything follows OBS: changes made in OBS itself show up on the device too.
//!
//! Published values for cards (plugin.json `data`): the current scene, whether streaming and
//! recording are on and for how long, dropped and skipped frames, OBS's CPU use and frame
//! rate. Events update them at once; the timers and stats are polled every second. They're
//! cleared while OBS is offline.

mod obs;

use lighthouse_plugin::{Binding, Colour, Feedback, Host, List, OptionItem, Plugin, async_trait};
use obs::{Event, Obs};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const DEFAULT_URL: &str = "ws://127.0.0.1:4455";
const RED: &str = "#ff2020";
const DIM: &str = "#322d46";
const OFF: &str = "#000000";

#[derive(Debug, Clone, PartialEq)]
enum Act {
    Scene { scene: String },
    Scenes,
    Record,
    Stream,
    Volume { input: String, step: f64 },
    Mute { input: String },
    Unknown,
}

impl Act {
    fn parse(action: &str, settings: &Json) -> Act {
        let s = |k: &str| settings.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        match action {
            "scene" => Act::Scene { scene: s("scene") },
            "scenes" => Act::Scenes,
            "record" => Act::Record,
            "stream" => Act::Stream,
            "volume" => Act::Volume {
                input: s("input"),
                step: settings.get("step").and_then(|v| v.as_f64()).unwrap_or(2.0).clamp(1.0, 20.0),
            },
            "mute" => Act::Mute { input: s("input") },
            _ => Act::Unknown,
        }
    }

    fn input(&self) -> Option<&str> {
        match self {
            Act::Volume { input, .. } | Act::Mute { input } if !input.is_empty() => Some(input),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Audio {
    db: f64,
    muted: bool,
}

/// What the plugin knows about OBS, and what's bound.
#[derive(Default)]
struct State {
    bindings: HashMap<String, Act>,
    connected: bool,
    scene: Option<String>,
    /// Every scene, in the order OBS shows them.
    scenes: Vec<String>,
    recording: bool,
    streaming: bool,
    audio: HashMap<String, Audio>,
    /// Values last sent to Lighthouse, so only changes are sent.
    published: HashMap<String, Json>,
}

impl State {
    fn feedback(&self, act: &Act) -> Feedback {
        let colour = |c: &str| Colour::parse(c);
        let offline = !self.connected;
        match act {
            Act::Scene { scene } => {
                let live = !offline && self.scene.as_deref() == Some(scene.as_str());
                Feedback {
                    label: Some(if scene.is_empty() { "Scene".into() } else { scene.clone() }),
                    text: Some(if offline { "OBS offline" } else if live { "Live" } else { "" }.into()),
                    active: Some(live),
                    ..Default::default()
                }
            }
            Act::Scenes => {
                let items = if offline { Vec::new() } else { self.scenes.iter().map(|s| s.as_str().into()).collect() };
                Feedback {
                    label: Some("Scenes".into()),
                    text: Some(if offline { "OBS offline" } else { "" }.into()),
                    list: Some(List { items, selected: self.scene.clone() }),
                    ..Default::default()
                }
            }
            Act::Record | Act::Stream => {
                let (label, on, on_text, off_text) = match act {
                    Act::Record => ("Record", self.recording, "REC", "Stopped"),
                    _ => ("Stream", self.streaming, "LIVE", "Off air"),
                };
                Feedback {
                    label: Some(label.into()),
                    text: Some(if offline { "OBS offline" } else if on { on_text } else { off_text }.into()),
                    active: Some(!offline && on),
                    colour: colour(if offline { OFF } else if on { RED } else { DIM }),
                    ..Default::default()
                }
            }
            Act::Volume { input, .. } => {
                let mut fb = Feedback { label: Some(input_label(input)), ..Default::default() };
                match self.audio.get(input).filter(|_| !offline) {
                    Some(a) => {
                        fb.value = Some((db_to_fader(a.db) * 100.0).round());
                        fb.text = Some(if a.muted { "Muted".into() } else { db_text(a.db) });
                        fb.active = Some(!a.muted);
                        fb.data.insert("muted".into(), json!(a.muted));
                    }
                    None => {
                        fb.text = Some(if offline { "OBS offline" } else { "No such source" }.into());
                        fb.active = Some(false);
                        fb.data.insert("muted".into(), json!(false));
                    }
                }
                fb
            }
            Act::Mute { input } => {
                let a = self.audio.get(input).filter(|_| !offline);
                let muted = a.is_some_and(|a| a.muted);
                let mut fb = Feedback {
                    label: Some(input_label(input)),
                    text: Some(match a {
                        _ if offline => "OBS offline".into(),
                        None => "No such source".into(),
                        Some(a) if a.muted => "Muted".into(),
                        Some(_) => "Live".into(),
                    }),
                    active: Some(muted),
                    colour: colour(if offline || a.is_none() { OFF } else if muted { RED } else { DIM }),
                    ..Default::default()
                };
                fb.data.insert("muted".into(), json!(muted));
                fb
            }
            Act::Unknown => Feedback { text: Some("Unknown action".into()), ..Default::default() },
        }
    }

    /// Send the values that changed.
    fn publish(&mut self, host: &Host, values: Vec<(&str, Json)>) {
        let changed: Vec<(String, Json)> = values
            .into_iter()
            .filter(|(k, v)| self.published.get(*k) != Some(v))
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        for (k, v) in &changed {
            self.published.insert(k.clone(), v.clone());
        }
        host.data(changed);
    }

    /// The values that follow OBS's events.
    fn publish_state(&mut self, host: &Host) {
        let scene = self.scene.clone().map(Json::from).unwrap_or(Json::Null);
        let values = vec![("scene.current", scene), ("stream.active", json!(self.streaming)), ("record.active", json!(self.recording))];
        self.publish(host, values);
    }

    /// OBS went away: clear everything published.
    fn unpublish(&mut self, host: &Host) {
        host.data(self.published.drain().map(|(k, _)| (k, Json::Null)));
    }

    fn report(&self, host: &Host, filter: impl Fn(&Act) -> bool) {
        for (id, act) in &self.bindings {
            if filter(act) {
                host.feedback(id, self.feedback(act));
            }
        }
    }
}

/// The scene names in a `GetSceneList` reply. OBS lists them bottom first; this is the order
/// its Scenes panel shows.
fn scene_names(reply: &Json) -> Vec<String> {
    reply["scenes"].as_array().into_iter().flatten().rev().filter_map(|s| s["sceneName"].as_str().map(String::from)).collect()
}

/// OBS's durations are in milliseconds.
fn seconds(ms: &Json) -> u64 {
    ms.as_u64().unwrap_or(0) / 1000
}

fn input_label(input: &str) -> String {
    if input.is_empty() { "Audio".into() } else { input.into() }
}

fn db_text(db: f64) -> String {
    if db <= -96.0 { "-inf dB".into() } else { format!("{db:.1} dB") }
}

// OBS's mixer fader ("log" type): 0 dB at the top, -96 dB at the bottom, spaced so the
// fader feels even. The same curve keeps the knob in step with the fader on screen.
const LOG_TOP: f64 = 0.778_151_250_383_643_6; // log10(6)
const LOG_BOTTOM: f64 = 2.008_600_171_761_917_6; // log10(102)

/// Fader position, 0-1, for a level in dB. Above 0 dB shows as the top.
fn db_to_fader(db: f64) -> f64 {
    if db >= 0.0 {
        1.0
    } else if db <= -96.0 {
        0.0
    } else {
        (LOG_BOTTOM - (6.0 - db).log10()) / (LOG_BOTTOM - LOG_TOP)
    }
}

fn fader_to_db(pos: f64) -> f64 {
    if pos >= 1.0 {
        0.0
    } else if pos <= 0.0 {
        -100.0
    } else {
        6.0 - 10f64.powf(LOG_BOTTOM - pos * (LOG_BOTTOM - LOG_TOP))
    }
}

struct ObsPlugin {
    state: Arc<Mutex<State>>,
    obs: Option<Obs>,
    events: Option<JoinHandle<()>>,
    poll: Option<JoinHandle<()>>,
}

impl ObsPlugin {
    fn obs(&self) -> anyhow::Result<&Obs> {
        self.obs.as_ref().ok_or_else(|| anyhow::anyhow!("not started"))
    }

    /// Ask OBS for an input's level and mute state, and remember them.
    async fn fetch_audio(obs: &Obs, state: &Mutex<State>, input: &str) {
        let data = json!({ "inputName": input });
        let (volume, mute) = tokio::join!(obs.request("GetInputVolume", data.clone()), obs.request("GetInputMute", data));
        let mut s = state.lock().unwrap();
        match (volume, mute) {
            (Ok(v), Ok(m)) => {
                let db = v["inputVolumeDb"].as_f64().unwrap_or(-100.0);
                s.audio.insert(input.into(), Audio { db, muted: m["inputMuted"].as_bool().unwrap_or(false) });
            }
            _ => {
                s.audio.remove(input);
            }
        }
    }

    /// Ask OBS for its scenes and which is live, and remember them.
    async fn fetch_scenes(obs: &Obs, state: &Mutex<State>) {
        if let Ok(v) = obs.request("GetSceneList", json!({})).await {
            let mut s = state.lock().unwrap();
            s.scene = v["currentProgramSceneName"].as_str().map(String::from);
            s.scenes = scene_names(&v);
        }
    }

    /// Fetch everything bound actions show, after connecting.
    async fn refresh(obs: &Obs, state: &Mutex<State>, host: &Host) {
        let (_, record, stream) = tokio::join!(
            Self::fetch_scenes(obs, state),
            obs.request("GetRecordStatus", json!({})),
            obs.request("GetStreamStatus", json!({})),
        );
        let inputs: Vec<String> = {
            let mut s = state.lock().unwrap();
            s.recording = record.ok().and_then(|v| v["outputActive"].as_bool()).unwrap_or(false);
            s.streaming = stream.ok().and_then(|v| v["outputActive"].as_bool()).unwrap_or(false);
            let mut inputs: Vec<String> = s.bindings.values().filter_map(|a| a.input().map(String::from)).collect();
            inputs.sort();
            inputs.dedup();
            inputs
        };
        for input in inputs {
            Self::fetch_audio(obs, state, &input).await;
        }
        let mut s = state.lock().unwrap();
        s.report(host, |_| true);
        s.publish_state(host);
    }

    /// Every second while connected: the stream and recording timers and OBS's stats.
    async fn poll(obs: Obs, state: Arc<Mutex<State>>, host: Host) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if !state.lock().unwrap().connected {
                continue;
            }
            let (stats, stream, record) = tokio::join!(
                obs.request("GetStats", json!({})),
                obs.request("GetStreamStatus", json!({})),
                obs.request("GetRecordStatus", json!({})),
            );
            let mut values = Vec::new();
            if let Ok(v) = stats {
                values.push(("stats.cpu", json!(v["cpuUsage"].as_f64().unwrap_or(0.0))));
                values.push(("stats.fps", json!(v["activeFps"].as_f64().unwrap_or(0.0).round())));
                values.push(("stats.render_skipped", json!(v["renderSkippedFrames"].as_u64().unwrap_or(0))));
            }
            if let Ok(v) = stream {
                values.push(("stream.duration", json!(seconds(&v["outputDuration"]))));
                values.push(("stream.dropped", json!(v["outputSkippedFrames"].as_u64().unwrap_or(0))));
            }
            if let Ok(v) = record {
                values.push(("record.duration", json!(seconds(&v["outputDuration"]))));
                values.push(("record.paused", json!(v["outputPaused"].as_bool().unwrap_or(false))));
            }
            let mut s = state.lock().unwrap();
            if s.connected {
                s.publish(&host, values);
            }
        }
    }

    /// Follow the connection and OBS's events.
    async fn follow(mut rx: mpsc::UnboundedReceiver<Event>, obs: Obs, state: Arc<Mutex<State>>, host: Host) {
        let mut last_reason = String::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                Event::Connected { websocket_version } => {
                    eprintln!("connected to OBS (obs-websocket {websocket_version})");
                    last_reason.clear();
                    state.lock().unwrap().connected = true;
                    host.status(true, Some(&format!("Connected (obs-websocket {websocket_version})")));
                    Self::refresh(&obs, &state, &host).await;
                }
                Event::Disconnected { reason } => {
                    let was = std::mem::replace(&mut state.lock().unwrap().connected, false);
                    if reason != last_reason {
                        eprintln!("{reason}");
                        host.status(false, Some(&reason));
                        last_reason = reason;
                    }
                    if was {
                        let mut s = state.lock().unwrap();
                        s.report(&host, |_| true);
                        s.unpublish(&host);
                    }
                }
                // Scenes were added, removed, reordered or renamed: read them again.
                Event::Obs { kind, .. } if matches!(kind.as_str(), "SceneListChanged" | "SceneNameChanged" | "CurrentSceneCollectionChanged") => {
                    Self::fetch_scenes(&obs, &state).await;
                    let mut s = state.lock().unwrap();
                    s.report(&host, |a| matches!(a, Act::Scene { .. } | Act::Scenes));
                    s.publish_state(&host);
                }
                Event::Obs { kind, data } => {
                    let s = &mut *state.lock().unwrap();
                    let name = data["inputName"].as_str().unwrap_or_default().to_string();
                    match kind.as_str() {
                        "CurrentProgramSceneChanged" => {
                            s.scene = data["sceneName"].as_str().map(String::from);
                            s.report(&host, |a| matches!(a, Act::Scene { .. } | Act::Scenes));
                            s.publish_state(&host);
                        }
                        "RecordStateChanged" => {
                            s.recording = data["outputActive"].as_bool().unwrap_or(false);
                            s.report(&host, |a| *a == Act::Record);
                            let paused = data["outputState"].as_str() == Some("OBS_WEBSOCKET_OUTPUT_PAUSED");
                            s.publish(&host, vec![("record.paused", json!(paused))]);
                            s.publish_state(&host);
                        }
                        "StreamStateChanged" => {
                            s.streaming = data["outputActive"].as_bool().unwrap_or(false);
                            s.report(&host, |a| *a == Act::Stream);
                            s.publish_state(&host);
                        }
                        "InputVolumeChanged" => {
                            if let Some(a) = s.audio.get_mut(&name) {
                                a.db = data["inputVolumeDb"].as_f64().unwrap_or(a.db);
                                s.report(&host, |a| a.input() == Some(name.as_str()));
                            }
                        }
                        "InputMuteStateChanged" => {
                            if let Some(a) = s.audio.get_mut(&name) {
                                a.muted = data["inputMuted"].as_bool().unwrap_or(a.muted);
                                s.report(&host, |a| a.input() == Some(name.as_str()));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

#[async_trait]
impl Plugin for ObsPlugin {
    async fn initialize(&mut self, settings: Json, host: &Host) -> anyhow::Result<()> {
        let url = settings["url"].as_str().map(str::trim).filter(|u| !u.is_empty()).unwrap_or(DEFAULT_URL).to_string();
        let password = settings["password"].as_str().map(String::from);
        let (tx, rx) = mpsc::unbounded_channel();
        let obs = Obs::start(url.clone(), password, tx);
        host.status(false, Some(&format!("Connecting to {url}")));
        self.events = Some(tokio::spawn(Self::follow(rx, obs.clone(), self.state.clone(), host.clone())));
        self.poll = Some(tokio::spawn(Self::poll(obs.clone(), self.state.clone(), host.clone())));
        self.obs = Some(obs);
        Ok(())
    }

    async fn binding_added(&mut self, b: Binding, host: &Host) {
        let act = Act::parse(&b.action, &b.settings);
        let (connected, needs_audio) = {
            let mut s = self.state.lock().unwrap();
            let needs = act.input().filter(|i| !s.audio.contains_key(*i)).map(String::from);
            s.bindings.insert(b.id.clone(), act.clone());
            (s.connected, needs)
        };
        if let (true, Some(input), Ok(obs)) = (connected, needs_audio, self.obs()) {
            Self::fetch_audio(obs, &self.state, &input).await;
        }
        let s = self.state.lock().unwrap();
        host.feedback(&b.id, s.feedback(&act));
    }

    async fn binding_removed(&mut self, binding: &str, _host: &Host) {
        self.state.lock().unwrap().bindings.remove(binding);
    }

    async fn press(&mut self, binding: &str, host: &Host) {
        let Some(act) = self.state.lock().unwrap().bindings.get(binding).cloned() else { return };
        let Ok(obs) = self.obs() else { return };
        let result = match &act {
            Act::Scene { scene } if !scene.is_empty() => obs.request("SetCurrentProgramScene", json!({ "sceneName": scene })).await,
            Act::Record => obs.request("ToggleRecord", json!({})).await,
            Act::Stream => obs.request("ToggleStream", json!({})).await,
            Act::Volume { input, .. } | Act::Mute { input } if !input.is_empty() => {
                obs.request("ToggleInputMute", json!({ "inputName": input })).await
            }
            _ => return,
        };
        if let Err(e) = result {
            eprintln!("{binding}: {e}");
            // Show the real state again (e.g. after an optimistic change).
            let s = self.state.lock().unwrap();
            host.feedback(binding, s.feedback(&act));
        }
    }

    async fn select(&mut self, binding: &str, value: &str, _host: &Host) {
        // OBS's scene change event reports the list again with the new scene live.
        let Ok(obs) = self.obs() else { return };
        if let Err(e) = obs.request("SetCurrentProgramScene", json!({ "sceneName": value })).await {
            eprintln!("{binding}: {e}");
        }
    }

    async fn turn(&mut self, binding: &str, delta: i32, host: &Host) {
        let (input, step, current) = {
            let s = self.state.lock().unwrap();
            let Some(Act::Volume { input, step }) = s.bindings.get(binding) else { return };
            let Some(a) = s.audio.get(input).filter(|_| s.connected) else {
                host.feedback(binding, s.feedback(&Act::Volume { input: input.clone(), step: *step }));
                return;
            };
            (input.clone(), *step, *a)
        };
        let pos = (db_to_fader(current.db) + delta as f64 * step / 100.0).clamp(0.0, 1.0);
        let db = fader_to_db(pos);
        let Ok(obs) = self.obs() else { return };
        match obs.request("SetInputVolume", json!({ "inputName": input, "inputVolumeDb": db })).await {
            Ok(_) => {
                let mut s = self.state.lock().unwrap();
                if let Some(a) = s.audio.get_mut(&input) {
                    a.db = db;
                }
                s.report(host, |a| a.input() == Some(input.as_str()));
            }
            Err(e) => {
                eprintln!("{binding}: {e}");
                let s = self.state.lock().unwrap();
                s.report(host, |a| a.input() == Some(input.as_str()));
            }
        }
    }

    async fn options(&mut self, action: &str, field: &str, _settings: &Json, _host: &Host) -> anyhow::Result<Vec<OptionItem>> {
        let obs = self.obs()?;
        let fail = |e: String| anyhow::anyhow!(e);
        match (action, field) {
            ("scene", "scene") => {
                let v = obs.request("GetSceneList", json!({})).await.map_err(fail)?;
                Ok(scene_names(&v).into_iter().map(OptionItem::from).collect())
            }
            ("volume" | "mute", "input") => {
                let v = obs.request("GetInputList", json!({})).await.map_err(fail)?;
                let names: Vec<String> =
                    v["inputs"].as_array().into_iter().flatten().filter_map(|i| i["inputName"].as_str().map(String::from)).collect();
                // Only inputs with audio answer a volume request.
                let mut out = Vec::new();
                for name in names {
                    if obs.request("GetInputVolume", json!({ "inputName": name })).await.is_ok() {
                        out.push(OptionItem::from(name));
                    }
                }
                Ok(out)
            }
            _ => Ok(Vec::new()),
        }
    }

    async fn shutdown(&mut self, _host: &Host) {
        self.obs = None; // closes the connection
        for t in [self.events.take(), self.poll.take()].into_iter().flatten() {
            t.abort();
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let plugin = ObsPlugin { state: Default::default(), obs: None, events: None, poll: None };
    lighthouse_plugin::run(plugin).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_matches_obs_and_round_trips() {
        assert_eq!(db_to_fader(0.0), 1.0);
        assert_eq!(db_to_fader(-96.0), 0.0);
        assert_eq!(db_to_fader(6.0), 1.0);
        for pos in [0.1, 0.25, 0.5, 0.75, 0.9] {
            assert!((db_to_fader(fader_to_db(pos)) - pos).abs() < 1e-9);
        }
        // Rises steadily from the bottom to the top.
        let steps: Vec<f64> = (0..=20).map(|i| fader_to_db(i as f64 / 20.0)).collect();
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
    }

    #[test]
    fn scene_list_follows_obs() {
        let reply = json!({ "currentProgramSceneName": "Game", "scenes": [{ "sceneName": "End" }, { "sceneName": "Game" }, { "sceneName": "Start" }] });
        let mut s = State { connected: true, scene: Some("Game".into()), scenes: scene_names(&reply), ..Default::default() };
        let list = s.feedback(&Act::Scenes).list.unwrap();
        assert_eq!(list.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Start", "Game", "End"], "as OBS shows them");
        assert_eq!(list.selected.as_deref(), Some("Game"));

        s.connected = false;
        let fb = s.feedback(&Act::Scenes);
        assert!(fb.list.unwrap().items.is_empty(), "nothing to pick while OBS is away");
        assert_eq!(fb.text.as_deref(), Some("OBS offline"));
    }

    #[test]
    fn feedback_shows_obs_state() {
        let mut s = State { connected: true, scene: Some("Game".into()), recording: true, ..Default::default() };
        let scene = s.feedback(&Act::Scene { scene: "Game".into() });
        assert_eq!((scene.active, scene.text.as_deref()), (Some(true), Some("Live")));
        assert_eq!(s.feedback(&Act::Scene { scene: "Chat".into() }).active, Some(false));
        let rec = s.feedback(&Act::Record);
        assert_eq!(rec.colour, Colour::parse(RED));
        assert_eq!(rec.text.as_deref(), Some("REC"));

        s.audio.insert("Mic".into(), Audio { db: 0.0, muted: true });
        let vol = s.feedback(&Act::Volume { input: "Mic".into(), step: 2.0 });
        assert_eq!(vol.value, Some(100.0));
        assert_eq!(vol.text.as_deref(), Some("Muted"));
        assert_eq!(vol.data["muted"], json!(true));

        s.connected = false;
        assert_eq!(s.feedback(&Act::Record).text.as_deref(), Some("OBS offline"));
        assert_eq!(s.feedback(&Act::Mute { input: "Mic".into() }).colour, Colour::parse(OFF));
    }
}
