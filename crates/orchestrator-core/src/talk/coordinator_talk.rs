//! What coordinators say: their story, replies and briefings.

use super::*;

/// Who a coordinator is and what it's doing: its folders and guards, its tasks, its workers.
pub fn coordinator_story(s: &Snapshot, c: &Coordinator) -> String {
    let mut out = format!(
        "I'm {} and I look after {}.",
        c.id,
        crate::coordinators::area(c)
    );
    if !c.guards.protected.is_empty() {
        out.push_str(&format!(
            " My workers never change {}.",
            c.guards.protected.join(", ")
        ));
    }
    if !c.guards.exclude.is_empty() {
        out.push_str(&format!(" I skip {}.", c.guards.exclude.join(", ")));
    }
    let mut quests: Vec<&Quest> = s
        .quests
        .iter()
        .filter(|q| q.coordinators.iter().any(|x| x == &c.id))
        .collect();
    quests.sort_by_key(|q| std::cmp::Reverse(q.events.first().map_or(0, |e| e.at)));
    if quests.is_empty() {
        out.push_str(" I haven't been given any work yet.");
    }
    for q in quests.iter().take(3) {
        out.push_str("\n\n");
        out.push_str(&quest_story(s, q));
    }
    out
}

/// A coordinator's answer to `text` from the snapshot alone: the tasks of its that the
/// question is about, else how it stands.
pub fn coordinator_reply(s: &Snapshot, c: &Coordinator, text: &str) -> (String, Option<QuestId>) {
    let found: Vec<&Quest> = find_quests(s, Some(&c.project), text)
        .into_iter()
        .filter(|q| q.coordinators.iter().any(|x| x == &c.id))
        .collect();
    match found.as_slice() {
        [] => (coordinator_story(s, c), None),
        [q] => (quest_story(s, q), Some(q.id.clone())),
        many => (
            many.iter()
                .map(|q| quest_story(s, q))
                .collect::<Vec<_>>()
                .join("\n\n"),
            None,
        ),
    }
}

/// What the orchestrator says when a worker finishes: what it reported and, when it
/// changed no files, that there's nothing to merge; else that its Mate decides what's next.
pub fn finished_line(c: &Coordinator, w: &Worker, quest: Option<&Quest>, changed: bool) -> String {
    let what = quest.map_or(String::new(), |q| format!(" \"{}\"", q.title));
    let said = w
        .progress
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!(" It reported: \"{}\".", p.trim_end_matches('.')))
        .unwrap_or_default();
    let tail = match (w.status, changed) {
        (WorkerStatus::Failed, _) => {
            " Open its chat to see why, or write to it to try again.".to_string()
        }
        (_, false) => " It didn't change any files, so there's nothing to merge.".to_string(),
        (_, true) => format!(
            " Its changes are on its branch; {} decides whether to merge and clean up.",
            c.id
        ),
    };
    let verb = if w.status == WorkerStatus::Failed {
        "failed on"
    } else {
        "finished"
    };
    format!("{} on {} {verb}{what}.{said}{tail}", w.slug, c.id)
}
