//! Agent tools: lets agents on the app's MCP server ask about waiting items, quests and
//! coordinators. Read-only; the answers come from [`crate::store::Store`]'s snapshot.
//!
//! ```ignore
//! if let Some(dispatch) = orchestrator_ui::agent::dispatch(cx) {
//!     server = server.with_orchestrator_dispatch(dispatch);
//! }
//! ```

use std::sync::{Arc, mpsc};

use gpui_kit::App;
use orchestrator_core::agent::{Dispatch, answer};

use crate::store::Store;

/// Answers tool calls from any thread. `None` until a store is installed ([`crate::init`]
/// installs an empty one).
pub fn dispatch(cx: &App) -> Option<Dispatch> {
    let store = Store::global(cx)?.clone();
    Some(Arc::new(move |command| {
        let (reply, answer_rx) = mpsc::channel();
        let _ = reply.send(answer(&store.read(), store.now(), &command));
        answer_rx
    }))
}
