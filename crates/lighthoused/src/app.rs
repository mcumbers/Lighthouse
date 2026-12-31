//! The daemon's long-lived state: the bindings config, the action host built from it, and a
//! shared snapshot the local API reads (status, config, action catalogue, latest frame).
//!
//! Saving a config through the API replaces the host in place: the new config is validated
//! and written to disk, a new host starts with it, and the old one shuts down. The device
//! connection is unaffected. (Module state, such as `local` values, starts fresh.)
//!
//! Plugins are different: their processes start once and outlive config saves (see
//! `lighthouse_actions::plugin`). Each new host gets a fresh adapter for every plugin. Their
//! module settings are edited on their own (`set_module_settings`), which restarts only that
//! plugin; secrets among them go to the OS keychain.

use anyhow::Context;
use lighthouse_actions::config::{Config, Mode};
use lighthouse_actions::local::LocalModule;
use lighthouse_actions::manifest::ModuleManifest;
use lighthouse_actions::plugin::{self, PluginHandle, PluginSpec, PluginState};
use lighthouse_actions::{ActionModule, Host, ModuleEvent};
use lighthouse_core::frame::Frame;
use lighthouse_core::plugin_cards::PluginCards;
use lighthouse_system::SystemModule;
use lighthouse_system::macros::MacroModule;
use serde::Serialize;
use serde_json::{Map, Value as Json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

/// The modules this build ships with.
pub fn builtin_modules(config: &Config) -> Vec<Box<dyn ActionModule>> {
    vec![Box::new(LocalModule::new()), Box::new(SystemModule::new()), Box::new(MacroModule::new(config.macros.clone()))]
}

/// Module ids plugins can't use.
const RESERVED_IDS: [&str; 4] = ["lighthouse", "local", "macro", "system"];

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub name: String,
    /// `mix_create` or `mix` (see [`lighthouse_beacn::Model`]).
    pub model: String,
    pub serial: String,
    pub firmware: String,
    /// True for `--no-device`: frames are rendered for the preview but sent nowhere.
    pub preview_only: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub device: Option<DeviceInfo>,
    /// The device the settings page is laid out for: the connected one, else the last one
    /// connected (remembered across runs), else the Mix Create.
    pub model: String,
    /// While there's no device: why the Mix Create couldn't be opened, if it's plugged in
    /// (another program has it, or Linux permissions are missing).
    pub device_problem: Option<DeviceProblem>,
    /// Index of the leftmost visible column, and how many columns there are.
    pub offset: usize,
    pub column_count: usize,
    pub alt_held: bool,
    /// Bindings that were skipped (unknown module or action, wrong control).
    pub problems: Vec<String>,
    /// Awake, or asleep (screen off from idling). Dimming is beacn-lib's, and not tracked.
    pub power: Option<crate::power::PowerState>,
    /// Whether any module is keeping the device awake.
    pub kept_awake: bool,
    pub config_path: String,
    /// Each plugin's state (running, connected, message), by id.
    pub modules: BTreeMap<String, PluginState>,
    /// Mackie Control mode's connection to the DAW, while that mode is on.
    pub mackie: Option<MackieState>,
    /// Updates: kept by the Lighthouse app (`lighthoused` doesn't update itself).
    pub update: UpdateStatus,
}

/// Why the Mix Create couldn't be opened: a few words for the tray menu, and the whole
/// message for the settings page.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceProblem {
    pub short: String,
    pub message: String,
}

/// Where updating Lighthouse stands, for the settings page and the tray menu.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateStatus {
    /// This copy has an updater: the app, not `lighthoused`.
    pub supported: bool,
    /// Why this copy can check but not install updates (a development build, or a Mac app
    /// that isn't in Applications yet), if it can't.
    pub cant_install: Option<String>,
    /// The version running.
    pub current: String,
    pub state: UpdateState,
    /// The newer version found, and its release notes.
    pub available: Option<String>,
    pub notes: Option<String>,
    /// While downloading: how far, 0-100 (absent when the size isn't known).
    pub progress: Option<u8>,
    /// What went wrong with the last check or update.
    pub error: Option<String>,
    /// When it last checked successfully (Unix seconds).
    pub checked_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    /// Downloaded and verified: Lighthouse is stopping to install it.
    Installing,
    Failed,
}

/// What the settings page can ask the app's updater to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateRequest {
    Check,
    Install,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MackieState {
    /// The DAW is talking.
    pub connected: bool,
    pub message: String,
}

/// The plugins, for the API.
#[derive(Default)]
pub struct Plugins {
    /// The running plugins.
    pub handles: Vec<PluginHandle>,
    /// What was found in the running plugins' folders, including their cards.
    pub specs: Vec<PluginSpec>,
    /// Installed but switched off (the config's `disabled_plugins`): listed, not started.
    pub disabled: Vec<PluginSpec>,
    /// Where plugins from the catalog are installed: the user's plugins folder.
    pub install_dir: Option<PathBuf>,
    /// Plugin folders that couldn't be loaded, and why.
    pub problems: Vec<String>,
    /// Where plugins are looked for, in order (later ones override earlier ones).
    pub folders: Vec<PathBuf>,
    /// Which secret fields have a stored value, by module id. (Kept here so showing the
    /// settings doesn't read the keychain each time.)
    pub secrets_set: BTreeMap<String, BTreeSet<String>>,
}

/// What the API can read without going through the main loop.
pub struct Shared {
    pub status: RwLock<Status>,
    pub config: RwLock<Option<Config>>,
    pub manifests: RwLock<Vec<ModuleManifest>>,
    /// The latest rendered frame, for the settings UI's live preview.
    pub frame: Mutex<Option<Arc<Frame>>>,
    /// JPEG quality for the device (from the config's device settings).
    pub quality: AtomicU8,
    /// False while a screen action has turned the screen off: the display loop keeps
    /// rendering (for the preview) but stops sending, since drawing turns the screen back on.
    pub screen_on: AtomicBool,
    pub plugins: RwLock<Plugins>,
    /// Mackie Control mode's MIDI connection, while that mode is on. It outlives config
    /// saves, so the DAW connection and what the DAW said survive them.
    pub mackie: Mutex<Option<lighthouse_mackie::Link>>,
    /// The media cards' players, and their current frames for the renderer.
    pub media: Arc<crate::media::Media>,
    /// Every image the screen can show: those frames, and plugins' pictures.
    pub pictures: Arc<crate::pictures::Pictures>,
    /// Set by the Lighthouse app: brings up its settings window (`POST /api/show-window`,
    /// which a second copy of the app sends instead of starting).
    pub show_window: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// Set by the Lighthouse app: passes `POST /api/update` requests to its updater.
    pub updater: Mutex<Option<Box<dyn Fn(UpdateRequest) + Send + Sync>>>,
    /// The screen's theme with the plugins' cards, which the display loop draws with (switched
    /// by config saves).
    pub theme: RwLock<Arc<lighthouse_core::theme::Theme>>,
    /// What `theme` was made from: the theme itself, and the cards added to it.
    look: Mutex<(Arc<lighthouse_core::theme::Theme>, Vec<PluginCards>)>,
    /// Where themes are found, and which one is loaded.
    pub themes: Mutex<crate::themes::Picker>,
    /// The settings API's key, new each time Lighthouse starts: every API request must carry
    /// it (see api.rs). The app hands it to its settings window; `lighthoused` prints a link
    /// with it.
    pub key: String,
}

impl Default for Shared {
    fn default() -> Self {
        let media = Arc::new(crate::media::Media::default());
        let theme = Arc::new(lighthouse_core::theme::Theme::from_html(""));
        Shared {
            status: Default::default(),
            config: Default::default(),
            manifests: Default::default(),
            frame: Default::default(),
            quality: AtomicU8::new(100),
            screen_on: AtomicBool::new(true),
            plugins: Default::default(),
            mackie: Default::default(),
            pictures: Arc::new(crate::pictures::Pictures::new(media.clone())),
            media,
            show_window: Default::default(),
            updater: Default::default(),
            theme: RwLock::new(theme.clone()),
            look: Mutex::new((theme, Vec::new())),
            themes: Mutex::new(crate::themes::Picker::new(Vec::new(), None)),
            key: new_key(),
        }
    }
}

/// 32 random bytes as hex.
fn new_key() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("the system's random number generator");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Shared {
    /// The settings page's address, with the key in the fragment (which browsers never send
    /// anywhere: the page reads it and sends it as a header).
    pub fn settings_url(&self, port: u16) -> String {
        // `?v`: past the page that versions before 1.4.0 let the window cache.
        format!("http://127.0.0.1:{port}/?v={}#key={}", env!("CARGO_PKG_VERSION"), self.key)
    }

    /// Switch to the theme `config` names, if that's a change. On a problem the current theme
    /// stays (and the problem is logged).
    pub fn apply_theme(&self, config: &Config) {
        match self.themes.lock().unwrap().pick(config) {
            Ok(Some(theme)) => self.set_theme(theme),
            Ok(None) => {}
            Err(e) => warn!("{e:#}"),
        }
        self.apply_plugin_cards();
    }

    pub fn set_theme(&self, theme: Arc<lighthouse_core::theme::Theme>) {
        let mut look = self.look.lock().unwrap();
        *self.theme.write().unwrap() = Arc::new(theme.with_plugins(&look.1));
        look.0 = theme;
    }

    /// Draw with the running plugins' cards, if they changed (which redraws the screen), and
    /// look for pictures in their folders.
    fn apply_plugin_cards(&self) {
        let specs = self.plugins.read().unwrap().specs.clone();
        self.pictures.set_plugins(specs.iter().map(|s| (s.manifest.id.clone(), s.dir.clone())).collect());
        let cards: Vec<PluginCards> = specs.into_iter().filter_map(|s| s.cards).collect();
        let mut look = self.look.lock().unwrap();
        if look.1 != cards {
            *self.theme.write().unwrap() = Arc::new(look.0.with_plugins(&cards));
            look.1 = cards;
        }
    }
}

/// Requests from the API that the main loop carries out.
pub enum Command {
    SetConfig { config: Config, reply: oneshot::Sender<Result<Vec<String>, String>> },
    /// Scroll the device to show columns starting at `offset`.
    SetView { offset: usize },
    /// Save a module's settings and restart it with them. Secret fields: a string stores it,
    /// `null` forgets it, leaving it out keeps what's stored.
    SetModuleSettings { module: String, values: Map<String, Json>, reply: oneshot::Sender<Result<(), String>> },
    /// Install a plugin from the catalog (already downloaded and checked), replacing the
    /// installed copy, and start it.
    InstallPlugin { id: String, archive: Vec<u8>, reply: oneshot::Sender<Result<(), String>> },
    /// Remove a plugin installed from the catalog.
    RemovePlugin { id: String, reply: oneshot::Sender<Result<(), String>> },
}

pub struct App {
    pub host: Host,
    pub events: mpsc::UnboundedReceiver<ModuleEvent>,
    config_path: PathBuf,
    pub shared: Arc<Shared>,
}

impl App {
    /// Start the plugins found in `plugin_folders` (but the disabled ones), then the host.
    pub fn start(config: Config, config_path: PathBuf, plugin_folders: Vec<PathBuf>, shared: Arc<Shared>) -> anyhow::Result<Self> {
        shared.plugins.write().unwrap().folders = plugin_folders;
        for spec in plan_plugins(&config, &shared).start {
            launch_plugin(&config, &spec, &shared);
        }
        shared.apply_plugin_cards();
        let (running, modules) = running_config(&config, &shared);
        let (host, events) = Host::start(&running, modules)?;
        shared.status.write().unwrap().model = remembered_model(&config_path).id().into();
        let app = App { host, events, config_path, shared };
        app.shared.media.set(app.host.media_sources(), app.host.event_sender());
        app.shared.quality.store(config.device.jpeg_quality, Ordering::Relaxed);
        *app.shared.config.write().unwrap() = Some(config);
        *app.shared.manifests.write().unwrap() = app.host.manifests();
        app.sync_status();
        Ok(app)
    }

    /// Refresh the parts of the shared status that come from the host.
    pub fn sync_status(&self) {
        let mut s = self.shared.status.write().unwrap();
        s.offset = self.host.offset();
        s.column_count = self.host.column_count();
        s.alt_held = self.host.alt_held();
        s.problems = self.host.problems().to_vec();
        s.problems.extend(self.shared.plugins.read().unwrap().problems.iter().cloned());
        s.kept_awake = self.host.keep_awake();
        s.config_path = self.config_path.display().to_string();
        s.mackie = self.shared.mackie.lock().unwrap().as_ref().map(|l| {
            let (connected, message) = l.state();
            MackieState { connected, message }
        });
    }

    /// Validate, save and apply a new config. Returns the bindings that were skipped.
    pub async fn set_config(&mut self, mut config: Config) -> anyhow::Result<Vec<String>> {
        config.check()?;
        // Module settings are saved on their own; keep the current ones.
        config.modules = self.shared.config.read().unwrap().as_ref().map(|c| c.modules.clone()).unwrap_or_default();
        // Plugins switched on or off, or added to or removed from their folders.
        sync_plugins(&config, &self.shared).await;
        let (running, modules) = running_config(&config, &self.shared);
        let (mut host, events) = Host::start(&running, modules)?;
        save_config(&self.config_path, &config)?;
        // Keep showing the same columns (clamped if some were removed).
        host.scroll_to(self.host.offset());
        let old = std::mem::replace(&mut self.host, host);
        self.events = events;
        self.shared.media.set(self.host.media_sources(), self.host.event_sender());
        old.shutdown().await;
        let problems = self.host.problems().to_vec();
        info!("config saved and applied ({} columns, {} problem(s))", config.columns.len(), problems.len());
        self.shared.quality.store(config.device.jpeg_quality, Ordering::Relaxed);
        self.shared.apply_theme(&config);
        *self.shared.config.write().unwrap() = Some(config);
        // Plugins may have come or gone, and their actions with them.
        *self.shared.manifests.write().unwrap() = self.host.manifests();
        self.sync_status();
        Ok(problems)
    }

    pub async fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::SetConfig { config, reply } => {
                let result = self.set_config(config).await.map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    warn!("rejected config: {e}");
                }
                let _ = reply.send(result);
            }
            Command::SetView { offset } => {
                self.host.scroll_to(offset);
                self.sync_status();
            }
            Command::SetModuleSettings { module, values, reply } => {
                let result = self.set_module_settings(&module, values).await.map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    warn!("rejected settings for {module}: {e}");
                }
                let _ = reply.send(result);
            }
            Command::InstallPlugin { id, archive, reply } => {
                let result = self.install_plugin(&id, archive).await.map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    warn!("installing plugin {id}: {e}");
                }
                let _ = reply.send(result);
            }
            Command::RemovePlugin { id, reply } => {
                let result = self.remove_plugin(&id).await.map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    warn!("removing plugin {id}: {e}");
                }
                let _ = reply.send(result);
            }
        }
    }

    /// Stop the plugin if it's running (Windows can't replace a running program), unpack the
    /// new copy over the installed one, and apply: the plugins and the host restart around it.
    async fn install_plugin(&mut self, id: &str, archive: Vec<u8>) -> anyhow::Result<()> {
        let dir = self.shared.plugins.read().unwrap().install_dir.clone().context("there's no folder to install plugins into")?;
        self.stop_plugin(id).await;
        let id_owned = id.to_string();
        tokio::task::spawn_blocking(move || crate::catalog::unpack(&id_owned, &archive, &dir)).await??;
        info!("plugin {id} installed");
        self.reapply().await
    }

    /// Stop the plugin and delete its folder. Only plugins in the install folder can go: the
    /// ones Lighthouse ships with stay (they can be switched off instead).
    async fn remove_plugin(&mut self, id: &str) -> anyhow::Result<()> {
        let dir = self.shared.plugins.read().unwrap().install_dir.clone().context("there's no plugins folder")?;
        let folder = crate::catalog::installed_folder(&dir, id).with_context(|| format!("{id} isn't installed in {}", dir.display()))?;
        self.stop_plugin(id).await;
        tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&folder)).await??;
        info!("plugin {id} removed");
        self.reapply().await
    }

    async fn stop_plugin(&self, id: &str) {
        let handle = {
            let mut p = self.shared.plugins.write().unwrap();
            let i = p.handles.iter().position(|h| h.id() == id);
            i.map(|i| p.handles.remove(i))
        };
        if let Some(h) = handle {
            h.stop().await;
        }
    }

    /// Apply the current config again: finds the plugins afresh and restarts the host.
    async fn reapply(&mut self) -> anyhow::Result<()> {
        let config = self.shared.config.read().unwrap().clone().context("no config loaded")?;
        self.set_config(config).await?;
        Ok(())
    }

    /// Save a plugin's module settings (secrets to the keychain) and restart it with them.
    pub async fn set_module_settings(&mut self, module: &str, values: Map<String, Json>) -> anyhow::Result<()> {
        let handle = self.shared.plugins.read().unwrap().handles.iter().find(|h| h.id() == module).cloned();
        let Some(handle) = handle else { anyhow::bail!("no plugin {module:?}") };
        let fields = handle.manifest().settings.clone();

        let mut plain = Map::new();
        let mut secret_changes: Vec<(String, Option<String>)> = Vec::new();
        for f in &fields {
            let Some(key) = f.get("key").and_then(|k| k.as_str()) else { continue };
            let value = values.get(key);
            if is_secret(f) {
                match value {
                    Some(Json::String(s)) if !s.is_empty() => secret_changes.push((key.into(), Some(s.clone()))),
                    Some(Json::Null) => secret_changes.push((key.into(), None)),
                    _ => {}
                }
            } else if let Some(v) = value.filter(|v| !v.is_null()) {
                plain.insert(key.into(), v.clone());
            }
        }

        // The keychain can block (macOS may ask first), so keep it off the async threads.
        let id = module.to_string();
        let changes = secret_changes.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            for (key, value) in changes {
                match value {
                    Some(v) => crate::secrets::set(&id, &key, &v)?,
                    None => crate::secrets::delete(&id, &key)?,
                }
            }
            Ok(())
        })
        .await??;
        {
            let mut p = self.shared.plugins.write().unwrap();
            let set = p.secrets_set.entry(module.into()).or_default();
            for (key, value) in &secret_changes {
                if value.is_some() {
                    set.insert(key.clone());
                } else {
                    set.remove(key);
                }
            }
        }

        let mut config = self.shared.config.read().unwrap().clone().context("no config loaded")?;
        if plain.is_empty() {
            config.modules.remove(module);
        } else {
            config.modules.insert(module.into(), Json::Object(plain));
        }
        save_config(&self.config_path, &config)?;
        let manifest = handle.manifest().clone();
        let settings = tokio::task::spawn_blocking({
            let config = config.clone();
            move || resolve_settings(&config, &manifest)
        })
        .await?;
        *self.shared.config.write().unwrap() = Some(config);
        handle.configure(settings);
        info!("settings for {module} saved; restarting it");
        Ok(())
    }

    /// Stop every plugin process.
    pub async fn stop_plugins(shared: &Shared) {
        let handles = shared.plugins.read().unwrap().handles.clone();
        for h in &handles {
            h.stop().await;
        }
    }

    pub fn device_settings(&self) -> lighthouse_actions::config::DeviceSettings {
        self.shared.config.read().unwrap().as_ref().map(|c| c.device.clone()).unwrap_or_default()
    }

    pub fn set_device(&self, device: Option<DeviceInfo>) {
        let mut status = self.shared.status.write().unwrap();
        if let Some(d) = &device
            && status.model != d.model
        {
            status.model = d.model.clone();
            if !d.preview_only {
                remember_model(&self.config_path, &d.model);
            }
        }
        status.device = device;
    }
}

/// The last device model connected, kept next to the config (`last-device`), so a Mix owner's
/// settings page shows the Mix even before it's plugged in.
fn remembered_model(config_path: &Path) -> lighthouse_beacn::Model {
    let file = config_path.with_file_name("last-device");
    std::fs::read_to_string(file)
        .ok()
        .and_then(|s| lighthouse_beacn::Model::from_id(s.trim()))
        .unwrap_or(lighthouse_beacn::Model::MixCreate)
}

fn remember_model(config_path: &Path, model: &str) {
    if let Err(e) = std::fs::write(config_path.with_file_name("last-device"), format!("{model}
")) {
        warn!("couldn't remember the device model: {e}");
    }
}

/// The modules for a new host: the built-in ones and an adapter for each plugin.
/// What the host runs: the config itself, or in Mackie Control mode its fixed layout, with
/// the `mackie` module. Starts the Mackie link (or restarts it for new ports) or stops it.
fn running_config(config: &Config, shared: &Shared) -> (Config, Vec<Box<dyn ActionModule>>) {
    let mut modules = modules(config, shared);
    let mut link = shared.mackie.lock().unwrap();
    if config.mode != Mode::Mackie {
        link.take();
        return (config.clone(), modules);
    }
    if link.as_ref().is_none_or(|l| *l.ports() != config.mackie) {
        // Close the old ports first: on macOS the new ones may have the same name.
        link.take();
        *link = Some(lighthouse_mackie::Link::start(config.mackie.clone()));
    }
    modules.push(link.as_ref().expect("just started").module());
    (lighthouse_mackie::mackie_config(config), modules)
}

fn modules(config: &Config, shared: &Shared) -> Vec<Box<dyn ActionModule>> {
    let mut m = builtin_modules(config);
    m.extend(shared.plugins.read().unwrap().handles.iter().map(|h| h.module()));
    m
}

fn is_secret(field: &Json) -> bool {
    field.get("type").and_then(|t| t.as_str()) == Some("secret")
}

/// A module's settings as it receives them: each field's default, then what the config
/// holds, then the secrets from the keychain.
fn resolve_settings(config: &Config, manifest: &ModuleManifest) -> Json {
    let saved = config.modules.get(&manifest.id).and_then(|v| v.as_object());
    let mut out = Map::new();
    for f in &manifest.settings {
        let Some(key) = f.get("key").and_then(|k| k.as_str()) else { continue };
        let value = if is_secret(f) {
            crate::secrets::get(&manifest.id, key).map(Json::String)
        } else {
            saved.and_then(|s| s.get(key)).cloned().or_else(|| f.get("default").cloned())
        };
        if let Some(v) = value {
            out.insert(key.into(), v);
        }
    }
    Json::Object(out)
}

/// What finding the plugins again means for the running ones.
struct PluginPlan {
    start: Vec<PluginSpec>,
    stop: Vec<PluginHandle>,
}

/// Find the plugins in their folders and compare with what's running: new and re-enabled
/// plugins start; removed and disabled ones stop; ones whose folder or `plugin.json` changed
/// restart; the rest keep running. Updates the disabled list and the problems.
fn plan_plugins(config: &Config, shared: &Shared) -> PluginPlan {
    let mut p = shared.plugins.write().unwrap();
    let (specs, mut problems) = plugin::discover(&p.folders);
    let mut keep = Vec::new();
    let mut start = Vec::new();
    let mut disabled = Vec::new();
    let mut running = Vec::new();
    for spec in specs {
        let id = spec.manifest.id.clone();
        if RESERVED_IDS.contains(&id.as_str()) {
            problems.push(format!("plugin {}: the id {id:?} belongs to a built-in module", spec.dir.display()));
            continue;
        }
        if config.disabled_plugins.contains(&id) {
            disabled.push(spec);
            continue;
        }
        running.push(spec.clone());
        match p.handles.iter().find(|h| h.id() == id) {
            Some(h) if h.dir() == Some(spec.dir.as_path()) && *h.manifest() == spec.manifest => keep.push(h.clone()),
            _ => start.push(spec),
        }
    }
    let stop: Vec<PluginHandle> = p.handles.iter().filter(|h| !keep.iter().any(|k| k.id() == h.id())).cloned().collect();
    for h in &stop {
        p.secrets_set.remove(h.id());
    }
    for problem in &problems {
        warn!("{problem}");
    }
    p.handles = keep;
    p.specs = running;
    p.disabled = disabled;
    p.problems = problems;
    PluginPlan { start, stop }
}

/// Start one plugin with its settings.
fn launch_plugin(config: &Config, spec: &PluginSpec, shared: &Shared) {
    let id = spec.manifest.id.clone();
    let settings = resolve_settings(config, &spec.manifest);
    let set: BTreeSet<String> = spec
        .manifest
        .settings
        .iter()
        .filter(|f| is_secret(f))
        .filter_map(|f| f.get("key").and_then(|k| k.as_str()))
        .filter(|k| settings.get(*k).is_some())
        .map(String::from)
        .collect();
    info!("plugin {id}: {} ({})", spec.manifest.name, spec.dir.display());
    let handle = PluginHandle::start(spec, settings);
    let mut p = shared.plugins.write().unwrap();
    p.secrets_set.insert(id, set);
    p.handles.push(handle);
}

/// Bring the running plugins in line with their folders and the config (see [`plan_plugins`]).
async fn sync_plugins(config: &Config, shared: &Shared) {
    let plan = plan_plugins(config, shared);
    for h in &plan.stop {
        info!("plugin {}: stopping", h.id());
        h.stop().await;
    }
    for spec in &plan.start {
        launch_plugin(config, spec, shared);
    }
}

/// Write atomically: a crash mid-save never leaves a half-written config.
fn save_config(path: &Path, config: &Config) -> anyhow::Result<()> {
    let json = serde_json::to_string_pretty(config)? + "\n";
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// The user's config file. Without `--config`, it lives in the OS config directory
/// (`%APPDATA%\Lighthouse\config.json`, `~/Library/Application Support/Lighthouse/config.json`)
/// and is created from the shipped default on first run, so saving from the settings UI never
/// touches the default.
pub fn user_config_path(default: &Path) -> anyhow::Result<PathBuf> {
    let dir = dirs::config_dir().context("no user config directory")?.join("Lighthouse");
    let path = dir.join("config.json");
    if !path.exists() {
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(default, &path).with_context(|| format!("creating {} from {}", path.display(), default.display()))?;
        info!("created {} from the default config", path.display());
    }
    Ok(path)
}
