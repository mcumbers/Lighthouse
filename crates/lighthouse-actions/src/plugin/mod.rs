//! Plugin modules: separate processes that talk JSON-RPC over stdio ([`protocol`]).
//!
//! A plugin is a folder holding a `plugin.json`: its module manifest (actions, settings form)
//! plus the command that runs it. [`discover`] finds them; [`PluginHandle::start`] runs one.
//!
//! **A plugin process outlives the host.** Saving a config replaces the [`Host`](crate::Host)
//! and every built-in module, but restarting an integration's process (and its connection to
//! OBS or Home Assistant) on every save would be slow and visible. So each plugin runs under a
//! supervisor owned by the daemon, and each host gets a thin adapter ([`PluginHandle::module`])
//! that forwards to it. The supervisor keeps the current bindings, so it can replay them after
//! the process restarts.
//!
//! - **Crashes** restart the process with a growing delay (1 s, doubling to 30 s; reset after
//!   a minute of running). Meanwhile the module shows as disconnected, with the reason.
//! - **Settings changes** restart it at once with the new settings.
//! - **Hosts overlap** while a config is applied: the new host adds its bindings before the
//!   old one is shut down. Each adapter is an *owner*; removing an owner removes only the
//!   bindings it still owns, so the old host leaving never removes the new host's bindings.

pub mod protocol;

use crate::manifest::{ModuleManifest, Slot};
use crate::module::{ActionModule, BindingId, HostMsg, ModuleCtx};
use async_trait::async_trait;
use lighthouse_core::plugin_cards::PluginCards;
use protocol::{Message, method};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

/// How long a plugin has to answer `initialize`.
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a turn waits for the plugin's ack before the next one is sent anyway.
const TURN_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Running at least this long counts as healthy: the next crash restarts quickly again.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);

// ---------- discovery ----------

/// A plugin found on disk.
#[derive(Debug, Clone)]
pub struct PluginSpec {
    pub manifest: ModuleManifest,
    /// The plugin's folder; its command runs here.
    pub dir: PathBuf,
    /// Program and arguments.
    pub run: Vec<String>,
    /// Its cards' markup and styles, if it has cards.
    pub cards: Option<PluginCards>,
}

/// The folder in a plugin's own that its cards and pictures are in.
pub const ASSETS: &str = "assets";

#[derive(Deserialize)]
struct PluginFile {
    #[serde(flatten)]
    manifest: ModuleManifest,
    run: Vec<String>,
    protocol: u32,
}

/// Load one plugin folder's `plugin.json`.
pub fn load(dir: &Path) -> anyhow::Result<PluginSpec> {
    let path = dir.join("plugin.json");
    let text = std::fs::read_to_string(&path)?;
    let file: PluginFile = serde_json::from_str(&text)?;
    let id = &file.manifest.id;
    anyhow::ensure!(
        !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        "id {id:?} should be letters, digits, - and _"
    );
    anyhow::ensure!(
        file.protocol == protocol::PROTOCOL,
        "speaks protocol {}, but this Lighthouse speaks {}",
        file.protocol,
        protocol::PROTOCOL
    );
    anyhow::ensure!(!file.run.is_empty() && !file.run[0].is_empty(), "\"run\" names no program");
    let cards = load_cards(dir, &file.manifest)?;
    Ok(PluginSpec { manifest: file.manifest, dir: dir.to_path_buf(), run: file.run, cards })
}

/// The markup for the cards a plugin declares: a `<template>` for each in `assets/cards.html`.
fn load_cards(dir: &Path, manifest: &ModuleManifest) -> anyhow::Result<Option<PluginCards>> {
    if manifest.cards.is_empty() {
        return Ok(None);
    }
    let path = dir.join(ASSETS).join("cards.html");
    let html = std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
    let cards = PluginCards::parse(&manifest.id, &html);
    for (i, c) in manifest.cards.iter().enumerate() {
        c.check()?;
        anyhow::ensure!(cards.has(&c.id), "assets/cards.html has no <template data-card={:?}>", c.id);
        anyhow::ensure!(!manifest.cards[..i].iter().any(|o| o.id == c.id), "two cards have the id {:?}", c.id);
    }
    Ok(Some(cards))
}

/// Find plugins: each folder in `dirs` that holds a `plugin.json`. A later folder's plugin
/// replaces an earlier one with the same id (so a user's copy overrides a shipped one).
/// Missing folders are skipped. Returns the plugins and a description of each one that
/// couldn't be loaded.
pub fn discover(dirs: &[PathBuf]) -> (Vec<PluginSpec>, Vec<String>) {
    let mut found: BTreeMap<String, PluginSpec> = BTreeMap::new();
    let mut problems = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.join("plugin.json").is_file()).collect();
        folders.sort();
        for folder in folders {
            match load(&folder) {
                Ok(spec) => {
                    if let Some(old) = found.get(&spec.manifest.id) {
                        info!("plugin {} in {} replaces the one in {}", spec.manifest.id, folder.display(), old.dir.display());
                    }
                    found.insert(spec.manifest.id.clone(), spec);
                }
                Err(e) => problems.push(format!("plugin {}: {e:#}", folder.display())),
            }
        }
    }
    (found.into_values().collect(), problems)
}

// ---------- launching ----------

/// A running plugin's pipes.
pub struct Transport {
    /// The plugin's output (its stdout).
    pub reader: Box<dyn AsyncBufRead + Send + Unpin>,
    /// The plugin's input (its stdin).
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// The process, if it is one (tests run plugins in-process).
    pub child: Option<Child>,
}

/// Starts a plugin. Called inside the supervisor's task, so it can spawn tasks.
pub trait Launcher: Send + Sync + 'static {
    fn launch(&self) -> std::io::Result<Transport>;
}

struct ProcessLauncher {
    id: String,
    program: PathBuf,
    args: Vec<String>,
    dir: PathBuf,
}

impl ProcessLauncher {
    fn new(spec: &PluginSpec) -> Self {
        ProcessLauncher {
            id: spec.manifest.id.clone(),
            program: resolve_program(&spec.dir, &spec.run[0]),
            args: spec.run[1..].to_vec(),
            dir: spec.dir.clone(),
        }
    }
}

/// A path is relative to the plugin's folder. A bare name is looked for in the plugin's
/// folder, then next to the Lighthouse executable (where plugins built with Lighthouse
/// land), then on the PATH.
fn resolve_program(dir: &Path, program: &str) -> PathBuf {
    let p = Path::new(program);
    if p.is_absolute() || p.components().count() > 1 {
        return dir.join(p);
    }
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    for base in std::iter::once(dir.to_path_buf()).chain(exe_dir) {
        for name in [program.to_string(), format!("{program}{}", std::env::consts::EXE_SUFFIX)] {
            let candidate = base.join(&name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(program)
}

impl Launcher for ProcessLauncher {
    fn launch(&self) -> std::io::Result<Transport> {
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.args(&self.args)
            .current_dir(&self.dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            // No console window of its own if Lighthouse runs without one.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            std::io::Error::new(e.kind(), format!("couldn't run {}: {e}", self.program.display()))
        })?;
        let stdout = child.stdout.take().expect("piped");
        let stdin = child.stdin.take().expect("piped");
        if let Some(stderr) = child.stderr.take() {
            let id = self.id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    info!(plugin = %id, "{line}");
                }
            });
        }
        Ok(Transport { reader: Box::new(BufReader::new(stdout)), writer: Box::new(stdin), child: Some(child) })
    }
}

// ---------- the handle ----------

/// A plugin's state, for the settings UI.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PluginState {
    /// The process is up and answered `initialize`.
    pub running: bool,
    /// Running, and the plugin reports being connected to its service.
    pub connected: bool,
    pub message: Option<String>,
}

/// A supervised plugin. Clone it freely; [`PluginHandle::stop`] ends it.
#[derive(Clone)]
pub struct PluginHandle {
    inner: Arc<Inner>,
}

struct Inner {
    manifest: ModuleManifest,
    dir: Option<PathBuf>,
    tx: mpsc::UnboundedSender<Cmd>,
    state: Arc<Mutex<PluginState>>,
    next_owner: AtomicU64,
}

enum Cmd {
    Attach { owner: u64, ctx: ModuleCtx },
    Detach { owner: u64 },
    Host { owner: u64, msg: HostMsg, ack: Option<oneshot::Sender<()>> },
    Request { method: &'static str, params: Json, reply: oneshot::Sender<Result<Json, String>> },
    Configure(Json),
    Stop(oneshot::Sender<()>),
}

impl PluginHandle {
    /// Run the plugin's process with these module settings (secrets included).
    pub fn start(spec: &PluginSpec, settings: Json) -> Self {
        Self::spawn(spec.manifest.clone(), Some(spec.dir.clone()), Arc::new(ProcessLauncher::new(spec)), settings)
    }

    /// Run a plugin some other way (tests run them in-process).
    pub fn with_launcher(manifest: ModuleManifest, launcher: Arc<dyn Launcher>, settings: Json) -> Self {
        Self::spawn(manifest, None, launcher, settings)
    }

    fn spawn(manifest: ModuleManifest, dir: Option<PathBuf>, launcher: Arc<dyn Launcher>, settings: Json) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let state = Arc::new(Mutex::new(PluginState { message: Some("Starting".into()), ..Default::default() }));
        let sup = Supervisor {
            id: manifest.id.clone(),
            launcher,
            rx,
            state: state.clone(),
            settings,
            bindings: BTreeMap::new(),
            ctx: None,
            keep_awake: BTreeSet::new(),
            data: BTreeMap::new(),
            plugin_status: (false, None),
            down_reason: Some("Starting".into()),
        };
        tokio::spawn(sup.run());
        PluginHandle { inner: Arc::new(Inner { manifest, dir, tx, state, next_owner: AtomicU64::new(1) }) }
    }

    pub fn id(&self) -> &str {
        &self.inner.manifest.id
    }

    pub fn manifest(&self) -> &ModuleManifest {
        &self.inner.manifest
    }

    /// The plugin's folder (none for in-process test plugins).
    pub fn dir(&self) -> Option<&Path> {
        self.inner.dir.as_deref()
    }

    pub fn state(&self) -> PluginState {
        self.inner.state.lock().unwrap().clone()
    }

    /// An [`ActionModule`] for one host, forwarding to this plugin.
    pub fn module(&self) -> Box<dyn ActionModule> {
        Box::new(PluginModule {
            manifest: self.inner.manifest.clone(),
            tx: self.inner.tx.clone(),
            owner: self.inner.next_owner.fetch_add(1, Ordering::Relaxed),
        })
    }

    /// Ask the plugin for a dynamic select field's choices.
    pub async fn options(&self, action: &str, field: &str, settings: Json) -> Result<Json, String> {
        let params = json!({ "action": action, "field": field, "settings": settings });
        self.request(method::OPTIONS, params).await
    }

    async fn request(&self, method: &'static str, params: Json) -> Result<Json, String> {
        let (reply, rx) = oneshot::channel();
        self.inner.tx.send(Cmd::Request { method, params, reply }).map_err(|_| "the plugin has stopped".to_string())?;
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("the plugin stopped before answering".into()),
            Err(_) => Err("the plugin didn't answer in time".into()),
        }
    }

    /// Restart the plugin with new module settings.
    pub fn configure(&self, settings: Json) {
        let _ = self.inner.tx.send(Cmd::Configure(settings));
    }

    /// Ask the plugin to shut down, ending it if it doesn't within two seconds.
    pub async fn stop(&self) {
        let (done, rx) = oneshot::channel();
        if self.inner.tx.send(Cmd::Stop(done)).is_ok() {
            let _ = tokio::time::timeout(STOP_TIMEOUT * 3, rx).await;
        }
    }
}

// ---------- the adapter each host gets ----------

struct PluginModule {
    manifest: ModuleManifest,
    tx: mpsc::UnboundedSender<Cmd>,
    owner: u64,
}

#[async_trait]
impl ActionModule for PluginModule {
    fn manifest(&self) -> ModuleManifest {
        self.manifest.clone()
    }

    async fn start(&mut self, ctx: &ModuleCtx) {
        let _ = self.tx.send(Cmd::Attach { owner: self.owner, ctx: ctx.clone() });
    }

    async fn handle(&mut self, msg: HostMsg, _ctx: &ModuleCtx) -> anyhow::Result<()> {
        match msg {
            HostMsg::Shutdown => {
                let _ = self.tx.send(Cmd::Detach { owner: self.owner });
            }
            // Wait for the plugin's ack, so turns arriving meanwhile are added together.
            msg @ HostMsg::Turn { .. } => {
                let (ack, rx) = oneshot::channel();
                if self.tx.send(Cmd::Host { owner: self.owner, msg, ack: Some(ack) }).is_ok() {
                    let _ = tokio::time::timeout(TURN_TIMEOUT, rx).await;
                }
            }
            msg => {
                let _ = self.tx.send(Cmd::Host { owner: self.owner, msg, ack: None });
            }
        }
        Ok(())
    }
}

// ---------- the supervisor ----------

struct Bound {
    owner: u64,
    action: String,
    slot: Slot,
    settings: Json,
    visible: bool,
}

struct Supervisor {
    id: String,
    launcher: Arc<dyn Launcher>,
    rx: mpsc::UnboundedReceiver<Cmd>,
    state: Arc<Mutex<PluginState>>,
    settings: Json,
    bindings: BTreeMap<BindingId, Bound>,
    /// The current host's context, and which adapter it belongs to.
    ctx: Option<(u64, ModuleCtx)>,
    /// Keep-awake reasons the running plugin holds.
    keep_awake: BTreeSet<String>,
    /// The latest of the running plugin's published values.
    data: BTreeMap<String, Json>,
    /// What the plugin last said about its own connection.
    plugin_status: (bool, Option<String>),
    /// Why the process isn't running, when it isn't.
    down_reason: Option<String>,
}

enum Ended {
    /// Stop requested, or every handle dropped.
    Stopped,
    /// New settings: start again now.
    Reconfigure,
    Failed(String),
}

/// A request the running plugin hasn't answered yet.
enum Pending {
    Initialize,
    Ack(oneshot::Sender<()>),
    Reply(oneshot::Sender<Result<Json, String>>),
}

/// What a command means for the running session.
enum Flow {
    Continue,
    Stop(Option<oneshot::Sender<()>>),
    Reconfigure,
}

impl Supervisor {
    async fn run(mut self) {
        let mut backoff = FIRST_BACKOFF;
        let mut stopped: Option<oneshot::Sender<()>> = None;
        loop {
            let started = Instant::now();
            let ended = match self.launcher.launch() {
                Ok(t) => self.session(t, &mut stopped).await,
                Err(e) => Ended::Failed(e.to_string()),
            };
            self.after_session();
            match ended {
                Ended::Stopped => break,
                Ended::Reconfigure => {
                    backoff = FIRST_BACKOFF;
                    self.set_down("Restarting with new settings".into());
                }
                Ended::Failed(reason) => {
                    if started.elapsed() >= HEALTHY_AFTER {
                        backoff = FIRST_BACKOFF;
                    }
                    warn!(plugin = %self.id, "{reason}; restarting in {} s", backoff.as_secs());
                    self.set_down(format!("{reason}; restarting in {} s", backoff.as_secs()));
                    match self.wait_offline(backoff, &mut stopped).await {
                        Flow::Stop(_) => break,
                        Flow::Reconfigure => backoff = FIRST_BACKOFF,
                        Flow::Continue => backoff = (backoff * 2).min(MAX_BACKOFF),
                    }
                }
            }
        }
        self.set_down("Stopped".into());
        if let Some(done) = stopped {
            let _ = done.send(());
        }
    }

    /// Between runs: keep track of bindings until it's time to start again.
    async fn wait_offline(&mut self, delay: Duration, stopped: &mut Option<oneshot::Sender<()>>) -> Flow {
        let sleep = tokio::time::sleep(delay);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => return Flow::Continue,
                cmd = self.rx.recv() => {
                    let Some(cmd) = cmd else { return Flow::Stop(None) };
                    match self.offline(cmd) {
                        Flow::Continue => {}
                        Flow::Stop(done) => {
                            *stopped = done;
                            return Flow::Stop(None);
                        }
                        Flow::Reconfigure => return Flow::Reconfigure,
                    }
                }
            }
        }
    }

    /// Handle a command while the plugin isn't running (or hasn't initialized yet).
    fn offline(&mut self, cmd: Cmd) -> Flow {
        match cmd {
            Cmd::Attach { owner, ctx } => self.attach(owner, ctx),
            Cmd::Detach { owner } => {
                self.detach(owner);
            }
            Cmd::Host { owner, msg, ack } => {
                self.track(owner, msg);
                if let Some(ack) = ack {
                    let _ = ack.send(());
                }
            }
            Cmd::Request { reply, .. } => {
                let why = self.down_reason.clone().unwrap_or_else(|| "starting".into());
                let _ = reply.send(Err(format!("the plugin isn't running ({why})")));
            }
            Cmd::Configure(settings) => {
                self.settings = settings;
                return Flow::Reconfigure;
            }
            Cmd::Stop(done) => return Flow::Stop(Some(done)),
        }
        Flow::Continue
    }

    /// Run the plugin until it exits or is stopped.
    async fn session(&mut self, t: Transport, stopped: &mut Option<oneshot::Sender<()>>) -> Ended {
        let Transport { reader, mut writer, mut child } = t;
        let mut lines = reader.lines();
        let mut pending: HashMap<u64, Pending> = HashMap::new();
        let mut next_id: u64 = 1;
        let mut initialized = false;

        let init = json!({
            "lighthouse": env!("CARGO_PKG_VERSION"),
            "protocol": protocol::PROTOCOL,
            "settings": self.settings,
        });
        pending.insert(next_id, Pending::Initialize);
        if let Err(e) = send(&mut writer, &Message::request(next_id, method::INITIALIZE, init)).await {
            return Ended::Failed(exit_reason(&mut child, &format!("couldn't talk to it: {e}")).await);
        }
        next_id += 1;
        let init_deadline = tokio::time::sleep(INIT_TIMEOUT);
        tokio::pin!(init_deadline);

        loop {
            tokio::select! {
                line = lines.next_line() => {
                    let line = match line {
                        Ok(Some(l)) => l,
                        Ok(None) => return Ended::Failed(exit_reason(&mut child, "it closed its output").await),
                        Err(e) => return Ended::Failed(exit_reason(&mut child, &format!("reading its output: {e}")).await),
                    };
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let msg = match Message::parse(line) {
                        Ok(m) => m,
                        Err(e) => {
                            warn!(plugin = %self.id, "ignoring a line that isn't protocol ({e}): {line}");
                            continue;
                        }
                    };
                    match msg {
                        Message::Response { id, result } => {
                            let Some(p) = id.as_u64().and_then(|id| pending.remove(&id)) else {
                                debug!(plugin = %self.id, "response to an unknown request {id}");
                                continue;
                            };
                            match p {
                                Pending::Initialize => match result {
                                    Ok(_) => {
                                        initialized = true;
                                        if let Err(e) = self.replay(&mut writer).await {
                                            return Ended::Failed(exit_reason(&mut child, &format!("couldn't talk to it: {e}")).await);
                                        }
                                        self.down_reason = None;
                                        self.publish();
                                        info!(plugin = %self.id, "started");
                                    }
                                    Err(e) => {
                                        let _ = finish(&mut writer, &mut child).await;
                                        return Ended::Failed(format!("initialize failed: {}", e.message));
                                    }
                                },
                                Pending::Ack(ack) => { let _ = ack.send(()); }
                                Pending::Reply(reply) => { let _ = reply.send(result.map_err(|e| e.message)); }
                            }
                        }
                        Message::Notification { method, params } => self.from_plugin(&method, params),
                        Message::Request { id, method, .. } => {
                            let reply = Message::Response {
                                id,
                                result: Err(protocol::RpcError { code: protocol::code::METHOD_NOT_FOUND, message: format!("the host has no method {method:?}") }),
                            };
                            let _ = send(&mut writer, &reply).await;
                        }
                    }
                }
                cmd = self.rx.recv() => {
                    let flow = match cmd {
                        None => Flow::Stop(None),
                        Some(cmd) if !initialized => self.offline_while_starting(cmd),
                        Some(cmd) => match self.online(cmd, &mut writer, &mut pending, &mut next_id).await {
                            Ok(flow) => flow,
                            Err(e) => return Ended::Failed(exit_reason(&mut child, &format!("couldn't talk to it: {e}")).await),
                        },
                    };
                    match flow {
                        Flow::Continue => {}
                        Flow::Stop(done) => {
                            *stopped = done;
                            self.shut_down(&mut writer, &mut lines, &mut child, next_id).await;
                            return Ended::Stopped;
                        }
                        Flow::Reconfigure => {
                            self.shut_down(&mut writer, &mut lines, &mut child, next_id).await;
                            return Ended::Reconfigure;
                        }
                    }
                }
                _ = &mut init_deadline, if !initialized => {
                    let _ = finish(&mut writer, &mut child).await;
                    return Ended::Failed(format!("it didn't answer initialize within {} s", INIT_TIMEOUT.as_secs()));
                }
            }
        }
    }

    /// Before `initialize` is answered, commands are tracked (and replayed once it is).
    fn offline_while_starting(&mut self, cmd: Cmd) -> Flow {
        match cmd {
            Cmd::Request { reply, .. } => {
                let _ = reply.send(Err("the plugin is still starting".into()));
                Flow::Continue
            }
            other => self.offline(other),
        }
    }

    async fn online(
        &mut self,
        cmd: Cmd,
        writer: &mut (dyn AsyncWrite + Send + Unpin),
        pending: &mut HashMap<u64, Pending>,
        next_id: &mut u64,
    ) -> std::io::Result<Flow> {
        match cmd {
            Cmd::Host { owner, msg, ack } => {
                let out = self.track(owner, msg);
                match (out, ack) {
                    (Some(Out::Request(method, params)), Some(ack)) => {
                        pending.insert(*next_id, Pending::Ack(ack));
                        send(writer, &Message::request(*next_id, method, params)).await?;
                        *next_id += 1;
                    }
                    (Some(Out::Request(method, params)), None) => {
                        send(writer, &Message::request(*next_id, method, params)).await?;
                        *next_id += 1;
                    }
                    (Some(Out::Notify(method, params)), ack) => {
                        send(writer, &Message::notification(method, params)).await?;
                        if let Some(ack) = ack {
                            let _ = ack.send(());
                        }
                    }
                    (None, ack) => {
                        if let Some(ack) = ack {
                            let _ = ack.send(());
                        }
                    }
                }
            }
            Cmd::Detach { owner } => {
                for b in self.detach(owner) {
                    send(writer, &Message::notification(method::BINDING_REMOVED, json!({ "binding": b }))).await?;
                }
            }
            Cmd::Request { method, params, reply } => {
                pending.insert(*next_id, Pending::Reply(reply));
                send(writer, &Message::request(*next_id, method, params)).await?;
                *next_id += 1;
            }
            Cmd::Attach { owner, ctx } => self.attach(owner, ctx),
            Cmd::Configure(settings) => {
                self.settings = settings;
                return Ok(Flow::Reconfigure);
            }
            Cmd::Stop(done) => return Ok(Flow::Stop(Some(done))),
        }
        Ok(Flow::Continue)
    }

    /// Ask the plugin to stop, then make sure it has.
    async fn shut_down(
        &mut self,
        writer: &mut Box<dyn AsyncWrite + Send + Unpin>,
        lines: &mut tokio::io::Lines<Box<dyn AsyncBufRead + Send + Unpin>>,
        child: &mut Option<Child>,
        id: u64,
    ) {
        let _ = send(writer, &Message::request(id, method::SHUTDOWN, json!({}))).await;
        // Wait for the reply (or for it to exit), then close its input.
        let _ = tokio::time::timeout(STOP_TIMEOUT, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(Message::Response { id: rid, .. }) = Message::parse(&line)
                    && rid.as_u64() == Some(id)
                {
                    break;
                }
            }
        })
        .await;
        let _ = finish(writer, child).await;
    }

    /// Record what a host message means for the bindings; returns what to tell the plugin.
    fn track(&mut self, owner: u64, msg: HostMsg) -> Option<Out> {
        let owns = |s: &Self, b: &BindingId| s.bindings.get(b).is_some_and(|x| x.owner == owner);
        match msg {
            HostMsg::BindingAdded { binding, action, slot, settings } => {
                let params = json!({ "binding": binding, "action": action, "control": slot, "settings": settings });
                self.bindings.insert(binding, Bound { owner, action, slot, settings, visible: false });
                Some(Out::Notify(method::BINDING_ADDED, params))
            }
            HostMsg::BindingRemoved { binding } if owns(self, &binding) => {
                self.bindings.remove(&binding);
                Some(Out::Notify(method::BINDING_REMOVED, json!({ "binding": binding })))
            }
            HostMsg::Visible { binding } if owns(self, &binding) => {
                self.bindings.get_mut(&binding)?.visible = true;
                Some(Out::Notify(method::BINDING_VISIBLE, json!({ "binding": binding })))
            }
            HostMsg::Hidden { binding } if owns(self, &binding) => {
                self.bindings.get_mut(&binding)?.visible = false;
                Some(Out::Notify(method::BINDING_HIDDEN, json!({ "binding": binding })))
            }
            HostMsg::Press { binding } if owns(self, &binding) => Some(Out::Notify(method::PRESS, json!({ "binding": binding }))),
            HostMsg::Release { binding } if owns(self, &binding) => Some(Out::Notify(method::RELEASE, json!({ "binding": binding }))),
            HostMsg::Turn { binding, delta } if owns(self, &binding) => {
                Some(Out::Request(method::TURN, json!({ "binding": binding, "delta": delta })))
            }
            HostMsg::Select { binding, value } if owns(self, &binding) => {
                Some(Out::Notify(method::SELECT, json!({ "binding": binding, "value": value })))
            }
            _ => None,
        }
    }

    fn attach(&mut self, owner: u64, ctx: ModuleCtx) {
        self.ctx = Some((owner, ctx));
        // Bring the new host up to date.
        self.publish();
        if let Some((_, ctx)) = &self.ctx {
            for reason in &self.keep_awake {
                ctx.keep_awake(reason, true);
            }
            ctx.data(self.data.clone());
        }
    }

    /// Forget an adapter: its bindings that no newer adapter took over. Returns them.
    fn detach(&mut self, owner: u64) -> Vec<BindingId> {
        let gone: Vec<BindingId> = self.bindings.iter().filter(|(_, b)| b.owner == owner).map(|(id, _)| id.clone()).collect();
        for b in &gone {
            self.bindings.remove(b);
        }
        if self.ctx.as_ref().is_some_and(|(o, _)| *o == owner) {
            self.ctx = None;
        }
        gone
    }

    /// Tell a freshly started plugin about every binding.
    async fn replay(&mut self, writer: &mut (dyn AsyncWrite + Send + Unpin)) -> std::io::Result<()> {
        for (id, b) in &self.bindings {
            let params = json!({ "binding": id, "action": b.action, "control": b.slot, "settings": b.settings });
            send(writer, &Message::notification(method::BINDING_ADDED, params)).await?;
            if b.visible {
                send(writer, &Message::notification(method::BINDING_VISIBLE, json!({ "binding": id }))).await?;
            }
        }
        Ok(())
    }

    /// A notification from the plugin.
    fn from_plugin(&mut self, method: &str, params: Json) {
        let ctx = self.ctx.as_ref().map(|(_, c)| c.clone());
        match method {
            method::FEEDBACK => match serde_json::from_value::<protocol::FeedbackParams>(params) {
                Ok(p) if self.bindings.contains_key(&p.binding) => {
                    if let Some(ctx) = ctx {
                        ctx.feedback(&p.binding, p.feedback);
                    }
                }
                Ok(p) => debug!(plugin = %self.id, "feedback for a binding it doesn't have: {}", p.binding),
                Err(e) => warn!(plugin = %self.id, "bad feedback: {e}"),
            },
            method::STATUS => match serde_json::from_value::<protocol::StatusParams>(params) {
                Ok(p) => {
                    self.plugin_status = (p.connected, p.message);
                    self.publish();
                }
                Err(e) => warn!(plugin = %self.id, "bad status: {e}"),
            },
            method::WAKE => {
                if let Some(ctx) = ctx {
                    ctx.wake();
                }
            }
            method::KEEP_AWAKE => match serde_json::from_value::<protocol::KeepAwakeParams>(params) {
                Ok(p) => {
                    if p.on {
                        self.keep_awake.insert(p.reason.clone());
                    } else {
                        self.keep_awake.remove(&p.reason);
                    }
                    if let Some(ctx) = ctx {
                        ctx.keep_awake(&p.reason, p.on);
                    }
                }
                Err(e) => warn!(plugin = %self.id, "bad keep_awake: {e}"),
            },
            method::DATA => match serde_json::from_value::<protocol::DataParams>(params) {
                Ok(p) => {
                    for (key, value) in &p.values {
                        if value.is_null() {
                            self.data.remove(key);
                        } else {
                            self.data.insert(key.clone(), value.clone());
                        }
                    }
                    if let Some(ctx) = ctx {
                        ctx.data(p.values);
                    }
                }
                Err(e) => warn!(plugin = %self.id, "bad data: {e}"),
            },
            other => debug!(plugin = %self.id, "ignoring notification {other:?}"),
        }
    }

    /// After a run: whatever the plugin held is released.
    fn after_session(&mut self) {
        if let Some((_, ctx)) = &self.ctx {
            for reason in &self.keep_awake {
                ctx.keep_awake(reason, false);
            }
        }
        self.keep_awake.clear();
        // Its values went with it.
        let gone: BTreeMap<String, Json> = std::mem::take(&mut self.data).into_keys().map(|k| (k, Json::Null)).collect();
        if let Some((_, ctx)) = &self.ctx {
            ctx.data(gone);
        }
        self.plugin_status = (false, None);
    }

    fn set_down(&mut self, reason: String) {
        self.down_reason = Some(reason);
        self.publish();
    }

    /// Update the shared state and tell the current host.
    fn publish(&self) {
        let running = self.down_reason.is_none();
        let state = PluginState {
            running,
            connected: running && self.plugin_status.0,
            message: if running { self.plugin_status.1.clone() } else { self.down_reason.clone() },
        };
        if let Some((_, ctx)) = &self.ctx {
            ctx.status(state.connected, state.message.clone());
        }
        *self.state.lock().unwrap() = state;
    }
}

enum Out {
    Notify(&'static str, Json),
    Request(&'static str, Json),
}

async fn send(writer: &mut (dyn AsyncWrite + Send + Unpin), msg: &Message) -> std::io::Result<()> {
    let mut line = msg.to_line();
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

/// Close the plugin's input and make sure the process is gone.
async fn finish(writer: &mut (dyn AsyncWrite + Send + Unpin), child: &mut Option<Child>) -> std::io::Result<()> {
    let _ = writer.shutdown().await;
    if let Some(child) = child {
        if tokio::time::timeout(STOP_TIMEOUT, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
    }
    Ok(())
}

/// Describe why a plugin stopped, using its exit status if it has exited.
async fn exit_reason(child: &mut Option<Child>, fallback: &str) -> String {
    let Some(c) = child else { return format!("Plugin stopped: {fallback}") };
    match tokio::time::timeout(Duration::from_secs(1), c.wait()).await {
        Ok(Ok(status)) => format!("Plugin exited ({status})"),
        _ => {
            let _ = c.kill().await;
            format!("Plugin stopped: {fallback}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_cards_and_says_whats_wrong_with_them() {
        let dir = std::env::temp_dir().join(format!("lighthouse-cards-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(ASSETS)).unwrap();
        let load_with = |cards: Json, html: &str| {
            let file = json!({ "id": "wx", "name": "Weather", "protocol": 1, "run": ["x"], "actions": [], "cards": cards });
            std::fs::write(dir.join("plugin.json"), file.to_string()).unwrap();
            std::fs::write(dir.join(ASSETS).join("cards.html"), html).unwrap();
            load(&dir).map_err(|e| format!("{e:#}"))
        };
        let now = "<template data-card=\"now\">hi</template>";
        let spec = load_with(json!([{ "id": "now", "name": "Now" }]), now).unwrap();
        assert_eq!(spec.manifest.cards[0].default_size, (2, 2));
        assert_eq!(spec.cards.unwrap().cards["wx.now"], "hi");
        assert!(load_with(json!([]), "").unwrap().cards.is_none());
        for (cards, wrong) in [
            (json!([{ "id": "now", "name": "Now" }, { "id": "later", "name": "Later" }]), "later"),
            (json!([{ "id": "now", "name": "Now" }, { "id": "now", "name": "Again" }]), "two cards"),
            (json!([{ "id": "a.b", "name": "Now" }]), "card id"),
            (json!([{ "id": "now", "name": "Now", "default_size": [2, 5] }]), "sizes"),
            (json!([{ "id": "now", "name": "Now", "default_size": [1, 1], "min_size": [2, 1] }]), "sizes"),
        ] {
            let e = load_with(cards, now).unwrap_err();
            assert!(e.contains(wrong), "{e}");
        }
        std::fs::remove_file(dir.join(ASSETS).join("cards.html")).unwrap();
        assert!(load(&dir).unwrap_err().to_string().contains("cards.html"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write(dir: &Path, name: &str, json: &str) -> PathBuf {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("plugin.json"), json).unwrap();
        d
    }

    const OK: &str = r#"{ "id": "demo", "name": "Demo", "protocol": 1, "run": ["demo"], "actions": [] }"#;

    #[test]
    fn discovers_and_lets_later_folders_override() {
        let root = std::env::temp_dir().join(format!("lighthouse-discover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (shipped, user) = (root.join("shipped"), root.join("user"));
        write(&shipped, "demo", OK);
        write(&shipped, "broken", r#"{ "id": "broken" }"#);
        write(&shipped, "future", r#"{ "id": "future", "name": "F", "protocol": 99, "run": ["x"], "actions": [] }"#);
        let mine = write(&user, "my-demo", OK);

        let (found, problems) = discover(&[shipped, user, root.join("missing")]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].dir, mine);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("protocol 99")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_programs() {
        let dir = Path::new("plugins/demo");
        assert_eq!(resolve_program(dir, "./run.sh"), dir.join("./run.sh"));
        assert_eq!(resolve_program(dir, "bin/demo"), dir.join("bin/demo"));
        // Not found anywhere: left to the PATH.
        assert_eq!(resolve_program(dir, "surely-not-a-real-program"), PathBuf::from("surely-not-a-real-program"));
    }
}
