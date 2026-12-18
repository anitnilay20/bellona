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

/// The tokio runtime the socket's listener runs on (GPUI has its own executor).
fn runtime() -> Option<&'static tokio::runtime::Runtime> {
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

/// The active project's first folder, if a project is active.
fn active_project_root(cx: &GpuiApp) -> Option<PathBuf> {
    let s = &cx.global::<SettingsStore>().settings;
    s.active_project
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .and_then(|p| p.project_locations.first().cloned())
}

impl App {
    /// The chat's `--mcp-config`: a `bellona` server that is this app in bridge mode
    /// (`bellona-ui --mcp-bridge <socket>`). `None` while no socket runs.
    pub(crate) fn chat_mcp_config(&self) -> Option<String> {
        self.mcp_socket.as_ref()?;
        let socket = socket_path(self.mcp_root.as_ref()?);
        let exe = std::env::current_exe().ok()?;
        let config = serde_json::json!({ "mcpServers": { "bellona": {
            "type": "stdio",
            "command": exe,
            "args": ["--mcp-bridge", socket],
        }}});
        Some(config.to_string())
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
        let Some(runtime) = runtime() else { return };

        let engine = match CoreEngine::open_workspace(&root) {
            Ok(engine) => Arc::new(engine),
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
        if let Some(dispatch) = browser_ui::agent_dispatch(cx) {
            server = server.with_browser_dispatch(dispatch);
        }
        let path = socket_path(&root);
        let _entered = runtime.enter();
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
