//! "Explain" for a waiting item: what is being asked, why it reached the user, what each
//! choice does, and what happens if nobody answers. Built from the item and the snapshot
//! alone, so it shows at once and costs nothing.

use crate::model::{Need, NeedKind, Snapshot};

/// What an item means, in plain sentences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    /// What is being asked, in one or two sentences.
    pub asking: String,
    /// Why it came to the user rather than being decided by an agent.
    pub why: String,
    /// Each option and what choosing it does.
    pub choices: Vec<(String, String)>,
    /// What happens while it waits.
    pub waiting: String,
    /// What's known that helps decide: the quest, the worker's last report, its checks.
    pub context: Vec<String>,
    /// Where to change things so this kind of item stops (or keeps) reaching the user.
    pub change: Option<String>,
}

/// Explains `need`.
pub fn explain(s: &Snapshot, need: &Need) -> Explanation {
    let coordinator = need.asker.coordinator.as_str();
    let worker = need.asker.worker.as_deref();
    let names = s.words(Some(need.asker.project.as_str()));
    let who = match worker {
        Some(w) => format!("{w}, {} of the {coordinator} {},", names.a_bot(), names.mate),
        None if coordinator.is_empty() => format!("The {}", names.captain),
        None => format!("The {coordinator} {}", names.mate),
    };
    let quest = s.quest(&need.quest);
    let quest_name = quest.map(|q| q.title.clone());

    let mut context = Vec::new();
    if let Some(q) = quest {
        context.push(format!("Quest: {} ({})", q.title, q.stage.label()));
    }
    if let (Some(c), Some(slug)) = (s.coordinator(coordinator), worker)
        && let Some(w) = c.workers.iter().find(|w| w.slug == slug)
    {
        if let Some(p) = &w.progress {
            context.push(format!("{slug} last said: {p}"));
        }
        if let Some(checks) = &w.checks {
            context.push(format!(
                "Its checks {}: {}",
                if checks.passed { "passed" } else { "failed" },
                checks.summary
            ));
        }
        if let Some(path) = &w.worktree {
            context.push(format!("Its work is in {path}"));
        }
    }
    if let Some(detail) = &need.asker.detail {
        context.push(format!("Detail: {detail}"));
    }
    if !need.blocked.is_empty() {
        context.push(format!(
            "Held up while this waits: {}",
            need.blocked.join(", ")
        ));
    }
    if let Some(via) = &need.escalated_via {
        context.push(format!(
            "Passed up by {}",
            via.id
                .clone()
                .unwrap_or_else(|| format!("the {}", names.captain))
        ));
    }

    let rule = need.why.rule.as_deref().and_then(|id| s.rule(id));
    let why = match (rule, need.why.text.as_deref()) {
        (Some(r), _) => format!(
            "Your rule \"{}\" says to ask you, so no agent was allowed to decide this on its own.",
            r.sentence
        ),
        (None, Some(t)) => format!(
            "{} No rule lets an agent decide this on its own.",
            sentence(t)
        ),
        (None, None) => {
            "No rule lets an agent decide this on its own, so it waits for you.".to_string()
        }
    };

    let (asking, waiting, change) = match need.kind {
        NeedKind::Pr => (
            format!(
                "{who} finished its part{}. Its changes are on its own branch, and it asks to merge them into the quest's epic branch. That's a local branch for this quest, not main: nothing is pushed or opened on GitHub by merging.",
                quest_name
                    .as_deref()
                    .map(|q| format!(" of \"{q}\""))
                    .unwrap_or_default()
            ),
            format!("The {} stays parked with its work unmerged; other {} on the quest don't see its changes yet.", names.bot, names.bots()),
            Some(format!(
                "To let {coordinator} merge without asking, turn off \"Ask before merge\" in its Boundaries, or change the merge rule in Project rules."
            )),
        ),
        NeedKind::Approval => (
            format!("{who} wants to do something its autonomy level doesn't allow without asking: {}", need.question),
            format!("The {} is paused at that step until you answer.", names.bot),
            Some(format!("Raise the {}'s autonomy in its Boundaries, or add an Autonomy rule in Project rules, to let it go ahead next time.", names.mate)),
        ),
        NeedKind::Sandbox => (
            format!("{who} tried something the sandbox blocked: {}", need.question),
            format!("The {} is stopped at that step; the rest of its work waits.", names.bot),
            Some("Sandbox settings live in Project rules.".to_string()),
        ),
        NeedKind::Conflict => (
            format!("Two pieces of work changed the same files. {} Only one version can win, or they need combining.", sentence(&need.question)),
            "Neither change merges until this is settled.".to_string(),
            None,
        ),
        NeedKind::Limit => (
            format!("An agent account is close to its usage limit. {}", sentence(&need.question)),
            "Work keeps going until the window runs out, then stalls until it resets.".to_string(),
            None,
        ),
        NeedKind::Budget => (
            format!("The project hit its daily spending cap. {}", need.question),
            format!("Paused {} stay paused until tomorrow (local midnight) or until you raise the cap.", names.bots()),
            Some("Change the daily budget in Project rules.".to_string()),
        ),
        NeedKind::Access => (
            format!("Work here needs another project: {}", need.question),
            "The task waits for that access.".to_string(),
            None,
        ),
        NeedKind::Level => (
            format!("{who} has a good enough track record to earn more autonomy. {}", need.question),
            "Nothing is blocked; it keeps working at its current level.".to_string(),
            Some("Accepting saves an Autonomy rule you can undo in Project rules.".to_string()),
        ),
        NeedKind::Question => (
            format!("{who} needs a decision it can't make itself: {}", need.question),
            "The work that depends on the answer waits.".to_string(),
            None,
        ),
    };

    let choices = need
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut effect = effect(need.kind, o, coordinator, worker);
            if i == need.recommended && need.options.len() > 1 {
                effect.push_str(" (Suggested.)");
            }
            (o.clone(), effect)
        })
        .chain(std::iter::once((
            "Reply…".to_string(),
            format!(
                "Answer in your own words instead: {} reads it and acts on it.",
                if coordinator.is_empty() {
                    format!("the {}", names.captain)
                } else {
                    coordinator.to_string()
                }
            ),
        )))
        .collect();

    Explanation {
        asking,
        why,
        choices,
        waiting,
        context,
        change,
    }
}

/// `t` as a sentence: a capital first letter and one closing mark.
fn sentence(t: &str) -> String {
    let t = t.trim();
    let mut chars = t.chars();
    let mut out: String = match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => return String::new(),
    };
    if !out.ends_with(['.', '?', '!']) {
        out.push('.');
    }
    out
}

/// What picking `option` does, from its words and the item's kind.
fn effect(kind: NeedKind, option: &str, coordinator: &str, worker: Option<&str>) -> String {
    let o = option.to_lowercase();
    let names = crate::agent::shown();
    let the_bot = format!("the {}", names.bot);
    let worker = worker.unwrap_or(&the_bot);
    let has = |w: &str| o.contains(w);
    match kind {
        NeedKind::Pr if has("merge") => format!(
            "Runs the merge checks on {worker}'s branch, then merges it into the epic branch. If the checks find a conflict, you get a conflict item instead."
        ),
        NeedKind::Pr if has("wait") || has("hold") || has("later") => format!(
            "Leaves it unmerged. Look at {worker}'s chat or worktree first; merge later from the quest."
        ),
        _ if has("approve") || has("allow") || has("yes") || has("go ahead") => {
            "Lets it go ahead with exactly what it asked.".to_string()
        }
        _ if has("deny") || has("reject") || (has("no") && o.len() <= 3) || has("stop") => {
            "Refuses; the agent looks for another way or reports back.".to_string()
        }
        NeedKind::Conflict if has("keep") || has("use") || has("take") => format!(
            "\"{option}\": that version of the shared files wins and the other side's change to them is dropped; the other side redoes its part on top if it still needs to."
        ),
        NeedKind::Conflict if has("combine") || has("both") => {
            "Both changes are merged together by hand or by an agent, then checked again."
                .to_string()
        }
        _ if has("raise") => format!("{option}: paused work starts again now."),
        _ if has("pause") => format!("{option}: nothing new starts until you resume."),
        _ if has("keep") || has("wait") || has("leave") => {
            "Changes nothing; it stays as it is.".to_string()
        }
        _ if has("rebase") => {
            format!("{worker} rebases its work onto the epic branch and tries again.")
        }
        _ => format!(
            "Tells {} \"{option}\", and it carries on from there.",
            if coordinator.is_empty() {
                format!("the {}", names.captain)
            } else {
                coordinator.to_string()
            }
        ),
    }
}

/// The explanation as plain text (for tests, a tooltip or copying).
pub fn to_text(e: &Explanation) -> String {
    let mut out = format!(
        "What it's asking\n{}\n\nWhy you\n{}\n\nYour choices\n",
        e.asking, e.why
    );
    for (o, effect) in &e.choices {
        out.push_str(&format!("• {o}: {effect}\n"));
    }
    out.push_str(&format!("\nIf you don't answer\n{}\n", e.waiting));
    if !e.context.is_empty() {
        out.push_str("\nWhat's known\n");
        for c in &e.context {
            out.push_str(&format!("• {c}\n"));
        }
    }
    if let Some(c) = &e.change {
        out.push_str(&format!("\n{c}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Asker, NeedState, Why};

    #[test]
    fn sentences_get_one_closing_mark() {
        assert_eq!(sentence("keep ios or android?"), "Keep ios or android?");
        assert_eq!(sentence("they disagree"), "They disagree.");
    }

    #[test]
    fn a_merge_item_says_what_merging_does() {
        let s = Snapshot::default();
        let need = Need {
            id: "pr:t1".into(),
            kind: NeedKind::Pr,
            asker: Asker {
                project: "mono".into(),
                coordinator: "shared-core".into(),
                worker: Some("worker-865c0271".into()),
                ..Default::default()
            },
            question: "Merge worker-865c0271 into the epic branch?".into(),
            why: Why {
                rule: None,
                text: Some("A merge rule asks before merging.".into()),
            },
            options: vec!["Merge now".into(), "Wait".into()],
            recommended: 0,
            blocked: Vec::new(),
            created_at: 0,
            coordinator: "shared-core".into(),
            quest: "q1".into(),
            escalated_via: None,
            state: NeedState::Open,
            snoozed_until: None,
            answer: None,
            reminded_at: None,
            auto_answer_at: None,
        };
        let e = explain(&s, &need);
        assert!(e.asking.contains("epic branch") && e.asking.contains("not main"));
        assert!(e.why.starts_with("A merge rule asks"));
        assert_eq!(e.choices.len(), 3);
        assert!(
            e.choices[0].1.contains("merge checks") && e.choices[0].1.ends_with("(Suggested.)")
        );
        assert!(e.choices[1].1.contains("unmerged"));
        assert!(e.change.as_deref().unwrap().contains("Ask before merge"));
        assert!(to_text(&e).contains("Your choices"));
    }
}
