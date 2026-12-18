//! Agent control: runs `ide_core`'s MCP server while it's turned on (Settings, or
//! [`set_enabled`]) and carries out the tools agents call, on the main thread.
//!
//! Off by default. When on, agents reach it at `http://127.0.0.1:<port>/mcp` with the
//! bearer token from [`claude_code_command`]. They can list projects and files, read
//! files (the editor's text, unsaved changes included), search, and ask the language
//! servers for diagnostics, hover and definitions. Under [`Permission::Ask`] (the
//! default) every edit waits for the user to allow it, with its diff shown in the IDE.
//! Edits land in the editor, where the user can undo them.
//!
//! ```ignore
//! ide_ui::agent::set_enabled(true, cx);
//! let setup = ide_ui::agent::claude_code_command(cx); // for the user to run
//! ```

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool, mpsc};
use std::time::{Duration, Instant};

use futures::{
    StreamExt as _,
    channel::mpsc as async_mpsc,
    future::{Either, select},
};
use gpui_kit::*;
use lsp_types::{
    Diagnostic, DiagnosticSeverity, GotoDefinitionParams, GotoDefinitionResponse, HoverContents,
    HoverParams, MarkedString, NumberOrString, TextDocumentPositionParams,
    request::{GotoDefinition, HoverRequest},
};

pub use crate::ide_core::agent::Permission;
use crate::ide_core::agent::{
    self as core, Command, Dispatch, Gate, Server, ToolOutput, tools::ProjectRef,
};
use crate::ide_core::edit::{self, FileDiff};
use crate::ide_core::env::ServerCheck;
use crate::ide_core::lsp::LanguageServer;
use crate::ide_core::{project, text};
use crate::ui::document::read_text;
use crate::ui::{Decision, Document, IdeWorkspace, LspStore, ServerStatus};

/// How long the status bar marks an agent's last call.
pub const ACTIVITY_GLOW: Duration = Duration::from_secs(3);
/// How long an edit waits for the user to allow it.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long a language server may take to start for a file, and to answer.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(60);
const LSP_TIMEOUT: Duration = Duration::from_secs(30);
/// Replies longer than this are cut in the middle.
const MAX_REPLY_CHARS: usize = 60_000;
/// Files `list_files` and `search` walk, at most.
const MAX_WALK: usize = 200_000;

#[derive(Clone, Debug, PartialEq)]
pub enum AgentStatus {
    Off,
    Running { port: u16 },
    Failed(String),
}

struct Job {
    command: Command,
    reply: mpsc::Sender<ToolOutput>,
}

struct Registered {
    id: u64,
    handle: AnyWindowHandle,
    workspace: WeakEntity<IdeWorkspace>,
}

struct Agent {
    server: Option<Server>,
    status: AgentStatus,
    /// The port a start failed on (not retried until the settings change).
    failed_port: Option<u16>,
    token: Option<String>,
    data_dir: PathBuf,
    queue: async_mpsc::UnboundedSender<Job>,
    /// IDEs (windows and panels) with their windows and project ids, most recently
    /// used first.
    workspaces: Vec<Registered>,
    next_project_id: u64,
    last_activity: Option<Instant>,
    _store: Subscription,
}

impl Global for Agent {}

fn agent_mut(cx: &mut App) -> Option<&mut Agent> {
    cx.has_global::<Agent>().then(|| cx.global_mut::<Agent>())
}

/// Sets agent control up (once; [`crate::init`] calls it). The token is kept in
/// `data_dir`; the settings live in the IDE's settings file.
pub(crate) fn init(data_dir: PathBuf, cx: &mut App) {
    if cx.has_global::<Agent>() {
        return;
    }
    let (queue, mut jobs) = async_mpsc::unbounded::<Job>();
    // Settings changes (from the settings view or the file) start and stop the server.
    let store = LspStore::global(cx);
    let subscription = cx.observe(&store, |_, cx| sync(cx));
    cx.set_global(Agent {
        server: None,
        status: AgentStatus::Off,
        failed_port: None,
        token: None,
        data_dir,
        queue,
        workspaces: Vec::new(),
        next_project_id: 1,
        last_activity: None,
        _store: subscription,
    });
    cx.spawn(async move |cx| {
        while let Some(Job { command, reply }) = jobs.next().await {
            // Each call runs on its own, so one waiting for the user doesn't hold up the rest.
            cx.spawn(async move |cx| {
                let _ = reply.send(execute(command, cx).await);
            })
            .detach();
        }
    })
    .detach();
    sync(cx);
}

/// Starts or stops the server to match the settings.
fn sync(cx: &mut App) {
    if !cx.has_global::<Agent>() {
        return;
    }
    let settings = LspStore::global(cx).read(cx).config().agent.clone();
    let agent = cx.global_mut::<Agent>();
    let running_port = agent.server.as_ref().map(Server::port);
    if settings.enabled {
        // Port 0: any free port, picked when the server starts.
        if agent.token.is_some()
            && running_port.is_some_and(|p| settings.port == 0 || p == settings.port)
        {
            return;
        }
        if agent.server.is_none() && agent.failed_port == Some(settings.port) {
            return;
        }
    } else if agent.server.is_none() && agent.status == AgentStatus::Off {
        return;
    }
    agent.server = None;
    agent.status = AgentStatus::Off;
    agent.failed_port = None;
    if !settings.enabled {
        cx.refresh_windows();
        return;
    }
    let token = match agent
        .token
        .clone()
        .map(Ok)
        .unwrap_or_else(|| core::load_or_create_token(&agent.data_dir))
    {
        Ok(token) => token,
        Err(err) => {
            agent.status = AgentStatus::Failed(format!("Could not create the access token: {err}"));
            agent.failed_port = Some(settings.port);
            cx.refresh_windows();
            return;
        }
    };
    let queue = agent.queue.clone();
    let dispatch: Dispatch = Arc::new(move |command| {
        let (reply, answer) = mpsc::channel();
        if let Err(err) = queue.unbounded_send(Job { command, reply }) {
            let _ = err
                .into_inner()
                .reply
                .send(ToolOutput::error("The IDE is shutting down"));
        }
        answer
    });
    match Server::start(settings.port, token.clone(), dispatch) {
        Ok(server) => {
            agent.status = AgentStatus::Running {
                port: server.port(),
            };
            agent.server = Some(server);
        }
        Err(err) => {
            agent.failed_port = Some(settings.port);
            agent.status = AgentStatus::Failed(if err.kind() == std::io::ErrorKind::AddrInUse {
                format!("Port {} is in use by another program", settings.port)
            } else {
                format!("Could not start on port {}: {err}", settings.port)
            });
        }
    }
    agent.token = Some(token);
    cx.refresh_windows();
}

// ------------------------------------------------------------------- public API

/// A [`Dispatch`] that hands agent commands to the IDE, for another MCP server (such
/// as Bellona's unified one) to serve its tools. Works whether or not the IDE's own
/// HTTP server is on; the IDE's permission setting still applies, so edits can wait
/// for the user. `None` before [`crate::init`].
pub fn dispatch(cx: &App) -> Option<Dispatch> {
    let queue = cx.try_global::<Agent>()?.queue.clone();
    Some(Arc::new(move |command| {
        let (reply, answer) = mpsc::channel();
        if let Err(err) = queue.unbounded_send(Job { command, reply }) {
            let _ = err
                .into_inner()
                .reply
                .send(ToolOutput::error("The IDE is shutting down"));
        }
        answer
    }))
}

/// Turns the MCP server on or off (saved in the settings file).
pub fn set_enabled(enabled: bool, cx: &mut App) {
    if let Some(agent) = agent_mut(cx) {
        // Turning it on again retries a port that failed.
        agent.failed_port = None;
    }
    LspStore::global(cx).update(cx, |store, cx| {
        store.update_agent(|a| a.enabled = enabled, cx)
    });
    sync(cx);
}

/// Changes what agents may do without asking (saved in the settings file).
pub fn set_permission(permission: Permission, cx: &mut App) {
    LspStore::global(cx).update(cx, |store, cx| {
        store.update_agent(|a| a.permission = permission, cx)
    });
}

pub fn permission(cx: &App) -> Permission {
    LspStore::global(cx).read(cx).config().agent.permission
}

pub fn status(cx: &App) -> AgentStatus {
    cx.try_global::<Agent>()
        .map(|a| a.status.clone())
        .unwrap_or(AgentStatus::Off)
}

/// The command that adds this IDE to Claude Code, while the server runs.
pub fn claude_code_command(cx: &App) -> Option<String> {
    let agent = cx.try_global::<Agent>()?;
    let AgentStatus::Running { port } = agent.status else {
        return None;
    };
    Some(core::claude_code_command(port, agent.token.as_deref()?))
}

/// An `mcpServers` entry for other MCP clients, while the server runs.
pub fn json_config(cx: &App) -> Option<String> {
    let agent = cx.try_global::<Agent>()?;
    let AgentStatus::Running { port } = agent.status else {
        return None;
    };
    Some(core::json_config(port, agent.token.as_deref()?))
}

/// Makes a new token; agents set up with the old one must be set up again.
pub fn reset_token(cx: &mut App) -> std::io::Result<()> {
    let Some(agent) = agent_mut(cx) else {
        return Ok(());
    };
    let token = core::new_token(&agent.data_dir)?;
    agent.token = Some(token);
    // Restart so the server checks the new token.
    agent.server = None;
    agent.status = AgentStatus::Off;
    sync(cx);
    Ok(())
}

/// Whether an agent called a tool within [`ACTIVITY_GLOW`].
pub fn recently_active(cx: &App) -> bool {
    cx.try_global::<Agent>()
        .and_then(|a| a.last_activity)
        .is_some_and(|at| at.elapsed() < ACTIVITY_GLOW)
}

// ------------------------------------------------------------------- registry

pub(crate) fn register(handle: AnyWindowHandle, workspace: WeakEntity<IdeWorkspace>, cx: &mut App) {
    if let Some(agent) = agent_mut(cx) {
        agent.workspaces.retain(|r| {
            r.workspace.entity_id() != workspace.entity_id() && r.workspace.upgrade().is_some()
        });
        let id = agent.next_project_id;
        agent.next_project_id += 1;
        agent.workspaces.insert(
            0,
            Registered {
                id,
                handle,
                workspace,
            },
        );
    }
}

/// Moves an IDE the user just used to the front: agents' default project.
pub(crate) fn workspace_used(id: EntityId, cx: &mut App) {
    if let Some(agent) = agent_mut(cx)
        && let Some(ix) = agent
            .workspaces
            .iter()
            .position(|r| r.workspace.entity_id() == id)
    {
        let entry = agent.workspaces.remove(ix);
        agent.workspaces.insert(0, entry);
    }
}

fn workspaces(cx: &App) -> Vec<(AnyWindowHandle, Entity<IdeWorkspace>)> {
    cx.try_global::<Agent>()
        .map(|a| {
            a.workspaces
                .iter()
                .filter_map(|r| Some((r.handle, r.workspace.upgrade()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// The small number agents name a project by.
fn project_id(workspace: &Entity<IdeWorkspace>, cx: &App) -> u64 {
    cx.try_global::<Agent>()
        .and_then(|a| {
            a.workspaces
                .iter()
                .find(|r| r.workspace.entity_id() == workspace.entity_id())
                .map(|r| r.id)
        })
        .unwrap_or_default()
}

fn find_project(
    project: ProjectRef,
    cx: &App,
) -> Result<(AnyWindowHandle, Entity<IdeWorkspace>), String> {
    let all = workspaces(cx);
    match project {
        None => all
            .into_iter()
            .next()
            .ok_or_else(|| "No IDE window is open".to_string()),
        Some(id) => all
            .into_iter()
            .find(|(_, w)| project_id(w, cx) == id)
            .ok_or_else(|| format!("No project {id}. Call list_projects for the open ones.")),
    }
}

/// A file an agent named: the IDE it belongs to and its absolute path.
struct Target {
    handle: AnyWindowHandle,
    workspace: Entity<IdeWorkspace>,
    root: PathBuf,
    path: PathBuf,
}

impl Target {
    /// The path as the agent should see it: relative to the project root.
    fn display(&self) -> String {
        display_path(&self.root, &self.path)
    }

    fn document(&self, cx: &App) -> Option<Entity<Document>> {
        self.workspace.read(cx).document_for(&self.path, cx)
    }
}

fn display_path(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.to_string_lossy().replace('\\', "/"),
        _ => path.display().to_string(),
    }
}

fn target(project: ProjectRef, path: &str, cx: &App) -> Result<Target, String> {
    if Path::new(path).is_absolute() {
        // The innermost open project that holds it.
        let found = workspaces(cx)
            .into_iter()
            .filter_map(|(handle, workspace)| {
                let root = workspace.read(cx).root().to_path_buf();
                let path = edit::resolve_in(&root, path).ok()?;
                Some(Target {
                    handle,
                    workspace,
                    root,
                    path,
                })
            })
            .max_by_key(|t| t.root.components().count());
        return found.ok_or_else(|| {
            let roots: Vec<String> = workspaces(cx)
                .iter()
                .map(|(_, w)| w.read(cx).root().display().to_string())
                .collect();
            format!(
                "{path} isn't in an open project (open: {}).",
                roots.join(", ")
            )
        });
    }
    let (handle, workspace) = find_project(project, cx)?;
    let root = workspace.read(cx).root().to_path_buf();
    let path = edit::resolve_in(&root, path)?;
    Ok(Target {
        handle,
        workspace,
        root,
        path,
    })
}

/// The file's text: the editor's when it's open (and whether that has unsaved changes),
/// else the disk's.
fn current_text(target: &Target, cx: &App) -> Result<(String, bool), String> {
    if let Some(document) = target.document(cx)
        && let Some(text) = document.read(cx).text(cx)
    {
        return Ok((text, document.read(cx).is_dirty()));
    }
    if target.path.is_dir() {
        return Err(format!(
            "{} is a folder; list_files lists files",
            target.display()
        ));
    }
    if !target.path.exists() {
        return Err(format!("{} doesn't exist", target.display()));
    }
    read_text(&target.path)
        .map(|text| (text, false))
        .map_err(|err| format!("{}: {err}", target.display()))
}

fn mark_activity(cx: &mut App) {
    if let Some(agent) = agent_mut(cx) {
        agent.last_activity = Some(Instant::now());
    }
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(ACTIVITY_GLOW + Duration::from_millis(50))
            .await;
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

// ------------------------------------------------------------------- commands

async fn timeout<T>(
    future: impl Future<Output = T>,
    duration: Duration,
    cx: &AsyncApp,
) -> Option<T> {
    let timer = cx.background_executor().timer(duration);
    futures::pin_mut!(future);
    futures::pin_mut!(timer);
    match select(future, timer).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

/// Keeps the start and end of long replies.
fn clip(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_REPLY_CHARS {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX_REPLY_CHARS / 2).collect();
    let tail: String = text.chars().skip(count - MAX_REPLY_CHARS / 2).collect();
    format!(
        "{head}\n… {} characters left out …\n{tail}",
        count - MAX_REPLY_CHARS
    )
}

async fn execute(command: Command, cx: &mut AsyncApp) -> ToolOutput {
    cx.update(mark_activity);
    match run(command, cx).await {
        Ok(output) | Err(output) => output,
    }
}

fn err(message: impl Into<String>) -> ToolOutput {
    ToolOutput::error(message)
}

async fn run(command: Command, cx: &mut AsyncApp) -> Result<ToolOutput, ToolOutput> {
    let permission = cx.update(|cx| permission(cx));
    let gate = command.gate(permission);
    if gate == Gate::Refused {
        return Err(err(format!(
            "Not allowed: the user set agent access to {}, so edits and saves are off.",
            permission.label().to_lowercase()
        )));
    }
    let ask = gate == Gate::Ask;

    match command {
        Command::ListProjects => Ok(ToolOutput::text(cx.update(list_projects))),
        Command::ListFiles {
            project,
            query,
            limit,
        } => {
            let (_, workspace) = cx.update(|cx| find_project(project, cx)).map_err(err)?;
            let root = cx.update(|cx| workspace.read(cx).root().to_path_buf());
            let (files, truncated) = cx
                .background_executor()
                .spawn(async move { project::list_files(&root, MAX_WALK) })
                .await;
            let files: Vec<String> = files
                .iter()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect();
            let picked: Vec<&str> = match &query {
                Some(query) => project::fuzzy_filter(query, &files, limit)
                    .into_iter()
                    .map(|(ix, _)| files[ix].as_str())
                    .collect(),
                None => files.iter().take(limit).map(String::as_str).collect(),
            };
            let mut out = match &query {
                Some(query) => format!(
                    "{} best matches for {query:?} (of {} files):\n",
                    picked.len(),
                    files.len()
                ),
                None if picked.len() < files.len() => format!(
                    "The first {} of {} files (pass query to find others):\n",
                    picked.len(),
                    files.len()
                ),
                None => format!("{} files:\n", files.len()),
            };
            if truncated {
                out.insert_str(0, &format!("(Stopped listing after {MAX_WALK} files.)\n"));
            }
            for file in picked {
                out.push_str(file);
                out.push('\n');
            }
            Ok(ToolOutput::text(out))
        }
        Command::ReadFile {
            path,
            offset,
            limit,
        } => {
            let target = cx.update(|cx| target(None, &path, cx)).map_err(err)?;
            let (text, unsaved) = cx.update(|cx| current_text(&target, cx)).map_err(err)?;
            let (lines, total) = edit::numbered(&text, offset, limit);
            if total == 0 {
                return Ok(ToolOutput::text(format!("{} is empty.", target.display())));
            }
            if offset > total {
                return Err(err(format!(
                    "{} has {total} lines; offset {offset} is past the end.",
                    target.display()
                )));
            }
            let last = (offset + limit - 1).min(total);
            let mut header = format!("{} ({total} lines", target.display());
            if unsaved {
                header.push_str("; open in the IDE with unsaved changes, shown here");
            }
            header.push_str(")\n");
            let mut out = header + &lines;
            if last < total {
                out.push_str(&format!(
                    "… lines {offset}–{last} of {total}. Read on with offset {}.\n",
                    last + 1
                ));
            }
            Ok(ToolOutput::text(clip(&out)))
        }
        Command::Search {
            project,
            query,
            case_sensitive,
            limit,
        } => {
            let (_, workspace) = cx.update(|cx| find_project(project, cx)).map_err(err)?;
            let (root, unsaved) = cx.update(|cx| {
                (
                    workspace.read(cx).root().to_path_buf(),
                    workspace.read(cx).unsaved_texts(cx),
                )
            });
            let mut unsaved_paths: Vec<String> = unsaved
                .keys()
                .filter_map(|p| p.strip_prefix(&root).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect();
            unsaved_paths.sort();
            let unsaved_note = if unsaved_paths.is_empty() {
                String::new()
            } else {
                format!(
                    "\nSearched the editor's unsaved text for: {}.",
                    unsaved_paths.join(", ")
                )
            };
            let q = query.clone();
            let results = cx
                .background_executor()
                .spawn(async move {
                    project::search(
                        &root,
                        &q,
                        case_sensitive,
                        limit,
                        &unsaved,
                        &AtomicBool::new(false),
                    )
                })
                .await;
            if results.matches.is_empty() {
                return Ok(ToolOutput::text(format!(
                    "No matches for {query:?} in {} files.{unsaved_note}",
                    results.files_searched
                )));
            }
            let mut out = format!("{} matches for {query:?}", results.matches.len());
            out.push_str(if results.truncated {
                " (stopped at the limit):\n"
            } else {
                ":\n"
            });
            for m in &results.matches {
                out.push_str(&format!(
                    "{}:{}:{}: {}\n",
                    m.path.to_string_lossy().replace('\\', "/"),
                    m.line + 1,
                    m.column + 1,
                    m.text.trim_end()
                ));
            }
            out.push_str(unsaved_note.trim_start());
            Ok(ToolOutput::text(clip(&out)))
        }
        Command::GetDiagnostics { project, path } => Ok(ToolOutput::text(
            cx.update(|cx| diagnostics(project, path.as_deref(), cx))
                .map_err(err)?,
        )),
        Command::Hover { path, line, column } => {
            let (server, params) = lsp_position(&path, line, column, cx).await?;
            let request = server.request::<HoverRequest>(HoverParams {
                text_document_position_params: params,
                work_done_progress_params: Default::default(),
            });
            match timeout(request, LSP_TIMEOUT, cx).await {
                None => Err(err(
                    "The language server didn't answer in 30 s (it may still be indexing).",
                )),
                Some(Err(e)) => Err(err(format!("The language server failed: {e}"))),
                Some(Ok(None)) => Ok(ToolOutput::text(
                    "Nothing to show there: the position may not be on a symbol, or the server is still indexing.",
                )),
                Some(Ok(Some(hover))) => Ok(ToolOutput::text(clip(&hover_text(hover.contents)))),
            }
        }
        Command::FindDefinition { path, line, column } => {
            let (server, params) = lsp_position(&path, line, column, cx).await?;
            let request = server.request::<GotoDefinition>(GotoDefinitionParams {
                text_document_position_params: params,
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            });
            let locations = match timeout(request, LSP_TIMEOUT, cx).await {
                None => {
                    return Err(err(
                        "The language server didn't answer in 30 s (it may still be indexing).",
                    ));
                }
                Some(Err(e)) => return Err(err(format!("The language server failed: {e}"))),
                Some(Ok(None)) => Vec::new(),
                Some(Ok(Some(GotoDefinitionResponse::Scalar(l)))) => vec![(l.uri, l.range.start)],
                Some(Ok(Some(GotoDefinitionResponse::Array(ls)))) => {
                    ls.into_iter().map(|l| (l.uri, l.range.start)).collect()
                }
                Some(Ok(Some(GotoDefinitionResponse::Link(ls)))) => ls
                    .into_iter()
                    .map(|l| (l.target_uri, l.target_selection_range.start))
                    .collect(),
            };
            if locations.is_empty() {
                return Ok(ToolOutput::text(
                    "No definition found there (or the server is still indexing).",
                ));
            }
            let utf16 = server.uses_utf16();
            let out = cx.update(|cx| {
                let mut out = String::new();
                for (uri, start) in locations {
                    let Some(path) = text::uri_to_path(&uri) else {
                        out.push_str(&format!("{}\n", uri.as_str()));
                        continue;
                    };
                    let file_text = open_text(&path, cx)
                        .or_else(|| read_text(&path).ok())
                        .unwrap_or_default();
                    let line_text = text::line_at(&file_text, start.line);
                    let column = if utf16 {
                        text::utf16_to_char_column(line_text, start.character)
                    } else {
                        start.character
                    };
                    let shown = workspaces(cx)
                        .iter()
                        .map(|(_, w)| w.read(cx).root().to_path_buf())
                        .find(|root| path.starts_with(root))
                        .map(|root| display_path(&root, &path))
                        .unwrap_or_else(|| path.display().to_string());
                    out.push_str(&format!(
                        "{shown}:{}:{}\n    {}\n",
                        start.line + 1,
                        column + 1,
                        line_text.trim()
                    ));
                }
                out
            });
            Ok(ToolOutput::text(clip(&out)))
        }
        Command::OpenFile { path, line, column } => {
            let target = cx.update(|cx| target(None, &path, cx)).map_err(err)?;
            if !target.path.is_file() {
                return Err(err(format!("{} isn't a file", target.display())));
            }
            let (workspace, file) = (target.workspace.clone(), target.path.clone());
            cx.update(|cx| {
                target.handle.update(cx, |_, window, cx| {
                    workspace.update(cx, |w, cx| match line {
                        Some(line) => {
                            w.open_at(file, line - 1, column.unwrap_or(1) - 1, 0, window, cx)
                        }
                        None => {
                            w.open_file(file, window, cx);
                        }
                    })
                })
            })
            .map_err(|_| err("The IDE's window closed"))?;
            Ok(ToolOutput::text(match line {
                Some(line) => format!("Opened {} at line {line}.", target.display()),
                None => format!("Opened {}.", target.display()),
            }))
        }
        Command::EditFile { path, edits, save } => {
            let target = cx.update(|cx| target(None, &path, cx)).map_err(err)?;
            let make = move |text: &str| edit::apply_edits(text, &edits);
            change_file(target, make, save, ask, cx).await
        }
        Command::WriteFile {
            path,
            content,
            save,
        } => {
            let target = cx.update(|cx| target(None, &path, cx)).map_err(err)?;
            let exists = target.path.exists() || cx.update(|cx| target.document(cx).is_some());
            if exists {
                change_file(target, move |_: &str| Ok(content.clone()), save, ask, cx).await
            } else {
                create_file(target, content, ask, cx).await
            }
        }
        Command::SaveFile { path } => save_files(path, cx),
    }
}

fn list_projects(cx: &mut App) -> String {
    let mut projects = Vec::new();
    for (ix, (_, workspace)) in workspaces(cx).into_iter().enumerate() {
        let w = workspace.read(cx);
        let root = w.root().to_path_buf();
        let active = w.active_document();
        let files: Vec<_> = w
            .documents()
            .iter()
            .map(|d| {
                let d = d.read(cx);
                serde_json::json!({ "path": display_path(&root, d.path()), "unsaved": d.is_dirty() })
            })
            .collect();
        let cursor = active.as_ref().and_then(|d| {
            let p = d.read(cx).editor()?.read(cx).cursor_position();
            Some(serde_json::json!({ "line": p.line + 1, "column": p.character + 1 }))
        });
        projects.push(serde_json::json!({
            "project_id": project_id(&workspace, cx),
            "root": root,
            "in_front": ix == 0,
            "open_files": files,
            "active_file": active.map(|d| display_path(&root, d.read(cx).path())),
            "cursor": cursor,
            "edit_waiting_for_user": w.approvals().read(cx).is_waiting(),
        }));
    }
    if projects.is_empty() {
        return "No IDE window is open.".into();
    }
    serde_json::to_string_pretty(&projects).unwrap_or_default()
}

/// The editor's text for a file open in any IDE.
fn open_text(path: &Path, cx: &App) -> Option<String> {
    workspaces(cx)
        .iter()
        .find_map(|(_, w)| w.read(cx).document_for(path, cx)?.read(cx).text(cx))
}

fn severity(d: &Diagnostic) -> &'static str {
    match d.severity {
        Some(DiagnosticSeverity::WARNING) => "warning",
        Some(DiagnosticSeverity::INFORMATION) => "info",
        Some(DiagnosticSeverity::HINT) => "hint",
        _ => "error",
    }
}

/// What a file's language server is doing, when it isn't simply running.
fn server_note(target: &Target, cx: &App) -> Option<String> {
    let spec = crate::ui::lsp_store::spec_for(&target.path)?;
    let root = crate::ide_core::language::server_root(spec, &target.root, &target.path);
    let store = LspStore::global(cx).read(cx);
    if !store.config().server(spec.id).enabled {
        return Some(format!("{} is turned off in the IDE's settings.", spec.id));
    }
    if spec.needs_project && !crate::ide_core::language::has_project(spec, &root) {
        return Some(format!(
            "{} needs a {} above the file, and there's none.",
            spec.id, spec.root_markers[0]
        ));
    }
    match store.instance(spec.id, &root) {
        Some(i) => match i.status {
            ServerStatus::Running => i.progress.map(|p| format!("{} is busy: {p}.", spec.id)),
            ServerStatus::Starting => Some(format!("{} is starting.", spec.id)),
            ServerStatus::Failed(why) => Some(format!("{} failed: {why}", spec.id)),
        },
        None => match store.check(spec.id) {
            Some(ServerCheck::Missing { .. }) => Some(format!(
                "{} isn't installed (the IDE's settings can install it).",
                spec.id
            )),
            Some(ServerCheck::Broken { message, .. }) => {
                Some(format!("{} doesn't run: {message}", spec.id))
            }
            _ => Some(format!(
                "{} isn't running for this file (it starts when the file is opened).",
                spec.id
            )),
        },
    }
}

fn format_diagnostics(
    out: &mut String,
    shown: &str,
    file_text: &str,
    utf16: bool,
    diagnostics: &[Diagnostic],
) {
    for d in diagnostics {
        let start = d.range.start;
        let line_text = text::line_at(file_text, start.line);
        let column = if utf16 {
            text::utf16_to_char_column(line_text, start.character)
        } else {
            start.character
        };
        let mut tags = Vec::new();
        if let Some(source) = &d.source {
            tags.push(source.clone());
        }
        match &d.code {
            Some(NumberOrString::String(code)) => tags.push(code.clone()),
            Some(NumberOrString::Number(code)) => tags.push(code.to_string()),
            None => {}
        }
        let tags = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join(" "))
        };
        let message = d
            .message
            .trim()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n    ");
        out.push_str(&format!(
            "{shown}:{}:{}: {}: {message}{tags}\n",
            start.line + 1,
            column + 1,
            severity(d)
        ));
    }
}

fn diagnostics(project: ProjectRef, path: Option<&str>, cx: &App) -> Result<String, String> {
    let store = LspStore::global(cx).read(cx);
    match path {
        Some(path) => {
            let target = target(project, path, cx)?;
            let (file_text, _) = current_text(&target, cx)?;
            let shown = target.display();
            let mut out = String::new();
            for (utf16, set) in store.diagnostics(&target.path) {
                format_diagnostics(&mut out, &shown, &file_text, utf16, set);
            }
            if out.is_empty() {
                out = format!("No diagnostics for {shown}.");
                if target.document(cx).is_none() {
                    out.push_str(" It isn't open in the IDE; some servers only check open files (open_file it).");
                }
            }
            if let Some(note) = server_note(&target, cx) {
                out.push_str(&format!("\nNote: {note}"));
            }
            Ok(clip(&out))
        }
        None => {
            let (_, workspace) = find_project(project, cx)?;
            let root = workspace.read(cx).root().to_path_buf();
            let mut out = String::new();
            for (path, utf16, set) in store.diagnostics_under(&root) {
                let file_text = open_text(&path, cx)
                    .or_else(|| read_text(&path).ok())
                    .unwrap_or_default();
                format_diagnostics(
                    &mut out,
                    &display_path(&root, &path),
                    &file_text,
                    utf16,
                    &set,
                );
            }
            if out.is_empty() {
                out = "No diagnostics in the project. Servers report on files they've checked: some (rust-analyzer) the whole project, others only open files.".into();
            }
            Ok(clip(&out))
        }
    }
}

/// Opens the file (in a background tab when it isn't open), waits for its language server
/// and returns the request position for a 1-based line and character column.
async fn lsp_position(
    path: &str,
    line: u32,
    column: u32,
    cx: &mut AsyncApp,
) -> Result<(Arc<LanguageServer>, TextDocumentPositionParams), ToolOutput> {
    let target = cx.update(|cx| target(None, path, cx)).map_err(err)?;
    if !target.path.is_file() {
        return Err(err(format!("{} isn't a file", target.display())));
    }
    let (workspace, file) = (target.workspace.clone(), target.path.clone());
    let document = cx
        .update(|cx| {
            target.handle.update(cx, |_, window, cx| {
                workspace.update(cx, |w, cx| w.open_in_background(file, window, cx))
            })
        })
        .ok()
        .flatten()
        .ok_or_else(|| err("The IDE's window closed"))?;
    let lines = cx.update(|cx| document.read(cx).text(cx).map(|t| t.split('\n').count()));
    let Some(lines) = lines else {
        return Err(err(format!(
            "{} can't be opened in the editor",
            target.display()
        )));
    };
    if line as usize > lines {
        return Err(err(format!("{} has {lines} lines", target.display())));
    }
    let started = Instant::now();
    loop {
        let ready = cx.update(|cx| {
            let d = document.read(cx);
            if let Some(found) = d.lsp_position(line - 1, column - 1, cx) {
                return Ok(Some(found));
            }
            if d.server().is_none() {
                return Err(format!(
                    "There's no language server for {} files.",
                    d.language().name
                ));
            }
            match server_note(&target, cx) {
                Some(note)
                    if note.contains("failed")
                        || note.contains("installed")
                        || note.contains("turned off")
                        || note.contains("doesn't run")
                        || note.contains("needs a") =>
                {
                    Err(note)
                }
                _ => Ok(None),
            }
        });
        match ready {
            Ok(Some(found)) => return Ok(found),
            Err(why) => return Err(err(why)),
            Ok(None) if started.elapsed() > ATTACH_TIMEOUT => {
                return Err(err("The language server didn't start within a minute."));
            }
            Ok(None) => {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await
            }
        }
    }
}

fn marked(text: MarkedString) -> String {
    match text {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(l) => format!("```{}\n{}\n```", l.language, l.value),
    }
}

fn hover_text(contents: HoverContents) -> String {
    match contents {
        HoverContents::Markup(m) => m.value,
        HoverContents::Scalar(s) => marked(s),
        HoverContents::Array(items) => items
            .into_iter()
            .map(marked)
            .collect::<Vec<_>>()
            .join("\n\n"),
    }
}

/// Asks the user to allow a change in the IDE that owns the file.
async fn approve(
    target: &Target,
    title: String,
    detail: String,
    diff: FileDiff,
    cx: &mut AsyncApp,
) -> Result<(), ToolOutput> {
    let approvals = cx.update(|cx| target.workspace.read(cx).approvals().clone());
    if cx.update(|cx| approvals.read(cx).is_trusted()) {
        return Ok(());
    }
    let answer = cx.update(|cx| approvals.update(cx, |a, cx| a.request(title, detail, diff, cx)));
    let decision = timeout(answer, APPROVAL_TIMEOUT, cx).await;
    // A request nobody waits for any more leaves the card.
    cx.update(|cx| approvals.update(cx, |a, cx| a.prune(cx)));
    match decision {
        Some(Ok(Decision::Allow | Decision::AllowAlways)) => Ok(()),
        Some(Ok(Decision::Deny)) => Err(err("The user denied this change.")),
        Some(Err(_)) => Err(err("The IDE closed before the user answered.")),
        None => Err(err(
            "The user didn't answer within 5 minutes, so nothing was changed.",
        )),
    }
}

/// Edits an existing file through the editor: diff, approval, then the change as one
/// undoable edit, and a save.
async fn change_file(
    target: Target,
    make: impl Fn(&str) -> Result<String, String>,
    save: bool,
    ask: bool,
    cx: &mut AsyncApp,
) -> Result<ToolOutput, ToolOutput> {
    let shown = target.display();
    if edit::in_git_dir(&target.root, &target.path) {
        return Err(err("Agents don't write inside .git."));
    }
    let (old, _) = cx.update(|cx| current_text(&target, cx)).map_err(err)?;
    let new = make(&old).map_err(err)?;
    if new == old {
        return Ok(ToolOutput::text(format!(
            "No change: {shown} already has that text."
        )));
    }
    let diff = edit::diff(&old, &new, 3);
    if ask {
        approve(
            &target,
            format!("Edit {shown}"),
            diff.summary(),
            diff.clone(),
            cx,
        )
        .await?;
    }
    // The user (or another agent) may have typed while this waited.
    let (now, unsaved) = cx.update(|cx| current_text(&target, cx)).map_err(err)?;
    let new = if now == old {
        new
    } else {
        make(&now).map_err(|e| {
            err(format!(
                "{shown} changed while waiting, and the edit no longer applies: {e}"
            ))
        })?
    };
    let (workspace, file) = (target.workspace.clone(), target.path.clone());
    let document = cx
        .update(|cx| {
            target.handle.update(cx, |_, window, cx| {
                let document =
                    workspace.update(cx, |w, cx| w.open_in_background(file, window, cx))?;
                document.read(cx).editor()?;
                document.update(cx, |d, cx| d.replace_text(&new, window, cx));
                Some(document)
            })
        })
        .ok()
        .flatten()
        .ok_or_else(|| err(format!("{shown} couldn't be opened in the editor")))?;
    let saved = if save {
        cx.update(|cx| workspace.update(cx, |w, cx| w.save_quietly(&document, cx)))
            .map_err(|e| {
                err(format!(
                    "Edited {shown} in the editor, but saving failed: {e}"
                ))
            })?;
        if unsaved {
            ", and saved (with the user's unsaved changes in it)"
        } else {
            ", and saved"
        }
    } else {
        ", not saved"
    };
    let unified = similar::TextDiff::from_lines(&old, &new)
        .unified_diff()
        .context_radius(2)
        .header(&shown, &shown)
        .to_string();
    Ok(ToolOutput::text(clip(&format!(
        "Edited {shown} ({}){saved}.\n\n{unified}",
        diff.summary()
    ))))
}

async fn create_file(
    target: Target,
    content: String,
    ask: bool,
    cx: &mut AsyncApp,
) -> Result<ToolOutput, ToolOutput> {
    let shown = target.display();
    if edit::in_git_dir(&target.root, &target.path) {
        return Err(err("Agents don't write inside .git."));
    }
    let lines = content.lines().count();
    if ask {
        let diff = edit::diff("", &content, 3);
        approve(
            &target,
            format!("Create {shown}"),
            format!("New file, {lines} lines"),
            diff,
            cx,
        )
        .await?;
    }
    if target.path.exists() {
        return Err(err(format!(
            "{shown} was created while waiting; read it and use edit_file."
        )));
    }
    if let Some(parent) = target.path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| err(format!("Couldn't create {}: {e}", parent.display())))?;
    }
    std::fs::write(&target.path, &content)
        .map_err(|e| err(format!("Couldn't write {shown}: {e}")))?;
    let (workspace, file) = (target.workspace.clone(), target.path.clone());
    let _ = cx.update(|cx| {
        target.handle.update(cx, |_, window, cx| {
            workspace.update(cx, |w, cx| {
                w.refresh_files(cx);
                w.open_in_background(file, window, cx);
            })
        })
    });
    Ok(ToolOutput::text(format!(
        "Created {shown} ({lines} lines)."
    )))
}

fn save_files(path: Option<String>, cx: &mut AsyncApp) -> Result<ToolOutput, ToolOutput> {
    cx.update(|cx| {
        let documents: Vec<(Entity<IdeWorkspace>, PathBuf, Entity<Document>)> = match &path {
            Some(path) => {
                let target = target(None, path, cx).map_err(err)?;
                let Some(document) = target.document(cx) else {
                    return Ok(ToolOutput::text(format!(
                        "{} isn't open in the IDE, so nothing is unsaved.",
                        target.display()
                    )));
                };
                if !document.read(cx).is_dirty() {
                    return Ok(ToolOutput::text(format!(
                        "{} has no unsaved changes.",
                        target.display()
                    )));
                }
                vec![(target.workspace, target.root, document)]
            }
            None => workspaces(cx)
                .into_iter()
                .flat_map(|(_, w)| {
                    let root = w.read(cx).root().to_path_buf();
                    let dirty: Vec<_> = w
                        .read(cx)
                        .documents()
                        .into_iter()
                        .filter(|d| d.read(cx).is_dirty())
                        .collect();
                    dirty.into_iter().map(move |d| (w.clone(), root.clone(), d))
                })
                .collect(),
        };
        if documents.is_empty() {
            return Ok(ToolOutput::text(
                "Nothing to save: no open file has unsaved changes.",
            ));
        }
        let mut saved = Vec::new();
        let mut failed = Vec::new();
        for (workspace, root, document) in documents {
            let shown = display_path(&root, document.read(cx).path());
            match workspace.update(cx, |w, cx| w.save_quietly(&document, cx)) {
                Ok(()) => saved.push(shown),
                Err(e) => failed.push(format!("{shown}: {e}")),
            }
        }
        let mut out = String::new();
        if !saved.is_empty() {
            out.push_str(&format!("Saved {}.", saved.join(", ")));
        }
        if failed.is_empty() {
            Ok(ToolOutput::text(out))
        } else {
            Err(err(format!("{out}\nCouldn't save: {}", failed.join("; "))))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{MAX_REPLY_CHARS, clip, display_path};
    use std::path::Path;

    #[test]
    fn clips_long_replies_in_the_middle() {
        let text = "a".repeat(MAX_REPLY_CHARS) + &"b".repeat(MAX_REPLY_CHARS);
        let clipped = clip(&text);
        assert!(clipped.starts_with('a') && clipped.ends_with('b'));
        assert!(clipped.contains("characters left out"));
        assert_eq!(clip("short"), "short");
    }

    #[test]
    fn shows_paths_relative_to_the_project() {
        assert_eq!(
            display_path(Path::new("/p"), Path::new("/p/src/lib.rs")),
            "src/lib.rs"
        );
        assert_eq!(
            display_path(Path::new("/p"), Path::new("/usr/lib/x.h")),
            "/usr/lib/x.h"
        );
    }
}
