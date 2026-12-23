//! Talking with the orchestrator: whether a message is a question or work, which tasks a
//! question is about, and answers in plain words from the snapshot. A host can hand
//! [`briefing`] to an agent for a fuller answer; [`status_reply`] answers at once without one.

use crate::model::*;

/// Words that make a message a request for work even when it ends in `?`.
const REQUEST_STARTS: &[&str] = &[
    "can you",
    "could you",
    "would you",
    "will you",
    "please",
    "pls",
    "go ahead",
    "let's",
    "lets ",
];

/// Openings that ask rather than tell.
const QUESTION_STARTS: &[&str] = &[
    "what",
    "what's",
    "whats",
    "why",
    "how",
    "how's",
    "hows",
    "when",
    "where",
    "who",
    "which",
    "is ",
    "are ",
    "was ",
    "were ",
    "did ",
    "does ",
    "do ",
    "has ",
    "have ",
    "any update",
    "any news",
    "status",
    "explain",
    "tell me",
];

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

/// Whether `text` asks the orchestrator something rather than giving it work. "Can you
/// fix…?" is work; "what happened with LIN-482?" and "status of the login bug" are not.
pub fn is_question(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    if STATUS_PHRASES.iter().any(|p| t.contains(p)) {
        return true;
    }
    if REQUEST_STARTS.iter().any(|p| t.starts_with(p)) {
        return false;
    }
    if QUESTION_STARTS.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    // "…, can you add it as an environment and create the coordinator?" asks for a
    // change to Bellona's setup, which is work for the setup coordinator.
    !is_setup(&t) && t.ends_with('?')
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

/// Everything an agent needs to answer `text` as the orchestrator: its role, the facts,
/// the recent conversation and the question. Read-only by design.
pub fn briefing(s: &Snapshot, project: Option<&str>, text: &str) -> String {
    let name = project
        .and_then(|p| s.project(p))
        .map_or("this workspace".to_string(), |p| p.name.clone());
    let found = find_quests(s, project, text);
    let facts = if found.is_empty() {
        overview(s, project)
    } else {
        found
            .iter()
            .map(|q| quest_story(s, q))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let recent: Vec<String> = s
        .talk
        .iter()
        .rev()
        .filter(|l| !l.pending)
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|l| {
            format!(
                "{}: {}",
                match l.from {
                    TalkFrom::User => "User",
                    TalkFrom::Orchestrator => "You",
                },
                l.text
            )
        })
        .collect();
    format!(
        "You are the orchestrator in Bellona, talking with the user about {name}. Answer \
         their message the way a helpful teammate would: plainly, briefly (a few sentences), \
         and specifically. Say what happened and what, if anything, they need to decide. \
         Use the facts below, what you can read in the repository, and Bellona's \
         read-only tools if you have them (list_needs, quest_status, list_coordinators, \
         coordinator_brief, list_environments). You only answer and route: don't change \
         files, run builds or start work. If they want something done, tell \
         them to send it as a task.\n\n{guide}\n\nWhat Bellona knows:\n{facts}\n\n\
         Recent conversation:\n{}\n\nThe user asks: {text}",
        if recent.is_empty() {
            "(none)".to_string()
        } else {
            recent.join("\n")
        },
        guide = guide(s),
    )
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

/// What Bellona can do, for the orchestrator's and coordinators' briefs, so they can answer
/// "can Bellona…?" and say how to ask for it.
pub fn guide(s: &Snapshot) -> String {
    let elsewhere = if s
        .environments
        .iter()
        .any(|e| e.kind != RunEnvironmentKind::Local)
    {
        "To run a task's worker somewhere else, say so in the task: \"… on <environment \
         name>\", \"… over ssh\" or \"… in the cloud\"."
    } else {
        "SSH machines and cloud environments can be added in Settings → Environments; then \
         a task that says \"… on <environment name>\" runs its worker there."
    };
    format!(
        "What Bellona can do (use this when the user asks what's possible, and say how to \
         ask for it):\n\
         - Tasks the user sends go to a coordinator. Each coordinator owns some folders of \
         the project and hands work to worker agents. A task can name its coordinator \
         (\"billing: fix the invoice total\"); otherwise Bellona picks one by the folders \
         and words in it, or asks in the Inbox.\n\
         - New coordinators: \"make a payments coordinator for services/payments, never \
         touch migrations\". Coordinators have rules, folders they must never touch, a \
         budget and a limit on workers at once.\n\
         - Workers are coding agents (whichever agents are set up in Bellona), each in its \
         own git worktree and branch. Their changes wait for the user to review and merge.\n\
         - Surveys (\"look at all my open issues\") go to a Discovery coordinator. Its \
         worker reports back a list of tasks, which the user can start with one click.\n\
         - Questions and decisions a worker needs from the user land in the Inbox.\n\
         - Workers and chats can use Bellona's browser, editor and terminal through its MCP \
         server.\n\
         - Workers can run on {}. {elsewhere}",
        environments_line(s)
    )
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

/// What the routing agent is told: the coordinators, what each looks after, and the
/// task. It ends with a `Route:` line ([`routing_pick`] reads it).
pub fn routing_brief(s: &Snapshot, project: &str, task: &str) -> String {
    use crate::coordinators::{area, is_discovery_id, is_setup_id};
    let name = s.project(project).map_or(project, |p| p.name.as_str());
    let mut list = String::new();
    for c in s
        .coordinators
        .iter()
        .filter(|c| c.project == project && !is_discovery_id(&c.id) && !is_setup_id(&c.id))
    {
        list.push_str(&format!(
            "- {}: {} — looks after {}",
            c.id,
            c.title,
            area(c)
        ));
        let brief = c.memory.brief.trim();
        if !brief.is_empty() {
            list.push_str(&format!("; {}", brief.lines().next().unwrap_or_default()));
        }
        list.push('\n');
    }
    if list.is_empty() {
        list.push_str("(none yet)\n");
    }
    format!(
        "You route work in Bellona for the {name} project. Decide which coordinator should \
         take the task below, by what the work is about, not only by which folder a word \
         matches: an area can be folders or a topic that spans folders (like SSO). Look at \
         the repository if it helps you see where the work is. Don't change anything.\n\n\
         Coordinators:\n{list}\nTask: {}\n\nEnd your reply with exactly one line, one \
         of:\nRoute: <coordinator id> | <why, in a few words>\nRoute: new | <short name> | \
         <keywords, comma separated> | <folders, comma separated, or none> | <why> (when none \
         fits and the work is a lasting area of its own)\nRoute: unsure",
        task.trim()
    )
}

/// What the routing agent decided.
#[derive(Clone, Debug, PartialEq)]
pub enum RoutingPick {
    /// An existing coordinator, and why.
    To(String, String),
    /// A new coordinator (folders or a topic), and why.
    New(Box<crate::coordinators::CoordinatorDraft>, String),
    Unsure,
}

/// The routing agent's decision, from the last `Route:` line of its reply.
pub fn routing_pick(project: &str, reply: &str) -> RoutingPick {
    let Some(line) = reply.lines().rev().find_map(|l| {
        let l = l.trim().trim_matches(['*', '`', '_']).trim();
        l.get(..6)
            .filter(|h| h.eq_ignore_ascii_case("route:"))
            .map(|_| l[6..].trim().to_string())
    }) else {
        return RoutingPick::Unsure;
    };
    let parts: Vec<String> = line
        .split('|')
        .map(|p| p.trim().trim_matches('`').trim().to_string())
        .collect();
    let list = |i: usize| -> Vec<String> {
        parts
            .get(i)
            .map(|p| {
                p.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty() && !x.eq_ignore_ascii_case("none"))
                    .collect()
            })
            .unwrap_or_default()
    };
    match parts[0].to_lowercase().as_str() {
        "" | "unsure" => RoutingPick::Unsure,
        "new" => {
            let name = parts.get(1).cloned().unwrap_or_default();
            if name.is_empty() {
                return RoutingPick::Unsure;
            }
            let draft = crate::coordinators::CoordinatorDraft {
                project: project.to_string(),
                title: name,
                scope: list(3),
                guards: crate::model::Guards {
                    keywords: list(2),
                    created_by: Some(crate::model::ActorKind::Orchestrator),
                    ..Default::default()
                },
                ..Default::default()
            };
            RoutingPick::New(Box::new(draft), parts.get(4).cloned().unwrap_or_default())
        }
        _ => RoutingPick::To(parts[0].clone(), parts.get(1).cloned().unwrap_or_default()),
    }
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

/// A choice that copies `text` instead of answering: "Copy code HI7D-XZ02W". The Inbox
/// copies it when it's picked and the item stays open.
pub fn copy_choice(text: &str) -> String {
    format!("Copy code {text}")
}

/// What a choice made with [`copy_choice`] copies; `None` for any other choice.
pub fn copied(option: &str) -> Option<&str> {
    option
        .strip_prefix("Copy code ")
        .filter(|t| !t.is_empty() && !t.contains(char::is_whitespace))
}

/// The choice that signs the agent in on `machine`: "Sign in on sso-dev".
pub fn sign_in_choice(machine: &str) -> String {
    format!("Sign in on {machine}")
}

/// What to ask when `worker` couldn't run because `agent` isn't signed in on `machine`,
/// and Bellona can run the agent's own sign-in there: one click, approved in the browser.
pub fn sign_in_offer(worker: &str, agent: &str, machine: &str) -> (String, Vec<String>) {
    (
        format!(
            "{worker} can't run: `{agent}` isn't signed in on {machine}. Sign in there with one \
             click: the sign-in page opens in your browser and you approve it. The worker \
             starts again by itself once it's done. Or run it on this computer, where \
             you're signed in."
        ),
        vec![
            sign_in_choice(machine),
            FAILED_HERE.to_string(),
            FAILED_CANCEL.to_string(),
        ],
    )
}

/// Where a sign-in of `agent` on `machine` is, as the Inbox says it, and its choices.
/// `url`: its page opened; `code`: the code to enter there; `paste`: the agent waits for
/// the code the page shows; `pasted`: one was sent; `done`: how it ended.
pub fn sign_in_status(
    agent: &str,
    machine: &str,
    url: bool,
    code: Option<&str>,
    paste: bool,
    pasted: bool,
    done: Option<Result<(), &str>>,
) -> (String, Vec<String>) {
    let waiting = || vec![SIGN_IN_REOPEN.to_string(), SIGN_IN_STOP.to_string()];
    match (done, url, code) {
        (Some(Err(why)), _, _) => (
            format!(
                "Signing `{agent}` in on {machine} didn't work: {}. Try again, or run it on \
                 this computer.",
                why.trim_end_matches('.')
            ),
            vec![
                SIGN_IN_AGAIN.to_string(),
                FAILED_HERE.to_string(),
                FAILED_CANCEL.to_string(),
            ],
        ),
        (Some(Ok(())), _, _) => (
            format!("`{agent}` is signed in on {machine}. The worker is starting again."),
            Vec::new(),
        ),
        (None, _, _) if pasted => (
            format!("Checking the code with `{agent}` on {machine}…"),
            vec![SIGN_IN_STOP.to_string()],
        ),
        (None, true, Some(code)) => (
            format!(
                "Approve the sign-in in your browser: enter the code `{code}` on the page \
                 that opened. The worker starts again by itself once `{agent}` is signed in \
                 on {machine}."
            ),
            [vec![copy_choice(code)], waiting()].concat(),
        ),
        (None, true, None) if paste => (
            format!(
                "Sign in on the page that opened in your browser. It then shows a code: \
                 paste it here and press Send, and `{agent}` finishes signing in on {machine}."
            ),
            waiting(),
        ),
        (None, true, None) => (
            format!(
                "Approve the sign-in on the page that opened in your browser. The worker \
                 starts again by itself once `{agent}` is signed in on {machine}."
            ),
            waiting(),
        ),
        (None, false, _) => (
            format!("Starting `{agent}`'s sign-in on {machine}…"),
            vec![SIGN_IN_STOP.to_string()],
        ),
    }
}

/// Whether an agent's error means it isn't signed in, whichever agent it is.
pub fn means_signed_out(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not logged in",
        "not signed in",
        "please run /login",
        "run /login",
        "invalid api key",
        "oauth token has expired",
        "authentication_error",
        "please log in",
        "please sign in",
        "login required",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// The sign-in command an agent's error names (`Run \`codex login\` or …`), if any.
fn login_command(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find("run `")? + "run `".len();
    let end = at + text[at..].find('`')?;
    Some(text[at..end].trim().to_string()).filter(|c| !c.is_empty())
}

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

/// Everything an agent needs to answer `text` as coordinator `c`. Read-only by design.
pub fn coordinator_briefing(s: &Snapshot, c: &Coordinator, text: &str) -> String {
    let recent: Vec<String> = s
        .talk
        .iter()
        .filter(|l| in_chat(l, Some(&c.id)) && !l.pending)
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|l| {
            format!(
                "{}: {}",
                match l.from {
                    TalkFrom::User => "User",
                    TalkFrom::Orchestrator => "You",
                },
                l.text
            )
        })
        .collect();
    let memory = if c.memory.brief.trim().is_empty() {
        "(nothing yet)".to_string()
    } else {
        c.memory.brief.trim().to_string()
    };
    format!(
        "You are the {id} coordinator in Bellona, talking with the user in your own chat. \
         You own part of the project and hand its work to worker agents; you never write \
         code yourself. Answer the way a helpful teammate would: plainly, briefly (a few \
         sentences) and specifically, about your area, your tasks and what your workers did. \
         Use the facts below, what you can read in the repository, and Bellona's \
         read-only tools if you have them (list_needs, quest_status, list_coordinators, \
         coordinator_brief, list_environments). You only answer and route: don't change \
         files, run builds or start work. If they want something done, tell \
         them to send it to you as a task from this chat.\n\n{guide}\n\nWhat Bellona \
         knows:\n{facts}\n\nWhat you remember:\n{memory}\n\nRecent conversation:\n{}\n\n\
         The user asks: {text}",
        if recent.is_empty() {
            "(none)".to_string()
        } else {
            recent.join("\n")
        },
        id = c.id,
        facts = coordinator_story(s, c),
        guide = guide(s),
    )
}

/// What the orchestrator says when a worker finishes: what it reported and, when it
/// changed no files, that there's nothing to merge.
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
        (WorkerStatus::Failed, _) => " Open its chat to see why, or write to it to try again.",
        (_, false) => " It didn't change any files, so there's nothing to merge.",
        (_, true) => " Its changes are on its branch, ready to merge.",
    };
    let verb = if w.status == WorkerStatus::Failed {
        "failed on"
    } else {
        "finished"
    };
    format!("{} on {} {verb}{what}.{said}{tail}", w.slug, c.id)
}

/// Whether `text` asks to look into many things and see what can be done (a survey of
/// open issues, a backlog, every failing check) rather than to do one thing. Such a task
/// goes to the discovery coordinator; the orchestrator hands out what it reports.
pub fn is_discovery(text: &str) -> bool {
    let t = text.to_lowercase();
    const LOOK: &[&str] = &[
        "look at all",
        "look at every",
        "look through",
        "go through",
        "look into all",
        "review all",
        "check all",
        "triage",
        "see what can be done",
        "what can be done",
        "what needs doing",
        "find what",
        "figure out what",
        "audit",
        "sweep",
        "survey",
    ];
    const MANY: &[&str] = &[
        "all ",
        "every",
        "issues",
        "tickets",
        "backlog",
        "bugs",
        "todos",
        "pull requests",
        "prs",
        "alerts",
        "tasks",
    ];
    // "Make SSO available to every workspace… with an audit log" builds one thing,
    // whatever words it uses later.
    const BUILD: &[&str] = &[
        "make",
        "add",
        "build",
        "implement",
        "create",
        "ship",
        "fix",
        "support",
        "enable",
        "allow",
        "migrate",
        "refactor",
        "update",
        "change",
        "write",
        "rename",
        "remove",
        "delete",
        "replace",
        "move",
        "set",
        "introduce",
        "integrate",
        "wire",
        "port",
        "upgrade",
        "bump",
        "rework",
        "redesign",
    ];
    let first = t
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| !w.is_empty())
        .unwrap_or_default();
    if BUILD.contains(&first) {
        return false;
    }
    // An audit log or trail is a thing to build, not a survey.
    let surveys = LOOK.iter().any(|w| {
        t.match_indices(w).any(|(i, _)| {
            let after = t[i + w.len()..].trim_start();
            !(*w == "audit"
                && ["log", "trail", "event", "record", "history"]
                    .iter()
                    .any(|n| after.starts_with(n)))
        })
    });
    surveys && MANY.iter().any(|w| t.contains(w))
}

/// Whether `text` asks to change Bellona's own setup: a coordinator or area, or a
/// machine workers run on ("make a coordinator for SSO work", "set up a devbox for
/// this and add it to your environments"). Such work goes to the setup coordinator
/// before any folder matching.
pub fn is_setup(text: &str) -> bool {
    let lower = text.to_lowercase();
    let w: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|x| !x.is_empty())
        .collect();
    const DO: &[&str] = &[
        "create",
        "make",
        "add",
        "setup",
        "register",
        "remove",
        "delete",
        "rename",
        "configure",
        "provision",
    ];
    const WHAT: &[&str] = &[
        "coordinator",
        "coordinators",
        "devbox",
        "devboxes",
        "environment",
        "environments",
    ];
    // The thing it acts on comes within three words of the verb ("make a new SSO
    // coordinator", "set up a hutch devbox", "add it to your environments").
    let verb_at = |i: usize| -> Option<usize> {
        match (w[i], w.get(i + 1)) {
            ("set" | "spin", Some(&"up")) => Some(i + 2),
            (v, _) if DO.contains(&v) => Some(i + 1),
            _ => None,
        }
    };
    (0..w.len()).filter_map(verb_at).any(|from| {
        (from..(from + 4).min(w.len())).any(|j| {
            let object = WHAT.contains(&w[j]) || (w[j] == "dev" && w.get(j + 1) == Some(&"box"));
            // "add an environment variable" is about the code, not Bellona.
            let variable = matches!(
                w.get(j + 1),
                Some(&("variable" | "variables" | "var" | "vars"))
            );
            object && !variable
        })
    })
}

/// What the setup worker is told: the user's words, and that it makes changes through
/// Bellona's tools, which may ask the user first.
pub fn setup_brief(text: &str) -> String {
    format!(
        "You're Bellona's setup worker. The user asked:\n\n{}\n\nMake the change \
         with Bellona's tools: `list_coordinators` and `list_environments` show what's \
         there, `create_coordinator` adds a coordinator (its folders, or keywords for \
         work that isn't one folder, such as SSO; its `environment` is the machine its \
         workers run on, by its name in `list_environments`), and `add_environment` adds \
         an SSH machine workers can run on. A machine that's already listed is used as it \
         is, never added again. A machine you add waits for the user's yes, so create the \
         coordinator without `environment` then and tell the user to set its Runs on \
         once the machine is added. Don't edit Bellona's files yourself. Some changes \
         wait for the user's yes in their Inbox; say so and end your turn. If something \
         is missing that only the user knows (a host name, which folders), ask with \
         `bellona_ask_decision` instead of guessing. If the task needs something you \
         can't do with your tools (creating a machine somewhere), say exactly what the \
         user has to do. End with one line saying what changed.",
        text.trim()
    )
}

/// What the discovery worker is told: look, report, change nothing, and end with the
/// work worth doing as a list the orchestrator can hand out.
pub fn discovery_brief(text: &str) -> String {
    format!(
        "You're Bellona's discovery worker. The user asked:\n\n{}\n\nLook into it and \
         report back. Don't change any files (you can't write here) and don't start the \
         work itself: use the tools you have (issue trackers, the code, the browser) to \
         find what's there and what state each item is in. Say briefly what you checked \
         and what's already done.\n\nThen end your reply with a line that says exactly \
         `Tasks:` followed by one line per piece of work worth doing, each starting with \
         `- ` and written as a task for another worker: what to do, the ticket key or \
         link if there is one, and the folder it's in if you know. If nothing needs \
         doing, end with `Tasks:` and `- none`. Don't ask questions at the end.",
        text.trim()
    )
}

/// The tasks a discovery report lists after its `Tasks:` line, at most 20.
pub fn discovered_tasks(report: &str) -> Vec<String> {
    let lines: Vec<&str> = report.lines().collect();
    let Some(start) = lines.iter().rposition(|l| {
        let l = l.trim().trim_matches(['*', '#', '_']).trim();
        l.eq_ignore_ascii_case("tasks:") || l.eq_ignore_ascii_case("tasks")
    }) else {
        return Vec::new();
    };
    lines[start + 1..]
        .iter()
        .filter_map(|l| bullet(l))
        .filter(|t| !t.trim_end_matches('.').eq_ignore_ascii_case("none"))
        .take(20)
        .collect()
}

/// What the orchestrator says when discovery finishes: what it found, and who each
/// task would go to.
pub fn discovery_line(slug: &str, tasks: &[ProposedTask]) -> String {
    if tasks.is_empty() {
        return format!(
            "Discovery ({slug}) finished and found nothing new to hand out. Open its chat to \
             read what it checked."
        );
    }
    let mut out = format!(
        "Discovery ({slug}) finished. It found {} to do; here's who I'd give each to:",
        if tasks.len() == 1 {
            "one thing".to_string()
        } else {
            format!("{} things", tasks.len())
        }
    );
    for t in tasks {
        let who = t
            .coordinator
            .as_deref()
            .unwrap_or("you pick, or a new coordinator");
        out.push_str(&format!("\n• {} → {who}", t.text));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_routing_agent_picks_or_proposes() {
        assert_eq!(
            routing_pick(
                "p",
                "Looked around.\n**Route: billing | refunds live there**"
            ),
            RoutingPick::To("billing".into(), "refunds live there".into())
        );
        let RoutingPick::New(d, why) = routing_pick(
            "p",
            "Route: new | sso | sso, saml, okta | none | login work spans folders",
        ) else {
            panic!("expected a new coordinator");
        };
        assert_eq!(
            (d.title.as_str(), why.as_str()),
            ("sso", "login work spans folders")
        );
        assert!(d.scope.is_empty());
        assert_eq!(d.guards.keywords, vec!["sso", "saml", "okta"]);
        assert_eq!(routing_pick("p", "Route: unsure"), RoutingPick::Unsure);
        assert_eq!(routing_pick("p", "No idea."), RoutingPick::Unsure);
    }

    #[test]
    fn a_stuck_worker_asks_the_user() {
        let said = "The devbox is reachable and saved. Codex on the new machine needs your \
                    personal sign-in before it can run a remote worker. Please run `ssh -t \
                    sso-dev 'codex login --device-auth'` in your terminal and follow the prompt.";
        let (q, options) = needs_you(said, None).unwrap();
        assert!(
            q.starts_with("It needs you: Codex on the new machine needs your"),
            "{q}"
        );
        assert_eq!(options[0], "Done, carry on");
        let (q, options) = needs_you(
            "All set up.",
            Some("Remote Codex login status still reports Not logged in."),
        )
        .unwrap();
        assert!(q.contains("Its checks failed: Remote Codex login"), "{q}");
        assert_eq!(options[0], "I fixed it, check again");
        assert_eq!(needs_you("Fixed the form. Tests pass.", None), None);
    }

    #[test]
    fn setup_requests_are_told_apart_from_work() {
        for yes in [
            "make a coordinator for SSO work",
            "can you setup a hutch devbox for sso work and add it to your environments so we can do the task there",
            "Create a new payments coordinator for services/payments",
            "set up an SSH environment for the GPU box",
            "remove the docs coordinator",
            "spin up a dev box for this",
        ] {
            assert!(is_setup(yes), "{yes}");
        }
        for no in [
            "ask the web coordinator to add a button to the login page",
            "Fix the SSO redirect loop",
            "add an environment variable for the Stripe key",
            "make the checkout faster",
            "what's the web coordinator doing",
        ] {
            assert!(!is_setup(no), "{no}");
        }
    }

    use super::*;

    #[test]
    fn questions_are_told_from_work() {
        assert!(is_question("what's the status on VULN-498?"));
        assert!(is_question("status of the login bug"));
        assert!(is_question("did shared-core finish"));
        assert!(is_question("why is it waiting?"));
        assert!(!is_question("Fix the login redirect"));
        assert!(!is_question("can you fix the login redirect?"));
        assert!(!is_question(
            "We need a new coordinator for sso related work, its workers should run on ssh \
             environmen, i have a devbox ssh connection enabled with name sso-dev can you add \
             it as enironment and also create the new coordinator?"
        ));
        assert!(is_question("how do I add an environment?"));
        assert!(is_question("which environments do you have?"));
        assert!(!is_question("https://linear.app/acme/issue/VULN-498"));
    }

    fn snapshot() -> Snapshot {
        let mut s = Snapshot::default();
        let mut q = Quest {
            id: "q1".into(),
            title: "VULN-498 token leak".into(),
            source: String::new(),
            source_kind: SourceKind::Text,
            projects: vec!["p".into()],
            coordinators: vec!["shared-core".into()],
            stage: Stage::Building,
            side: None,
            paused: false,
            prs: Vec::new(),
            events: Vec::new(),
            spend_usd: 0.0,
            estimate_usd: None,
        };
        s.quests.push(q.clone());
        q.id = "q2".into();
        q.title = "Dark mode toggle".into();
        s.quests.push(q);
        s.coordinators.push(Coordinator {
            id: "shared-core".into(),
            project: "p".into(),
            workers: vec![Worker {
                slug: "worker-865c0271".into(),
                agent: "codex".into(),
                model: None,
                status: WorkerStatus::Completed,
                ctx_pct: 0,
                worktree: None,
                disk_bytes: 0,
                quest: Some("q1".into()),
                last_activity_at: None,
                spend_usd: 0.0,
                progress: Some("Found VULN-498 already fixed in #1123".into()),
                checks: None,
            }],
            ..Coordinator::default()
        });
        s
    }

    #[test]
    fn a_status_question_is_answered_from_the_quest() {
        let s = snapshot();
        let (reply, quest) = status_reply(&s, Some("p"), "what happened with vuln-498?");
        assert_eq!(quest.as_deref(), Some("q1"));
        assert!(reply.contains("worker-865c0271 on shared-core (codex) finished"));
        assert!(reply.contains("already fixed"));
        let (reply, quest) = status_reply(&s, Some("p"), "what's going on?");
        assert!(quest.is_none());
        assert!(reply.contains("0 workers running"));
    }

    #[test]
    fn a_closing_question_and_its_choices_are_found() {
        let text = "I checked the ticket history.\n\nSecurity reopened VULN-506 for a retest. \
                    Should I close it on the existing evidence or leave it open?\n\n\
                    - Keep In Review until the paid-plan retest\n\
                    - Mark **Done** based on the verified fix\n";
        let (q, options) = closing_question(text).unwrap();
        assert!(q.starts_with("Security reopened VULN-506"));
        assert!(q.ends_with("leave it open?"));
        assert_eq!(
            options,
            vec![
                "Keep In Review until the paid-plan retest".to_string(),
                "Mark Done based on the verified fix".to_string()
            ]
        );
        assert_eq!(
            closing_question("Do you want me to push it?"),
            Some(("Do you want me to push it?".to_string(), Vec::new()))
        );
        // A report that doesn't end by asking.
        assert_eq!(
            closing_question("Why did it fail? A typo. Fixed and tested."),
            None
        );
        assert_eq!(closing_question("Done:\n- fixed a\n- fixed b"), None);
    }

    #[test]
    fn a_coordinator_answers_about_its_own_work() {
        let s = snapshot();
        let c = s.coordinator("shared-core").unwrap();
        let (reply, quest) = coordinator_reply(&s, c, "did you finish vuln-498?");
        assert_eq!(quest.as_deref(), Some("q1"));
        assert!(reply.contains("already fixed"));
        // Asked about nothing of its: how it stands.
        let (reply, quest) = coordinator_reply(&s, c, "how are things?");
        assert!(quest.is_none());
        assert!(reply.starts_with("I'm shared-core"));
        assert!(coordinator_briefing(&s, c, "hi").contains("You are the shared-core coordinator"));
    }

    #[test]
    fn a_finished_worker_without_changes_has_nothing_to_merge() {
        let s = snapshot();
        let (c, w) = s.workers().next().unwrap();
        let line = finished_line(c, w, s.quest("q1"), false);
        assert!(line.contains("nothing to merge"));
        assert!(line.contains("already fixed"));
    }

    #[test]
    fn a_survey_goes_to_discovery_and_its_report_is_handed_out() {
        assert!(is_discovery(
            "can you look at all the open issues assigned to me in linear and see what can be done."
        ));
        assert!(is_discovery("triage the open bugs"));
        assert!(!is_discovery("Fix the login redirect"));
        assert!(!is_discovery(
            "https://linear.app/acme/issue/VULN-506/validate-billing"
        ));
        assert!(!is_discovery("go through the auth module and tidy it"));
        // A feature spec that mentions an audit log and every workspace builds one thing.
        assert!(!is_discovery(
            "Make self-serve SSO available to every eligible workspace. Record each change \
             in the audit log and list the tasks left."
        ));
        assert!(!is_discovery(
            "SSO for every workspace, with an audit log of sign-ins and follow-up tasks"
        ));
        assert!(is_discovery(
            "audit all our open alerts and see what can be done"
        ));
        let report = "Checked 4 issues; VULN-506 is already fixed.\n\n**Tasks:**\n- Fix the \
                      redirect in web/login (VULN-512)\n- Add a test for billing export\n";
        assert_eq!(
            discovered_tasks(report),
            [
                "Fix the redirect in web/login (VULN-512)",
                "Add a test for billing export"
            ]
        );
        assert!(discovered_tasks("Tasks:\n- none").is_empty());
        assert!(discovered_tasks("No list here.").is_empty());
        let line = discovery_line(
            "triage-open-bugs",
            &[ProposedTask {
                text: "Fix the redirect".into(),
                coordinator: Some("web".into()),
            }],
        );
        assert!(line.contains("one thing"), "{line}");
        assert!(line.contains("\n• Fix the redirect → web"), "{line}");
    }

    #[test]
    fn an_unrelated_question_doesnt_bring_up_a_task() {
        let s = snapshot();
        let q = "what all envs do you have access to? if i ask you to take a task on ssh will you be able to?";
        assert!(find_quests(&s, None, q).is_empty());
        let (said, quest) = first_reply(&s, None, q);
        assert_eq!(quest, None);
        assert!(said.starts_with("Let me think"), "{said}");
        assert!(is_status("what's going on?"));
    }

    #[test]
    fn a_sign_in_is_offered_and_said_as_it_goes() {
        let (q, options) = sign_in_offer("web-fix-login", "codex", "sso-dev");
        assert!(q.contains("`codex` isn't signed in on sso-dev"));
        assert_eq!(options[0], "Sign in on sso-dev");
        assert_eq!(&options[1..], [FAILED_HERE, FAILED_CANCEL]);

        let (q, options) = sign_in_status(
            "codex",
            "sso-dev",
            true,
            Some("WXYZ-12AB"),
            false,
            false,
            None,
        );
        assert!(q.contains("enter the code `WXYZ-12AB`"));
        assert_eq!(
            options,
            ["Copy code WXYZ-12AB", SIGN_IN_REOPEN, SIGN_IN_STOP]
        );
        assert_eq!(copied(&options[0]), Some("WXYZ-12AB"));
        assert_eq!(copied(SIGN_IN_REOPEN), None);
        assert_eq!(copied("Copy code "), None);
        let (q, _) = sign_in_status("claude", "sso-dev", true, None, true, false, None);
        assert!(q.contains("paste it here and press Send"));
        let (q, options) = sign_in_status(
            "codex",
            "sso-dev",
            true,
            None,
            false,
            false,
            Some(Err("Login cancelled.")),
        );
        assert!(
            q.ends_with("didn't work: Login cancelled. Try again, or run it on this computer.")
        );
        assert_eq!(options[0], SIGN_IN_AGAIN);
    }

    #[test]
    fn a_sign_in_error_on_another_computer_says_where_to_sign_in() {
        let error = "Codex stopped (exit code 1).\n\nwarning: Untrusted project-local \
                     configuration is disabled.\nError: Not logged in. Run `codex login` or \
                     set CODEX_API_KEY.";
        let (q, options) = failure_question("worker-6eb5", error, "codex", Some("sso-dev"));
        assert!(q.contains("`codex` isn't signed in on sso-dev"), "{q}");
        assert!(q.contains("run `codex login` on sso-dev"), "{q}");
        assert_eq!(options, [FAILED_RETRY, FAILED_HERE, FAILED_CANCEL]);
        // Here: no "this computer" choice, and the agent's own command.
        let (q, options) =
            failure_question("w", "Invalid API key · Please run /login", "claude", None);
        assert!(q.contains("Run `claude` in a terminal"), "{q}");
        assert_eq!(options, [FAILED_RETRY, FAILED_CANCEL]);
    }

    #[test]
    fn any_other_error_is_said_in_its_own_words() {
        let (q, _) = failure_question(
            "w",
            "warning: slow disk\nError: cargo wasn't found",
            "codex",
            None,
        );
        assert_eq!(
            q,
            "w stopped: Error: cargo wasn't found. Fix it and try again, or tell it what to do."
        );
        assert!(!means_signed_out("cargo wasn't found"));
        let (q, _) = failure_question(
            "w",
            "devbox has no clone of this project. Clone it there first.",
            "claude",
            Some("devbox"),
        );
        assert_eq!(
            q,
            "w stopped on devbox: devbox has no clone of this project. Clone it there first."
        );
    }
}
