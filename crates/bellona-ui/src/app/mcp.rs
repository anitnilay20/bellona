//! Bellona's unified MCP server for the active project, served on
//! `<project>/.bellona/mcp.sock` with the IDE, terminal and browser attached. Agents
//! reach it through `bellona-mcp`, which bridges stdio to that socket.
//!
//! Each panel applies its own permission setting, so an agent's edit can still wait for
//! the user in the IDE. Set `BELLONA_MCP=0` to turn the socket off.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use bellona_core::{CoreEngine, McpServer};
use gpui_kit::{App as GpuiApp, Context};

use crate::app::App;
use crate::settings::SettingsStore;

/// Where the socket lives in a project.
pub fn socket_path(root: &std::path::Path) -> PathBuf {
    root.join(".bellona").join("mcp.sock")
}

/// The tokio runtime agent work runs on: the Command Center's engines, Bots' runs and
/// merges (GPUI has its own executor). Bellona's MCP sockets don't: see
/// [`socket_runtime`].
pub(super) fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("bellona-mcp")
                .enable_all()
                .build()
                .map_err(|err| tracing::error!(%err, "Could not start the MCP runtime"))
                .ok()
        })
        .as_ref()
}

/// The tokio runtime Bellona's MCP sockets are served on, apart from [`runtime`]: however
/// busy agent work keeps that one (a Bot's worktree checking out a big repo, say), an
/// agent connecting for its tools is still answered right away. Tool calls run on its
/// blocking threads.
pub(crate) fn socket_runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("bellona-mcp-socket")
                .enable_all()
                .build()
                .map_err(|err| tracing::error!(%err, "Could not start the MCP socket runtime"))
                .ok()
        })
        .as_ref()
}

/// The active project's first folder, if a project is active.
fn active_project_root(cx: &GpuiApp) -> Option<PathBuf> {
    let s = &cx.global::<SettingsStore>().settings;
    s.active_project
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .and_then(|p| p.project_locations.first().cloned())
}

impl App {
    /// The chat's `--mcp-config`: Bellona's unified socket bridge (`bellona`) merged with any
    /// enabled project/global MCP servers from `.bellona/mcp.json`, `.mcp.json`, and `~/.bellona/mcp.json` (#22).
    pub(crate) fn chat_mcp_config_with_registry(&self, disabled_mcp: &[String]) -> Option<String> {
        let mut servers = serde_json::Map::new();
        if self.mcp_socket.is_some()
            && let Some(root) = self.mcp_root.as_ref()
            && let Ok(exe) = std::env::current_exe()
        {
            let socket = socket_path(root);
            servers.insert(
                "bellona".into(),
                serde_json::json!({
                    "type": "stdio",
                    "command": exe,
                    // Named, so a page it opens in the browser says it came from the chat.
                    "args": ["--mcp-bridge", socket, "--as", "Chat"],
                }),
            );
        }
        for entry in bellona_core::discover_mcp_servers(self.mcp_root.as_deref(), disabled_mcp) {
            if entry.enabled && !servers.contains_key(&entry.name) {
                servers.insert(
                    entry.name,
                    serde_json::json!({
                        "command": entry.command,
                        "args": entry.args,
                        "env": entry.env,
                    }),
                );
            }
        }
        if servers.is_empty() {
            None
        } else {
            Some(serde_json::json!({ "mcpServers": servers }).to_string())
        }
    }

    /// Stops the socket and removes its file.
    pub(crate) fn stop_mcp(&mut self) {
        self.mcp_socket = None;
        if let Some(root) = &self.mcp_root {
            let _ = std::fs::remove_file(socket_path(root));
        }
    }

    /// Serves the unified MCP socket for the active project; moves it when the project
    /// changes, and stops it when none is active.
    pub(crate) fn sync_mcp(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("BELLONA_MCP").is_some_and(|v| v == "0") {
            return;
        }
        let root = active_project_root(cx);
        if root == self.mcp_root {
            return;
        }
        // Dropping the handle stops the listener and removes the socket file.
        self.mcp_socket = None;
        self.mcp_root = root.clone();
        let Some(root) = root else { return };
        if runtime().is_none() {
            return;
        }

        // The Command Center's runtime holds each project's engine, so both see its bus,
        // and creates the coordinators agents ask for: it's installed before the server.
        self.ensure_core_runtime(cx);
        let opened = match &self.core_runtime {
            Some(core) => core.engine_at(&root),
            None => CoreEngine::open_workspace(&root).map(Arc::new),
        };
        let engine = match opened {
            Ok(engine) => engine,
            Err(err) => {
                tracing::error!(root = %root.display(), %err, "Could not open the project for MCP");
                return;
            }
        };
        let mut server = McpServer::new(engine);
        if let Some(dispatch) = ide_ui::agent::dispatch(cx) {
            server = server.with_ide_dispatch(dispatch);
        }
        if let Some(dispatch) = terminal_ui::agent::dispatch(cx) {
            server = server.with_terminal_dispatch(dispatch);
        }
        let disabled = cx
            .global::<SettingsStore>()
            .settings
            .disabled_skills
            .clone();
        let off = |name: &str| disabled.iter().any(|d| d.eq_ignore_ascii_case(name));
        // What every agent that connects learns, from the built-in skills the user kept on.
        let mut instructions = Vec::new();
        if let Some(dispatch) = browser_ui::agent_dispatch(cx) {
            server = server.with_browser_dispatch(dispatch);
            if !off("browser") {
                let guide = bellona_core::skills::builtin_skill_path("browser");
                instructions.push(bellona_core::skills::browser_mcp_instructions(&guide));
            }
        }
        // The Command Center's tools, creating coordinators among them.
        if let Some(dispatch) = orchestrator_ui::agent::dispatch(cx) {
            server = server.with_orchestrator_dispatch(dispatch);
            if !off("coordinators") {
                let guide = bellona_core::skills::builtin_skill_path("coordinators");
                instructions.push(bellona_core::skills::coordinators_mcp_instructions(&guide));
            }
        }
        if !instructions.is_empty() {
            server = server.with_instructions(instructions.join("\n\n"));
        }
        let path = socket_path(&root);
        let Some(sockets) = socket_runtime() else {
            return;
        };
        let _entered = sockets.enter();
        match Arc::new(server).serve_unix_socket(&path) {
            Ok(handle) => {
                tracing::info!(socket = %path.display(), "Unified MCP server listening");
                self.mcp_socket = Some(handle);
            }
            Err(err) => {
                tracing::error!(socket = %path.display(), %err, "Could not start the MCP socket")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// However busy agent work keeps its runtime (both threads held, as by a big repo's
    /// checkout), the sockets' runtime still answers at once.
    #[test]
    fn sockets_answer_while_agent_work_holds_its_threads() {
        let (work, sockets) = (runtime().unwrap(), socket_runtime().unwrap());
        for _ in 0..4 {
            work.spawn(async { std::thread::sleep(Duration::from_millis(600)) });
        }
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        let answered = sockets
            .block_on(async { sockets.spawn(async move { start.elapsed() }).await.unwrap() });
        assert!(answered < Duration::from_millis(200), "{answered:?}");
    }
}
