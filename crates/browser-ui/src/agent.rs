//! Agent control: runs `browser_core`'s MCP server while the setting is on and carries
//! out the commands it receives on the main thread.
//!
//! The server thread hands each command to [`Agent`]'s queue; `ui::agent_bridge` runs it
//! against the right window and tab and answers on the command's reply channel.

use std::{
    collections::HashMap,
    sync::mpsc,
    time::{Duration, Instant},
};

use browser_core::agent::{self, Command, Dispatch, Server, ToolOutput};
use futures::{StreamExt as _, channel::mpsc as async_mpsc};
use gpui_kit::*;

use crate::{engine::TabId, state::AppState, ui::BrowserWindow};

/// How long a tab shows that an agent is using it after the last command.
pub const ACTIVITY_GLOW: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq)]
pub enum AgentStatus {
    Off,
    Running { port: u16 },
    Failed(String),
}

pub struct Job {
    pub command: Command,
    pub reply: mpsc::Sender<ToolOutput>,
}

pub struct Agent {
    server: Option<Server>,
    pub status: AgentStatus,
    pub token: Option<String>,
    queue: async_mpsc::UnboundedSender<Job>,
    /// Browsers (windows and panels) with the window each is in, most recently used first.
    windows: Vec<(AnyWindowHandle, WeakEntity<BrowserWindow>)>,
    /// When each tab last started loading a page.
    load_started: HashMap<TabId, Instant>,
    /// When an agent last acted on each tab.
    activity: HashMap<TabId, Instant>,
    /// Commands carried out since the server started.
    pub calls: u64,
}

impl Global for Agent {}

impl Agent {
    pub fn init(cx: &mut App) {
        let (queue, mut jobs) = async_mpsc::unbounded::<Job>();
        cx.set_global(Self {
            server: None,
            status: AgentStatus::Off,
            token: None,
            queue,
            windows: Vec::new(),
            load_started: HashMap::new(),
            activity: HashMap::new(),
            calls: 0,
        });
        cx.spawn(async move |cx| {
            while let Some(job) = jobs.next().await {
                cx.update(|cx| crate::ui::agent_bridge::run(job, cx));
            }
        })
        .detach();
        sync_with_settings(cx);
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Live browser windows, most recently active first.
    pub fn windows(cx: &App) -> Vec<(AnyWindowHandle, Entity<BrowserWindow>)> {
        Self::get(cx)
            .windows
            .iter()
            .filter_map(|(h, w)| Some((*h, w.upgrade()?)))
            .collect()
    }
}

/// Starts or stops the server to match the settings.
pub fn sync_with_settings(cx: &mut App) {
    let settings = AppState::settings(cx);
    let (enabled, port) = (settings.agent_enabled, settings.agent_port);
    let agent = cx.global_mut::<Agent>();
    let running_port = agent.server.as_ref().map(Server::port);
    if enabled && running_port == Some(port) {
        return;
    }
    agent.server = None;
    agent.status = AgentStatus::Off;
    if !enabled {
        cx.refresh_windows();
        return;
    }
    let token = match agent
        .token
        .clone()
        .map(Ok)
        .unwrap_or_else(agent::load_or_create_token)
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
                .send(ToolOutput::error("The browser is shutting down"));
        }
        answer
    });
    match Server::start(port, token.clone(), dispatch) {
        Ok(server) => {
            eprintln!("agent: MCP server listening on {}", server.url());
            agent.status = AgentStatus::Running {
                port: server.port(),
            };
            agent.server = Some(server);
        }
        Err(err) => {
            let message = if err.kind() == std::io::ErrorKind::AddrInUse {
                format!("Port {port} is in use by another program. Choose another port.")
            } else {
                format!("Could not start on port {port}: {err}")
            };
            eprintln!("agent: {message}");
            agent.status = AgentStatus::Failed(message);
        }
    }
    agent.token = Some(token);
    cx.refresh_windows();
}

/// A [`Dispatch`] that hands agent commands to the browser, for another MCP server
/// (such as Bellona's unified one) to serve the browser's tools. Works whether or not
/// the browser's own HTTP server is on. `None` before [`crate::init`].
pub fn dispatch(cx: &App) -> Option<Dispatch> {
    let queue = cx.try_global::<Agent>()?.queue.clone();
    Some(std::sync::Arc::new(move |command| {
        let (reply, answer) = mpsc::channel();
        if let Err(err) = queue.unbounded_send(Job { command, reply }) {
            let _ = err
                .into_inner()
                .reply
                .send(ToolOutput::error("The browser is shutting down"));
        }
        answer
    }))
}

/// Makes a new token; agents set up with the old one must be set up again.
pub fn reset_token(cx: &mut App) {
    match agent::new_token() {
        Ok(token) => {
            let agent = cx.global_mut::<Agent>();
            agent.token = Some(token);
            // Restart so the server checks the new token.
            agent.server = None;
            sync_with_settings(cx);
        }
        Err(err) => eprintln!("agent: could not reset the token: {err}"),
    }
}

pub fn register_window(handle: AnyWindowHandle, browser: WeakEntity<BrowserWindow>, cx: &mut App) {
    if !cx.has_global::<Agent>() {
        return;
    }
    let windows = &mut cx.global_mut::<Agent>().windows;
    windows.retain(|(_, w)| w.entity_id() != browser.entity_id() && w.upgrade().is_some());
    windows.insert(0, (handle, browser));
}

/// Moves the browsers in `handle`'s window to the front, keeping their order.
pub fn window_activated(handle: AnyWindowHandle, cx: &mut App) {
    if !cx.has_global::<Agent>() {
        return;
    }
    let windows = &mut cx.global_mut::<Agent>().windows;
    let (mut front, back): (Vec<_>, Vec<_>) = windows.drain(..).partition(|(h, _)| *h == handle);
    front.extend(back);
    *windows = front;
}

/// Moves a browser the user just focused (one of several panels, say) to the front.
pub fn browser_focused(browser: EntityId, cx: &mut App) {
    if !cx.has_global::<Agent>() {
        return;
    }
    let windows = &mut cx.global_mut::<Agent>().windows;
    if let Some(ix) = windows.iter().position(|(_, w)| w.entity_id() == browser) {
        let entry = windows.remove(ix);
        windows.insert(0, entry);
    }
}

pub fn load_started(tab: TabId, cx: &mut App) {
    if cx.has_global::<Agent>() {
        cx.global_mut::<Agent>()
            .load_started
            .insert(tab, Instant::now());
    }
}

pub fn last_load_start(tab: TabId, cx: &App) -> Option<Instant> {
    Agent::get(cx).load_started.get(&tab).copied()
}

/// Records that an agent acted on `tab` (it glows for a moment).
pub fn mark_activity(tab: TabId, cx: &mut App) {
    let agent = cx.global_mut::<Agent>();
    agent.activity.insert(tab, Instant::now());
    agent.calls += 1;
}

/// Whether an agent acted on `tab` within [`ACTIVITY_GLOW`].
pub fn recently_active(tab: TabId, cx: &App) -> bool {
    cx.has_global::<Agent>()
        && Agent::get(cx)
            .activity
            .get(&tab)
            .is_some_and(|at| at.elapsed() < ACTIVITY_GLOW)
}

pub fn is_running(cx: &App) -> bool {
    cx.has_global::<Agent>() && matches!(Agent::get(cx).status, AgentStatus::Running { .. })
}
