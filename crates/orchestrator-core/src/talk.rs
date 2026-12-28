//! Talking with the orchestrator: whether a message is a question or work, which tasks a
//! question is about, and answers in plain words from the snapshot. A host can hand
//! [`briefing`] to an agent for a fuller answer; [`status_reply`] answers at once without one.

use crate::model::*;

mod captain;
mod coordinator_talk;
mod discovery;
mod mate;
mod sign_in;

pub use captain::*;
pub use coordinator_talk::*;
pub use discovery::*;
pub use mate::*;
pub use sign_in::*;

/// Phrases that ask about work already going, wherever they appear.
const STATUS_PHRASES: &[&str] = &[
    "status",
    "progress",
    "update on",
    "what happened",
    "what's happening",
    "what is happening",
    "what's going on",
    "what is going on",
    "where are we",
    "is it done",
    "done yet",
    "any news",
    "how far",
    "why did",
    "why is",
    "why was",
    "what did",
];

/// A short muted label when a `TalkFrom::User` line is actually an internal instruction
/// Bellona sent to the Captain (board moves, roll-ups, Inbox answers, restart resumes).
/// Returns `None` for normal user messages.
pub fn internal_note(text: &str) -> Option<String> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix("The user moved the quest \"")
        && let Some((title, after_title)) = rest.split_once("\" (")
        && let Some((_, after_id)) = after_title.split_once(") from ")
        && let Some((lanes, _)) = after_id.split_once(" on the board.")
    {
        return Some(format!("Moved \"{title}\" from {lanes}"));
    }
    if t.starts_with("(Roll-up)") {
        return Some("Rolled up shared task updates".to_string());
    }
    if t.starts_with("(Answer from the Inbox)") {
        return Some("Answered from the Inbox".to_string());
    }
    if t.starts_with("(Still open from before Bellona restarted.)") {
        return Some("Resumed after restart".to_string());
    }
    None
}

/// Whether `text` asks how things stand ("status of…", "what's going on"), which the
/// orchestrator can answer from what Bellona tracks.
pub fn is_status(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    STATUS_PHRASES.iter().any(|p| t.contains(p))
}

/// What the orchestrator says at once while an agent works on a fuller answer: how
/// things stand when the question is about that or names a task, else a short note
/// (rather than an unrelated task's story).
pub fn first_reply(s: &Snapshot, project: Option<&str>, text: &str) -> (String, Option<QuestId>) {
    if is_status(text) || !find_quests(s, project, text).is_empty() {
        return status_reply(s, project, text);
    }
    ("Let me think about that…".to_string(), None)
}

/// Words too common to tell tasks apart.
const STOP: &[&str] = &[
    "about",
    "after",
    "again",
    "already",
    "also",
    "and",
    "any",
    "are",
    "can",
    "did",
    "does",
    "doing",
    "done",
    "for",
    "from",
    "going",
    "happened",
    "happening",
    "have",
    "how",
    "into",
    "it's",
    "its",
    "just",
    "know",
    "last",
    "latest",
    "more",
    "now",
    "off",
    "one",
    "our",
    "please",
    "progress",
    "should",
    "status",
    "task",
    "tell",
    "than",
    "that",
    "the",
    "them",
    "then",
    "there",
    "this",
    "ticket",
    "update",
    "was",
    "what",
    "what's",
    "when",
    "where",
    "which",
    "while",
    "who",
    "why",
    "will",
    "with",
    "work",
    "you",
    "your",
];

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '#'))
        .map(|w| w.trim_matches(|c: char| c == '-' || c == '#'))
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

/// Whether `w` looks like a ticket key or a number: `lin-482`, `vuln-498`, `1845`.
fn is_key(w: &str) -> bool {
    w.chars().any(|c| c.is_ascii_digit())
}

/// The quests `text` is about, best match first. A ticket key, worker or coordinator name
/// counts most; shared words count a little.
pub fn find_quests<'a>(s: &'a Snapshot, project: Option<&str>, text: &str) -> Vec<&'a Quest> {
    let asked = words(text);
    if asked.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, UnixSecs, &Quest)> = s
        .quests
        .iter()
        .filter(|q| project.is_none_or(|p| q.projects.iter().any(|x| x == p)))
        .filter_map(|q| {
            let mut names = words(&format!("{} {}", q.title, q.source));
            names.extend(q.coordinators.iter().map(|c| c.to_lowercase()));
            names.extend(
                s.workers()
                    .filter(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()))
                    .map(|(_, w)| w.slug.to_lowercase()),
            );
            let score: usize = asked
                .iter()
                .map(|a| match names.iter().any(|n| n == a) {
                    true if is_key(a) || a.starts_with("worker-") => 10,
                    true => 1,
                    false => 0,
                })
                .sum();
            let latest = q.events.first().map_or(0, |e| e.at);
            // One shared word ("all", "task") is chance, not a match.
            (score >= 2).then_some((score, latest, q))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let best = scored.first().map_or(0, |b| b.0);
    // A key or name match beats loose word overlap: keep only quests that close.
    scored
        .into_iter()
        .filter(|(score, ..)| *score * 2 >= best)
        .map(|(.., q)| q)
        .take(3)
        .collect()
}

/// Where a quest stands, in a few words.
fn stage_words(q: &Quest) -> &'static str {
    match q.side {
        Some(SideState::Failed) => "it failed",
        Some(SideState::Cancelled) => "you cancelled it",
        Some(SideState::Needs) => "it's waiting on you",
        Some(SideState::Conflict) => "it's stuck on a file conflict",
        Some(SideState::Paused) => "it's paused",
        Some(SideState::Blocked) => "it's blocked",
        None => match q.stage {
            Stage::Intake => "it has just come in",
            Stage::Planning => "it's being planned",
            Stage::Building => "it's being worked on",
            Stage::Review => "it's in review",
            Stage::PrOpen => "it's ready to merge",
            Stage::Ci => "checks are running on it",
            Stage::Merged => "it's done and merged",
            Stage::Closed => "it's done, with nothing left to merge",
        },
    }
}

/// What a worker is doing or did, as a sentence.
pub fn worker_sentence(c: &Coordinator, w: &Worker) -> String {
    let said = w
        .progress
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!(": \"{}\"", p.trim_end_matches('.')))
        .unwrap_or_default();
    let who = format!("{} on {} ({})", w.slug, c.id, w.agent);
    let mut out = match w.status {
        WorkerStatus::Queued => format!("{who} is queued to start."),
        WorkerStatus::Running => format!("{who} is working on it{said}."),
        WorkerStatus::WaitingApproval | WorkerStatus::WaitingDecision => {
            format!("{who} is waiting for your answer in the Inbox{said}.")
        }
        WorkerStatus::PausedBudget => format!("{who} is paused: the daily budget ran out."),
        WorkerStatus::PausedByUser => format!("{who} is paused."),
        WorkerStatus::Conflict => format!("{who} finished, but its changes conflict{said}."),
        WorkerStatus::Completed => format!("{who} finished{said}."),
        WorkerStatus::Terminated => format!("{who} was stopped{said}."),
        WorkerStatus::Failed => {
            format!("{who} failed{said}. Writing to it in its chat picks it up again.")
        }
    };
    if let Some(checks) = &w.checks {
        out.push_str(&format!(
            " Checks {}: {}.",
            if checks.passed { "passed" } else { "failed" },
            checks.summary.trim_end_matches('.')
        ));
    }
    out
}

/// A quest's story so far: where it stands, its workers, and what it waits on.
pub fn quest_story(s: &Snapshot, q: &Quest) -> String {
    let name = if q.source.trim().is_empty() || q.title.contains(&q.source) {
        format!("\"{}\"", q.title)
    } else {
        format!("{} \"{}\"", q.source, q.title)
    };
    let mut out = format!("{name}: {}.", stage_words(q));
    let workers: Vec<_> = s
        .workers()
        .filter(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()))
        .collect();
    for (c, w) in &workers {
        out.push_str("\n• ");
        out.push_str(&worker_sentence(c, w));
    }
    for n in s
        .needs
        .iter()
        .filter(|n| n.quest == q.id && n.state == NeedState::Open)
    {
        out.push_str(&format!(
            "\nWaiting on you: {} (open it in the Inbox; Explain there says what each choice does).",
            n.question.trim_end_matches('.')
        ));
    }
    if workers.is_empty()
        && let Some(e) = q.events.first()
    {
        out.push_str(&format!(
            " Latest: {} {}.",
            e.verb,
            e.text.trim_end_matches('.')
        ));
    }
    out
}

/// How things stand overall, for a question that names no task.
pub fn overview(s: &Snapshot, project: Option<&str>) -> String {
    let in_project = |p: &str| project.is_none_or(|x| x == p);
    let workers: Vec<_> = s
        .workers()
        .filter(|(c, _)| in_project(&c.project))
        .collect();
    let running = workers
        .iter()
        .filter(|(_, w)| w.status == WorkerStatus::Running)
        .count();
    let waiting = s
        .needs
        .iter()
        .filter(|n| n.state == NeedState::Open && in_project(&n.asker.project))
        .count();
    let mut quests: Vec<&Quest> = s
        .quests
        .iter()
        .filter(|q| q.projects.iter().any(|p| in_project(p)))
        .collect();
    quests.sort_by_key(|q| std::cmp::Reverse(q.events.first().map_or(0, |e| e.at)));
    if quests.is_empty() {
        return "Nothing is going on yet. Send me a task, a ticket or a link and I'll route it."
            .to_string();
    }
    let mut out = format!(
        "{running} worker{} running, {waiting} item{} waiting on you.",
        if running == 1 { "" } else { "s" },
        if waiting == 1 { "" } else { "s" },
    );
    for q in quests.iter().take(3) {
        out.push_str("\n\n");
        out.push_str(&quest_story(s, q));
    }
    out
}

/// An answer to `text` from the snapshot alone, and the quest it's about if it's one.
pub fn status_reply(s: &Snapshot, project: Option<&str>, text: &str) -> (String, Option<QuestId>) {
    let found = find_quests(s, project, text);
    match found.as_slice() {
        [] => {
            let named = words(text).into_iter().any(|w| is_key(&w));
            let lead = if named {
                "I don't have a task matching that. Here's what's going on:\n\n"
            } else {
                ""
            };
            (format!("{lead}{}", overview(s, project)), None)
        }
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

/// Where workers can run, in words: "this computer; over SSH: a, b; in the cloud: c".
pub fn environments_line(s: &Snapshot) -> String {
    let of = |kind: RunEnvironmentKind| {
        s.environments
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut places = vec!["this computer (the default)".to_string()];
    let ssh = of(RunEnvironmentKind::Ssh);
    if !ssh.is_empty() {
        places.push(format!("over SSH on {ssh}"));
    }
    let cloud = of(RunEnvironmentKind::Cloud);
    if !cloud.is_empty() {
        places.push(format!(
            "not in the cloud yet ({cloud} is set up, but workers' changes have to come \
             back here for review)"
        ));
    }
    places.join("; ")
}

/// A list item's text: `- a`, `* a`, `• a`, `1. a`, `2) a`.
fn bullet(line: &str) -> Option<String> {
    let l = line.trim();
    let rest = ["- ", "* ", "• ", "– "]
        .iter()
        .find_map(|b| l.strip_prefix(b))
        .or_else(|| {
            let digits = l.chars().take_while(char::is_ascii_digit).count();
            (digits > 0)
                .then(|| &l[digits..])
                .and_then(|r| r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")))
        })?;
    let text = rest.replace("**", "").replace('`', "").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The question an agent ended its turn with, and the choices it listed after it: the
/// last paragraph when it ends in `?` (or `:` before a list). Any agent's plain text works,
/// so a worker that asks in prose instead of through Bellona's ask tool still reaches the
/// Inbox. `None` when the turn didn't end by asking.
pub fn closing_question(text: &str) -> Option<(String, Vec<String>)> {
    let lines: Vec<&str> = text.trim().lines().map(str::trim).collect();
    let mut end = lines.len();
    let mut options = Vec::new();
    while end > 0 {
        let l = lines[end - 1];
        if l.is_empty() && !options.is_empty() {
            end -= 1;
            continue;
        }
        match bullet(l) {
            Some(o) => {
                options.push(o);
                end -= 1;
            }
            None => break,
        }
    }
    options.reverse();
    while end > 0 && lines[end - 1].is_empty() {
        end -= 1;
    }
    let start = lines[..end]
        .iter()
        .rposition(|l| l.is_empty())
        .map_or(0, |i| i + 1);
    let paragraph = lines[start..end].join(" ");
    let paragraph = paragraph.trim();
    let asks = paragraph.ends_with('?')
        || (!options.is_empty() && paragraph.ends_with(':') && paragraph.contains('?'));
    if !asks || options.len() > 6 {
        return None;
    }
    let question: String = paragraph.chars().take(700).collect();
    Some((question, options))
}

/// The choices when a worker's checks failed and it stopped there.
pub const CHECKS_FAILED_OPTIONS: [&str; 3] = [
    "I fixed it, check again",
    "Try another way",
    "Leave it as it is",
];

/// The choices when a worker's reply asks the user to do something.
pub const NEEDS_YOU_OPTIONS: [&str; 3] = [
    "Done, carry on",
    "I can't, find another way",
    "Leave it as it is",
];

/// The choices when a worker stopped on an error: try again (after the user fixed it),
/// run it on this computer (only when it ran on another one), or cancel the task.
pub const FAILED_RETRY: &str = "Try again";
pub const FAILED_HERE: &str = "Run it on this computer";
pub const FAILED_CANCEL: &str = "Cancel it";
/// Signing in again after a sign-in that didn't work.
pub const SIGN_IN_AGAIN: &str = "Try signing in again";
/// Opening the page of a sign-in under way again.
pub const SIGN_IN_REOPEN: &str = "Open the sign-in page again";
/// Stopping a sign-in under way.
pub const SIGN_IN_STOP: &str = "Stop signing in";

/// What a coordinator asks the user when its worker stopped on an error: the question in
/// plain words and its choices. `agent` is the agent's program name (`codex`, `claude`),
/// `machine` the other computer it ran on, if any. A sign-in error says where to sign in,
/// since the user's sign-in on this computer doesn't reach another one.
pub fn failure_question(
    worker: &str,
    error: &str,
    agent: &str,
    machine: Option<&str>,
) -> (String, Vec<String>) {
    let mut options = vec![FAILED_RETRY.to_string()];
    if machine.is_some() {
        options.push(FAILED_HERE.to_string());
    }
    options.push(FAILED_CANCEL.to_string());
    let question = if means_signed_out(error) {
        let login = login_command(error).unwrap_or_else(|| agent.to_string());
        match machine {
            Some(m) => format!(
                "{worker} stopped: `{agent}` isn't signed in on {m}. Your sign-in on this \
                 computer doesn't reach it. Sign in there (run `{login}` on {m}), then try \
                 again, or run it on this computer instead."
            ),
            None => format!(
                "{worker} stopped: `{agent}` isn't signed in. Run `{login}` in a terminal \
                 and sign in, then try again."
            ),
        }
    } else {
        // The error's first line that says something (agents print warnings first).
        let line = error
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.to_lowercase().starts_with("warning"))
            .find(|l| l.to_lowercase().starts_with("error"))
            .or_else(|| error.lines().map(str::trim).find(|l| !l.is_empty()))
            .unwrap_or("it ended before finishing");
        let line: String = line.chars().take(300).collect();
        let line = line.trim_end_matches('.');
        let place = machine.map(|m| format!(" on {m}")).unwrap_or_default();
        // An error that already says what to do ("… Clone it there first.") needs no more.
        if line.contains(". ") {
            format!("{worker} stopped{place}: {line}.")
        } else {
            format!("{worker} stopped{place}: {line}. Fix it and try again, or tell it what to do.")
        }
    };
    (question, options)
}

/// What to ask the user when a worker ended its turn stuck without asking: its checks
/// failed (`failed_checks`, their summary), or its reply asks the user to do something
/// ("Please run `ssh -t sso-dev 'codex login'`…"). The question and its choices; `None`
/// when it isn't stuck. Whatever they pick goes back to the worker as its next message.
pub fn needs_you(said: &str, failed_checks: Option<&str>) -> Option<(String, Vec<String>)> {
    let short = |t: &str, n: usize| -> String {
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.chars().count() > n {
            format!("{}…", t.chars().take(n).collect::<String>().trim_end())
        } else {
            t
        }
    };
    let ask = sentences(said).into_iter().find(|x| asks_the_user(x));
    match (failed_checks, ask) {
        (Some(checks), ask) => {
            let mut q = format!("Its checks failed: {}", short(checks, 400));
            if let Some(ask) = ask {
                q.push_str(&format!(" It says: {}", short(&ask, 300)));
            }
            q.push_str(" Check it, or tell it what to do.");
            Some((q, CHECKS_FAILED_OPTIONS.map(String::from).to_vec()))
        }
        (None, Some(ask)) => Some((
            format!("It needs you: {}", short(&ask, 500)),
            NEEDS_YOU_OPTIONS.map(String::from).to_vec(),
        )),
        (None, None) => None,
    }
}

/// `text`'s sentences, roughly: split after `.`, `!` or `?` followed by a space, and at
/// line breaks.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cur = String::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            cur.push(c);
            if matches!(c, '.' | '!' | '?') && chars.peek().is_some_and(|n| n.is_whitespace()) {
                out.push(std::mem::take(&mut cur).trim().to_string());
            }
        }
        if !cur.trim().is_empty() {
            out.push(cur.trim().to_string());
        }
    }
    out
}

/// Whether a sentence asks the user to do something themselves.
fn asks_the_user(sentence: &str) -> bool {
    let t = sentence.to_lowercase();
    const ASKS: &[&str] = &[
        "please run",
        "please sign in",
        "please log in",
        "please check",
        "please confirm",
        "please approve",
        "please add",
        "please install",
        "please open",
        "please set",
        "you'll need to",
        "you will need to",
        "you need to",
        "needs your",
        "need you to",
        "requires your",
        "run this in your terminal",
        "in your terminal",
    ];
    ASKS.iter().any(|a| t.contains(a))
}

/// Whether `l` belongs in a chat: the orchestrator's (`None`) or a coordinator's. A
/// coordinator's chat also shows what its workers finished.
pub fn in_chat(l: &TalkLine, coordinator: Option<&str>) -> bool {
    match coordinator {
        None => l.coordinator.is_none(),
        Some(id) => {
            l.coordinator.as_deref() == Some(id)
                || (l.coordinator.is_none()
                    && l.asked.is_none()
                    && l.id.starts_with("done:")
                    && l.worker.as_ref().is_some_and(|(c, _)| c == id))
        }
    }
}

#[cfg(test)]
mod tests;
