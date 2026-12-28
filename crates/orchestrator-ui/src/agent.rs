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

mod record;

/// Answers tool calls from any thread. `None` until a store is installed ([`crate::init`]
/// installs an empty one).
pub fn dispatch(cx: &App) -> Option<Dispatch> {
    let store = Store::global(cx)?.clone();
    Some(Arc::new(move |command| {
        let (reply, answer_rx) = mpsc::channel();
        let out = match command {
            Command::CreateCoordinator(draft) => create(&store, *draft),
            Command::StartTask { caller, task } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .start_task(project.as_deref(), task)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::ProposePlan { caller, plan } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .propose_plan(project.as_deref(), *plan)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::SubmitPlan { caller, plan } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .submit_plan(&caller, project.as_deref(), *plan)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::AskUser { caller, question } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .ask_user(&caller, project.as_deref(), question)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::AskUp { caller, question } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .ask_up(&caller, project.as_deref(), question)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::CheckMachine {
                caller,
                machine,
                agent,
            } => match store.runtime() {
                Some(runtime) => runtime
                    .check_machine(&caller, &machine, agent.as_deref())
                    .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text),
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::AnswerMate { ask, answer, .. } => match store.runtime() {
                Some(runtime) => runtime
                    .answer_mate(&ask, &answer)
                    .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text),
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::MessageMate { caller, mate, text } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .message_mate(project.as_deref(), &mate, &text)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::RemoveMate { caller, mate } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .remove_mate(project.as_deref(), &mate)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::ChangeSetting { caller, change } => match store.runtime() {
                Some(runtime) => {
                    let project = caller.project_in(&store.read());
                    runtime
                        .change_setting(project.as_deref(), change)
                        .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text)
                }
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::Bot { caller, action } => match store.runtime() {
                Some(runtime) => runtime
                    .bot(&caller, action)
                    .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text),
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            Command::AddEnvironment(draft) => match store.runtime() {
                Some(runtime) => runtime
                    .add_environment(draft)
                    .map_or_else(|e| ToolOutput::error(e.to_string()), ToolOutput::text),
                None => ToolOutput::error("No project is open in the Command Center."),
            },
            other => record::answer(&store, &other)
                .unwrap_or_else(|| answer(&store.read(), store.now(), &other)),
        };
        let _ = reply.send(out);
        answer_rx
    }))
}

fn create(store: &Store, draft: orchestrator_core::coordinators::CoordinatorDraft) -> ToolOutput {
    let Some(runtime) = store.runtime() else {
        return ToolOutput::error("No project is open in the Command Center.");
    };
    // A read-only Mate (the plan Mate) owns no folders and no topic.
    let scope = match (draft.scope.is_empty(), draft.guards.keywords.is_empty()) {
        (false, _) => format!("owning {}", draft.scope.join(", ")),
        (true, false) => format!("owning tasks about {}", draft.guards.keywords.join(", ")),
        (true, true) => "owning no folders (it only reads)".to_string(),
    };
    match runtime.save_coordinator(draft) {
        Ok(id) => {
            let s = store.read();
            let guards = s
                .coordinator(&id)
                .map(|c| c.guards.clone())
                .unwrap_or_default();
            let mut out = format!("Created coordinator {id}, {scope}.");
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
