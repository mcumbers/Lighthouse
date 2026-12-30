//! Mackie Control mode: Lighthouse acts as a Mackie Control surface, so a DAW drives the Mix
//! Create the way it would a motorised mixer.
//!
//! - [`protocol`]: the messages (handshake, display text, faders, meters, lights, colours).
//! - [`surface`]: what the DAW has said about each of the eight strips.
//! - [`Link`]: the MIDI ports to and from the DAW. It lives as long as Mackie mode is on, so
//!   saving a config (which restarts the host) keeps the connection and what the DAW said.
//! - [`MackieModule`]: the `mackie` action module each host gets. Its actions drive a strip:
//!   `volume` (knob turn: the strip's fader), `solo` and `mute` (presses), and `bank_left` /
//!   `bank_right` (paging). Feedback carries the strip's name, fader, meter, record arm, solo,
//!   mute and colour for the screen.
//! - [`mackie_config`]: the fixed layout Mackie mode uses: four columns, each a knob (turn:
//!   volume, press: solo), a button (mute) and one channel card; Mix is the Alternate (hold)
//!   button.
//!
//! **Paging.** The DAW sends eight strips; the screen shows four of them, strips 1-4 or 5-8.
//! Page right first moves the screen to strips 5-8, and after that asks the DAW to move its
//! tracks by four (page left mirrors it). DAWs stop moving once the last track is on strip 8,
//! and strips 5-8 then show the last four tracks, so every track can be reached.
//!
//! **Ports.** On macOS and Linux, leaving a port setting empty creates a virtual port called
//! "Lighthouse MCU" the DAW can pick. Windows has no virtual ports for apps, so there each
//! setting names an existing port (loopMIDI or Windows MIDI Services), matched by part of
//! its name. The DAW's output goes to our input and our output to the DAW's input, so on
//! Windows that's two loopback ports.

pub mod protocol;
pub mod surface;

use async_trait::async_trait;
use lighthouse_actions::config::{BindingConfig, Card, Column, Config, ControlConfig};
use lighthouse_actions::manifest::{ActionManifest, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use lighthouse_actions::{ActionModule, BindingId, Colour, Feedback, HostMsg, ModuleCtx};
use lighthouse_core::input::Rgb;
use protocol::{STRIPS, note};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use surface::Surface;
use tracing::{info, warn};

pub const MODULE: &str = "mackie";
/// Columns Mackie mode shows: the first four of the DAW's eight strips.
pub const COLUMNS: usize = 4;
/// The virtual ports' name on macOS and Linux.
pub const VIRTUAL_PORT: &str = "Lighthouse MCU";
/// How far one knob tick moves a fader, in percent.
const STEP: f64 = 1.5;
/// A fader is let go (touch off) this long after the last turn.
const TOUCH_HOLD: Duration = Duration::from_millis(500);
/// The display (names, and other strips' value text) is held this long after the last turn:
/// DAWs keep showing the value over it for a while after the fader is let go (Logic:
/// "Volume" and a blank, a couple of seconds).
const NAME_HOLD: Duration = Duration::from_secs(4);
const RETRY: Duration = Duration::from_secs(3);

const RED: Rgb = Rgb(230, 30, 40);
const UNLIT: Rgb = Rgb(60, 55, 80);
const NAV: Rgb = Rgb(180, 170, 220);

/// Which MIDI ports to use (the config's `mackie` section). Empty: the virtual
/// "Lighthouse MCU" ports on macOS and Linux; on Windows, nothing (they must be chosen).
pub use lighthouse_actions::config::MackieSettings as Ports;

/// The fixed config for Mackie mode, keeping `base`'s device and module settings.
pub fn mackie_config(base: &Config) -> Config {
    let binding = |action: &str, strip: usize| BindingConfig { action: format!("{MODULE}.{action}"), settings: json!({ "strip": strip }) };
    let global = |action: &str| ControlConfig { press: Some(BindingConfig { action: action.into(), settings: json!({}) }), ..Default::default() };
    let columns = (0..COLUMNS)
        .map(|i| Column {
            pin: None,
            group: None,
            dial: Some(ControlConfig { turn: Some(binding("volume", i)), press: Some(binding("solo", i)), ..Default::default() }),
            button: Some(ControlConfig { press: Some(binding("mute", i)), ..Default::default() }),
            cards: Some(vec![Card { kind: "channel".into(), x: 0, y: 0, w: 2, h: 4, shows: None, settings: json!({}) }]),
        })
        .collect();
    Config {
        pinned_alt: Default::default(),
        version: base.version,
        mode: base.mode,
        mackie: base.mackie.clone(),
        device: base.device.clone(),
        theme: base.theme.clone(),
        check_for_updates: base.check_for_updates,
        disabled_plugins: base.disabled_plugins.clone(),
        global: [
            ("mix".to_string(), global("lighthouse.alt")),
            ("page_left".to_string(), global(&format!("{MODULE}.bank_left"))),
            ("page_right".to_string(), global(&format!("{MODULE}.bank_right"))),
        ]
        .into_iter()
        .collect(),
        columns,
        macros: base.macros.clone(),
        modules: base.modules.clone(),
    }
}

/// The MIDI ports available: (inputs, outputs).
pub fn port_names() -> (Vec<String>, Vec<String>) {
    let inputs = midir::MidiInput::new("Lighthouse").map(|i| i.ports().iter().filter_map(|p| i.port_name(p).ok()).collect()).unwrap_or_default();
    let outputs = midir::MidiOutput::new("Lighthouse").map(|o| o.ports().iter().filter_map(|p| o.port_name(p).ok()).collect()).unwrap_or_default();
    (inputs, outputs)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Volume,
    Solo,
    Mute,
    BankLeft,
    BankRight,
}

struct Attached {
    owner: u64,
    ctx: ModuleCtx,
    bindings: HashMap<BindingId, (Role, usize)>,
}

/// Where messages to the DAW go: a MIDI port, or a capture in tests.
trait Output: Send {
    fn send(&mut self, msg: &[u8]) -> Result<(), String>;
}

impl Output for midir::MidiOutputConnection {
    fn send(&mut self, msg: &[u8]) -> Result<(), String> {
        midir::MidiOutputConnection::send(self, msg).map_err(|e| e.to_string())
    }
}

/// Collects what's sent, for [`Link::simulated`].
struct Capture(Arc<Mutex<Vec<Vec<u8>>>>);

impl Output for Capture {
    fn send(&mut self, msg: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().push(msg.to_vec());
        Ok(())
    }
}

#[derive(Default)]
struct Inner {
    ports: Ports,
    surface: Mutex<Surface>,
    out: Mutex<Option<Box<dyn Output>>>,
    /// A simulated DAW: no ports are opened.
    simulated: bool,
    input: Mutex<Option<midir::MidiInputConnection<()>>>,
    host: Mutex<Option<Attached>>,
    /// (connected, message) for the settings UI.
    state: Mutex<(bool, String)>,
    /// When each strip's fader was last turned, while it's touched.
    touched: Mutex<[Option<Instant>; STRIPS]>,
    /// The last knob turn, while the display is held.
    names_held_since: Mutex<Option<Instant>>,
    /// The first strip on screen: 0 (strips 1-4) or 4 (strips 5-8).
    first: std::sync::atomic::AtomicUsize,
    next_owner: AtomicU64,
}

/// The connection to the DAW. Dropping it closes the ports.
pub struct Link {
    inner: Arc<Inner>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
        self.inner.close();
    }
}

impl Link {
    /// Open the ports (retrying until they exist) and keep the strips up to date.
    pub fn start(ports: Ports) -> Link {
        let inner = Arc::new(Inner { ports, ..Default::default() });
        *inner.state.lock().unwrap() = (false, "Opening the MIDI ports".into());
        let task = tokio::spawn(run(Arc::downgrade(&inner)));
        Link { inner, task }
    }

    pub fn ports(&self) -> &Ports {
        &self.inner.ports
    }

    /// Whether the DAW is talking, and a short message for the settings UI.
    pub fn state(&self) -> (bool, String) {
        self.inner.state.lock().unwrap().clone()
    }

    /// A link with no MIDI ports, for tests: [`Link::from_daw`] plays the DAW's part, and
    /// [`Link::sent`] returns what was sent to it.
    pub fn simulated() -> (Link, SimulatedDaw) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let inner = Arc::new(Inner { simulated: true, ..Default::default() });
        *inner.out.lock().unwrap() = Some(Box::new(Capture(sent.clone())));
        *inner.state.lock().unwrap() = (false, "Simulated".into());
        let task = tokio::spawn(run(Arc::downgrade(&inner)));
        let daw = SimulatedDaw { inner: Arc::downgrade(&inner), sent };
        (Link { inner, task }, daw)
    }

    /// The `mackie` module for a new host.
    pub fn module(&self) -> Box<dyn ActionModule> {
        let owner = self.inner.next_owner.fetch_add(1, Ordering::Relaxed) + 1;
        Box::new(MackieModule { link: self.inner.clone(), owner })
    }
}

/// The DAW's side of a [`Link::simulated`] link.
pub struct SimulatedDaw {
    inner: Weak<Inner>,
    sent: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl SimulatedDaw {
    /// A message from the DAW.
    pub fn send(&self, msg: &[u8]) {
        if let Some(inner) = self.inner.upgrade() {
            inner.receive(msg);
        }
    }

    /// Everything sent to the DAW since the last call.
    pub fn received(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

/// How often meters are animated (and the rest below checked): about 30 times a second.
const FRAME: Duration = Duration::from_millis(33);

/// Every frame: open the ports if they aren't, let meters fall and ease the shown ones
/// towards their levels, let go of faders.
async fn run(inner: Weak<Inner>) {
    let mut tick = tokio::time::interval(FRAME);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_try: Option<Instant> = None;
    let mut last = Instant::now();
    loop {
        tick.tick().await;
        let Some(inner) = inner.upgrade() else { return };
        let now = Instant::now();
        // A late tick (a busy or sleeping machine) shouldn't make the meters lurch.
        let dt = now.duration_since(last).as_secs_f32().min(0.1);
        last = now;
        let open = inner.simulated || inner.out.lock().unwrap().is_some() && inner.input.lock().unwrap().is_some();
        if !open && last_try.is_none_or(|t| now.duration_since(t) >= RETRY) {
            last_try = Some(now);
            inner.open();
        }
        let changed = {
            let mut surface = inner.surface.lock().unwrap();
            surface.decay(now);
            surface.animate(dt)
        };
        inner.release_touches(now);
        if changed != 0 {
            inner.report(changed);
        }
    }
}

impl Inner {
    fn set_state(&self, connected: bool, message: impl Into<String>) {
        let message = message.into();
        let mut state = self.state.lock().unwrap();
        if *state != (connected, message.clone()) {
            *state = (connected, message.clone());
            if let Some(a) = self.host.lock().unwrap().as_ref() {
                a.ctx.status(connected, Some(message));
            }
        }
    }

    fn open(self: &Arc<Self>) {
        match open_ports(&self.ports, Arc::downgrade(self)) {
            Ok((input, out, names)) => {
                info!("mackie: listening on {}, sending to {}", names.0, names.1);
                *self.input.lock().unwrap() = Some(input);
                *self.out.lock().unwrap() = Some(Box::new(out));
                self.surface.lock().unwrap().reset();
                self.first.store(0, Ordering::Relaxed);
                self.set_state(false, format!("Waiting for the DAW (in: {}, out: {})", names.0, names.1));
                self.report(0xFF);
            }
            Err(e) => {
                let first = self.state.lock().unwrap().1 != e;
                if first {
                    warn!("mackie: {e}");
                }
                self.set_state(false, e);
            }
        }
    }

    fn close(&self) {
        self.input.lock().unwrap().take();
        self.out.lock().unwrap().take();
    }

    fn send(&self, msg: &[u8]) {
        let mut out = self.out.lock().unwrap();
        if let Some(conn) = out.as_mut()
            && let Err(e) = conn.send(msg)
        {
            // The ticker reopens both ports. (Not the input here: this may be its own thread.)
            warn!("mackie: sending to the DAW failed ({e}); reopening the ports");
            out.take();
        }
    }

    /// A message from the DAW (on the MIDI input thread).
    fn receive(&self, msg: &[u8]) {
        let r = self.surface.lock().unwrap().receive(msg, Instant::now());
        for reply in &r.reply {
            self.send(reply);
        }
        if r.first {
            info!("mackie: the DAW is talking");
            self.set_state(true, "Connected to the DAW");
            self.report(0xFF);
        } else if r.changed != 0 {
            self.report(r.changed);
        }
    }

    fn release_touches(&self, now: Instant) {
        let mut touched = self.touched.lock().unwrap();
        for (strip, t) in touched.iter_mut().enumerate() {
            if t.is_some_and(|t| now.duration_since(t) >= TOUCH_HOLD) {
                *t = None;
                self.send(&protocol::button(note::FADER_TOUCH + strip as u8, false));
            }
        }
        drop(touched);
        // Long after the last turn: take in the names the DAW sent meanwhile.
        let mut held = self.names_held_since.lock().unwrap();
        if held.is_some_and(|t| now.duration_since(t) >= NAME_HOLD) {
            *held = None;
            drop(held);
            let changed = self.surface.lock().unwrap().release();
            if changed != 0 {
                self.report(changed);
            }
        }
    }

    /// Turn a strip's fader: touch it (DAWs record automation only while touched), move it.
    fn turn(&self, strip: usize, delta: i32) {
        let value = {
            let mut surface = self.surface.lock().unwrap();
            // While a fader is touched and for a while after, DAWs (Logic especially) write
            // its value over the track names and the neighbours' value text.
            surface.hold(strip);
            *self.names_held_since.lock().unwrap() = Some(Instant::now());
            let current = surface.strips[strip].fader as f64;
            let next = (current + delta as f64 * STEP / 100.0 * protocol::FADER_MAX as f64).round().clamp(0.0, protocol::FADER_MAX as f64) as u16;
            surface.set_fader(strip, next);
            next
        };
        let was_touched = self.touched.lock().unwrap()[strip].replace(Instant::now()).is_some();
        if !was_touched {
            self.send(&protocol::button(note::FADER_TOUCH + strip as u8, true));
        }
        self.send(&protocol::fader(strip, value));
        self.report(1 << strip);
    }

    /// The DAW strip a column shows.
    fn strip(&self, column: usize) -> usize {
        (column + self.first.load(Ordering::Relaxed)).min(STRIPS - 1)
    }

    /// Push the feedback for strips in `mask` to the current host.
    fn report(&self, mask: u8) {
        let host = self.host.lock().unwrap();
        let Some(a) = host.as_ref() else { return };
        let surface = self.surface.lock().unwrap();
        for (binding, (role, column)) in &a.bindings {
            let global = matches!(role, Role::BankLeft | Role::BankRight);
            let strip = self.strip(*column);
            if global && mask == 0xFF || !global && mask & (1 << strip) != 0 {
                a.ctx.feedback(binding, feedback(*role, &surface, strip));
            }
        }
    }

    /// Page left or right: across the DAW's eight strips first, then the DAW's tracks.
    fn page(&self, right: bool) {
        let first = self.first.load(Ordering::Relaxed);
        match (right, first) {
            (true, 0) | (false, COLUMNS) => {
                self.first.store(if right { COLUMNS } else { 0 }, Ordering::Relaxed);
                self.report(0xFF);
            }
            _ => {
                let n = if right { note::CHANNEL_RIGHT } else { note::CHANNEL_LEFT };
                for _ in 0..COLUMNS {
                    self.send(&protocol::button(n, true));
                    self.send(&protocol::button(n, false));
                }
            }
        }
    }
}

/// What a binding shows.
fn feedback(role: Role, surface: &Surface, strip: usize) -> Feedback {
    let s = &surface.strips[strip];
    let colour = |rgb: Rgb| Some(Colour(rgb));
    match role {
        Role::Volume => {
            let mut fb = Feedback {
                value: Some(s.fader_percent()),
                label: Some(s.name.clone()),
                text: Some(if s.text.is_empty() { format!("{:.0}%", s.fader_percent()) } else { s.text.clone() }),
                active: Some(!s.mute),
                ..Default::default()
            };
            let hex = s.colour.map(|(r, g, b)| format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or_default();
            for (k, v) in [
                ("meter", json!(s.meter_shown())),
                ("clip", json!(s.clip)),
                ("rec", json!(s.rec)),
                ("solo", json!(s.solo)),
                ("muted", json!(s.mute)),
                ("select", json!(s.select)),
                ("coloured", json!(s.colour.is_some())),
                ("colour", json!(hex)),
                // A strip the DAW shows a track on (the name cell isn't blank).
                ("present", json!(!s.name.is_empty())),
                ("connected", json!(surface.talking)),
            ] {
                fb.data.insert(k.into(), v);
            }
            fb
        }
        Role::Solo => Feedback { label: Some("Solo".into()), active: Some(s.solo), ..Default::default() },
        Role::Mute => {
            let lit = if s.mute { RED } else { s.colour.map(|(r, g, b)| Rgb(r, g, b)).unwrap_or(UNLIT) };
            let mut fb = Feedback {
                label: Some("Mute".into()),
                text: Some(if s.mute { "Muted" } else { "" }.into()),
                active: Some(s.mute),
                colour: if surface.talking { colour(lit) } else { colour(Rgb::OFF) },
                ..Default::default()
            };
            fb.data.insert("muted".into(), json!(s.mute));
            fb
        }
        Role::BankLeft | Role::BankRight => Feedback {
            label: Some(if role == Role::BankLeft { "Previous tracks" } else { "Next tracks" }.into()),
            colour: colour(if surface.talking { NAV } else { Rgb::OFF }),
            ..Default::default()
        },
    }
}

type Opened = (midir::MidiInputConnection<()>, midir::MidiOutputConnection, (String, String));

fn open_ports(ports: &Ports, inner: Weak<Inner>) -> Result<Opened, String> {
    let mut input = midir::MidiInput::new("Lighthouse").map_err(|e| format!("MIDI isn't available: {e}"))?;
    input.ignore(midir::Ignore::TimeAndActiveSense);
    let output = midir::MidiOutput::new("Lighthouse").map_err(|e| format!("MIDI isn't available: {e}"))?;
    let callback = move |_: u64, msg: &[u8], _: &mut ()| {
        if let Some(inner) = inner.upgrade() {
            inner.receive(msg);
        }
    };

    #[cfg(unix)]
    let (input_conn, in_name) = if ports.from_daw.trim().is_empty() {
        use midir::os::unix::VirtualInput;
        (input.create_virtual(VIRTUAL_PORT, callback, ()).map_err(|e| format!("Couldn't create the {VIRTUAL_PORT} input: {e}"))?, VIRTUAL_PORT.to_string())
    } else {
        connect_input(input, &ports.from_daw, callback)?
    };
    #[cfg(not(unix))]
    let (input_conn, in_name) = connect_input(input, &ports.from_daw, callback)?;

    #[cfg(unix)]
    let (output_conn, out_name) = if ports.to_daw.trim().is_empty() {
        use midir::os::unix::VirtualOutput;
        (output.create_virtual(VIRTUAL_PORT).map_err(|e| format!("Couldn't create the {VIRTUAL_PORT} output: {e}"))?, VIRTUAL_PORT.to_string())
    } else {
        connect_output(output, &ports.to_daw)?
    };
    #[cfg(not(unix))]
    let (output_conn, out_name) = connect_output(output, &ports.to_daw)?;

    Ok((input_conn, output_conn, (in_name, out_name)))
}

/// The first port whose name contains `wanted` (ignoring case).
fn pick<'a>(wanted: &str, names: &'a [String], direction: &str) -> Result<usize, String> {
    let w = wanted.trim().to_lowercase();
    if w.is_empty() {
        return Err(format!("Choose the MIDI port {direction} in the Mackie Control settings"));
    }
    names.iter().position(|n| n.to_lowercase().contains(&w)).ok_or_else(|| {
        format!("No MIDI port {direction} matches \"{}\" (there are: {})", wanted.trim(), if names.is_empty() { "none".into() } else { names.join(", ") })
    })
}

fn connect_input(
    input: midir::MidiInput,
    wanted: &str,
    callback: impl FnMut(u64, &[u8], &mut ()) + Send + 'static,
) -> Result<(midir::MidiInputConnection<()>, String), String> {
    let ports = input.ports();
    let names: Vec<String> = ports.iter().map(|p| input.port_name(p).unwrap_or_default()).collect();
    let i = pick(wanted, &names, "from the DAW")?;
    let name = names[i].clone();
    let conn = input.connect(&ports[i], "Lighthouse MCU", callback, ()).map_err(|e| format!("Couldn't open {name}: {e}"))?;
    Ok((conn, name))
}

fn connect_output(output: midir::MidiOutput, wanted: &str) -> Result<(midir::MidiOutputConnection, String), String> {
    let ports = output.ports();
    let names: Vec<String> = ports.iter().map(|p| output.port_name(p).unwrap_or_default()).collect();
    let i = pick(wanted, &names, "to the DAW")?;
    let name = names[i].clone();
    let conn = output.connect(&ports[i], "Lighthouse MCU").map_err(|e| format!("Couldn't open {name}: {e}"))?;
    Ok((conn, name))
}

/// The `mackie` module one host uses: a thin front onto the [`Link`].
pub struct MackieModule {
    link: Arc<Inner>,
    owner: u64,
}

impl MackieModule {
    fn press(&self, role: Role, column: usize, down: bool) {
        let strip = self.link.strip(column);
        match role {
            Role::Solo => self.link.send(&protocol::button(note::SOLO + strip as u8, down)),
            Role::Mute => self.link.send(&protocol::button(note::MUTE + strip as u8, down)),
            Role::BankLeft | Role::BankRight if down => self.link.page(role == Role::BankRight),
            _ => {}
        }
    }

    fn bound(&self, binding: &BindingId) -> Option<(Role, usize)> {
        let host = self.link.host.lock().unwrap();
        host.as_ref().filter(|a| a.owner == self.owner).and_then(|a| a.bindings.get(binding).copied())
    }
}

pub fn manifest() -> ModuleManifest {
    let action = |id: &str, name: &str, controls: Vec<Slot>, feedback: FeedbackSpec| ActionManifest {
        id: id.into(),
        name: name.into(),
        controls,
        settings: vec![json!({ "key": "strip", "label": "Column (0-3)", "type": "number", "default": 0, "min": 0, "max": 3 })],
        feedback,
    };
    let lit = FeedbackSpec { label: true, active: true, ..Default::default() };
    ModuleManifest {
        cards: vec![],
        id: MODULE.into(),
        name: "Mackie Control".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        settings: vec![],
        data: vec![],
        actions: vec![
            action(
                "volume",
                "Strip volume",
                vec![Slot::KnobTurn, Slot::Knob],
                FeedbackSpec {
                    value: Some(ValueSpec { min: 0.0, max: 100.0, optimistic: true, per_tick: STEP, per_tick_setting: None }),
                    label: true,
                    text: true,
                    active: true,
                    ..Default::default()
                },
            ),
            action("solo", "Strip solo", vec![Slot::KnobPress, Slot::Button], lit.clone()),
            action("mute", "Strip mute", vec![Slot::Button, Slot::KnobPress], FeedbackSpec { colour: true, text: true, ..lit.clone() }),
            action("bank_left", "Previous tracks", vec![Slot::Button], FeedbackSpec { colour: true, ..Default::default() }),
            action("bank_right", "Next tracks", vec![Slot::Button], FeedbackSpec { colour: true, ..Default::default() }),
        ],
    }
}

#[async_trait]
impl ActionModule for MackieModule {
    fn manifest(&self) -> ModuleManifest {
        manifest()
    }

    async fn start(&mut self, ctx: &ModuleCtx) {
        *self.link.host.lock().unwrap() = Some(Attached { owner: self.owner, ctx: ctx.clone(), bindings: HashMap::new() });
        let (connected, message) = self.link.state.lock().unwrap().clone();
        ctx.status(connected, Some(message));
    }

    async fn handle(&mut self, msg: HostMsg, _ctx: &ModuleCtx) -> anyhow::Result<()> {
        match msg {
            HostMsg::BindingAdded { binding, action, settings, .. } => {
                let role = match action.as_str() {
                    "volume" => Role::Volume,
                    "solo" => Role::Solo,
                    "mute" => Role::Mute,
                    "bank_left" => Role::BankLeft,
                    "bank_right" => Role::BankRight,
                    _ => return Ok(()),
                };
                // The column it's in; which strip that shows depends on the paging.
                let column = settings.get("strip").and_then(Json::as_u64).unwrap_or(0).min(COLUMNS as u64 - 1) as usize;
                let mut host = self.link.host.lock().unwrap();
                if let Some(a) = host.as_mut().filter(|a| a.owner == self.owner) {
                    a.bindings.insert(binding.clone(), (role, column));
                    let surface = self.link.surface.lock().unwrap();
                    a.ctx.feedback(&binding, feedback(role, &surface, self.link.strip(column)));
                }
            }
            HostMsg::BindingRemoved { binding } => {
                if let Some(a) = self.link.host.lock().unwrap().as_mut().filter(|a| a.owner == self.owner) {
                    a.bindings.remove(&binding);
                }
            }
            HostMsg::Press { binding } => {
                if let Some((role, strip)) = self.bound(&binding) {
                    self.press(role, strip, true);
                }
            }
            HostMsg::Release { binding } => {
                if let Some((role, strip)) = self.bound(&binding) {
                    self.press(role, strip, false);
                }
            }
            HostMsg::Turn { binding, delta } => {
                if let Some((Role::Volume, column)) = self.bound(&binding) {
                    self.link.turn(self.link.strip(column), delta);
                }
            }
            HostMsg::Shutdown => {
                let mut host = self.link.host.lock().unwrap();
                if host.as_ref().is_some_and(|a| a.owner == self.owner) {
                    *host = None;
                }
            }
            HostMsg::Visible { .. } | HostMsg::Hidden { .. } | HostMsg::Select { .. } => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_ports_by_part_of_their_name() {
        let names = vec!["Microsoft GS Wavetable Synth".to_string(), "Lighthouse MCU from DAW".to_string()];
        assert_eq!(pick("from daw", &names, "x"), Ok(1));
        assert!(pick("", &names, "from the DAW").unwrap_err().contains("Choose the MIDI port"));
        assert!(pick("nope", &names, "to the DAW").unwrap_err().contains("there are: Microsoft GS Wavetable Synth, Lighthouse MCU from DAW"));
    }

    #[test]
    fn strip_feedback_carries_what_the_screen_shows() {
        let mut s = Surface::default();
        let now = Instant::now();
        s.receive(&[0xF0, 0, 0, 0x66, 0x14, 0x12, 0, b'V', b'o', b'x', 0xF7], now);
        s.receive(&[0x90, 0x00, 0x7F], now);
        s.receive(&[0xE0, 0x00, 0x40], now);
        s.receive(&[0xD0, 0x06], now);
        // The meter eases up to the DAW's level on screen.
        assert_eq!(feedback(Role::Volume, &s, 0).data["meter"], json!(0.0));
        for _ in 0..60 {
            s.animate(1.0 / 30.0);
        }
        let fb = feedback(Role::Volume, &s, 0);
        assert_eq!(fb.label.as_deref(), Some("Vox"));
        assert_eq!(fb.value.map(f64::round), Some(50.0));
        assert_eq!(fb.data["rec"], json!(true));
        assert_eq!(fb.data["meter"], json!(50.0));
        assert_eq!(fb.data["present"], json!(true));
        assert_eq!(feedback(Role::Volume, &s, 1).data["present"], json!(false), "no track on strip 2");

        s.receive(&[0x90, 0x10, 0x7F], now);
        let mute = feedback(Role::Mute, &s, 0);
        assert_eq!((mute.active, mute.colour), (Some(true), Some(Colour(RED))));
    }
}
