//! Building coordinator and worker specs: guards, globs and prompts.

use super::*;

/// A saved spec as the model's guards.
pub(crate) fn guards_of(spec: &CoordinatorSpec) -> Guards {
    Guards {
        exclude: spec.exclude.clone(),
        protected: spec.protected.clone(),
        autonomy_cap: spec.autonomy_cap.map(rules::autonomy_of),
        budget_usd: spec.budget_usd,
        max_workers: spec.max_workers,
        ask_before_merge: spec.ask_before_merge,
        keywords: spec.keywords.clone(),
        agent: spec
            .agent
            .as_deref()
            .map(|a| agent_id(&provider_program(a))),
        created_by: match spec.created_by.as_str() {
            "user" => Some(ActorKind::User),
            "orchestrator" => Some(ActorKind::Orchestrator),
            _ => None,
        },
        environment: spec
            .environment
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(Into::into),
    }
}

/// A draft as the spec saved for the domain `id`.
pub(crate) fn spec_of(id: &str, d: &CoordinatorDraft) -> CoordinatorSpec {
    let clean = |v: &[String]| -> Vec<String> {
        v.iter()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect()
    };
    CoordinatorSpec {
        id: id.into(),
        include: clean(d.scope.get(1..).unwrap_or_default()),
        exclude: clean(&d.guards.exclude),
        protected: clean(&d.guards.protected),
        agent: d
            .agent
            .clone()
            .or_else(|| d.guards.agent.clone())
            .filter(|a| !a.trim().is_empty()),
        autonomy_cap: d.guards.autonomy_cap.map(rules::mode),
        budget_usd: d.guards.budget_usd,
        max_workers: d.guards.max_workers,
        ask_before_merge: d.guards.ask_before_merge,
        brief: d.brief.trim().to_string(),
        keywords: clean(&d.guards.keywords),
        created_by: match d.guards.created_by {
            Some(ActorKind::User) => "user",
            Some(ActorKind::Orchestrator) => "orchestrator",
            _ => "",
        }
        .into(),
        environment: d
            .guards
            .environment
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(Into::into),
    }
}

/// `c`'s globs for its workers and the merge gate: its scope, then `!` for what it skips
/// and what it may never change.
pub(crate) fn worker_globs(c: &Coordinator) -> Vec<String> {
    let mut globs = c.scope.clone();
    globs.extend(
        c.guards
            .exclude
            .iter()
            .chain(&c.guards.protected)
            .map(|g| format!("!{g}")),
    );
    globs
}

/// `task` with what `c`'s workers should know: its area (the folders it owns, or its
/// topic), what it skips, what they may never change, and its brief. Just `task` when
/// the coordinator has none of these.
pub(crate) fn worker_prompt(task: &str, c: &Coordinator) -> String {
    let g = &c.guards;
    let brief = c.memory.brief.trim();
    // A topic Mate (no folder) has an area only once it has words for it.
    let topic =
        orchestrator_ui::orchestrator_core::coordinators::is_topic(c) && !g.keywords.is_empty();
    let has_area = topic || !c.scope.is_empty();
    if !has_area && g.exclude.is_empty() && g.protected.is_empty() && brief.is_empty() {
        return task.to_string();
    }
    let mut out = format!("{task}\n\nFrom the {} coordinator:\n", c.title);
    if topic {
        out.push_str(&format!(
            "- Your area: {}. It isn't one folder: change what the task needs, and keep to \
             it.\n",
            orchestrator_ui::orchestrator_core::coordinators::area(c)
        ));
    } else if has_area {
        out.push_str(&format!("- Your area: {}.\n", c.scope.join(", ")));
    }
    if !g.exclude.is_empty() {
        out.push_str(&format!(
            "- Not this area's (ask before editing): {}.\n",
            g.exclude.join(", ")
        ));
    }
    if !g.protected.is_empty() {
        out.push_str(&format!(
            "- Never change: {}. Say in your summary what should change there instead.\n",
            g.protected.join(", ")
        ));
    }
    if !brief.is_empty() {
        out.push('\n');
        out.push_str(brief);
        out.push('\n');
    }
    out
}
