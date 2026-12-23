//! The Live feed's posts: what just happened, at all three levels, one card each.
//!
//! - A **worker** post is a burst of its updates: consecutive lines with no gap over five
//!   minutes and no change of state (a run that fails or finishes ends its burst).
//! - A **coordinator** post is one thing it did: escalated to the user, answered a worker
//!   or decided under a rule, noted something on a task, or replied in its own chat.
//! - An **orchestrator** post is one reply in its conversation: to the user, or a routing.
//!
//! Each leads with a verb and one plain sentence ([`Post::verb`], [`Post::sentence`]),
//! with paths shortened ([`depath`]); the raw lines stay for the chat panel and Copy log.

use std::collections::{HashMap, HashSet};

use crate::derive;
use crate::model::{
    ActorKind, Coordinator, NeedState, Snapshot, TalkFrom, UnixSecs, Worker, WorkerLine,
    WorkerLineKind, WorkerStatus,
};
use crate::text;

/// A gap longer than this starts a new burst.
pub const BURST_GAP: UnixSecs = 5 * 60;
/// How long a summary sentence gets.
const SENTENCE: usize = 160;

/// Whose post it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Orchestrator,
    Coordinator,
    Worker,
}

/// What state a post shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PostStatus {
    Running,
    /// An earlier burst of a worker that is still on its task.
    Idle,
    Done,
    Failed,
    Conflict,
    NeedsYou,
    Paused,
    /// A coordinator's or the orchestrator's message: nothing to watch.
    Said,
}

impl PostStatus {
    /// The pill's words.
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Idle => "earlier",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Conflict => "conflict",
            Self::NeedsYou => "needs you",
            Self::Paused => "paused",
            Self::Said => "said",
        }
    }
}

/// One message in a coordinator's or the orchestrator's thread.
#[derive(Clone, Debug, PartialEq)]
pub struct PostMessage {
    pub author: String,
    pub from_user: bool,
    pub at: UnixSecs,
    pub text: String,
}

/// One card in the Live feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Post {
    /// Stable while the post grows: a burst keeps its first line's time.
    pub id: String,
    pub source: Source,
    pub status: PostStatus,
    pub project: String,
    pub coordinator: Option<String>,
    pub worker: Option<String>,
    pub quest: Option<String>,
    pub agent: Option<String>,
    pub started_at: UnixSecs,
    pub last_at: UnixSecs,
    /// The bold word or two: "Working.", "Failed.", "Escalated to you.".
    pub verb: String,
    /// One plain sentence, outcome first, paths shortened.
    pub sentence: String,
    /// Where it runs ("this computer", "sso-dev") or the conversation ("web chat").
    pub place: String,
    /// A worker's lines in this burst, newest first, as they were (full paths).
    pub lines: Vec<WorkerLine>,
    /// A chat's messages around the event, oldest first.
    pub messages: Vec<PostMessage>,
    /// The Inbox item it waits on, its choices and the recommended one.
    pub need: Option<String>,
    pub options: Vec<String>,
    pub recommended: usize,
}

impl Post {
    /// How many updates or messages it holds.
    pub fn count(&self) -> usize {
        if self.source == Source::Worker {
            self.lines.len()
        } else {
            self.messages.len()
        }
    }

    /// The whole thing as text, full paths kept (Copy log).
    pub fn log(&self) -> String {
        if self.source == Source::Worker {
            self.lines
                .iter()
                .rev()
                .map(|l| format!("{} {}", text::clock(l.at), l.text))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            self.messages
                .iter()
                .map(|m| format!("{} {}: {}", text::clock(m.at), m.author, m.text))
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

/// Which posts show; every part narrows (they're AND-ed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PostFilter {
    pub source: Option<Source>,
    pub status: Option<StatusFilter>,
    pub coordinator: Option<String>,
    pub quest: Option<String>,
    pub agent: Option<String>,
    /// (coordinator, worker), from a story.
    pub worker: Option<(String, String)>,
    /// The orchestrator's story.
    pub orchestrator: bool,
    pub search: String,
}

/// The status chips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusFilter {
    NeedsYou,
    Running,
    Failed,
    Done,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 4] = [Self::NeedsYou, Self::Running, Self::Failed, Self::Done];

    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Running => "Running",
            Self::Failed => "Failed",
            Self::Done => "Done",
        }
    }

    pub fn keeps(self, status: PostStatus) -> bool {
        match self {
            Self::NeedsYou => matches!(status, PostStatus::NeedsYou | PostStatus::Conflict),
            Self::Running => matches!(
                status,
                PostStatus::Running | PostStatus::Idle | PostStatus::Paused | PostStatus::Said
            ),
            Self::Failed => status == PostStatus::Failed,
            Self::Done => status == PostStatus::Done,
        }
    }
}

impl PostFilter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether `p` passes. `quest_title` gives a task's title, for search.
    pub fn keeps(&self, p: &Post, quest_title: impl Fn(&str) -> Option<String>) -> bool {
        if self.source.is_some_and(|s| s != p.source) {
            return false;
        }
        if self.status.is_some_and(|s| !s.keeps(p.status)) {
            return false;
        }
        if self
            .coordinator
            .as_ref()
            .is_some_and(|c| p.coordinator.as_ref() != Some(c))
        {
            return false;
        }
        if self
            .quest
            .as_ref()
            .is_some_and(|q| p.quest.as_ref() != Some(q))
        {
            return false;
        }
        if self
            .agent
            .as_ref()
            .is_some_and(|a| p.agent.as_ref() != Some(a))
        {
            return false;
        }
        if let Some((c, w)) = &self.worker
            && (p.source != Source::Worker
                || p.coordinator.as_ref() != Some(c)
                || p.worker.as_ref() != Some(w))
        {
            return false;
        }
        if self.orchestrator && p.source != Source::Orchestrator {
            return false;
        }
        let q = self.search.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let title = p
            .quest
            .as_deref()
            .and_then(&quest_title)
            .unwrap_or_default();
        [
            p.sentence.as_str(),
            p.verb.as_str(),
            p.worker.as_deref().unwrap_or_default(),
            p.coordinator.as_deref().unwrap_or_default(),
            title.as_str(),
        ]
        .iter()
        .any(|t| t.to_lowercase().contains(&q))
            || p.lines.iter().any(|l| l.text.to_lowercase().contains(&q))
            || p.messages
                .iter()
                .any(|m| m.text.to_lowercase().contains(&q))
    }
}

/// How many posts each status chip and source chip would show, over all of them (so the
/// counts don't jump as filters change).
pub fn counts(posts: &[Post]) -> (HashMap<StatusFilter, usize>, HashMap<Source, usize>) {
    let mut status = HashMap::new();
    let mut source = HashMap::new();
    for p in posts {
        for f in StatusFilter::ALL {
            if f.keeps(p.status) {
                *status.entry(f).or_insert(0) += 1;
            }
        }
        *source.entry(p.source).or_insert(0) += 1;
    }
    (status, source)
}

/// `text` with every absolute path cut to its last two parts (`/private/tmp/…/acme/README.md`
/// → `acme/README.md`), for display only.
pub fn depath(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        let lead = word
            .find(['/', '~'])
            .filter(|&i| word[..i].chars().all(|c| "(\"'`[".contains(c)));
        match lead {
            Some(i) if is_path(&word[i..]) => {
                let (head, rest) = word.split_at(i);
                let end = rest.trim_end_matches(|c: char| ".,;:)\"'`]".contains(c));
                let tail = &rest[end.len()..];
                let parts: Vec<&str> = end.split('/').filter(|p| !p.is_empty()).collect();
                let short = parts[parts.len().saturating_sub(2)..].join("/");
                out.push_str(head);
                out.push_str(&short);
                out.push_str(tail);
            }
            _ => out.push_str(word),
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn is_path(w: &str) -> bool {
    let w = w.strip_prefix('~').unwrap_or(w);
    w.starts_with('/') && w.matches('/').count() >= 3
}

/// The first sentence of `text`, plain, paths shortened, at most [`SENTENCE`] characters.
pub fn sentence(text: &str) -> String {
    let plain = depath(&text::plain(text));
    let one = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = one
        .char_indices()
        .find(|&(i, c)| {
            matches!(c, '.' | '!' | '?')
                && one[i + 1..].starts_with(' ')
                && i > 12
                && !one[..i].ends_with("e.g")
                && !one[..i].ends_with("i.e")
        })
        .map_or(one.as_str(), |(i, _)| &one[..=i]);
    let cut = cut.trim().trim_end_matches(['.', ':']);
    if cut.chars().count() > SENTENCE {
        format!(
            "{}…",
            cut.chars()
                .take(SENTENCE - 1)
                .collect::<String>()
                .trim_end()
        )
    } else {
        cut.to_string()
    }
}

/// Where a worker ran, from its lines ("Running on sso-dev over SSH."); else here.
fn place_of(lines: &[WorkerLine]) -> String {
    lines
        .iter()
        .rev()
        .find_map(|l| {
            l.text
                .strip_prefix("Running on ")
                .and_then(|m| m.strip_suffix(" over SSH."))
                .map(String::from)
        })
        .unwrap_or_else(|| "this computer".into())
}

/// The spans of one worker's lines (oldest first) that make its bursts: a gap over
/// [`BURST_GAP`], or a line that ends a run (finished, failed), closes one.
pub fn bursts(lines: &[WorkerLine]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..lines.len() {
        let next = lines.get(i + 1);
        let ends = matches!(
            lines[i].kind,
            WorkerLineKind::Finished | WorkerLineKind::Failed
        );
        let gap = next.is_some_and(|n| n.at - lines[i].at > BURST_GAP);
        // A new run starts a new burst too, except the one the user's message started.
        let restart = next.is_some_and(|n| n.kind == WorkerLineKind::Started)
            && !matches!(lines[i].kind, WorkerLineKind::User | WorkerLineKind::Answer);
        if next.is_none() || ends || gap || restart {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    out
}

/// Words that mark a line as something the worker did, for "Working." sentences.
const ACTIONS: &[&str] = &[
    "edit", "ran ", "running", "commit", "opened", "read", "wrote", "writ", "add", "updat",
    "creat", "fix", "test", "build", "install", "chang", "remov", "check", "search",
];

/// The last thing a worker did in `lines` (oldest first), in its words.
fn last_action(lines: &[WorkerLine]) -> Option<&WorkerLine> {
    let said = |l: &&WorkerLine| {
        matches!(
            l.kind,
            WorkerLineKind::Output | WorkerLineKind::Progress | WorkerLineKind::Note
        ) && !l.text.trim().is_empty()
    };
    lines
        .iter()
        .rev()
        .filter(said)
        .find(|l| {
            let t = l.text.to_lowercase();
            ACTIONS.iter().any(|a| t.contains(a))
        })
        .or_else(|| lines.iter().rev().find(said))
}

/// The checks a worker last reported in `lines`, as the end of a sentence.
fn checks(lines: &[WorkerLine]) -> Option<String> {
    let l = lines.iter().rev().find(|l| {
        matches!(
            l.kind,
            WorkerLineKind::ChecksPassed | WorkerLineKind::ChecksFailed
        )
    })?;
    Some(if l.kind == WorkerLineKind::ChecksPassed {
        "checks passing".into()
    } else {
        format!("checks failing ({})", sentence(&l.text).to_lowercase())
    })
}

/// A worker's posts: one per burst of its `lines` (oldest first). The newest burst shows
/// the worker's state now; an earlier one, how it ended.
pub fn worker_posts(s: &Snapshot, c: &Coordinator, w: &Worker, lines: &[WorkerLine]) -> Vec<Post> {
    let spans = bursts(lines);
    let last = spans.len().saturating_sub(1);
    let now_status = derive::effective_status(s, c, w);
    let need = s.needs.iter().find(|n| {
        n.state == NeedState::Open
            && n.asker.worker.as_deref() == Some(w.slug.as_str())
            && n.coordinator == c.id
    });
    let place = place_of(lines);
    spans
        .into_iter()
        .enumerate()
        .map(|(ix, span)| {
            let part = &lines[span.clone()];
            let ended = part.last().map(|l| l.kind);
            let status = match ended {
                // Its changes conflict now, however its run ended.
                _ if ix == last && now_status == WorkerStatus::Conflict => PostStatus::Conflict,
                Some(WorkerLineKind::Failed) => PostStatus::Failed,
                Some(WorkerLineKind::Finished) => PostStatus::Done,
                _ if ix < last => PostStatus::Idle,
                _ => match now_status {
                    WorkerStatus::Conflict => PostStatus::Conflict,
                    WorkerStatus::WaitingApproval | WorkerStatus::WaitingDecision => {
                        PostStatus::NeedsYou
                    }
                    WorkerStatus::PausedBudget | WorkerStatus::PausedByUser => PostStatus::Paused,
                    WorkerStatus::Failed => PostStatus::Failed,
                    WorkerStatus::Completed | WorkerStatus::Terminated => PostStatus::Done,
                    WorkerStatus::Queued | WorkerStatus::Running => PostStatus::Running,
                },
            };
            // The newest burst carries what waits on the user.
            let need = need.filter(|_| ix == last);
            let status = if need.is_some() && status != PostStatus::Conflict {
                if status == PostStatus::Failed {
                    PostStatus::Failed
                } else {
                    PostStatus::NeedsYou
                }
            } else {
                status
            };
            let (verb, sentence) = worker_summary(status, now_status, part, need);
            let mut newest = part.to_vec();
            newest.reverse();
            Post {
                id: format!("w:{}:{}:{}", c.id, w.slug, part.first().map_or(0, |l| l.at)),
                source: Source::Worker,
                status,
                project: c.project.clone(),
                coordinator: Some(c.id.clone()),
                worker: Some(w.slug.clone()),
                quest: w.quest.clone(),
                agent: Some(w.agent.clone()),
                started_at: part.first().map_or(0, |l| l.at),
                last_at: part.last().map_or(0, |l| l.at),
                verb: verb.into(),
                sentence,
                place: place.clone(),
                lines: newest,
                messages: Vec::new(),
                need: need.map(|n| n.id.clone()),
                options: need.map(|n| n.options.clone()).unwrap_or_default(),
                recommended: need.map_or(0, |n| n.recommended),
            }
        })
        .collect()
}

fn worker_summary(
    status: PostStatus,
    now: WorkerStatus,
    part: &[WorkerLine],
    need: Option<&crate::model::Need>,
) -> (&'static str, String) {
    let action = last_action(part).map(|l| sentence(&l.text));
    let did = |kind: WorkerLineKind| part.iter().rev().find(|l| l.kind == kind);
    match status {
        PostStatus::Running | PostStatus::Idle => {
            let mut s = action.unwrap_or_else(|| "Getting started".into());
            if let Some(checks) = checks(part) {
                s = format!("{s}; {checks}");
            }
            (
                if status == PostStatus::Running {
                    "Working."
                } else {
                    "Worked."
                },
                format!("{s}."),
            )
        }
        PostStatus::Done => {
            let what = did(WorkerLineKind::Finished)
                .map(|l| sentence(&l.text))
                .filter(|t| !t.is_empty())
                .or(action)
                .unwrap_or_else(|| "Finished its task".into());
            let checks = checks(part).map(|c| format!("; {c}")).unwrap_or_default();
            ("Done.", format!("{what}{checks}."))
        }
        PostStatus::Failed => {
            let started = part.iter().any(|l| {
                matches!(l.kind, WorkerLineKind::Output | WorkerLineKind::Progress)
                    && !l.text.starts_with("Running on ")
                    && !l.text.starts_with("Copying the worktree")
                    && !l.text.starts_with("Setting up the worktree")
                    && !l.text.starts_with("Checking that ")
            });
            let error = did(WorkerLineKind::Failed)
                .map(|l| failure_line(&l.text))
                .unwrap_or_else(|| "It stopped before finishing".into());
            let next = if need.is_some() {
                " Its coordinator asks you what to do in the Inbox."
            } else {
                ""
            };
            (
                if started {
                    "Failed."
                } else {
                    "Could not start."
                },
                format!("{error}.{next}"),
            )
        }
        PostStatus::Conflict | PostStatus::NeedsYou => {
            let (what, verb) = match (status, need) {
                (PostStatus::Conflict, _) => (
                    "Its changes conflict with the task branch".to_string(),
                    "Hit a conflict.",
                ),
                (_, Some(n)) => (sentence(&n.question), "Needs you."),
                _ => ("It waits for an answer".to_string(), "Needs you."),
            };
            let waiting = need
                .filter(|n| !n.options.is_empty())
                .map(|n| {
                    let rec = n.options.get(n.recommended).or(n.options.first());
                    let alt = n
                        .options
                        .iter()
                        .enumerate()
                        .find(|(i, _)| *i != n.recommended)
                        .map(|(_, o)| o);
                    match (rec, alt) {
                        (Some(r), Some(a)) => format!(" Waiting for you: {r}, or {a}."),
                        (Some(r), None) => format!(" Waiting for you: {r}."),
                        _ => String::new(),
                    }
                })
                .unwrap_or_else(|| " Waiting for you in the Inbox.".into());
            (verb, format!("{what}.{waiting}"))
        }
        PostStatus::Paused => (
            "Paused.",
            if now == WorkerStatus::PausedBudget {
                "The budget cap paused it.".into()
            } else {
                "You paused it.".into()
            },
        ),
        PostStatus::Said => ("Said.", action.unwrap_or_default()),
    }
}

/// An error's line that says something (agents print warnings first).
fn failure_line(error: &str) -> String {
    let line = error
        .lines()
        .map(str::trim)
        .find(|l| l.to_lowercase().starts_with("error"))
        .or_else(|| {
            error
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.to_lowercase().starts_with("warning"))
        })
        .unwrap_or("It stopped before finishing");
    sentence(line)
}

/// The coordinators' and the orchestrator's posts: escalations, answers and decisions,
/// notes on tasks, and replies in their chats.
pub fn chat_posts(s: &Snapshot) -> Vec<Post> {
    let mut out = Vec::new();
    let coordinator = |id: &str| s.coordinators.iter().find(|c| c.id == id);
    let project_of = |id: &str| {
        coordinator(id)
            .map(|c| c.project.clone())
            .unwrap_or_default()
    };
    let agent_of = |id: &str| coordinator(id).map(|c| c.agent.clone());
    let chat_name = |c: Option<&str>| {
        let n = s
            .talk
            .iter()
            .filter(|l| l.coordinator.as_deref() == c && !l.pending)
            .count();
        let name = c.unwrap_or("orchestrator");
        match n {
            0 => format!("{name} chat"),
            1 => format!("{name} chat · 1 message"),
            n => format!("{name} chat · {n} messages"),
        }
    };
    // What waits on the user, raised by a coordinator.
    for n in &s.needs {
        if n.coordinator.is_empty() || coordinator(&n.coordinator).is_none() {
            continue;
        }
        let c = n.coordinator.clone();
        let base = |status, verb: &str, sentence: String, at: UnixSecs| Post {
            id: format!("n:{}:{}", n.id, verb),
            source: Source::Coordinator,
            status,
            project: project_of(&c),
            coordinator: Some(c.clone()),
            worker: n.asker.worker.clone(),
            quest: (!n.quest.is_empty()).then(|| n.quest.clone()),
            agent: agent_of(&c),
            started_at: n.created_at,
            last_at: at,
            verb: verb.into(),
            sentence,
            place: chat_name(Some(&c)),
            lines: Vec::new(),
            messages: vec![PostMessage {
                author: c.clone(),
                from_user: false,
                at: n.created_at,
                text: n.question.clone(),
            }],
            need: None,
            options: Vec::new(),
            recommended: 0,
        };
        match (n.state, &n.answer) {
            (NeedState::Open, _) => {
                let via = n
                    .escalated_via
                    .as_ref()
                    .is_some_and(|a| a.kind == ActorKind::Orchestrator);
                let mut p = base(
                    PostStatus::NeedsYou,
                    "Escalated to you.",
                    format!(
                        "{}.{}",
                        sentence(&n.question),
                        if via {
                            " Asked the orchestrator, which handed it to you."
                        } else {
                            " It waits for you in the Inbox."
                        }
                    ),
                    n.created_at,
                );
                p.need = Some(n.id.clone());
                p.options = n.options.clone();
                p.recommended = n.recommended;
                out.push(p);
            }
            (NeedState::Answered, Some(a)) if a.by.kind != ActorKind::User => {
                let answer = a
                    .text
                    .clone()
                    .or_else(|| a.option.and_then(|i| n.options.get(i).cloned()))
                    .unwrap_or_default();
                let worker = n.asker.worker.clone().unwrap_or_else(|| "A worker".into());
                let (verb, sentence) = if a.by.kind == ActorKind::Rule {
                    ("Decided.", format!("{}; under a rule.", sentence(&answer)))
                } else {
                    (
                        "Answered a worker.",
                        format!(
                            "{worker} asked {}; {c} said {}, without escalating.",
                            sentence(&n.question).to_lowercase(),
                            sentence(&answer)
                        ),
                    )
                };
                let mut p = base(PostStatus::Said, verb, sentence, a.at.max(n.created_at));
                p.messages.push(PostMessage {
                    author: c.clone(),
                    from_user: false,
                    at: a.at,
                    text: answer,
                });
                out.push(p);
            }
            _ => {}
        }
    }
    // Notes a coordinator left on a task ("Couldn't start a worker").
    for q in &s.quests {
        for e in q
            .events
            .iter()
            .filter(|e| e.by.kind == ActorKind::Coordinator)
        {
            let Some(c) = e.by.id.clone() else { continue };
            let failed = e.verb.to_lowercase().contains("couldn't");
            out.push(Post {
                id: format!("e:{}", e.id),
                source: Source::Coordinator,
                status: if failed {
                    PostStatus::Failed
                } else {
                    PostStatus::Said
                },
                project: project_of(&c),
                coordinator: Some(c.clone()),
                worker: None,
                quest: Some(q.id.clone()),
                agent: agent_of(&c),
                started_at: e.at,
                last_at: e.at,
                verb: format!("{}.", e.verb.trim_end_matches('.')),
                sentence: format!("{}.", sentence(&e.text)),
                place: chat_name(Some(&c)),
                lines: Vec::new(),
                messages: vec![PostMessage {
                    author: c.clone(),
                    from_user: false,
                    at: e.at,
                    text: format!("{}: {}", e.verb, e.text),
                }],
                need: None,
                options: Vec::new(),
                recommended: 0,
            });
        }
    }
    // Replies in the chats: a coordinator's own, and the orchestrator's.
    for (i, l) in s.talk.iter().enumerate() {
        if l.from != TalkFrom::Orchestrator || l.pending || l.text.trim().is_empty() {
            continue;
        }
        let chat = l.coordinator.as_deref();
        let asked: Vec<PostMessage> = s.talk[..i]
            .iter()
            .rev()
            .filter(|p| p.coordinator.as_deref() == chat)
            .take_while(|p| p.from == TalkFrom::User)
            .map(|p| PostMessage {
                author: "You".into(),
                from_user: true,
                at: p.at,
                text: p.text.clone(),
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let replied = !asked.is_empty();
        let name = chat.map_or_else(|| "Orchestrator".to_string(), String::from);
        let routed = l.text.starts_with("On it: I sent this to")
            || l.text.starts_with("No coordinator owned this");
        let verb = match (chat, routed, replied) {
            (None, true, _) => "Routed.",
            (_, _, true) => "Replied to you.",
            _ => "Reported.",
        };
        let mut messages = asked;
        messages.push(PostMessage {
            author: name.clone(),
            from_user: false,
            at: l.at,
            text: l.text.clone(),
        });
        let first = messages.first().map_or(l.at, |m| m.at);
        out.push(Post {
            id: format!("t:{}", l.id),
            source: if chat.is_some() {
                Source::Coordinator
            } else {
                Source::Orchestrator
            },
            status: PostStatus::Said,
            project: l
                .project
                .clone()
                .or_else(|| chat.map(project_of))
                .unwrap_or_default(),
            coordinator: chat
                .map(String::from)
                .or_else(|| l.worker.as_ref().map(|(c, _)| c.clone())),
            worker: l.worker.as_ref().map(|(_, w)| w.clone()),
            quest: l.quest.clone(),
            agent: chat.and_then(agent_of),
            started_at: first,
            last_at: l.at,
            verb: verb.into(),
            sentence: format!("{}.", sentence(&l.text)),
            place: chat_name(chat),
            lines: Vec::new(),
            messages,
            need: None,
            options: Vec::new(),
            recommended: 0,
        });
    }
    out
}

/// Every post, newest first: today's, and yesterday's that still matter (running, failed
/// or waiting on the user). `lines` holds each worker's lines, oldest first, by
/// (coordinator, worker).
pub fn posts(
    s: &Snapshot,
    lines: &HashMap<(String, String), Vec<WorkerLine>>,
    now: UnixSecs,
) -> Vec<Post> {
    let mut out = chat_posts(s);
    // An escalation about a worker dates from its worker's last update (the Inbox item's
    // own time is when Bellona last loaded it).
    for p in out.iter_mut().filter(|p| p.id.starts_with("n:")) {
        let last = p
            .coordinator
            .clone()
            .zip(p.worker.clone())
            .and_then(|key| lines.get(&key))
            .and_then(|l| l.last())
            .map(|l| l.at);
        if let Some(at) = last.filter(|at| *at < p.last_at) {
            p.last_at = at;
            p.started_at = p.started_at.min(at);
            for m in &mut p.messages {
                m.at = m.at.min(at);
            }
        }
    }
    for (c, w) in s.workers() {
        if let Some(l) = lines.get(&(c.id.clone(), w.slug.clone())) {
            out.extend(worker_posts(s, c, w, l));
        }
    }
    let today = text::local_day(now);
    out.retain(|p| {
        let day = text::local_day(p.last_at);
        day == today
            || (day == today - 1
                && matches!(
                    p.status,
                    PostStatus::Running
                        | PostStatus::Failed
                        | PostStatus::NeedsYou
                        | PostStatus::Conflict
                ))
    });
    // One post per id (a talk line can't be two posts, but be safe).
    let mut seen = HashSet::new();
    out.retain(|p| seen.insert(p.id.clone()));
    out.sort_by(|a, b| b.last_at.cmp(&a.last_at).then_with(|| a.id.cmp(&b.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    fn line(at: UnixSecs, kind: WorkerLineKind, text: &str) -> WorkerLine {
        WorkerLine {
            at,
            kind,
            text: text.into(),
        }
    }

    fn talk(id: &str, at: UnixSecs, from: TalkFrom, text: &str) -> crate::model::TalkLine {
        crate::model::TalkLine {
            id: id.into(),
            at,
            from,
            text: text.into(),
            project: None,
            quest: None,
            worker: None,
            pending: false,
            asked: None,
            coordinator: None,
            tasks: Vec::new(),
        }
    }

    #[test]
    fn paths_are_cut_to_their_last_two_parts() {
        assert_eq!(
            depath("Added a line to /private/tmp/claude/s8/acme-shop/README.md, done."),
            "Added a line to acme-shop/README.md, done."
        );
        assert_eq!(depath("see (~/code/app/src/main.rs)"), "see (src/main.rs)");
        assert_eq!(depath("a/b and /usr is fine"), "a/b and /usr is fine");
        assert!(!sentence("Working in /private/tmp/x/y/z/wt").contains("/private"));
    }

    #[test]
    fn a_gap_or_an_ending_starts_a_new_burst() {
        let lines = vec![
            line(100, WorkerLineKind::Started, "Worker started"),
            line(160, WorkerLineKind::Output, "Reading the routes"),
            line(
                160 + BURST_GAP + 1,
                WorkerLineKind::Output,
                "Edited api/routes.rs",
            ),
            line(600, WorkerLineKind::Failed, "Error: tests failed"),
            line(950, WorkerLineKind::Started, "Continuing with your message"),
            line(990, WorkerLineKind::Output, "Fixed it"),
        ];
        assert_eq!(bursts(&lines), [0..2, 2..4, 4..6]);
        // The user's message joins the run it starts.
        let lines = vec![
            line(100, WorkerLineKind::Failed, "Error: not logged in"),
            line(200, WorkerLineKind::User, "Try again"),
            line(201, WorkerLineKind::Started, "Continuing with your message"),
            line(220, WorkerLineKind::Finished, "Done"),
        ];
        assert_eq!(bursts(&lines), [0..1, 1..4]);
    }

    #[test]
    fn worker_bursts_lead_with_what_happened() {
        let mut s = fixtures::snapshot(fixtures::Scenario::Normal);
        s.needs.clear();
        let (c, mut w) = s
            .workers()
            .next()
            .map(|(c, w)| (c.clone(), w.clone()))
            .unwrap();
        w.status = WorkerStatus::Running;
        let lines = vec![
            line(100, WorkerLineKind::Started, "Worker started"),
            line(110, WorkerLineKind::Output, "Running on sso-dev over SSH."),
            line(
                120,
                WorkerLineKind::Output,
                "Error: Not logged in. Run `codex login` or set CODEX_API_KEY.",
            ),
            line(
                130,
                WorkerLineKind::Failed,
                "Codex stopped (exit code 1).\n\nwarning: untrusted\nError: Not logged in. Run `codex login`.",
            ),
            line(
                2000,
                WorkerLineKind::Started,
                "Continuing with your message",
            ),
            line(
                2010,
                WorkerLineKind::Output,
                "Edited /home/me/acme/api/routes.rs to add /health",
            ),
            line(2020, WorkerLineKind::ChecksPassed, "cargo test: 12 passed"),
        ];
        let posts = worker_posts(&s, &c, &w, &lines);
        assert_eq!(posts.len(), 2);
        let failed = &posts[0];
        assert_eq!(failed.status, PostStatus::Failed);
        assert_eq!(failed.verb, "Failed.");
        assert!(
            failed.sentence.starts_with("Error: Not logged in"),
            "{}",
            failed.sentence
        );
        assert_eq!(failed.place, "sso-dev");
        let newest = &posts[1];
        assert!(
            newest
                .sentence
                .starts_with("Edited api/routes.rs to add /health; checks passing"),
            "{}",
            newest.sentence
        );
        assert_eq!(newest.lines[0].kind, WorkerLineKind::ChecksPassed);
        assert!(newest.log().contains("/home/me/acme/api/routes.rs"));
    }

    #[test]
    fn a_worker_that_never_got_going_could_not_start() {
        let s = fixtures::snapshot(fixtures::Scenario::Normal);
        let (c, w) = s
            .workers()
            .next()
            .map(|(c, w)| (c.clone(), w.clone()))
            .unwrap();
        let lines = vec![
            line(100, WorkerLineKind::Started, "Worker started"),
            line(
                101,
                WorkerLineKind::Output,
                "Copying the worktree to devbox over SSH…",
            ),
            line(
                102,
                WorkerLineKind::Failed,
                "devbox has no clone of this project.",
            ),
        ];
        let p = &worker_posts(&s, &c, &w, &lines)[0];
        assert_eq!(p.verb, "Could not start.");
    }

    #[test]
    fn filters_narrow_and_counts_stay_put() {
        let mut s = fixtures::snapshot(fixtures::Scenario::Normal);
        s.talk.clear();
        s.talk
            .push(talk("u1", 1, TalkFrom::User, "how is billing going?"));
        s.talk.push(talk(
            "o1",
            2,
            TalkFrom::Orchestrator,
            "Billing is halfway. The refunds worker is on tests.",
        ));
        let posts = chat_posts(&s);
        let reply = posts.iter().find(|p| p.id == "t:o1").unwrap();
        assert_eq!(reply.source, Source::Orchestrator);
        assert_eq!(reply.verb, "Replied to you.");
        assert_eq!(reply.sentence, "Billing is halfway.");
        assert_eq!(reply.messages.len(), 2);
        assert!(reply.messages[0].from_user);
        let (status, source) = counts(&posts);
        assert_eq!(source.get(&Source::Orchestrator), Some(&1));
        let only = PostFilter {
            source: Some(Source::Orchestrator),
            ..Default::default()
        };
        assert_eq!(posts.iter().filter(|p| only.keeps(p, |_| None)).count(), 1);
        let search = PostFilter {
            search: "REFUNDS".into(),
            ..Default::default()
        };
        assert!(search.keeps(reply, |_| None));
        assert_eq!(counts(&posts).0, status);
    }
}
