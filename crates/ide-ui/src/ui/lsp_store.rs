//! The running language servers, shared by every IDE window (a GPUI global).
//!
//! One server runs per server and project root, started when a file needs it. The store
//! keeps the settings file, what each server's check found (installed, broken, missing),
//! the diagnostics servers publish, and their progress ("Indexing 40%"). Documents
//! subscribe to its [`LspEvent`]s to attach to servers as they come and go.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::*;
use lsp_types::{
    Diagnostic, DiagnosticSeverity, NumberOrString, ProgressParams, ProgressParamsValue,
    WorkDoneProgress,
};

use crate::ide_core::env::{self, ServerCheck};
use crate::ide_core::language::{self, Install, SERVERS, ServerSpec};
use crate::ide_core::lsp::{EXITED, LanguageServer, ServerNotification, Spawn};
use crate::ide_core::text::uri_to_path;
use crate::ide_core::{AgentConfig, Config, ServerSettings};

/// How long `initialize` may take.
const INIT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub enum LspEvent {
    /// A server finished starting: documents it handles can attach.
    ServerReady {
        id: &'static str,
        root: PathBuf,
        server: Arc<LanguageServer>,
    },
    /// A server stopped (restarted, turned off, or crashed): documents detach.
    ServerStopped { id: &'static str, root: PathBuf },
    /// New diagnostics for this file.
    Diagnostics(PathBuf),
    /// Checks, statuses or progress changed (for views that show them).
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    Starting,
    Running,
    /// Didn't start, or stopped on its own: why.
    Failed(String),
}

/// A server running (or trying to) for one project root.
struct Instance {
    id: &'static str,
    root: PathBuf,
    /// Tells this instance from an earlier one for the same root.
    generation: u64,
    status: ServerStatus,
    server: Option<Arc<LanguageServer>>,
    /// Work-done progress by token: the latest text.
    progress: BTreeMap<String, String>,
    _task: Task<()>,
}

/// What [`LspStore::instances`] reports.
#[derive(Clone, Debug)]
pub struct InstanceInfo {
    pub root: PathBuf,
    pub status: ServerStatus,
    pub progress: Option<String>,
}

pub struct LspStore {
    config_path: PathBuf,
    config: Config,
    config_error: Option<String>,
    checks: HashMap<&'static str, ServerCheck>,
    /// Install commands whose tools are there, per server.
    installs: HashMap<&'static str, Vec<Install>>,
    checking: bool,
    instances: Vec<Instance>,
    next_generation: u64,
    /// Diagnostics by file, per server instance (generation), with whether their
    /// positions are UTF-16.
    diagnostics: HashMap<PathBuf, Vec<(u64, bool, Vec<Diagnostic>)>>,
    _check_task: Option<Task<()>>,
}

impl EventEmitter<LspEvent> for LspStore {}

struct GlobalStore(Entity<LspStore>);

impl Global for GlobalStore {}

/// Creates the store (once; [`crate::init`] calls it).
pub fn init(data_dir: PathBuf, cx: &mut App) {
    if cx.has_global::<GlobalStore>() {
        return;
    }
    let store = cx.new(|cx| LspStore::new(data_dir.join("settings.json"), cx));
    cx.set_global(GlobalStore(store));
    // Servers are child processes: stop them politely when the app quits.
    cx.on_app_quit(|cx| {
        let store = LspStore::global(cx);
        store.update(cx, |store, _| store.stop_all());
        async {}
    })
    .detach();
}

impl LspStore {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalStore>().0.clone()
    }

    fn new(config_path: PathBuf, cx: &mut Context<Self>) -> Self {
        let (config, config_error) = Config::load(&config_path);
        let mut this = Self {
            config_path,
            config,
            config_error,
            checks: HashMap::new(),
            installs: HashMap::new(),
            checking: false,
            instances: Vec::new(),
            next_generation: 0,
            diagnostics: HashMap::new(),
            _check_task: None,
        };
        this.recheck(cx);
        this
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Why the settings file couldn't be read, if it couldn't.
    pub fn config_error(&self) -> Option<&str> {
        self.config_error.as_deref()
    }

    /// What the last check found for a server (`None` before the first check ends).
    pub fn check(&self, id: &str) -> Option<&ServerCheck> {
        self.checks.get(id)
    }

    /// The ways to install a server that work here (their tools are found), best first.
    pub fn installs(&self, id: &str) -> &[Install] {
        self.installs.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn is_checking(&self) -> bool {
        self.checking
    }

    /// The server's instances (one per project root).
    pub fn instances(&self, id: &str) -> Vec<InstanceInfo> {
        self.instances
            .iter()
            .filter(|i| i.id == id)
            .map(Self::info)
            .collect()
    }

    /// The instance for a file's server and root.
    pub fn instance(&self, id: &str, root: &Path) -> Option<InstanceInfo> {
        self.instances
            .iter()
            .find(|i| i.id == id && i.root == root)
            .map(Self::info)
    }

    fn info(instance: &Instance) -> InstanceInfo {
        InstanceInfo {
            root: instance.root.clone(),
            status: instance.status.clone(),
            progress: instance.progress.values().next_back().cloned(),
        }
    }

    /// A file's diagnostics from every server, with whether each set's positions are
    /// UTF-16.
    pub fn diagnostics(&self, path: &Path) -> Vec<(bool, &[Diagnostic])> {
        self.diagnostics
            .get(path)
            .map(|sets| {
                sets.iter()
                    .map(|(_, utf16, d)| (*utf16, d.as_slice()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every file under `root` with diagnostics: path, whether positions are UTF-16,
    /// and the diagnostics, sorted by path.
    pub fn diagnostics_under(&self, root: &Path) -> Vec<(PathBuf, bool, Vec<Diagnostic>)> {
        let mut out: Vec<_> = self
            .diagnostics
            .iter()
            .filter(|(path, _)| path.starts_with(root))
            .flat_map(|(path, sets)| {
                sets.iter()
                    .filter(|(_, _, d)| !d.is_empty())
                    .map(move |(_, utf16, d)| (path.clone(), *utf16, d.clone()))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Errors and warnings in files under `root`.
    pub fn diagnostic_counts(&self, root: &Path) -> (usize, usize) {
        let mut counts = (0, 0);
        for (path, sets) in &self.diagnostics {
            if !path.starts_with(root) {
                continue;
            }
            for d in sets.iter().flat_map(|(_, _, d)| d) {
                match d.severity {
                    Some(DiagnosticSeverity::ERROR) | None => counts.0 += 1,
                    Some(DiagnosticSeverity::WARNING) => counts.1 += 1,
                    _ => {}
                }
            }
        }
        counts
    }

    /// The running server for `spec` at `root`, starting it if there's none yet. `None`
    /// while it starts (a [`LspEvent::ServerReady`] follows) or when it failed.
    pub fn ensure_server(
        &mut self,
        spec: &'static ServerSpec,
        root: &Path,
        cx: &mut Context<Self>,
    ) -> Option<Arc<LanguageServer>> {
        if let Some(instance) = self
            .instances
            .iter()
            .find(|i| i.id == spec.id && i.root == root)
        {
            return instance
                .server
                .clone()
                .filter(|_| instance.status == ServerStatus::Running);
        }
        if !self.config.server(spec.id).enabled {
            return None;
        }
        self.start(spec, root.to_path_buf(), cx);
        None
    }

    fn start(&mut self, spec: &'static ServerSpec, root: PathBuf, cx: &mut Context<Self>) {
        let generation = self.next_generation;
        self.next_generation += 1;
        let settings = self.config.server(spec.id);
        let task_root = root.clone();
        let task = cx.spawn(async move |this, cx| {
            let root = task_root;
            let id = spec.id;
            // Finding and checking the program runs the login shell and the server: off
            // the main thread.
            let spawn_root = root.clone();
            let spawned = cx
                .background_spawn(async move {
                    let path = match env::check_server(spec, &settings) {
                        ServerCheck::Ready { path, .. } => path,
                        ServerCheck::Missing { program } => {
                            return Err(format!("{program} isn't installed."));
                        }
                        ServerCheck::Broken { message, .. } => return Err(message),
                        ServerCheck::Disabled => return Err("Turned off in settings.".into()),
                    };
                    let spawn = Spawn {
                        program: path,
                        args: settings
                            .args
                            .clone()
                            .unwrap_or_else(|| spec.args.iter().map(|a| a.to_string()).collect()),
                        cwd: spawn_root,
                        path_var: Some(env::server_path_var()),
                    };
                    LanguageServer::spawn(id, &spawn, settings)
                        .map_err(|err| format!("Couldn't start {id}: {err}"))
                })
                .await;
            let (server, mut notifications) = match spawned {
                Ok(spawned) => spawned,
                Err(message) => {
                    let _ = this.update(cx, |this, cx| this.set_failed(generation, message, cx));
                    return;
                }
            };
            let timeout = cx.background_executor().timer(INIT_TIMEOUT);
            let init = server.initialize(&root);
            let result = match futures::future::select(Box::pin(init), Box::pin(timeout)).await {
                futures::future::Either::Left((result, _)) => result.map_err(|err| err.to_string()),
                futures::future::Either::Right(_) => {
                    Err("It didn't finish starting within a minute.".into())
                }
            };
            if let Err(message) = result {
                let tail = server.stderr_tail();
                server.stop();
                let message = match tail.last() {
                    Some(line) => format!("{message} ({line})"),
                    None => message,
                };
                let _ = this.update(cx, |this, cx| this.set_failed(generation, message, cx));
                return;
            }
            let ready = this.update(cx, |this, cx| {
                let Some(instance) = this
                    .instances
                    .iter_mut()
                    .find(|i| i.generation == generation)
                else {
                    return false;
                };
                instance.status = ServerStatus::Running;
                instance.server = Some(server.clone());
                cx.emit(LspEvent::ServerReady {
                    id,
                    root: root.clone(),
                    server: server.clone(),
                });
                cx.emit(LspEvent::Changed);
                true
            });
            if !matches!(ready, Ok(true)) {
                // Restarted or stopped while starting.
                server.stop();
                return;
            }
            while let Some(notification) = notifications.next().await {
                let alive = this.update(cx, |this, cx| {
                    this.on_notification(generation, &server, notification, cx)
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.instances.push(Instance {
            id: spec.id,
            root,
            generation,
            status: ServerStatus::Starting,
            server: None,
            progress: BTreeMap::new(),
            _task: task,
        });
        cx.emit(LspEvent::Changed);
    }

    fn set_failed(&mut self, generation: u64, message: String, cx: &mut Context<Self>) {
        if let Some(instance) = self
            .instances
            .iter_mut()
            .find(|i| i.generation == generation)
        {
            instance.status = ServerStatus::Failed(message);
            instance.server = None;
            instance.progress.clear();
            cx.emit(LspEvent::Changed);
        }
    }

    /// Handles a server's notification; false once the instance is gone.
    fn on_notification(
        &mut self,
        generation: u64,
        server: &LanguageServer,
        n: ServerNotification,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ix) = self
            .instances
            .iter()
            .position(|i| i.generation == generation)
        else {
            return false;
        };
        if n.method == EXITED {
            let instance = &mut self.instances[ix];
            let tail = server.stderr_tail();
            let detail = tail.iter().rev().find(|l| !l.trim().is_empty()).cloned();
            instance.status = ServerStatus::Failed(match detail {
                Some(line) => format!("It stopped: {line}"),
                None => "It stopped unexpectedly.".into(),
            });
            instance.server = None;
            instance.progress.clear();
            let (id, root) = (instance.id, instance.root.clone());
            self.clear_diagnostics(generation, cx);
            cx.emit(LspEvent::ServerStopped { id, root });
            cx.emit(LspEvent::Changed);
            return false;
        }
        if let Some(params) = n.parse::<lsp_types::notification::PublishDiagnostics>() {
            let Some(path) = uri_to_path(&params.uri) else {
                return true;
            };
            let sets = self.diagnostics.entry(path.clone()).or_default();
            sets.retain(|(g, _, _)| *g != generation);
            if !params.diagnostics.is_empty() {
                sets.push((generation, server.uses_utf16(), params.diagnostics));
            }
            if sets.is_empty() {
                self.diagnostics.remove(&path);
            }
            cx.emit(LspEvent::Diagnostics(path));
            cx.emit(LspEvent::Changed);
        } else if let Some(ProgressParams {
            token,
            value: ProgressParamsValue::WorkDone(progress),
        }) = n.parse::<lsp_types::notification::Progress>()
        {
            let token = match token {
                NumberOrString::Number(n) => n.to_string(),
                NumberOrString::String(s) => s,
            };
            let progress_map = &mut self.instances[ix].progress;
            match progress {
                WorkDoneProgress::Begin(begin) => {
                    progress_map.insert(
                        token,
                        progress_text(
                            Some(&begin.title),
                            begin.message.as_deref(),
                            begin.percentage,
                        ),
                    );
                }
                WorkDoneProgress::Report(report) => {
                    let title = progress_map
                        .get(&token)
                        .and_then(|t| t.split(" · ").next())
                        .map(str::to_string);
                    progress_map.insert(
                        token,
                        progress_text(
                            title.as_deref(),
                            report.message.as_deref(),
                            report.percentage,
                        ),
                    );
                }
                WorkDoneProgress::End(_) => {
                    progress_map.remove(&token);
                }
            }
            cx.emit(LspEvent::Changed);
        }
        true
    }

    fn clear_diagnostics(&mut self, generation: u64, cx: &mut Context<Self>) {
        let mut cleared = Vec::new();
        self.diagnostics.retain(|path, sets| {
            let before = sets.len();
            sets.retain(|(g, _, _)| *g != generation);
            if sets.len() != before {
                cleared.push(path.clone());
            }
            !sets.is_empty()
        });
        for path in cleared {
            cx.emit(LspEvent::Diagnostics(path));
        }
    }

    /// Stops every instance of a server. Documents then ask for it again, which starts
    /// fresh ones (when it's enabled).
    pub fn restart(&mut self, id: &str, cx: &mut Context<Self>) {
        let (stopping, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.instances)
            .into_iter()
            .partition(|i| i.id == id);
        self.instances = kept;
        for instance in stopping {
            if let Some(server) = &instance.server {
                server.stop();
            }
            self.clear_diagnostics(instance.generation, cx);
            cx.emit(LspEvent::ServerStopped {
                id: instance.id,
                root: instance.root.clone(),
            });
        }
        cx.emit(LspEvent::Changed);
    }

    /// Checks every server again (after an install, say), and retries the ones that
    /// failed and now look fine.
    pub fn recheck(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        cx.emit(LspEvent::Changed);
        let config = self.config.clone();
        self._check_task = Some(cx.spawn(async move |this, cx| {
            let (checks, installs) = cx
                .background_spawn(async move {
                    let checks = SERVERS
                        .iter()
                        .map(|spec| (spec.id, env::check_server(spec, &config.server(spec.id))))
                        .collect::<HashMap<_, _>>();
                    let installs = SERVERS
                        .iter()
                        .map(|spec| {
                            let usable = spec
                                .install
                                .iter()
                                .filter(|i| i.needs.is_none_or(|n| env::find_program(n).is_some()))
                                .copied();
                            (spec.id, usable.collect::<Vec<_>>())
                        })
                        .collect::<HashMap<_, _>>();
                    (checks, installs)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                let retry: Vec<&'static str> = this
                    .instances
                    .iter()
                    .filter(|i| {
                        matches!(i.status, ServerStatus::Failed(_))
                            && checks.get(i.id).is_some_and(ServerCheck::is_ready)
                    })
                    .map(|i| i.id)
                    .collect();
                this.checks = checks;
                this.installs = installs;
                for id in retry {
                    this.restart(id, cx);
                }
                cx.emit(LspEvent::Changed);
            });
        }));
    }

    /// Changes a server's settings, saves them, and restarts the server.
    pub fn update_server(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut ServerSettings),
        cx: &mut Context<Self>,
    ) {
        let before = self.config.server(id);
        self.config.update_server(id, f);
        let after = self.config.server(id);
        if before == after {
            return;
        }
        if let Err(err) = self.config.save(&self.config_path) {
            self.config_error = Some(format!(
                "Couldn't save {}: {err}",
                self.config_path.display()
            ));
        } else {
            self.config_error = None;
        }
        let only_settings_changed = ServerSettings {
            settings: None,
            ..before.clone()
        } == ServerSettings {
            settings: None,
            ..after.clone()
        };
        if only_settings_changed {
            // Running servers take new settings without a restart.
            for server in self
                .instances
                .iter()
                .filter(|i| i.id == id)
                .filter_map(|i| i.server.clone())
            {
                server.set_settings(after.clone());
            }
        } else {
            self.restart(id, cx);
            self.recheck(cx);
        }
        cx.emit(LspEvent::Changed);
    }

    /// Changes the agent server's settings and saves them (the agent module follows the
    /// store, so the server starts or stops to match).
    pub fn update_agent(&mut self, f: impl FnOnce(&mut AgentConfig), cx: &mut Context<Self>) {
        let mut agent = self.config.agent.clone();
        f(&mut agent);
        if agent == self.config.agent {
            return;
        }
        self.config.agent = agent;
        if let Err(err) = self.config.save(&self.config_path) {
            self.config_error = Some(format!(
                "Couldn't save {}: {err}",
                self.config_path.display()
            ));
        } else {
            self.config_error = None;
        }
        cx.emit(LspEvent::Changed);
        cx.notify();
    }

    /// Reads the settings file again (after editing it by hand) and restarts servers
    /// whose settings changed.
    pub fn reload_config(&mut self, cx: &mut Context<Self>) {
        let (config, error) = Config::load(&self.config_path);
        self.config_error = error;
        let changed: Vec<&'static str> = SERVERS
            .iter()
            .map(|s| s.id)
            .filter(|id| config.server(id) != self.config.server(id))
            .collect();
        self.config = config;
        for id in &changed {
            self.restart(id, cx);
        }
        self.recheck(cx);
        cx.notify();
    }

    fn stop_all(&mut self) {
        for instance in self.instances.drain(..) {
            if let Some(server) = instance.server {
                server.stop();
            }
        }
    }
}

fn progress_text(title: Option<&str>, message: Option<&str>, percentage: Option<u32>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        parts.push(title.to_string());
    }
    if let Some(message) = message.filter(|m| !m.is_empty()) {
        parts.push(message.to_string());
    }
    if let Some(percentage) = percentage {
        parts.push(format!("{percentage}%"));
    }
    parts.join(" · ")
}

/// The server for a file, if its language has one.
pub fn spec_for(path: &Path) -> Option<&'static ServerSpec> {
    language::for_path(path).server.and_then(language::server)
}
