//! The daemon's long-lived state: the bindings config, the action host built from it, and a
//! shared snapshot the local API reads (status, config, action catalogue, latest frame).
//!
//! Saving a config through the API replaces the host in place: the new config is validated
//! and written to disk, a new host starts with it, and the old one shuts down. The device
//! connection is unaffected. (Module state, such as `local` values, starts fresh.)

use anyhow::Context;
use lighthouse_actions::config::Config;
use lighthouse_actions::local::LocalModule;
use lighthouse_actions::manifest::ModuleManifest;
use lighthouse_actions::{ActionModule, Host, ModuleEvent};
use lighthouse_core::frame::Frame;
use lighthouse_system::SystemModule;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

/// The modules this build ships with.
pub fn builtin_modules() -> Vec<Box<dyn ActionModule>> {
    vec![Box::new(LocalModule::new()), Box::new(SystemModule::new())]
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub name: String,
    pub serial: String,
    pub firmware: String,
    /// True for `--no-device`: frames are rendered for the preview but sent nowhere.
    pub preview_only: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub device: Option<DeviceInfo>,
    /// Index of the leftmost visible column, and how many columns there are.
    pub offset: usize,
    pub column_count: usize,
    pub alt_held: bool,
    /// Bindings that were skipped (unknown module or action, wrong control).
    pub problems: Vec<String>,
    /// Awake, dimmed, or asleep (screen off from idling).
    pub power: Option<crate::power::PowerState>,
    /// Whether any module is keeping the device awake.
    pub kept_awake: bool,
    pub config_path: String,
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
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            status: Default::default(),
            config: Default::default(),
            manifests: Default::default(),
            frame: Default::default(),
            quality: AtomicU8::new(100),
            screen_on: AtomicBool::new(true),
        }
    }
}

/// Requests from the API that the main loop carries out.
pub enum Command {
    SetConfig { config: Config, reply: oneshot::Sender<Result<Vec<String>, String>> },
    /// Scroll the device to show columns starting at `offset`.
    SetView { offset: usize },
}

pub struct App {
    pub host: Host,
    pub events: mpsc::UnboundedReceiver<ModuleEvent>,
    config_path: PathBuf,
    pub shared: Arc<Shared>,
}

impl App {
    pub fn start(config: Config, config_path: PathBuf, shared: Arc<Shared>) -> anyhow::Result<Self> {
        let (host, events) = Host::start(&config, builtin_modules())?;
        let app = App { host, events, config_path, shared };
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
        s.kept_awake = self.host.keep_awake();
        s.config_path = self.config_path.display().to_string();
    }

    /// Validate, save and apply a new config. Returns the bindings that were skipped.
    pub async fn set_config(&mut self, config: Config) -> anyhow::Result<Vec<String>> {
        config.check()?;
        let (mut host, events) = Host::start(&config, builtin_modules())?;
        save_config(&self.config_path, &config)?;
        // Keep showing the same columns (clamped if some were removed).
        host.scroll_to(self.host.offset());
        let old = std::mem::replace(&mut self.host, host);
        self.events = events;
        old.shutdown().await;
        let problems = self.host.problems().to_vec();
        info!("config saved and applied ({} columns, {} problem(s))", config.columns.len(), problems.len());
        self.shared.quality.store(config.device.jpeg_quality, Ordering::Relaxed);
        *self.shared.config.write().unwrap() = Some(config);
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
        }
    }

    pub fn device_settings(&self) -> lighthouse_actions::config::DeviceSettings {
        self.shared.config.read().unwrap().as_ref().map(|c| c.device.clone()).unwrap_or_default()
    }

    pub fn set_device(&self, device: Option<DeviceInfo>) {
        self.shared.status.write().unwrap().device = device;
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
