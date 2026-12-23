//! Agent tools: lets agents on the app's MCP server ask about waiting items, quests and
//! coordinators, answered from [`crate::store::Store`]'s snapshot, and create coordinators
//! through its runtime.
//!
//! ```ignore
//! if let Some(dispatch) = orchestrator_ui::agent::dispatch(cx) {
//!     server = server.with_orchestrator_dispatch(dispatch);
//! }
//! ```

use std::sync::{Arc, mpsc};

use gpui_kit::App;
use orchestrator_core::agent::{Command, Dispatch, ToolOutput, answer};

use crate::store::Store;

/// Answers tool calls from any thread. `None` until a store is installed ([`crate::init`]
/// installs an empty one).
pub fn dispatch(cx: &App) -> Option<Dispatch> {
    let store = Store::global(cx)?.clone();
    Some(Arc::new(move |command| {
        let (reply, answer_rx) = mpsc::channel();
        let out = match command {
            Command::CreateCoordinator(draft) => create(&store, *draft),
            Command::AddEnvironment(draft) => match store.runtime() {
                Some(runtime) => runtime
                    .add_environment(draft)
                    .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text),
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            other => answer(&store.read(), store.now(), &other),
        };
        let _ = reply.send(out);
        answer_rx
    }))
}

fn create(store: &Store, draft: orchestrator_core::coordinators::CoordinatorDraft) -> ToolOutput {
    let Some(runtime) = store.runtime() else {
        return ToolOutput::error("No project is open in the Command Center.");
    };
    let scope = match draft.scope.is_empty() {
        false => draft.scope.join(", "),
        true => format!("tasks about {}", draft.guards.keywords.join(", ")),
    };
    match runtime.save_coordinator(draft) {
        Ok(id) => {
            let s = store.read();
            let guards = s
                .coordinator(&id)
                .map(|c| c.guards.clone())
                .unwrap_or_default();
            let mut out = format!("Created coordinator {id}, owning {scope}.");
            if !guards.protected.is_empty() {
                out.push_str(&format!(" Never changes: {}.", guards.protected.join(", ")));
            }
            if !guards.exclude.is_empty() {
                out.push_str(&format!(" Skips: {}.", guards.exclude.join(", ")));
            }
            out.push_str(" The user can change it from its card on the Command Center map.");
            ToolOutput::text(out)
        }
        Err(err) => ToolOutput::error(err.to_string()),
    }
}
