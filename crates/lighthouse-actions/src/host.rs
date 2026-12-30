//! The host side of actions: owns the running modules and the bindings from the config,
//! routes device input to the right binding, keeps each binding's feedback, and turns it
//! into theme state and LED colours.
//!
//! Display rules (docs/actions-design.md, "Feedback"):
//! - A knob's value, label and text come from its whole-knob action, else its turn action.
//!   `active` falls back to the press action's.
//! - Each button's LED comes from that button's binding: its `colour` feedback if given,
//!   otherwise accent when active, dim when bound, off when unbound.
//! - Knob N and button N belong to the Nth visible column. The device shows a window of four
//!   consecutive columns; unbound page buttons scroll it by four, lit when there is more in
//!   that direction. The navigation actions scroll by four or by one.
//! - A label in the config overrides any label an action reports.
//!
//! **Alternate layer.** The host itself provides one action, `lighthouse.alt` ("Alternate
//! (hold)"), because it changes routing, which modules can't. While any button bound to it is
//! held, input goes to each control's `alt` bindings instead; controls without one do nothing.
//! Releases always go to whichever binding received the press, so letting go of Alt first
//! never leaves a key stuck down. Themes get `alt.held` and `<control>.alt.*` to show what
//! the alternates are.
//!
//! **Pinning.** A pinned column keeps its place on the device while the rest scroll through the
//! places left ([`config::Strip`]). Alternate bindings can be pinned to a knob or button instead:
//! those run whichever column is there, before its own.
//!
//! **Cards.** Each column's slots (two across, four down) hold cards from the config. The
//! host places them on one grid across all the columns, skipping any that overlap or use an
//! unknown type, and gives the theme `cards.count` and `cardN.*` for each card at least
//! partly on screen: its position relative to the window (it may start off the left edge),
//! whether it can use the full height (every column it covers is ungrouped), and the state of
//! the control it shows, wherever that control's column is. Bindings shown by a visible card
//! count as on screen. A card can show a value a module publishes instead (its manifest's
//! `data`); the host keeps the latest of each, and themes get them all as `data.<module>.<key>`
//! too. Media cards play a source the daemon decodes: their state names the image the renderer
//! loads (`card.media`) and carries the frame number the daemon's player announces (as module
//! `media`), so each new frame redraws the screen.
//!
//! **Lists.** An action that declares `list` reports things to choose from, and which one is in
//! effect. The host keeps a highlight for each binding of it: the knob moves it at once, with no
//! round trip to the module, and a press sends the module the highlighted item. A highlight left
//! alone for [`HIGHLIGHT_HOLDS`] goes back to the item in effect, so a later press can't pick
//! something scrolled to and forgotten. List cards show the whole list; anything else showing
//! the knob gets the highlighted item as its text.
//!
//! **Selecting cards.** `lighthouse.card_select` (whole knob) turns one knob into a control for
//! everything on screen. Turning it moves a highlight over the visible cards. Pressing it on a
//! card that only has something to press does that press, and on one with nothing to operate (a
//! clock, or this knob's own) does nothing. On a card with something to turn, the knob takes over
//! that card's control: turns and short presses go there until [`CARD_EXIT_HOLD`] of holding it
//! down, the binding's timeout without input, or the card or knob leaving the screen. So that holding to
//! leave doesn't also press the control, a press there is passed on when the knob is let go.
//! These need timers: see [`Host::deadline`] and [`Host::expire`].
//!
//! **Pressing knobs.** A knob bound to a whole-knob action can have something else for its press,
//! or `lighthouse.nothing`. `lighthouse.knob_press` lets the button under a knob press it instead:
//! it does the whole-knob action's own press (else whatever the knob's press is bound to), and
//! shows that action's state. On the alternate layer it's the knob's alternate action.
//!
//! **Screen actions.** The host also provides `lighthouse.screen_brightness` (knob: turn to
//! change the Mix Create's screen brightness; whole-knob press turns the screen on or off) and
//! `lighthouse.screen` (button: screen on or off). Once off, the screen sleeps as it does
//! after the idle timeout: the next press or turn (or a module's wake) only turns it back
//! on. The device belongs to the daemon, so these
//! queue [`DeviceCommand`]s that the daemon collects with [`Host::take_device_commands`].

use crate::cards;
use crate::config::{self, Config, ControlConfig, Strip, SLOT_COLUMNS, SLOT_ROWS, WINDOW};
use crate::feedback::{Feedback, List};
use crate::manifest::{ActionManifest, DataKind, FeedbackSpec, ModuleManifest, Slot, ValueSpec};
use crate::module::{self, ActionModule, BindingId, HostMsg, ModuleEvent, Running};
use lighthouse_core::input::{Button, Dial, InputEvent, Light, Rgb};
use lighthouse_core::theme::{State, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::warn;

const ACCENT: Rgb = Rgb(255, 140, 26);
const DIM: Rgb = Rgb(50, 45, 70);
const NAV: Rgb = Rgb(180, 170, 220);
const ALT_AVAILABLE: Rgb = Rgb(120, 110, 160);

/// How long a list's highlight stays where it was scrolled to before it goes back to the item in
/// effect.
pub const HIGHLIGHT_HOLDS: Duration = Duration::from_secs(10);

/// How long to hold the knob down to stop controlling a card.
pub const CARD_EXIT_HOLD: Duration = Duration::from_secs(1);
/// How long a selected card stays controlled without input, unless the binding says otherwise.
const CARD_TIMEOUT_SECS: u64 = 10;
/// Whether selecting passes over cards with nothing to operate. Not a setting yet, but each
/// binding carries its own value, so it can become one.
const CARD_SKIP_INERT: bool = false;

/// Id of the actions the host implements itself.
pub const HOST_MODULE: &str = "lighthouse";

/// The host's own actions, listed alongside module manifests (e.g. for the settings UI).
pub fn host_manifest() -> ModuleManifest {
    ModuleManifest {
        cards: vec![],
        data: vec![],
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
            ActionManifest {
                id: "card_select".into(),
                name: "Select cards".into(),
                controls: vec![Slot::Knob],
                settings: vec![serde_json::json!({
                    "key": "timeout", "label": "Go back to selecting after (seconds without input)", "type": "number",
                    "default": CARD_TIMEOUT_SECS, "min": 1, "max": 300
                })],
                feedback: FeedbackSpec { label: true, text: true, active: true, ..Default::default() },
            },
            ActionManifest {
                id: "knob_press".into(),
                name: "Press knob".into(),
                controls: vec![Slot::Button],
                settings: vec![],
                feedback: FeedbackSpec { label: true, text: true, active: true, colour: true, ..Default::default() },
            },
            // In no menu of its own: only for the press of a knob with a whole-knob action.
            ActionManifest {
                id: "nothing".into(),
                name: "Nothing".into(),
                controls: vec![],
                settings: vec![],
                feedback: FeedbackSpec::default(),
            },
            nav_action("page_prev", "Previous page (4 columns)"),
            nav_action("page_next", "Next page (4 columns)"),
            nav_action("column_prev", "Previous column"),
            nav_action("column_next", "Next column"),
            ActionManifest {
                id: "scroll_columns".into(),
                name: "Scroll columns".into(),
                controls: vec![Slot::KnobTurn],
                settings: vec![],
                feedback: FeedbackSpec::default(),
            },
        ],
    }
}

fn nav_action(id: &str, name: &str) -> ActionManifest {
    ActionManifest {
        id: id.into(),
        name: name.into(),
        controls: vec![Slot::Button, Slot::KnobPress],
        settings: vec![],
        feedback: FeedbackSpec::default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nav {
    PagePrev,
    PageNext,
    ColumnPrev,
    ColumnNext,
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
    Module { module: String, settings: serde_json::Value, value: Option<ValueSpec>, list: bool, name: String },
    /// `lighthouse.alt`.
    Alt,
    /// `lighthouse.screen_brightness`.
    ScreenBrightness { step: i32 },
    /// `lighthouse.screen`.
    Screen,
    /// `lighthouse.page_prev` and friends.
    Nav(Nav),
    /// `lighthouse.scroll_columns`.
    ScrollColumns,
    /// `lighthouse.card_select`.
    CardSelect { timeout: Duration, skip_inert: bool },
    /// `lighthouse.knob_press`.
    PressKnob(KnobAbove),
    /// `lighthouse.nothing`.
    Nothing,
}

/// Which knob a `lighthouse.knob_press` button presses.
#[derive(Debug, Clone, Copy)]
enum KnobAbove {
    /// This column's.
    Column(usize),
    /// This column's, on the alternate layer.
    Alternate(usize),
    /// The one in this place (0-3), on the alternate layer.
    Place(usize),
}

/// Where a `lighthouse.card_select` binding is.
#[derive(Debug, Default)]
struct CardSelector {
    /// The card it's on (an index into the host's cards). If that isn't on screen, the first
    /// one that is stands in for it.
    cursor: Option<usize>,
    /// Set while the knob controls the card at `cursor`.
    control: Option<CardControl>,
}

#[derive(Debug)]
struct CardControl {
    last_input: Instant,
    timeout: Duration,
    /// The knob is held down: which one, and since when.
    down: Option<(String, Instant)>,
}

impl CardControl {
    /// When it ends by itself.
    fn ends(&self) -> Instant {
        match &self.down {
            Some((_, since)) => *since + CARD_EXIT_HOLD,
            None => self.last_input + self.timeout,
        }
    }
}

/// What selecting a card does.
enum CardUse {
    /// Presses this binding.
    Press(BindingId),
    /// Takes over a knob.
    Knob { turn: BindingId, press: Option<BindingId> },
}

/// The bindings of one control (a column's dial or button, or a global button).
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
        self.press.as_ref().or(self.knob.as_ref())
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

#[derive(Debug, Clone, Default)]
struct ColumnLayout {
    group: Option<String>,
    dial: ControlLayout,
    button: ControlLayout,
}

/// What a card displays.
#[derive(Debug, Clone, PartialEq)]
enum CardShows {
    Nothing,
    /// A column's knob (`button: false`) or button.
    Column { index: usize, button: bool },
    /// `mix`, `page_left` or `page_right`.
    Global(String),
    /// A value a module publishes: (module, key).
    Data(String, String),
}

/// A card placed on the grid of all the columns' slots.
#[derive(Debug, Clone)]
struct PlacedCard {
    kind: String,
    /// The column it's configured in.
    column: usize,
    /// Slot position across all the columns (two per column), and down.
    x: usize,
    y: u8,
    w: usize,
    h: u8,
    shows: CardShows,
    /// Settings with the card type's defaults filled in.
    settings: serde_json::Value,
    /// Every column it covers is ungrouped, so it can use the heading's space too.
    tall: bool,
}

/// A card on screen: its position in slots from the screen's left edge, and its width there.
struct VisibleCard<'a> {
    index: usize,
    card: &'a PlacedCard,
    x: i64,
    w: i64,
}

#[derive(Debug, Clone, PartialEq)]
struct Status {
    connected: bool,
    message: Option<String>,
}

pub struct Host {
    modules: HashMap<String, Running>,
    /// For things outside the modules that report to the host (the media players).
    tx: mpsc::UnboundedSender<ModuleEvent>,
    columns: Vec<ColumnLayout>,
    /// `mix`, `page_left`, `page_right`.
    global: HashMap<String, ControlLayout>,
    /// Alternate layers that stay on a knob or button (`dial1`, `mute1`...).
    pinned_alt: HashMap<String, ControlLayout>,
    /// Which columns are pinned, and how the others scroll.
    strip: Strip,
    bindings: HashMap<BindingId, Target>,
    feedback: HashMap<BindingId, Feedback>,
    /// Where each list was last scrolled to (an item's value), and when.
    highlights: HashMap<BindingId, (String, Instant)>,
    selectors: HashMap<BindingId, CardSelector>,
    status: BTreeMap<String, Status>,
    cards: Vec<PlacedCard>,
    /// The latest value of everything modules publish, by module then key.
    data: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// Column bindings currently shown: the window's columns and what visible cards show.
    on_screen: HashSet<BindingId>,
    /// How far the columns that aren't pinned are scrolled.
    offset: usize,
    /// Knobs held down.
    pressed: [bool; 4],
    /// Knobs whose press began on the alternate layer, so it isn't their normal control's.
    pressed_alt: [bool; 4],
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

        let (strip, pin_problems) = Strip::new(&config.columns);
        let mut host = Host {
            pinned_alt: HashMap::new(),
            strip,
            modules: running,
            tx: tx.clone(),
            columns: Vec::new(),
            global: HashMap::new(),
            bindings: HashMap::new(),
            feedback: HashMap::new(),
            highlights: HashMap::new(),
            selectors: HashMap::new(),
            status: BTreeMap::new(),
            cards: Vec::new(),
            data: BTreeMap::new(),
            on_screen: HashSet::new(),
            offset: 0,
            pressed: [false; 4],
            pressed_alt: [false; 4],
            held: HashMap::new(),
            alt_held: 0,
            screen_brightness: config.device.brightness,
            screen_on: true,
            device_commands: Vec::new(),
            wake_requested: false,
            keep_awake: Default::default(),
            problems: pin_problems,
        };

        for (id, cfg) in &config.global {
            let layout = host.register_control("g", id, cfg);
            host.global.insert(id.clone(), layout);
        }
        for (i, col) in config.columns.iter().enumerate() {
            let scope = format!("c{i}");
            let dial = col.dial.as_ref().map(|c| host.register_control(&scope, "dial", c)).unwrap_or_default();
            let button = col.button.as_ref().map(|c| host.register_control(&scope, "button", c)).unwrap_or_default();
            let group = col.group.clone().filter(|g| !g.trim().is_empty());
            host.columns.push(ColumnLayout { group, dial, button });
        }
        for (id, cfg) in &config.pinned_alt {
            let Some((part, place)) = config::pinned_control(id) else { continue };
            // "alt." because that's what it is: it can't hold the alternate layer itself.
            let layout = host.register_layer(&format!("p{place}"), part, "alt.", cfg);
            let control = if part == "dial" { "dial" } else { "mute" };
            host.pinned_alt.insert(format!("{control}{}", place + 1), layout);
        }
        host.place_cards(config);
        for p in &host.problems {
            warn!("config: {p}");
        }
        host.refresh_screen_feedback();

        // Globals and pinned alternates are always on screen; then the first four columns.
        let globals: Vec<BindingId> = host.bindings.keys().filter(|b| stays(b)).cloned().collect();
        for b in globals {
            host.send(&b, HostMsg::Visible { binding: b.clone() });
        }
        host.update_on_screen();
        Ok((host, rx))
    }

    /// A card type: one of Lighthouse's own, or a plugin's.
    fn card_type(&self, id: &str) -> Option<cards::CardType> {
        match id.split_once('.') {
            None => cards::card_type(id),
            Some((module, _)) => cards::plugin_card_types(&self.modules.get(module)?.manifest).find(|t| t.id == id),
        }
    }

    /// Put every column's cards on one grid, skipping (and reporting) cards that can't be shown.
    fn place_cards(&mut self, config: &Config) {
        let n = self.columns.len();
        let across = n * SLOT_COLUMNS as usize;
        let mut taken = vec![false; across * SLOT_ROWS as usize];
        for (i, col) in config.columns.iter().enumerate() {
            for (k, card) in col.cards().into_iter().enumerate() {
                let where_ = format!("column {}, card {}", i + 1, k + 1);
                let Some(kind) = self.card_type(&card.kind) else {
                    self.problems.push(match card.kind.split_once('.') {
                        Some((plugin, _)) if !self.modules.contains_key(plugin) => {
                            format!("{where_}: a {} card, whose plugin {plugin:?} isn't installed or is switched off", card.kind)
                        }
                        _ => format!("{where_}: unknown card type {:?}", card.kind),
                    });
                    continue;
                };
                let x = i * SLOT_COLUMNS as usize + card.x as usize;
                let mut w = card.w as usize;
                if x + w > across {
                    self.problems.push(format!("{where_}: runs past the last column; cut to fit"));
                    w = across - x;
                }
                // Columns that can be apart on the device can't share a card.
                let mut last = i;
                while (last + 1) * (SLOT_COLUMNS as usize) < x + w && self.strip.joined(last) {
                    last += 1;
                }
                let room = (last + 1) * SLOT_COLUMNS as usize - x;
                if w > room {
                    self.problems.push(format!("{where_}: runs on past a pinned column; cut to fit"));
                    w = room;
                }
                let cells = || (x..x + w).flat_map(|cx| (card.y..card.y + card.h).map(move |cy| cy as usize * across + cx));
                if cells().any(|c| taken[c]) {
                    self.problems.push(format!("{where_}: overlaps another card; not shown"));
                    continue;
                }
                for c in cells() {
                    taken[c] = true;
                }

                let data = card.shows.as_ref().and_then(|s| s.data.as_deref());
                let control = card.shows.as_ref().and_then(|s| s.control.as_deref()).or(kind.shows);
                let shows = match (data, control) {
                    _ if kind.picks == cards::Picks::Nothing => CardShows::Nothing,
                    (Some(full), _) => {
                        let (module, key) = full.split_once('.').unwrap_or((full, ""));
                        match self.modules.get(module) {
                            None => self.problems.push(format!("{where_}: shows {full}, but there's no module {module:?}")),
                            Some(m) if m.manifest.data_spec(key).is_none() => {
                                self.problems.push(format!("{where_}: shows {full}, which {module} doesn't publish"))
                            }
                            Some(_) => {}
                        }
                        CardShows::Data(module.to_string(), key.to_string())
                    }
                    (None, None) => CardShows::Nothing,
                    (None, Some(c @ ("dial" | "button"))) => {
                        let wanted = card.shows.as_ref().and_then(|s| s.column).map(|c| c - 1);
                        let index = match wanted {
                            Some(w) if w >= n => {
                                self.problems.push(format!("{where_}: shows column {}, which doesn't exist", w + 1));
                                i
                            }
                            Some(w) => w,
                            None => i,
                        };
                        CardShows::Column { index, button: c == "button" }
                    }
                    (None, Some(global)) => CardShows::Global(global.to_string()),
                };

                // Settings with defaults from the card type's form.
                let mut settings = card.settings.as_object().cloned().unwrap_or_default();
                for f in &kind.settings {
                    if let (Some(key), Some(default)) = (f.get("key").and_then(|k| k.as_str()), f.get("default")) {
                        settings.entry(key.to_string()).or_insert_with(|| default.clone());
                    }
                }

                let first_col = x / SLOT_COLUMNS as usize;
                let last_col = (x + w - 1) / SLOT_COLUMNS as usize;
                let tall = (first_col..=last_col).all(|c| self.columns[c].group.is_none());
                self.cards.push(PlacedCard {
                    kind: card.kind.clone(),
                    column: i,
                    x,
                    y: card.y,
                    w,
                    h: card.h,
                    shows,
                    settings: serde_json::Value::Object(settings),
                    tall,
                });
            }
        }
    }

    /// A sender into this host's event channel, for reporters that aren't modules (the
    /// daemon's media players announce frames with `ModuleEvent::Data`).
    pub fn event_sender(&self) -> mpsc::UnboundedSender<ModuleEvent> {
        self.tx.clone()
    }

    /// Every source a media card plays, once each.
    pub fn media_sources(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .cards
            .iter()
            .filter(|c| c.kind == "media")
            .filter_map(|c| c.settings.get("source").and_then(|s| s.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The column in each of the four places.
    fn places(&self) -> [Option<usize>; WINDOW] {
        self.strip.places(self.offset)
    }

    /// Where a column is on the device, if it's showing.
    fn place_of(&self, column: usize) -> Option<usize> {
        self.places().iter().position(|c| *c == Some(column))
    }

    /// Cards at least partly on screen.
    fn visible_cards(&self) -> impl Iterator<Item = VisibleCard<'_>> {
        let places = self.places();
        self.cards.iter().enumerate().filter_map(move |(index, card)| {
            let (x, w) = on_screen(card, &places)?;
            Some(VisibleCard { index, card, x, w })
        })
    }

    /// Column bindings on screen now: the window's columns and whatever visible cards show.
    fn displayed(&self) -> HashSet<BindingId> {
        let mut out: HashSet<BindingId> = HashSet::new();
        for col in self.window() {
            out.extend(col.dial.all().chain(col.button.all()).cloned());
        }
        for VisibleCard { card, .. } in self.visible_cards() {
            if let CardShows::Column { index, button } = card.shows
                && let Some(col) = self.columns.get(index)
            {
                let layout = if button { &col.button } else { &col.dial };
                out.extend(layout.all().cloned());
                // A button that presses its knob shows the knob's action.
                out.extend(layout.all().filter_map(|b| self.resolve(b)).cloned());
            }
        }
        out
    }

    /// Tell modules which bindings came into view or left it.
    fn update_on_screen(&mut self) {
        let next = self.displayed();
        for b in self.on_screen.difference(&next) {
            self.send(b, HostMsg::Hidden { binding: b.clone() });
        }
        for b in next.difference(&self.on_screen) {
            self.send(b, HostMsg::Visible { binding: b.clone() });
        }
        self.on_screen = next;
        // Controlling a card ends when it, or the knob doing it, leaves the screen.
        let visible: HashSet<usize> = self.visible_cards().map(|c| c.index).collect();
        let pinned = self.pinned_alt.values().flat_map(|l| l.own());
        let knobs: HashSet<BindingId> = self.window().flat_map(|c| c.dial.all()).chain(pinned).cloned().collect();
        for (id, s) in &mut self.selectors {
            if !knobs.contains(id) || s.cursor.is_none_or(|c| !visible.contains(&c)) {
                s.control = None;
            }
        }
    }

    /// What selecting a card would do, if it shows anything that can be operated.
    fn card_use(&self, card: &PlacedCard) -> Option<CardUse> {
        let (layout, knob) = match &card.shows {
            CardShows::Column { index, button } => {
                let col = self.columns.get(*index)?;
                (if *button { &col.button } else { &col.dial }, !button)
            }
            CardShows::Global(id) => (self.global.get(id)?, false),
            CardShows::Nothing | CardShows::Data(..) => return None,
        };
        match layout.turn_target().filter(|_| knob) {
            Some(turn) if self.is_card_select(turn) => None,
            Some(turn) => Some(CardUse::Knob { turn: turn.clone(), press: layout.press_target().cloned() }),
            // (A button that presses a card-selecting knob would only select itself.)
            None => layout.press.as_ref().and_then(|b| self.resolve(b)).filter(|b| !self.is_card_select(b)).cloned().map(CardUse::Press),
        }
    }

    /// The knob a `lighthouse.knob_press` binding presses.
    fn knob_above(&self, binding: &BindingId) -> Option<&ControlLayout> {
        let Some(Target::PressKnob(knob)) = self.bindings.get(binding) else { return None };
        let alt = |place: usize| self.alt(&format!("dial{}", place + 1));
        match *knob {
            KnobAbove::Column(i) => Some(&self.columns.get(i)?.dial),
            KnobAbove::Alternate(i) => match self.place_of(i) {
                Some(place) => alt(place),
                None => self.columns.get(i)?.dial.alt.as_deref(),
            },
            KnobAbove::Place(place) => alt(place),
        }
    }

    /// The binding that acts and reports for this one: itself, or for a button that presses a
    /// knob, the knob's. None if that knob has nothing to press.
    fn resolve<'a>(&'a self, binding: &'a BindingId) -> Option<&'a BindingId> {
        match self.bindings.get(binding) {
            Some(Target::PressKnob(_)) => {
                let knob = self.knob_above(binding)?;
                knob.knob.as_ref().or(knob.press.as_ref())
            }
            _ => Some(binding),
        }
    }

    fn is_nothing(&self, binding: &BindingId) -> bool {
        matches!(self.bindings.get(binding), Some(Target::Nothing))
    }

    fn is_card_select(&self, binding: &BindingId) -> bool {
        matches!(self.bindings.get(binding), Some(Target::CardSelect { .. }))
    }

    /// The cards on screen that a selector can be on: column by column, each from the top.
    fn selectable_cards(&self, selector: &BindingId) -> Vec<usize> {
        let skip = matches!(self.bindings.get(selector), Some(Target::CardSelect { skip_inert: true, .. }));
        let mut cards: Vec<VisibleCard> = self.visible_cards().filter(|c| !skip || self.card_use(c.card).is_some()).collect();
        cards.sort_by_key(|c| (c.x.div_euclid(SLOT_COLUMNS as i64), c.card.y, c.x));
        cards.into_iter().map(|c| c.index).collect()
    }

    /// The card a selector is on, and whether it's controlling it.
    fn selected_card(&self, selector: &BindingId) -> Option<(usize, bool)> {
        let cards = self.selectable_cards(selector);
        let state = self.selectors.get(selector);
        match state.and_then(|s| s.cursor).filter(|c| cards.contains(c)) {
            Some(c) => Some((c, state.is_some_and(|s| s.control.is_some()))),
            None => cards.first().map(|c| (*c, false)),
        }
    }

    /// The cards selected by the knobs that can select them right now, and whether each is being
    /// controlled.
    fn card_marks(&self) -> HashMap<usize, bool> {
        let mut marks = HashMap::new();
        for d in Dial::ALL {
            if let Some(b) = self.active(&control_id(d)).and_then(|l| l.turn_target()).filter(|b| self.is_card_select(b))
                && let Some((card, controlled)) = self.selected_card(b)
            {
                *marks.entry(card).or_default() |= controlled;
            }
        }
        marks
    }

    /// A card-selecting knob turned.
    fn turn_selector(&mut self, selector: &BindingId, delta: i32) -> bool {
        let Some((at, controlled)) = self.selected_card(selector) else { return false };
        if controlled {
            if let Some(c) = self.selectors.get_mut(selector).and_then(|s| s.control.as_mut()) {
                c.last_input = Instant::now();
            }
            return match self.card_use(&self.cards[at]) {
                Some(CardUse::Knob { turn, .. }) => self.turn(&turn, delta),
                _ => false,
            };
        }
        // Round and round: past the last card is the first.
        let cards = self.selectable_cards(selector);
        let i = cards.iter().position(|c| *c == at).unwrap_or(0) as i64;
        let next = cards[(i + delta as i64).rem_euclid(cards.len() as i64) as usize];
        self.selectors.entry(selector.clone()).or_default().cursor = Some(next);
        next != at
    }

    /// A card-selecting knob went down.
    fn press_selector(&mut self, control: String, selector: &BindingId) -> bool {
        let now = Instant::now();
        let selected = self.selected_card(selector);
        let action = selected.and_then(|(at, _)| self.card_use(&self.cards[at]));
        if let (Some((_, false)), Some(CardUse::Press(target))) = (selected, &action) {
            return self.press(control, Some(target.clone()));
        }
        self.held.insert(control.clone(), None);
        let (Some((at, controlled)), Some(_)) = (selected, action) else { return false };
        let timeout = match self.bindings.get(selector) {
            Some(Target::CardSelect { timeout, .. }) => *timeout,
            _ => return false,
        };
        let state = self.selectors.entry(selector.clone()).or_default();
        state.cursor = Some(at);
        let c = state.control.get_or_insert(CardControl { last_input: now, timeout, down: None });
        c.last_input = now;
        if controlled {
            // Held long enough, this leaves the card; let go before that, it's a press.
            c.down = Some((control, now));
        }
        !controlled
    }

    /// A knob was let go: if it was controlling a card, pass its press on.
    fn release_selector(&mut self, control: &str) -> bool {
        let now = Instant::now();
        let found = self.selectors.iter_mut().find_map(|(id, s)| {
            let c = s.control.as_mut()?;
            c.down.as_ref().filter(|(held, _)| held == control)?;
            let left = c.ends() <= now;
            c.down = None;
            c.last_input = now;
            if left {
                s.control = None;
            }
            Some((id.clone(), left))
        });
        let Some((selector, left)) = found else { return false };
        if left {
            return true;
        }
        let Some((at, _)) = self.selected_card(&selector) else { return false };
        let Some(CardUse::Knob { press, .. }) = self.card_use(&self.cards[at]) else { return false };
        let changed = self.press(control.to_string(), press);
        self.release(control) || changed
    }

    /// When [`Host::expire`] next has something to do, if nothing else happens first.
    pub fn deadline(&self) -> Option<Instant> {
        self.selectors.values().filter_map(|s| s.control.as_ref()).map(|c| c.ends()).min()
    }

    /// End what has timed out. Returns whether the display changed.
    pub fn expire(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        for s in self.selectors.values_mut() {
            if s.control.as_ref().is_some_and(|c| c.ends() <= now) {
                s.control = None;
                changed = true;
            }
        }
        changed
    }

    /// Register one control's bindings, normal and alternate.
    fn register_control(&mut self, scope: &str, control: &str, cfg: &ControlConfig) -> ControlLayout {
        let mut layout = self.register_layer(scope, control, "", cfg);
        // The Alternate (hold) button can't have alternate actions: holding it switches to
        // them, so its own release (and anything else it does) would go to them instead.
        let holds_alt = cfg.slots(control).iter().any(|(_, _, b)| b.action == format!("{HOST_MODULE}.alt"));
        if holds_alt && cfg.alt.is_some() {
            self.problems.push(format!(
                "{scope}.{control}.alt: the Alternate (hold) button can't have alternate actions; they're ignored"
            ));
            return layout;
        }
        if let Some(alt) = &cfg.alt {
            layout.alt = Some(Box::new(self.register_layer(scope, control, "alt.", alt)));
        }
        layout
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
                    Some(_) if action_id == "nothing" && slot == Slot::KnobPress => Target::Nothing,
                    Some(_) if action_id == "knob_press" && scope == "g" => {
                        self.problems.push(format!("{id}: there's no knob above this button to press"));
                        continue;
                    }
                    Some(a) if a.controls.contains(&slot) => match action_id {
                        "knob_press" => {
                            // Scopes are "c" and the column, or "p" and the place.
                            let n = scope[1..].parse().unwrap_or(0);
                            Target::PressKnob(match (scope.starts_with('p'), prefix.is_empty()) {
                                (true, _) => KnobAbove::Place(n),
                                (_, true) => KnobAbove::Column(n),
                                _ => KnobAbove::Alternate(n),
                            })
                        }
                        "alt" => Target::Alt,
                        "screen_brightness" => Target::ScreenBrightness {
                            step: b.settings.get("step").and_then(|v| v.as_i64()).unwrap_or(5).clamp(1, 25) as i32,
                        },
                        "page_prev" => Target::Nav(Nav::PagePrev),
                        "page_next" => Target::Nav(Nav::PageNext),
                        "column_prev" => Target::Nav(Nav::ColumnPrev),
                        "column_next" => Target::Nav(Nav::ColumnNext),
                        "scroll_columns" => Target::ScrollColumns,
                        "card_select" => Target::CardSelect {
                            timeout: Duration::from_secs(
                                b.settings.get("timeout").and_then(|v| v.as_u64()).unwrap_or(CARD_TIMEOUT_SECS).clamp(1, 300),
                            ),
                            skip_inert: CARD_SKIP_INERT,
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
                    list: action.feedback.list,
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
        // Something else was wanted for the press, but it can't be bound: better nothing than
        // the whole-knob action's own.
        if layout.knob.is_some() && layout.press.is_none() && cfg.press.is_some() {
            let id = format!("{scope}.{control}.{prefix}press");
            self.bindings.insert(id.clone(), Target::Nothing);
            layout.press = Some(id);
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

    /// How far the columns that aren't pinned are scrolled: the first showing, counting only them.
    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// Scroll the columns that aren't pinned to `offset` (clamped). Returns whether it moved.
    pub fn scroll_to(&mut self, offset: usize) -> bool {
        let offset = offset.min(self.strip.max_offset());
        if offset == self.offset {
            return false;
        }
        self.offset = offset;
        self.update_on_screen();
        true
    }

    fn navigate(&mut self, nav: Nav) -> bool {
        let (o, page) = (self.offset, self.strip.page());
        self.scroll_to(match nav {
            Nav::PagePrev => o.saturating_sub(page),
            Nav::PageNext => o + page,
            Nav::ColumnPrev => o.saturating_sub(1),
            Nav::ColumnNext => o + 1,
        })
    }

    /// The columns currently on screen.
    fn window(&self) -> impl Iterator<Item = &ColumnLayout> {
        self.places().into_iter().flatten().map(|i| &self.columns[i])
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
        if self.alt_held > 0 { self.alt(control) } else { self.normal(control) }
    }

    /// A control's alternate layer: the one pinned there, or else its column's. The Alternate
    /// (hold) button has none, even where one is pinned.
    fn alt(&self, control: &str) -> Option<&ControlLayout> {
        let holds = self.normal(control).and_then(|l| l.press.as_ref()).is_some_and(|p| matches!(self.bindings.get(p), Some(Target::Alt)));
        if holds {
            return None;
        }
        self.pinned_alt.get(control).or_else(|| self.normal(control)?.alt.as_deref())
    }

    /// `dialN`/`muteN`: the Nth visible column's knob/button; otherwise a global button.
    fn normal(&self, control: &str) -> Option<&ControlLayout> {
        let slot = |n: &str| n.parse::<usize>().ok().filter(|n| (1..=WINDOW).contains(n)).map(|n| self.places()[n - 1]);
        if let Some(i) = control.strip_prefix("dial").and_then(slot) {
            return Some(&self.columns[i?].dial);
        }
        if let Some(i) = control.strip_prefix("mute").and_then(slot) {
            return Some(&self.columns[i?].button);
        }
        self.global.get(control)
    }

    /// Press `control`: route to its press target in the active layer and remember it, so the
    /// release goes to the same place. Returns whether the display changed.
    fn press(&mut self, control: String, target: Option<BindingId>) -> bool {
        let target = target.and_then(|t| self.resolve(&t).cloned());
        let changed = match target.as_ref().and_then(|t| self.bindings.get(t)) {
            Some(Target::Alt) => {
                self.alt_held += 1;
                self.alt_held == 1
            }
            Some(Target::Module { list: true, .. }) => {
                self.select(target.as_ref().expect("checked above"));
                false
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
            Some(Target::Nav(nav)) => {
                let nav = *nav;
                self.navigate(nav)
            }
            Some(Target::CardSelect { .. }) => return self.press_selector(control, target.as_ref().expect("checked above")),
            Some(Target::ScrollColumns | Target::Nothing | Target::PressKnob(_)) | None => false,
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
            Some(Target::Module { list: true, .. }) => false,
            Some(Target::Module { .. }) => {
                self.send(&target, HostMsg::Release { binding: target.clone() });
                false
            }
            Some(_) | None => false,
        }
    }

    /// Route one device input. Returns whether the display changed immediately (page switch,
    /// knob press highlight, alt layer shown or hidden, or an optimistic value); module
    /// feedback arrives later.
    pub fn input(&mut self, event: InputEvent) -> bool {
        // A screen turned off by a screen action sleeps like the idle timer's: the next press
        // or turn only turns it back on, so nothing changes that you couldn't see. (The
        // release of that press finds nothing held, so it does nothing either.)
        if !self.screen_on && !matches!(event, InputEvent::ButtonUp(_)) {
            self.set_screen(true);
            return true;
        }
        match event {
            InputEvent::DialTurned { dial, delta } => {
                let Some(target) = self.active(&control_id(dial)).and_then(|l| l.turn_target()).cloned() else {
                    return false;
                };
                self.turn(&target, delta)
            }
            InputEvent::ButtonDown(Button::DialPress(d)) => {
                let control = control_id(d);
                let target = self.active(&control).and_then(|l| l.press_target()).cloned();
                self.pressed_alt[d.index()] = self.alt_held > 0;
                let alt_changed = self.press(control, target);
                let pressed_changed = !std::mem::replace(&mut self.pressed[d.index()], true);
                alt_changed || pressed_changed
            }
            InputEvent::ButtonUp(Button::DialPress(d)) => {
                let control = control_id(d);
                let alt_changed = self.release(&control) | self.release_selector(&control);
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
                    Button::PageLeft => self.navigate(Nav::PagePrev),
                    Button::PageRight => self.navigate(Nav::PageNext),
                    _ => false,
                }
            }
            // (A button can press a card-selecting knob.)
            InputEvent::ButtonUp(b) => self.release(&b.id()) | self.release_selector(&b.id()),
        }
    }

    /// Turn a binding.
    fn turn(&mut self, target: &BindingId, delta: i32) -> bool {
        match self.bindings.get(target) {
            Some(Target::ScreenBrightness { step }) => {
                let next = (self.screen_brightness as i32 + delta * step).clamp(1, 100) as u8;
                if next == self.screen_brightness {
                    return false;
                }
                self.screen_brightness = next;
                self.device_commands.push(DeviceCommand::Brightness(next));
                self.refresh_screen_feedback();
                true
            }
            Some(Target::ScrollColumns) => self.scroll_to((self.offset as i64 + delta as i64).max(0) as usize),
            Some(Target::CardSelect { .. }) => self.turn_selector(target, delta),
            Some(Target::Module { list: true, .. }) => self.scroll_list(target, delta),
            _ => {
                self.send(target, HostMsg::Turn { binding: target.clone(), delta });
                self.optimistic_turn(target, delta)
            }
        }
    }

    /// A binding's list, if it has anything in it, and the index of the highlighted item.
    fn list(&self, binding: &BindingId) -> Option<(&List, usize)> {
        let list = self.feedback.get(binding)?.list.as_ref().filter(|l| !l.items.is_empty())?;
        let selected = list.selected.as_deref().and_then(|s| list.position(s));
        let scrolled = self.highlights.get(binding).and_then(|(value, moved)| {
            // With nothing in effect to go back to, it stays put.
            let holds = selected.is_none() || moved.elapsed() < HIGHLIGHT_HOLDS;
            list.position(value).filter(|_| holds)
        });
        Some((list, scrolled.or(selected).unwrap_or(0)))
    }

    /// Move a list's highlight. Returns whether it moved.
    fn scroll_list(&mut self, binding: &BindingId, delta: i32) -> bool {
        let Some((list, at)) = self.list(binding) else { return false };
        let next = (at as i64 + delta as i64).clamp(0, list.items.len() as i64 - 1) as usize;
        let value = list.items[next].value.clone();
        self.highlights.insert(binding.clone(), (value, Instant::now()));
        next != at
    }

    /// Pick a list's highlighted item.
    fn select(&mut self, binding: &BindingId) {
        let Some((list, at)) = self.list(binding) else { return };
        let value = list.items[at].value.clone();
        // Keep it highlighted while the module puts it into effect.
        self.highlights.insert(binding.clone(), (value.clone(), Instant::now()));
        self.send(binding, HostMsg::Select { binding: binding.clone(), value });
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
            ModuleEvent::Feedback { binding, mut feedback } => {
                if !self.bindings.contains_key(&binding) {
                    return false;
                }
                if let Some(list) = &mut feedback.list {
                    // The highlight finds its item by value, so each may appear only once.
                    let mut seen = HashSet::new();
                    list.items.retain(|i| seen.insert(i.value.clone()));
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
                // Waking also undoes a screen action's "off", as it does the idle timer's.
                if !self.screen_on {
                    self.set_screen(true);
                }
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
            ModuleEvent::Data { module, values } => {
                let store = self.data.entry(module).or_default();
                let mut changed = false;
                for (key, value) in values {
                    changed |= if value.is_null() { store.remove(&key).is_some() } else { store.insert(key, value.clone()) != Some(value) };
                }
                changed
            }
        }
    }

    fn is_on_screen(&self, binding: &BindingId) -> bool {
        stays(binding) || self.on_screen.contains(binding)
    }

    fn fb(&self, binding: Option<&BindingId>) -> Option<&Feedback> {
        self.feedback.get(self.resolve(binding?)?)
    }

    /// A short description of what a binding does, for the alternate-actions panel:
    /// config label, else the action's reported label, else the action's name.
    fn describe(&self, label: Option<&String>, binding: Option<&BindingId>) -> String {
        if let Some(l) = label {
            return l.clone();
        }
        let Some(b) = binding else { return String::new() };
        if let (Some(knob), Some(pressed)) = (self.knob_above(b), self.resolve(b)) {
            return self.describe(knob.label.as_ref(), Some(pressed));
        }
        if let Some(l) = self.feedback.get(b).and_then(|f| f.label.clone()) {
            return l;
        }
        match self.bindings.get(b) {
            Some(Target::Module { name, .. }) => name.clone(),
            Some(Target::Alt) => "Alternate".into(),
            Some(Target::ScreenBrightness { .. }) => "Screen brightness".into(),
            Some(Target::Screen) => "Screen on/off".into(),
            Some(Target::Nav(Nav::PagePrev)) => "Previous page".into(),
            Some(Target::Nav(Nav::PageNext)) => "Next page".into(),
            Some(Target::Nav(Nav::ColumnPrev)) => "Previous column".into(),
            Some(Target::Nav(Nav::ColumnNext)) => "Next column".into(),
            Some(Target::ScrollColumns) => "Scroll columns".into(),
            Some(Target::CardSelect { .. }) => "Select cards".into(),
            Some(Target::PressKnob(_)) => "Press knob".into(),
            Some(Target::Nothing) => String::new(),
            None => String::new(),
        }
    }

    /// Flatten what's on screen into the key/value state themes bind against.
    pub fn theme_state(&self) -> State {
        let mut s = State::new();
        let n = self.columns.len();
        s.insert("view.offset".into(), Value::from(self.offset as u32));
        s.insert("view.count".into(), Value::from(n as u32));
        // The rest is about the columns that scroll: all of them, unless some are pinned.
        let places = self.places();
        let (page, scrolling) = (self.strip.page(), self.strip.len());
        let mut showing = places.iter().flatten().filter(|c| !self.strip.is_pinned(**c)).map(|c| *c as u32 + 1);
        let first = showing.next().unwrap_or(0);
        s.insert("view.first".into(), Value::from(first));
        s.insert("view.last".into(), Value::from(showing.last().unwrap_or(first)));
        s.insert("view.page".into(), Value::from((self.offset / page + 1) as u32));
        s.insert("view.pages".into(), Value::from(scrolling.div_ceil(page).max(1) as u32));
        // Where the window sits within them, as percentages, for a position bar.
        let pct = |x: usize| if scrolling == 0 { 0.0 } else { (x as f64 / scrolling as f64 * 100.0).min(100.0) };
        s.insert("view.start".into(), Value::from(pct(self.offset).round()));
        s.insert("view.size".into(), Value::from(pct(page.min(scrolling.saturating_sub(self.offset))).round()));
        s.insert("view.scrollable".into(), Value::from(scrolling > page));
        s.insert("alt.held".into(), Value::from(self.alt_held > 0));

        // Per visible column: whether it exists and its group, with where each run of the same
        // group starts and ends so themes can draw one heading across neighbouring columns.
        for slot in 0..WINDOW {
            let group = |slot: usize| places[slot].and_then(|i| self.columns[i].group.clone());
            let g = group(slot);
            let k = |field: &str| format!("col{}.{field}", slot + 1);
            s.insert(k("exists"), Value::from(places[slot].is_some()));
            s.insert(k("index"), Value::from(places[slot].map_or(0, |i| i as u32 + 1)));
            s.insert(k("pinned"), Value::from(places[slot].is_some_and(|i| self.strip.is_pinned(i))));
            // A colour slot (1-4) that stays with the column as the window scrolls.
            s.insert(k("tone"), Value::from(places[slot].map_or(slot, |i| self.strip.tone(i)) as u32 + 1));
            s.insert(k("group"), Value::from(g.clone().unwrap_or_default()));
            s.insert(k("grouped"), Value::from(g.is_some()));
            let start = g.is_some() && (slot == 0 || group(slot - 1) != g);
            let end = g.is_some() && (slot == WINDOW - 1 || group(slot + 1) != g);
            s.insert(k("group_start"), Value::from(start));
            s.insert(k("group_end"), Value::from(end));
        }

        let empty = ControlLayout::default();
        for control in config::CONTROL_IDS {
            let layout = self.normal(control).unwrap_or(&empty);
            let k = |field: &str| format!("{control}.{field}");
            let knob = config::is_knob(control);
            let default_label = control.strip_prefix("dial").map(|n| format!("Knob {n}")).unwrap_or_default();
            self.control_state(&mut s, control, layout, knob, default_label);
            if let Some(n) = control.strip_prefix("dial").and_then(|n| n.parse::<u8>().ok()) {
                s.insert(k("pressed"), Value::from(self.pressed[(n - 1) as usize]));
            }

            // What the alternate layer does with this control.
            let alt = self.alt(control);
            let (alt_main, alt_press) = match alt {
                Some(a) if knob => (a.turn_target(), a.press.as_ref().filter(|p| !self.is_nothing(p))),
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
        // Declared values that aren't there (yet) are empty rather than missing, for plugins' cards.
        for (id, m) in &self.modules {
            for d in &m.manifest.data {
                let none = if d.kind == DataKind::List { Value::Rows(vec![]) } else { Value::from("") };
                s.insert(format!("data.{id}.{}", d.key), none);
            }
        }
        // Media frames only matter to media cards (and would redraw the screen on every frame).
        for (module, values) in self.data.iter().filter(|(m, _)| m.as_str() != "media") {
            for (key, v) in values.iter().filter(|(_, v)| !v.is_null()) {
                s.insert(format!("data.{module}.{key}"), json_value(v));
            }
        }
        self.cards_state(&mut s, &chrono::Local::now());
        s
    }

    /// A control's display state under `prefix`: label, bound, text, active, muted, value
    /// (0-100) and `data.*`.
    fn control_state(&self, s: &mut State, prefix: &str, layout: &ControlLayout, knob: bool, default_label: String) {
        let k = |field: &str| format!("{prefix}.{field}");
        let (main, press) =
            if knob { (layout.turn_target(), layout.press_target()) } else { (layout.press.as_ref(), layout.press.as_ref()) };
        // A button that presses its knob shows the knob's action, under the knob's label.
        let knob_label = main.and_then(|b| self.knob_above(b)).and_then(|l| l.label.clone());
        let main = main.and_then(|b| self.resolve(b));
        let main_fb = self.fb(main);
        let press_fb = self.fb(press);

        let label = layout
            .label
            .clone()
            .or(knob_label.clone())
            .or_else(|| main_fb.and_then(|f| f.label.clone()))
            .or_else(|| press_fb.and_then(|f| f.label.clone()))
            .unwrap_or(default_label);
        s.insert(k("label"), Value::from(label));
        s.insert(k("bound"), Value::from(layout.is_bound()));
        let text = main_fb.and_then(|f| f.text.clone()).or_else(|| press_fb.and_then(|f| f.text.clone()));
        s.insert(k("text"), Value::from(text.unwrap_or_default()));
        let active = main_fb.and_then(|f| f.active).or_else(|| press_fb.and_then(|f| f.active));
        s.insert(k("active"), Value::from(active.unwrap_or(false)));
        // Muting is explicit (an action's `data.muted`), not inferred from `active`: a
        // screen-on button is active without being a mute.
        let muted = [main_fb, press_fb].into_iter().flatten().find_map(|f| f.data.get("muted").and_then(|m| m.as_bool()));
        s.insert(k("muted"), Value::from(muted.unwrap_or(false)));

        let percent = main.and_then(|b| {
            let v = self.feedback.get(b)?.value?;
            Some(match self.bindings.get(b) {
                Some(Target::Module { value: Some(spec), .. }) => spec.to_percent(v),
                _ => v.clamp(0.0, 100.0),
            })
        });
        s.insert(k("value"), Value::from(percent.unwrap_or(0.0).round()));

        // A card-selecting knob shows which card it's on.
        if let Some(selector) = main.filter(|b| self.is_card_select(b)) {
            if layout.label.is_none() && knob_label.is_none() {
                s.insert(k("label"), Value::from("Cards"));
            }
            let selected = self.selected_card(selector);
            let text = selected.map(|(at, _)| self.card_name(&self.cards[at])).unwrap_or_else(|| "None".into());
            s.insert(k("text"), Value::from(text));
            s.insert(k("active"), Value::from(selected.is_some_and(|(_, controlled)| controlled)));
        }

        if let Some((list, at)) = main.and_then(|b| self.list(b)) {
            let item = &list.items[at];
            s.insert(k("text"), Value::from(item.label.as_str()));
            s.insert(k("active"), Value::from(list.selected.as_ref() == Some(&item.value)));
            s.insert(k("value"), Value::from((at as f64 / (list.items.len() - 1).max(1) as f64 * 100.0).round()));
        }

        if let Some(fb) = main_fb {
            for (key, v) in &fb.data {
                s.insert(k(&format!("data.{key}")), json_value(v));
            }
        }
    }

    /// `cards.count` and `cardN.*` for each card at least partly on screen.
    fn cards_state<T: chrono::Datelike + chrono::Timelike>(&self, s: &mut State, now: &T) {
        let per_col = SLOT_COLUMNS as i64;
        let empty = ControlLayout::default();
        let mut count = 0u32;
        let marks = self.card_marks();
        for VisibleCard { index, card, x, w } in self.visible_cards() {
            count += 1;
            let p = format!("card{count}");
            let k = |field: &str| format!("{p}.{field}");
            // Position in slots, relative to the window's left edge.
            let end = x + w - 1;
            s.insert(k("type"), Value::from(card.kind.as_str()));
            for (field, v) in [
                ("x", x),
                ("y", card.y as i64),
                ("w", w),
                ("h", card.h as i64),
                ("col0", x.div_euclid(per_col)),
                ("half0", x.rem_euclid(per_col)),
                ("col1", end.div_euclid(per_col)),
                ("half1", end.rem_euclid(per_col)),
                ("column", card.column as i64 + 1),
            ] {
                s.insert(k(field), Value::from(v as f64));
            }
            s.insert(k("tall"), Value::from(card.tall));
            let mark = marks.get(&index);
            s.insert(k("highlighted"), Value::from(mark.is_some()));
            s.insert(k("controlled"), Value::from(mark == Some(&true)));

            let tone_column = match card.shows {
                CardShows::Column { index, .. } => index,
                _ => card.column,
            };
            s.insert(k("tone"), Value::from(self.strip.tone(tone_column) as u32 + 1));

            // The control it shows.
            let (layout, knob, default_label, pressed, column_button) = match &card.shows {
                CardShows::Nothing => (None, false, String::new(), false, None),
                CardShows::Column { index, button } => {
                    let col = self.columns.get(*index);
                    let slot = self.place_of(*index);
                    let name = match (button, slot) {
                        (false, Some(s)) => format!("Knob {}", s + 1),
                        (true, Some(s)) => format!("Button {}", s + 1),
                        (false, None) => format!("Column {} knob", index + 1),
                        (true, None) => format!("Column {} button", index + 1),
                    };
                    let pressed = !button && slot.is_some_and(|s| self.pressed[s] && !self.pressed_alt[s]);
                    let layout = col.map(|c| if *button { &c.button } else { &c.dial });
                    let pressed = pressed && !layout.and_then(|l| l.press_target()).is_some_and(|p| self.is_nothing(p));
                    // A knob's card also shows its column's button muting (e.g. volume + mute).
                    let column_button = if *button { None } else { col.map(|c| &c.button) };
                    (layout, !button, name, pressed, column_button)
                }
                CardShows::Global(id) => {
                    let name = match id.as_str() {
                        "mix" => "Mix",
                        "page_left" => "Page left",
                        _ => "Page right",
                    };
                    (self.global.get(id), false, name.to_string(), false, None)
                }
                CardShows::Data(..) => (None, false, String::new(), false, None),
            };
            let shows_control = matches!(card.shows, CardShows::Column { .. } | CardShows::Global(_));
            s.insert(k("has_control"), Value::from(shows_control));
            s.insert(k("has_data"), Value::from(matches!(card.shows, CardShows::Data(..))));
            self.control_state(s, &p, layout.unwrap_or(&empty), knob, default_label);
            if let Some(button) = column_button {
                let fb = self.fb(button.press.as_ref());
                if fb.and_then(|f| f.data.get("muted")).and_then(|m| m.as_bool()) == Some(true) {
                    s.insert(k("muted"), Value::from(true));
                }
            }
            s.insert(k("pressed"), Value::from(pressed));
            // The colour of its light, as the LED rules pick it (for button cards).
            let press = layout.and_then(|l| if knob { l.press_target() } else { l.press.as_ref() });
            let colour = match self.fb(press) {
                Some(Feedback { colour: Some(c), .. }) => c.0,
                Some(Feedback { active: Some(true), .. }) => ACCENT,
                _ if press.is_some() => DIM,
                _ => Rgb(42, 38, 56),
            };
            s.insert(k("colour"), Value::from(format!("#{:02x}{:02x}{:02x}", colour.0, colour.1, colour.2)));

            // One reading for the value, meter and status cards, from a control or a value:
            // `display` (text), `value` (0-100), `on`, `unit` and `available`.
            let get = |field: &str| s.get(&k(field)).cloned();
            let (display, percent, on, unit, available, label) = match &card.shows {
                CardShows::Data(module, key) => {
                    let spec = self.modules.get(module).and_then(|m| m.manifest.data_spec(key));
                    let v = self.data.get(module).and_then(|d| d.get(key));
                    let display = match (spec, v) {
                        (Some(spec), Some(v)) => spec.format(v),
                        (None, Some(v)) => json_value(v).display(),
                        _ => String::new(),
                    };
                    let percent = spec.zip(v).and_then(|(spec, v)| spec.percent(v)).unwrap_or(0.0);
                    let on = v.is_some_and(|v| match v {
                        serde_json::Value::Bool(b) => *b,
                        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
                        serde_json::Value::String(t) => !t.is_empty(),
                        _ => false,
                    });
                    let unit = spec.and_then(|s| s.unit.clone()).unwrap_or_default();
                    let label = spec.map(|s| s.label.clone()).unwrap_or_else(|| key.clone());
                    (display, percent, on, unit, v.is_some(), label)
                }
                _ => {
                    let text = get("text").map(|v| v.display()).unwrap_or_default();
                    let value = match get("value") {
                        Some(Value::Number(n)) => n,
                        _ => 0.0,
                    };
                    // A knob without text of its own shows its value as a percentage.
                    let (display, unit) = match (text.is_empty(), knob) {
                        (false, _) => (text, ""),
                        (true, true) => (value.to_string(), "%"),
                        (true, false) => (String::new(), ""),
                    };
                    let on = get("active") == Some(Value::from(true));
                    let bound = get("bound") == Some(Value::from(true));
                    let label = get("label").map(|v| v.display()).unwrap_or_default();
                    (display, value, on, unit.to_string(), bound, label)
                }
            };
            let label = card.settings.get("label").and_then(|l| l.as_str()).filter(|l| !l.trim().is_empty()).map(String::from).unwrap_or(label);
            s.insert(k("label"), Value::from(label));
            let display = if available { display } else { "\u{2013}".to_string() };
            // How long the text is, so a theme can size it to fit a small space (themes can't
            // measure text): in characters on one line, and on the longer of two lines.
            let shown = format!("{display}{}", if available { unit.as_str() } else { "" });
            s.insert(k("display_chars"), Value::from(shown.chars().count().max(1) as u32));
            s.insert(k("display_fit"), Value::from(two_line_fit(&shown) as u32));
            s.insert(k("display"), Value::from(display));
            s.insert(k("value"), Value::from(percent.round()));
            s.insert(k("on"), Value::from(on));
            s.insert(k("unit"), Value::from(if available { unit } else { String::new() }));
            s.insert(k("available"), Value::from(available));

            if let Some(settings) = card.settings.as_object() {
                for (key, v) in settings {
                    s.insert(k(&format!("settings.{key}")), json_value(v));
                }
            }
            if card.kind == "media" {
                let source = card.settings.get("source").and_then(|s| s.as_str()).map(str::trim).filter(|s| !s.is_empty());
                let (url, status, frame) = match source {
                    Some(src) => {
                        let key = cards::media_key(src);
                        let get = |field: &str| self.data.get("media").and_then(|d| d.get(&format!("{key}.{field}")));
                        let status = get("status").and_then(|s| s.as_str()).unwrap_or("Loading\u{2026}").to_string();
                        let frame = get("frame").and_then(|f| f.as_f64()).unwrap_or(0.0);
                        (format!("lh-media://{key}"), status, frame)
                    }
                    None => (String::new(), "Choose a picture or video".to_string(), 0.0),
                };
                s.insert(k("media"), Value::from(url));
                s.insert(k("media_status"), Value::from(status));
                s.insert(k("frame"), Value::from(frame));
            }
            if card.kind == "list" {
                self.list_state(s, &p, layout.filter(|_| knob).and_then(|l| l.turn_target()));
            }
            if card.kind == "clock" {
                let (time, ampm, date) = cards::clock_text(now, &card.settings);
                s.insert(k("time"), Value::from(time));
                s.insert(k("ampm"), Value::from(ampm));
                s.insert(k("date"), Value::from(date));
            }
        }
        s.insert("cards.count".into(), Value::from(count));
    }

    /// What a card is called: its label, what it shows, or else its type.
    fn card_name(&self, card: &PlacedCard) -> String {
        let own = card.settings.get("label").and_then(|l| l.as_str()).filter(|l| !l.trim().is_empty());
        if let Some(own) = own {
            return own.into();
        }
        let layout = match &card.shows {
            CardShows::Column { index, button } => self.columns.get(*index).map(|c| if *button { &c.button } else { &c.dial }),
            CardShows::Global(id) => self.global.get(id),
            CardShows::Nothing | CardShows::Data(..) => None,
        };
        let name = layout.map(|l| self.describe(l.label.as_ref(), l.turn_target().or(l.press.as_ref()))).unwrap_or_default();
        if !name.is_empty() {
            return name;
        }
        self.card_type(&card.kind).map(|t| t.name.to_string()).unwrap_or_default()
    }

    /// A list card's rows, where its highlight is, and what to say when there are none.
    fn list_state(&self, s: &mut State, prefix: &str, binding: Option<&BindingId>) {
        let k = |field: &str| format!("{prefix}.{field}");
        let list = binding.and_then(|b| self.list(b));
        let rows: Vec<State> = list
            .iter()
            .flat_map(|(list, at)| list.items.iter().enumerate().map(move |(i, item)| (list, *at, i, item)))
            .map(|(list, at, i, item)| {
                State::from([
                    ("label".into(), Value::from(item.label.as_str())),
                    ("number".into(), Value::from(i as u32 + 1)),
                    ("highlighted".into(), Value::from(i == at)),
                    ("selected".into(), Value::from(list.selected.as_ref() == Some(&item.value))),
                ])
            })
            .collect();
        let is_list = binding.is_some_and(|b| matches!(self.bindings.get(b), Some(Target::Module { list: true, .. })));
        let message = match (list.is_some(), is_list) {
            (true, _) => String::new(),
            (_, true) => self
                .fb(binding)
                .and_then(|f| f.text.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Nothing to choose from".into()),
            _ => "Bind its knob to a list".into(),
        };
        s.insert(k("message"), Value::from(message));
        s.insert(k("count"), Value::from(rows.len() as u32));
        s.insert(k("highlight"), Value::from(list.map_or(0, |(_, at)| at) as u32));
        s.insert(k("position"), Value::from(list.map_or(0, |(_, at)| at + 1) as u32));
        s.insert(k("rows"), Value::Rows(rows));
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
            match self.fb(Some(binding)) {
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
            (Light::PageLeft, "page_left", self.offset > 0),
            (Light::PageRight, "page_right", self.offset < self.strip.max_offset()),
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

/// Bindings that no scrolling takes off the device: the global buttons' and pinned alternates'.
fn stays(binding: &BindingId) -> bool {
    binding.starts_with("g.") || binding.starts_with('p')
}

/// A card's position across the four places (in slots) and how much of it shows, if any does.
/// It can run off the screen's edges, but not under a pinned column: a card the pinned column would
/// split shows in its widest part.
fn on_screen(card: &PlacedCard, places: &[Option<usize>; WINDOW]) -> Option<(i64, i64)> {
    let per_col = SLOT_COLUMNS as usize;
    let covers = card.x / per_col..=(card.x + card.w - 1) / per_col;
    let mut best: Option<(i64, i64)> = None;
    let mut slot = 0;
    while slot < WINDOW {
        let Some(first) = places[slot].filter(|c| covers.contains(c)) else {
            slot += 1;
            continue;
        };
        let start = slot;
        while slot + 1 < WINDOW && places[slot + 1] == Some(first + slot + 1 - start) && covers.contains(&(first + slot + 1 - start)) {
            slot += 1;
        }
        let last = first + slot - start;
        let from = if start == 0 { card.x } else { card.x.max(first * per_col) };
        let to = if slot == WINDOW - 1 { card.x + card.w } else { (card.x + card.w).min((last + 1) * per_col) };
        let x = (start * per_col) as i64 + from as i64 - (first * per_col) as i64;
        // Only what's inside the screen counts towards the widest part.
        let shown = |(x, w): (i64, i64)| (x + w).min((WINDOW * per_col) as i64) - x.max(0);
        let part = (x, (to - from) as i64);
        if shown(part) > 0 && best.is_none_or(|b| shown(part) > shown(b)) {
            best = Some(part);
        }
        slot += 1;
    }
    best
}

/// Characters on the longer line when `text` is split between words onto at most two lines,
/// as evenly as it can be.
fn two_line_fit(text: &str) -> usize {
    let words: Vec<&str> = text.split(' ').collect();
    let len = |ws: &[&str]| ws.join(" ").chars().count();
    (1..words.len()).map(|i| len(&words[..i]).max(len(&words[i..]))).fold(len(&words), usize::min).max(1)
}

fn json_value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Bool(b) => Value::from(*b),
        serde_json::Value::Number(n) => Value::from(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(t) => Value::from(t.as_str()),
        serde_json::Value::Null => Value::from(""),
        serde_json::Value::Array(items) => Value::Rows(
            items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let mut row: State = match item {
                        serde_json::Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), json_value(v))).collect(),
                        v => State::from([("value".into(), json_value(v))]),
                    };
                    row.insert("number".into(), Value::from(i as u32 + 1));
                    row
                })
                .collect(),
        ),
        other => Value::from(other.to_string()),
    }
}

fn control_id(d: Dial) -> String {
    format!("dial{}", d.number())
}
