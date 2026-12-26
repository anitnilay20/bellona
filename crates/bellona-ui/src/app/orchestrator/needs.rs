//! The items that wait on the user, built from what workers report: questions,
//! approvals, sandbox, conflicts, budget, PRs, failures, sign-in, limits, access.

use super::*;

// ------------------------------------------------------------------------ needs

#[allow(clippy::too_many_arguments)]
pub(super) fn base_need(
    id: String,
    kind: NeedKind,
    project: &str,
    coordinator: &str,
    quest: &str,
    question: String,
    options: Vec<String>,
    now: UnixSecs,
) -> Need {
    Need {
        id,
        kind,
        asker: Asker {
            project: project.into(),
            coordinator: coordinator.into(),
            ..Default::default()
        },
        question,
        why: Why::default(),
        options,
        recommended: 0,
        blocked: Vec::new(),
        created_at: now,
        coordinator: coordinator.into(),
        quest: quest.into(),
        escalated_via: Some(Actor::orchestrator()),
        state: NeedState::Open,
        snoozed_until: None,
        answer: None,
        reminded_at: None,
        auto_answer_at: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn question_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    gate_id: &str,
    worker: Option<String>,
    question: &str,
    options: &[String],
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("gate:{gate_id}"),
        NeedKind::Question,
        project,
        coordinator,
        quest,
        question.into(),
        options.to_vec(),
        now,
    );
    need.blocked = worker.iter().cloned().collect();
    need.asker.worker = worker;
    need
}

#[allow(clippy::too_many_arguments)]
pub(super) fn approval_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    approval_id: &str,
    task: &str,
    worker: Option<String>,
    tool: &str,
    target: &str,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("approval:{approval_id}:{task}"),
        NeedKind::Approval,
        project,
        coordinator,
        quest,
        format!("Allow {tool}: {target}?"),
        vec![
            "Allow once".into(),
            "Allow for this session".into(),
            "Deny".into(),
        ],
        now,
    );
    need.why.text =
        Some("The project's approval mode asks before writes and shell commands.".into());
    need.blocked = worker.iter().cloned().collect();
    need.asker.worker = worker;
    need
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sandbox_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    denial_id: &str,
    worker: &str,
    path: &str,
    reason: &str,
    kind: &str,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("denial:{denial_id}:{worker}"),
        NeedKind::Sandbox,
        project,
        coordinator,
        quest,
        format!("Let {} reach {path}?", short(worker)),
        vec!["Grant a temporary lease".into(), "Keep it blocked".into()],
        now,
    );
    need.asker.detail = Some(format!("{kind}: {path}"));
    need.why.text = (!reason.is_empty()).then(|| reason.into());
    need
}

pub(super) fn conflict_need(
    id: NeedId,
    project: &str,
    a: &str,
    b: &str,
    files: &[String],
    quest: QuestId,
    now: UnixSecs,
) -> Need {
    let side = if a == b {
        a.to_string()
    } else {
        format!("{a} ↔ {b}")
    };
    let mut need = base_need(
        id,
        NeedKind::Conflict,
        project,
        a,
        &quest,
        format!(
            "{side} changed the same {}",
            if files.len() == 1 { "file" } else { "files" }
        ),
        vec![
            "Rebase onto the epic branch".into(),
            "Leave it for me".into(),
        ],
        now,
    );
    need.asker.coordinator = side;
    need.asker.detail = Some(files.join(", "));
    need
}

pub(super) fn budget_need(
    project: &str,
    coordinator: &str,
    spent: f64,
    limit: f64,
    blocked: Vec<String>,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("budget:{project}"),
        NeedKind::Budget,
        project,
        coordinator,
        "",
        format!("Spent ${spent:.2} of the ${limit:.2} cap. Raise it?"),
        vec![
            format!("Raise the cap to ${:.0}", (limit * 1.5).ceil()),
            "Keep them paused".into(),
        ],
        now,
    );
    need.why.text = Some("The project's budget pauses its agents at the cap.".into());
    need.blocked = blocked;
    need
}

/// The Inbox item for worker `w` that stopped on an error: what went wrong in plain words,
/// asked by its coordinator. Its id counts the failures, so a later one asks again.
/// The program a failed run named as not signed in: "Not logged in: `gh` isn't signed in
/// on sso-dev." → `gh`.
pub(super) fn signed_out_program(error: &str) -> Option<String> {
    let rest = error.strip_prefix("Not logged in: `")?;
    let (program, rest) = rest.split_once('`')?;
    (rest.starts_with(" isn't signed in on ") && !program.is_empty()).then(|| program.to_string())
}

pub(super) fn failed_need(
    store: &bellona_core::StateStore,
    project: &str,
    coordinator: &str,
    quest: &str,
    w: &bellona_core::WorkerRecord,
    slug: &str,
    now: UnixSecs,
) -> Need {
    let lines: Vec<_> = store
        .list_worker_timeline(&w.task_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.task_id == w.task_id)
        .collect();
    let failures = lines.iter().filter(|r| r.kind == "failed").count();
    let error = lines
        .iter()
        .find(|r| r.kind == "failed")
        .map(|r| r.message.clone())
        .unwrap_or_default();
    // What it said just before: the agent's own words often name the cause.
    let said: Vec<&str> = lines
        .iter()
        .take_while(|r| r.kind != "started")
        .filter(|r| r.kind == "output")
        .map(|r| r.message.as_str())
        .collect();
    let machine = lines
        .iter()
        .take_while(|r| r.kind != "started")
        .find_map(|r| {
            let checking = r
                .message
                .strip_prefix("Checking that ")
                .and_then(|rest| rest.split_once(" is signed in on "))
                .map(|(_, m)| m);
            r.message
                .strip_prefix("Running on ")
                .or(checking)
                .and_then(|m| m.strip_suffix(" over SSH."))
                .map(String::from)
        });
    let agent = Path::new(&w.backend)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "the agent".into());
    let both = format!("{error}\n{}", said.join("\n"));
    // What isn't signed in: the agent, or what the check named (the git host's CLI).
    let program = signed_out_program(&error).unwrap_or_else(|| w.backend.clone());
    let (question, options) = match machine.as_deref() {
        // Bellona can run its own sign-in there: one click.
        Some(m)
            if orchestrator_ui::orchestrator_core::talk::means_signed_out(&both)
                && signin::can_sign_in(&program) =>
        {
            orchestrator_ui::orchestrator_core::talk::sign_in_offer(
                slug,
                &signin::binary(&program),
                m,
            )
        }
        _ => orchestrator_ui::orchestrator_core::talk::failure_question(
            slug,
            &both,
            &agent,
            machine.as_deref(),
        ),
    };
    let mut need = base_need(
        format!("failed:{}:{failures}", w.task_id),
        NeedKind::Question,
        project,
        coordinator,
        quest,
        question,
        options,
        now,
    );
    need.escalated_via = Some(Actor::new(ActorKind::Coordinator, coordinator));
    need.why.text = Some(format!(
        "The agent working on it stopped before finishing{}. Pick what to do, or reply in your own words and it tries again with that.",
        machine
            .as_deref()
            .map(|m| format!(" on {m}"))
            .unwrap_or_default()
    ));
    need.asker.worker = Some(slug.into());
    need.blocked = vec![slug.into()];
    need
}

/// The Inbox item for a sign-in of `agent` on `machine` that the user started: where it
/// is (the code to enter, or a box for the code the page gives back) and what they can do.
/// It takes the place (and id) of the question it answers.
pub(super) fn signin_need(
    machine: &str,
    agent: &str,
    ask: &signin::Ask,
    progress: &signin::Progress,
    now: UnixSecs,
) -> Need {
    let (question, options) = orchestrator_ui::orchestrator_core::talk::sign_in_status(
        agent,
        machine,
        progress.url.is_some(),
        progress.code.as_deref(),
        progress.paste,
        progress.pasted,
        progress
            .done
            .as_ref()
            .map(|d| d.as_ref().map(|_| ()).map_err(String::as_str)),
    );
    let mut need = base_need(
        ask.need.clone(),
        NeedKind::Question,
        &ask.project,
        &ask.coordinator,
        &ask.quest,
        question,
        options,
        now,
    );
    if ask.since > 0 {
        need.created_at = ask.since;
    }
    need.escalated_via = Some(Actor::new(ActorKind::Coordinator, ask.coordinator.as_str()));
    need.why.text = Some(format!(
        "{} needs `{agent}` signed in on {machine}. Bellona runs `{agent}`'s own sign-in there; \
         you approve it in your browser, and the sign-in stays on {machine}.",
        ask.worker
    ));
    if !ask.worker.is_empty() {
        need.asker.worker = Some(ask.worker.clone());
        need.blocked = vec![ask.worker.clone()];
    }
    need
}

pub(super) fn limit_need(
    account: &AgentAccount,
    pct: u8,
    resets_at: UnixSecs,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("limit:{}", account.id),
        NeedKind::Limit,
        "",
        "",
        "",
        format!(
            "{} is at {pct}% of its {} h window",
            account.label, account.window_hours
        ),
        vec!["Wait for the reset".into(), "Pause new work".into()],
        now,
    );
    need.asker.agent = Some(account.agent.clone());
    need.asker.coordinator = account.label.clone();
    need.why.text = Some(format!(
        "New work stalls when the window runs out; it was at {pct}% when the agent last reported."
    ));
    need.asker.detail = Some(format!(
        "resets in {} min",
        ((resets_at - now).max(0) + 59) / 60
    ));
    need
}

pub(super) fn access_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    target: &str,
    reason: &str,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("access:{quest}:{}", norm(target)),
        NeedKind::Access,
        project,
        coordinator,
        quest,
        format!("This quest needs {target}, which isn't onboarded here"),
        vec![format!("Onboard {target}"), "Skip this part".into()],
        now,
    );
    need.why.text = (!reason.is_empty()).then(|| reason.into());
    need
}
