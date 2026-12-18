//! Agent control: runs `terminal_core`'s MCP server while [`AgentSettings::enabled`] is
//! on and carries out the commands it receives on the main thread.
//!
//! Off by default. When on, agents reach it at `http://127.0.0.1:<port>/mcp` with the
//! bearer token from [`claude_code_command`]. Under [`Permission::Ask`] (the default)
//! every command an agent types waits for the user to allow it in the terminal, and a
//! terminal glows while an agent uses it.
//!
//! ```ignore
//! gpui_terminal::agent::set_enabled(true, cx);
//! let setup = gpui_terminal::agent::claude_code_command(cx); // for the user to run
//! ```

use std::{
    collections::HashMap,
    future::Future,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use futures::{
    StreamExt as _,
    channel::mpsc as async_mpsc,
    future::{Either, select},
};
use gpui_kit::*;

use crate::{
    TerminalPanel, TerminalSettings, TerminalView,
    terminal_core::{
        RunError,
        agent::{self as core, Command, Dispatch, Gate, Server, ToolOutput, tools::key_bytes},
        session::MAX_OUTPUT,
    },
    ui::Decision,
};
pub use terminal_core::agent::Permission;

/// Agent settings, part of [`TerminalSettings`].
#[derive(Clone, Debug, PartialEq)]
pub struct AgentSettings {
    /// Run the MCP server. Off by default.
    pub enabled: bool,
    /// 0: any free port (see [`status`] for the one picked).
    pub port: u16,
    pub permission: Permission,
    /// Where the access token is kept.
    pub data_dir: PathBuf,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: core::DEFAULT_PORT,
            permission: Permission::Ask,
            data_dir: core::default_data_dir(),
        }
    }
}

/// How long a terminal glows after an agent's last command.
pub const ACTIVITY_GLOW: Duration = Duration::from_secs(3);
/// How long a command waits for the user to allow it.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long `run_command` waits for a new shell's first prompt.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Output longer than this is cut in the middle before it goes to the agent.
const MAX_REPLY_CHARS: usize = 40_000;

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

struct Agent {
    server: Option<Server>,
    status: AgentStatus,
    token: Option<String>,
    queue: async_mpsc::UnboundedSender<Job>,
    /// Terminal panels with their windows, most recently used first.
    panels: Vec<(AnyWindowHandle, WeakEntity<TerminalPanel>)>,
    /// When an agent last acted on each terminal.
    activity: HashMap<u64, Instant>,
}

impl Global for Agent {}

/// The agent state, if [`init`] ran.
fn agent_mut(cx: &mut App) -> Option<&mut Agent> {
    cx.has_global::<Agent>().then(|| cx.global_mut::<Agent>())
}

pub(crate) fn init(cx: &mut App) {
    let (queue, mut jobs) = async_mpsc::unbounded::<Job>();
    cx.set_global(Agent {
        server: None,
        status: AgentStatus::Off,
        token: None,
        queue,
        panels: Vec::new(),
        activity: HashMap::new(),
    });
    cx.spawn(async move |cx| {
        while let Some(Job { command, reply }) = jobs.next().await {
            // Each command runs on its own, so a slow one (an approval, a long build)
            // doesn't hold up the rest.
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
pub(crate) fn sync(cx: &mut App) {
    if !cx.has_global::<Agent>() {
        return;
    }
    let settings = TerminalSettings::get(cx).agent.clone();
    let agent = cx.global_mut::<Agent>();
    let running_port = agent.server.as_ref().map(Server::port);
    // Port 0: any free port, picked when the server starts.
    if settings.enabled
        && agent.token.is_some()
        && running_port.is_some_and(|p| settings.port == 0 || p == settings.port)
    {
        return;
    }
    agent.server = None;
    agent.status = AgentStatus::Off;
    if !settings.enabled {
        cx.refresh_windows();
        return;
    }
    let token = match agent
        .token
        .clone()
        .map(Ok)
        .unwrap_or_else(|| core::load_or_create_token(&settings.data_dir))
    {
        Ok(token) => token,
        Err(err) => {
            agent.status = AgentStatus::Failed(format!("Could not create the access token: {err}"));
            cx.refresh_windows();
            return;
        }
    };
    let queue = agent.queue.clone();
    let dispatch: Dispatch = std::sync::Arc::new(move |command| {
        let (reply, answer) = mpsc::channel();
        if let Err(err) = queue.unbounded_send(Job { command, reply }) {
            let _ = err
                .into_inner()
                .reply
                .send(ToolOutput::error("The terminal is shutting down"));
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

/// A [`Dispatch`] that hands agent commands to the terminal panels, for another MCP
/// server (such as Bellona's unified one) to serve the terminal's tools. Works whether or
/// not the terminal's own HTTP server is on; its permission setting still applies.
/// `None` before [`crate::init`].
pub fn dispatch(cx: &App) -> Option<Dispatch> {
    let queue = cx.try_global::<Agent>()?.queue.clone();
    Some(std::sync::Arc::new(move |command| {
        let (reply, answer) = mpsc::channel();
        if let Err(err) = queue.unbounded_send(Job { command, reply }) {
            let _ = err
                .into_inner()
                .reply
                .send(ToolOutput::error("The terminal is shutting down"));
        }
        answer
    }))
}

/// Turns the MCP server on or off.
pub fn set_enabled(enabled: bool, cx: &mut App) {
    crate::update_settings(cx, |s| s.agent.enabled = enabled);
}

/// Changes what agents may do without asking.
pub fn set_permission(permission: Permission, cx: &mut App) {
    crate::update_settings(cx, |s| s.agent.permission = permission);
}

pub fn status(cx: &App) -> AgentStatus {
    cx.try_global::<Agent>()
        .map(|a| a.status.clone())
        .unwrap_or(AgentStatus::Off)
}

/// The command that adds this terminal to Claude Code, while the server runs.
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
    let token = core::new_token(&TerminalSettings::get(cx).agent.data_dir)?;
    if let Some(agent) = agent_mut(cx) {
        agent.token = Some(token);
        // Restart so the server checks the new token.
        agent.server = None;
    }
    sync(cx);
    Ok(())
}

/// Whether an agent acted on the terminal `id` within [`ACTIVITY_GLOW`].
pub fn recently_active(id: u64, cx: &App) -> bool {
    cx.try_global::<Agent>().is_some_and(|a| {
        a.activity
            .get(&id)
            .is_some_and(|at| at.elapsed() < ACTIVITY_GLOW)
    })
}

// ------------------------------------------------------------------- registry

pub(crate) fn register_panel(
    handle: AnyWindowHandle,
    panel: WeakEntity<TerminalPanel>,
    cx: &mut App,
) {
    if let Some(agent) = agent_mut(cx) {
        agent
            .panels
            .retain(|(_, p)| p.entity_id() != panel.entity_id() && p.upgrade().is_some());
        agent.panels.insert(0, (handle, panel));
    }
}

/// Moves a panel the user just used to the front: agents' default terminal is its
/// active one.
pub(crate) fn panel_used(panel: EntityId, cx: &mut App) {
    if let Some(agent) = agent_mut(cx)
        && let Some(ix) = agent
            .panels
            .iter()
            .position(|(_, p)| p.entity_id() == panel)
    {
        let entry = agent.panels.remove(ix);
        agent.panels.insert(0, entry);
    }
}

fn panels(cx: &App) -> Vec<(AnyWindowHandle, Entity<TerminalPanel>)> {
    cx.try_global::<Agent>()
        .map(|a| {
            a.panels
                .iter()
                .filter_map(|(h, p)| Some((*h, p.upgrade()?)))
                .collect()
        })
        .unwrap_or_default()
}

fn find(
    id: Option<u64>,
    cx: &App,
) -> Result<(AnyWindowHandle, Entity<TerminalPanel>, Entity<TerminalView>), String> {
    let panels = panels(cx);
    let found = match id {
        None => panels
            .into_iter()
            .find_map(|(h, p)| Some((h, p.clone(), p.read(cx).active_terminal()?))),
        Some(id) => panels.into_iter().find_map(|(h, p)| {
            let view = p
                .read(cx)
                .terminals()
                .into_iter()
                .find(|t| t.read(cx).id() == id)?;
            Some((h, p, view))
        }),
    };
    found.ok_or_else(|| match id {
        Some(id) => format!("No terminal {id}. Call list_terminals for the open ones."),
        None => "No terminal is open".into(),
    })
}

fn mark_activity(id: u64, cx: &mut App) {
    if let Some(agent) = agent_mut(cx) {
        agent.activity.insert(id, Instant::now());
    }
    cx.refresh_windows();
    // Redraw once the glow is over.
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

async fn sleep(duration: Duration, cx: &AsyncApp) {
    cx.background_executor().timer(duration).await;
}

/// Keeps the start and end of long output.
fn clip(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_REPLY_CHARS {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX_REPLY_CHARS / 4).collect();
    let tail: String = text.chars().skip(count - MAX_REPLY_CHARS * 3 / 4).collect();
    format!(
        "{head}\n… {} characters left out …\n{tail}",
        count - MAX_REPLY_CHARS
    )
}

fn last_lines(view: &Entity<TerminalView>, lines: usize, cx: &App) -> String {
    view.read(cx)
        .session()
        .map(|s| s.text(Some(lines)))
        .unwrap_or_default()
}

async fn execute(command: Command, cx: &mut AsyncApp) -> ToolOutput {
    match run_command(command, cx).await {
        Ok(output) | Err(output) => output,
    }
}

async fn run_command(command: Command, cx: &mut AsyncApp) -> Result<ToolOutput, ToolOutput> {
    let permission = cx.update(|cx| TerminalSettings::get(cx).agent.permission);

    match &command {
        Command::ListTerminals => return Ok(ToolOutput::text(cx.update(list_terminals))),
        Command::NewTerminal { cwd } => {
            if command.gate(permission, false) == Gate::Refused {
                return Err(refused(permission));
            }
            let cwd = match cwd {
                None => None,
                Some(cwd) => Some(
                    std::fs::canonicalize(cwd)
                        .ok()
                        .filter(|p| p.is_dir())
                        .ok_or_else(|| ToolOutput::error(format!("{cwd} is not a folder")))?,
                ),
            };
            let (handle, panel) = cx
                .update(|cx| panels(cx).into_iter().next())
                .ok_or_else(|| ToolOutput::error("No terminal window or panel is open"))?;
            let view = cx
                .update(|cx| {
                    handle.update(cx, |_, window, cx| {
                        panel.update(cx, |p, cx| p.new_terminal(cwd, window, cx))
                    })
                })
                .map_err(|_| ToolOutput::error("The terminal's window closed"))?;
            let id = cx.update(|cx| {
                let id = view.read(cx).id();
                mark_activity(id, cx);
                id
            });
            return Ok(ToolOutput::text(format!("Opened terminal {id}.")));
        }
        _ => {}
    }

    let (handle, panel, view) = cx
        .update(|cx| find(command.terminal(), cx))
        .map_err(ToolOutput::error)?;
    let (id, busy, trusted) = cx.update(|cx| {
        let v = view.read(cx);
        (v.id(), v.is_busy(), v.agent_trusted())
    });
    cx.update(|cx| mark_activity(id, cx));
    // Don't ask the user to allow a command that can't run.
    if matches!(command, Command::RunCommand { .. }) {
        wait_until_runnable(&view, id, cx).await?;
    }
    match command.gate(permission, busy) {
        Gate::Refused => return Err(refused(permission)),
        Gate::Ask if !trusted => {
            let action = match &command {
                Command::RunCommand { .. } => "run",
                Command::SendKeys { .. } => "type",
                _ => "close this terminal",
            };
            let answer = cx.update(|cx| {
                view.update(cx, |v, cx| {
                    v.request_approval(action, command.describe(), cx)
                })
            });
            match timeout(answer, APPROVAL_TIMEOUT, cx).await {
                Some(Ok(Decision::Allow | Decision::AllowAlways)) => {}
                Some(Ok(Decision::Deny)) => return Err(ToolOutput::error("The user denied this.")),
                Some(Err(_)) | None => {
                    cx.update(|cx| view.update(cx, |v, cx| v.cancel_approvals(cx)));
                    return Err(ToolOutput::error(
                        "The user didn't answer, so it wasn't done.",
                    ));
                }
            }
            cx.update(|cx| mark_activity(id, cx));
        }
        Gate::Ask | Gate::Allowed => {}
    }

    match command {
        Command::ListTerminals | Command::NewTerminal { .. } => unreachable!(),
        Command::CloseTerminal { .. } => {
            cx.update(|cx| {
                handle.update(cx, |_, window, cx| {
                    panel.update(cx, |p, cx| p.close_terminal(id, window, cx))
                })
            })
            .map_err(|_| ToolOutput::error("The terminal's window closed"))?;
            Ok(ToolOutput::text(format!("Closed terminal {id}.")))
        }
        Command::RunCommand {
            command,
            timeout_secs,
            ..
        } => {
            // The user may have started something while the agent waited for approval.
            wait_until_runnable(&view, id, cx).await?;
            let receiver = cx
                .update(|cx| view.update(cx, |v, cx| v.run(&command, cx)))
                .map_err(|err| busy_error(&view, id, err, cx))?;
            match timeout(receiver, Duration::from_secs(timeout_secs), cx).await {
                Some(Ok(result)) => {
                    let code = match result.exit_code {
                        Some(code) => format!("Exit code {code}."),
                        None => {
                            "No exit code (the shell didn't run the line; see the output).".into()
                        }
                    };
                    let note = if result.truncated {
                        format!(" Output cut to its last {} MB.", MAX_OUTPUT >> 20)
                    } else {
                        String::new()
                    };
                    let output = if result.output.is_empty() {
                        "(no output)".into()
                    } else {
                        clip(&result.output)
                    };
                    Ok(ToolOutput {
                        is_error: false,
                        ..ToolOutput::text(format!("{code}{note}\n\n{output}"))
                    })
                }
                Some(Err(_)) => Err(ToolOutput::error(format!(
                    "Terminal {id} closed before the command finished."
                ))),
                None => {
                    let (so_far, screen) = cx.update(|cx| {
                        let Some(session) = view.read(cx).session() else {
                            return (None, String::new());
                        };
                        let output = session.pending_output();
                        session.forget_run();
                        (output, session.text(Some(3)))
                    });
                    let hint = if looks_like_a_pager(&screen) {
                        " It looks like a pager is waiting for a key: send_keys with text \"q\" quits it (next time, use --no-pager or pipe to cat)."
                    } else {
                        ""
                    };
                    Ok(ToolOutput::text(format!(
                        "Still running after {timeout_secs} s (it keeps running in terminal {id}).{hint} Use wait_for to wait for it, read_output to see more, or interrupt to stop it.\n\nOutput so far:\n{}",
                        clip(&so_far.unwrap_or_default())
                    )))
                }
            }
        }
        Command::SendKeys { text, keys, .. } => {
            let mut bytes = text.map(String::into_bytes).unwrap_or_default();
            for key in &keys {
                bytes.extend(key_bytes(key).unwrap_or_default());
            }
            cx.update(|cx| view.update(cx, |v, cx| v.send_bytes(&bytes, cx)));
            sleep(Duration::from_millis(300), cx).await;
            Ok(ToolOutput::text(format!(
                "Sent. The terminal now shows:\n{}",
                cx.update(|cx| last_lines(&view, 30, cx))
            )))
        }
        Command::Interrupt { .. } => {
            cx.update(|cx| view.update(cx, |v, cx| v.send_bytes(b"\x03", cx)));
            sleep(Duration::from_millis(300), cx).await;
            Ok(ToolOutput::text(format!(
                "Sent Ctrl-C. The terminal now shows:\n{}",
                cx.update(|cx| last_lines(&view, 30, cx))
            )))
        }
        Command::ReadOutput { lines, .. } => Ok(ToolOutput::text(clip(
            &cx.update(|cx| last_lines(&view, lines, cx)),
        ))),
        Command::WaitFor {
            text, timeout_secs, ..
        } => {
            let deadline = Instant::now() + Duration::from_secs(timeout_secs);
            loop {
                let done = cx.update(|cx| {
                    let session = view.read(cx).session()?;
                    Some(match &text {
                        Some(text) => session
                            .text(Some(200))
                            .contains(text.as_str())
                            .then(|| format!("Found {text:?}.")),
                        None => session.is_ready().then(|| match session.last_exit_code() {
                            Some(code) => format!("Back at the prompt (last exit code {code})."),
                            None => "Back at the prompt.".into(),
                        }),
                    })
                });
                let Some(done) = done else {
                    return Err(ToolOutput::error(format!("Terminal {id} has no shell")));
                };
                if let Some(found) = done {
                    let tail = cx.update(|cx| last_lines(&view, 30, cx));
                    return Ok(ToolOutput::text(format!("{found} Last lines:\n{tail}")));
                }
                if Instant::now() >= deadline || cx.update(|cx| view.read(cx).has_exited()) {
                    let tail = cx.update(|cx| last_lines(&view, 30, cx));
                    return Err(ToolOutput::error(format!(
                        "Not yet after {timeout_secs} s. Last lines:\n{tail}"
                    )));
                }
                sleep(Duration::from_millis(100), cx).await;
            }
        }
    }
}

/// Waits out a new shell's start-up; fails if a program is running.
async fn wait_until_runnable(
    view: &Entity<TerminalView>,
    id: u64,
    cx: &mut AsyncApp,
) -> Result<(), ToolOutput> {
    let started = Instant::now();
    loop {
        let ready = cx.update(|cx| {
            view.read(cx)
                .session()
                .map(|s| s.can_run())
                .unwrap_or(Err(RunError::Exited))
        });
        match ready {
            Ok(()) => return Ok(()),
            Err(RunError::Starting) if started.elapsed() < START_TIMEOUT => {
                sleep(Duration::from_millis(100), cx).await
            }
            Err(err) => return Err(busy_error(view, id, err, cx)),
        }
    }
}

fn busy_error(
    view: &Entity<TerminalView>,
    id: u64,
    err: RunError,
    cx: &mut AsyncApp,
) -> ToolOutput {
    match err {
        RunError::Busy => {
            let process = cx
                .update(|cx| view.read(cx).session().map(|s| s.foreground_process()))
                .unwrap_or_default();
            ToolOutput::error(format!(
                "Terminal {id} is busy ({process} is running). Use another terminal (new_terminal), wait_for it, or interrupt it."
            ))
        }
        err => ToolOutput::error(format!("Terminal {id}: {err}")),
    }
}

/// Whether the bottom of the screen is a pager's prompt (less, more, man).
fn looks_like_a_pager(screen: &str) -> bool {
    let last = screen
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim();
    last == ":"
        || last == "(END)"
        || last.starts_with("--More--")
        || last.ends_with("(press h for help or q to quit)")
        || (last.starts_with("lines ") && last.contains('-'))
}

fn refused(permission: Permission) -> ToolOutput {
    ToolOutput::error(format!(
        "Not allowed: the user set agent access to {}. Only list_terminals, read_output and wait_for work.",
        permission.label().to_lowercase()
    ))
}

fn list_terminals(cx: &mut App) -> String {
    let mut terminals = Vec::new();
    for (ix, (_, panel)) in panels(cx).into_iter().enumerate() {
        let panel = panel.read(cx);
        let active = panel.active_terminal();
        for (worktree, view) in panel.terminals_by_worktree() {
            let v = view.read(cx);
            let session = v.session();
            let busy = v.is_busy();
            terminals.push(serde_json::json!({
                "terminal_id": v.id(),
                "title": v.title(),
                "worktree": worktree.path,
                "branch": worktree.branch,
                "cwd": session.and_then(|s| s.cwd()),
                "running": if busy { session.map(|s| s.foreground_process()) } else { None },
                "exited": v.has_exited(),
                "in_front": ix == 0 && active.as_ref() == Some(&view),
            }));
        }
    }
    if terminals.is_empty() {
        return "No terminals are open.".into();
    }
    serde_json::to_string_pretty(&terminals).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{MAX_REPLY_CHARS, clip};

    #[test]
    fn clips_long_output_in_the_middle() {
        let text = "a".repeat(MAX_REPLY_CHARS / 4)
            + &"b".repeat(MAX_REPLY_CHARS)
            + &"c".repeat(MAX_REPLY_CHARS * 3 / 4);
        let clipped = clip(&text);
        assert!(clipped.starts_with('a') && clipped.ends_with('c'));
        assert!(clipped.contains(&format!("{} characters left out", MAX_REPLY_CHARS)));
        assert_eq!(clip("short"), "short");
    }

    #[test]
    fn spots_pagers() {
        assert!(super::looks_like_a_pager("abc\n(END)\n"));
        assert!(super::looks_like_a_pager("abc\n:"));
        assert!(super::looks_like_a_pager(
            " Manual page ls(1) line 1 (press h for help or q to quit)"
        ));
        assert!(!super::looks_like_a_pager("$ make\nbuilding:"));
    }
}
