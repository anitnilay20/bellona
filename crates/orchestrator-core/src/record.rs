//! What agents write for the UI to show: the feed (one readable post per task, with its
//! status, which the board is built from) and lessons (how a role handles a kind of
//! question next time, saved after the user answers one).
//!
//! Both live in the project's `.bellona/`: the feed as `feed.jsonl` (append-only; a post
//! may replace an earlier one), lessons as `lessons/<role>.md`. Agents decide what goes in;
//! this module only stores and reads it.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::agent::Role;
use crate::model::{Stage, UnixSecs};

/// Where a task stands, as the agent posting about it says. The board is built from the
/// latest one per task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedStatus {
    Planning,
    Building,
    Review,
    PrOpen,
    Ci,
    Done,
    Closed,
    Blocked,
    NeedsYou,
}

impl FeedStatus {
    pub const ALL: [FeedStatus; 9] = [
        Self::Planning,
        Self::Building,
        Self::Review,
        Self::PrOpen,
        Self::Ci,
        Self::Done,
        Self::Closed,
        Self::Blocked,
        Self::NeedsYou,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Building => "building",
            Self::Review => "review",
            Self::PrOpen => "pr_open",
            Self::Ci => "ci",
            Self::Done => "done",
            Self::Closed => "closed",
            Self::Blocked => "blocked",
            Self::NeedsYou => "needs_you",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        Self::ALL.into_iter().find(|s| s.as_str() == raw)
    }

    /// The board column: `None` for blocked and waiting on the user, which keep the
    /// task where it was and mark it instead.
    pub fn stage(self) -> Option<Stage> {
        Some(match self {
            Self::Planning => Stage::Planning,
            Self::Building => Stage::Building,
            Self::Review => Stage::Review,
            Self::PrOpen => Stage::PrOpen,
            Self::Ci => Stage::Ci,
            Self::Done => Stage::Merged,
            Self::Closed => Stage::Closed,
            Self::Blocked | Self::NeedsYou => return None,
        })
    }
}

/// Who wrote a post: the orchestrator, or a coordinator by id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedAuthor {
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<String>,
}

/// One post in the feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedPost {
    pub id: String,
    /// Its project, filled in when the feed is read into the Command Center (each
    /// project's file holds only its own).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    pub task: String,
    pub status: FeedStatus,
    pub text: String,
    pub author: FeedAuthor,
    /// The earlier post this one takes the place of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    pub at: UnixSecs,
}

/// A post as an agent sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedDraft {
    pub task: String,
    pub status: FeedStatus,
    pub text: String,
    pub replaces: Option<String>,
}

pub fn feed_path(root: &Path) -> PathBuf {
    root.join(".bellona").join("feed.jsonl")
}

/// Every post, oldest first. Lines that don't parse are skipped.
pub fn read_feed(root: &Path) -> Vec<FeedPost> {
    std::fs::read_to_string(feed_path(root))
        .map(|raw| {
            raw.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Adds `draft` by `author`. A post may only replace one by the same author.
pub fn post(root: &Path, author: FeedAuthor, draft: FeedDraft, now: UnixSecs) -> Result<FeedPost> {
    let task = draft.task.trim();
    let text = draft.text.trim();
    if task.is_empty() {
        bail!("Say which task this is about: `task` is empty.");
    }
    if text.is_empty() {
        bail!("Say what happened: `text` is empty.");
    }
    let posts = read_feed(root);
    if let Some(earlier) = &draft.replaces {
        match posts.iter().find(|p| &p.id == earlier) {
            None => bail!("There's no post {earlier} to replace."),
            Some(p) if p.author != author => {
                bail!("Post {earlier} isn't yours: post a new one instead.")
            }
            Some(_) => {}
        }
    }
    let post = FeedPost {
        id: format!("f{}-{}", now, posts.len() + 1),
        project: String::new(),
        task: task.to_string(),
        status: draft.status,
        text: text.to_string(),
        author,
        replaces: draft.replaces,
        at: now,
    };
    let path = feed_path(root);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("Couldn't create {}", dir.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("Couldn't open {}", path.display()))?;
    writeln!(file, "{}", serde_json::to_string(&post)?)
        .with_context(|| format!("Couldn't write {}", path.display()))?;
    Ok(post)
}

/// The posts nothing has replaced, newest first.
pub fn current(posts: &[FeedPost]) -> Vec<&FeedPost> {
    let replaced: std::collections::HashSet<&str> =
        posts.iter().filter_map(|p| p.replaces.as_deref()).collect();
    let mut out: Vec<&FeedPost> = posts
        .iter()
        .filter(|p| !replaced.contains(p.id.as_str()))
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
    out
}

/// Each task's latest status, for the board: `(task, status)`, newest first.
pub fn task_statuses(posts: &[FeedPost]) -> Vec<(&str, FeedStatus)> {
    let mut seen = std::collections::HashSet::new();
    current(posts)
        .into_iter()
        .filter(|p| seen.insert(p.task.as_str()))
        .map(|p| (p.task.as_str(), p.status))
        .collect()
}

/// The feed for an agent to read: the latest post of each of the newest `limit` tasks,
/// one line each with the id to pass as `replaces`. Only `project`'s when given, and only
/// Mate `by`'s posts when given.
pub fn feed_brief(
    posts: &[FeedPost],
    project: Option<&str>,
    by: Option<&str>,
    limit: usize,
) -> String {
    let lines: Vec<String> = threads(posts)
        .into_iter()
        .filter_map(|thread| thread.last().copied())
        .filter(|p| project.is_none_or(|want| p.project.is_empty() || p.project == want))
        .filter(|p| by.is_none_or(|mate| p.author.coordinator.as_deref() == Some(mate)))
        .take(limit)
        .map(|p| {
            let text = p
                .text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            let text = match text.char_indices().nth(160) {
                Some((i, _)) => format!("{}…", &text[..i]),
                None => text.to_string(),
            };
            let who = match &p.author.coordinator {
                Some(mate) => mate.clone(),
                None => p.author.role.as_str().to_string(),
            };
            let task = if p.task.is_empty() {
                String::new()
            } else {
                format!(" {}:", p.task)
            };
            format!(
                "- [{}]{task} {text} (by {who}, id {})",
                p.status.as_str(),
                p.id
            )
        })
        .collect();
    if lines.is_empty() {
        "(no posts yet)".to_string()
    } else {
        lines.join("\n")
    }
}

/// Each task's posts, a thread per task: every version, oldest first. Threads come
/// newest first, by their latest post.
pub fn threads(posts: &[FeedPost]) -> Vec<Vec<&FeedPost>> {
    let mut by_task: Vec<(&str, Vec<&FeedPost>)> = Vec::new();
    let mut sorted: Vec<&FeedPost> = posts.iter().collect();
    sorted.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    for p in sorted {
        let key = (p.project.as_str(), p.task.as_str());
        match by_task
            .iter_mut()
            .find(|(t, v)| *t == key.1 && v[0].project == key.0)
        {
            Some((_, v)) => v.push(p),
            None => by_task.push((p.task.as_str(), vec![p])),
        }
    }
    let mut out: Vec<Vec<&FeedPost>> = by_task.into_iter().map(|(_, v)| v).collect();
    out.sort_by(|a, b| {
        let last = |v: &Vec<&FeedPost>| v.last().map_or(0, |p| p.at);
        last(b).cmp(&last(a))
    });
    out
}

/// Whether a post about `task` is about quest `quest` (`project:epic`): agents may name
/// it in full or by its epic part.
pub fn is_about(task: &str, quest: &str) -> bool {
    let task = task.trim();
    !task.is_empty()
        && (task == quest || quest.split_once(':').is_some_and(|(_, epic)| epic == task))
}

/// The post that speaks for a thread on the board: the Captain's latest (its roll-up of
/// a task several Mates share), else the latest by anyone.
fn lead(thread: &[&FeedPost]) -> Option<FeedStatus> {
    thread
        .iter()
        .rev()
        .find(|p| p.author.role == Role::Orchestrator)
        .or(thread.last())
        .map(|p| p.status)
}

/// Builds each quest's board column from the post that speaks for it ([`lead`]): its
/// status's stage, and blocked or waiting on the user as a mark on it. Quests no post is
/// about keep the stage Bellona gave them.
pub fn apply_statuses(s: &mut crate::model::Snapshot) {
    use crate::model::SideState;
    let latest: Vec<(String, String, FeedStatus)> = threads(&s.feed)
        .into_iter()
        .filter_map(|t| {
            let p = t.last()?;
            Some((p.project.clone(), p.task.clone(), lead(&t)?))
        })
        .collect();
    for q in &mut s.quests {
        let Some((_, _, status)) = latest.iter().find(|(project, task, _)| {
            is_about(task, &q.id) && (project.is_empty() || q.projects.iter().any(|p| p == project))
        }) else {
            continue;
        };
        match status.stage() {
            Some(stage) => {
                q.stage = stage;
                if matches!(q.side, Some(SideState::Blocked | SideState::Needs)) {
                    q.side = None;
                }
            }
            None => {
                q.side = Some(if *status == FeedStatus::Blocked {
                    SideState::Blocked
                } else {
                    SideState::Needs
                });
            }
        }
    }
}

/// The Live feed's id for the thread whose first post is `first`.
pub fn post_id(project: &str, first: &str) -> String {
    format!("feed:{project}:{first}")
}

/// A task in the feed that no quest stands for: a card of its own on the board.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardPost {
    /// Its thread's id in the Live feed ([`post_id`]).
    pub id: String,
    pub project: String,
    pub task: String,
    /// The first line of its latest post.
    pub text: String,
    /// The Mate that wrote its latest post; `None`: the Captain.
    pub author: Option<String>,
    pub status: FeedStatus,
    /// Its column: the latest status that has one (blocked and needs-you mark the card
    /// instead), else planning.
    pub stage: Stage,
    pub at: UnixSecs,
    pub updates: usize,
}

/// The feed's tasks no quest is about, newest first, as board cards.
pub fn board_posts(s: &crate::model::Snapshot) -> Vec<BoardPost> {
    threads(&s.feed)
        .into_iter()
        .filter(|t| {
            t.last().is_some_and(|p| {
                !s.quests.iter().any(|q| {
                    is_about(&p.task, &q.id)
                        && (p.project.is_empty() || q.projects.contains(&p.project))
                })
            })
        })
        .filter_map(|t| {
            let (first, last) = (*t.first()?, *t.last()?);
            let status = lead(&t)?;
            let stage = t
                .iter()
                .rev()
                .find_map(|p| p.status.stage())
                .unwrap_or(Stage::Planning);
            let text = last
                .text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(BoardPost {
                id: post_id(&last.project, &first.id),
                project: last.project.clone(),
                task: last.task.clone(),
                text,
                author: last.author.coordinator.clone(),
                status,
                stage,
                at: last.at,
                updates: t.len(),
            })
        })
        .collect()
}

pub fn lessons_path(root: &Path, role: Role) -> PathBuf {
    root.join(".bellona")
        .join("lessons")
        .join(format!("{}.md", role.as_str()))
}

/// Saves a lesson for `role`, saying who learned it.
pub fn remember(root: &Path, role: Role, who: &str, lesson: &str) -> Result<()> {
    let lesson = lesson.split_whitespace().collect::<Vec<_>>().join(" ");
    if lesson.is_empty() {
        bail!("Say what to remember: `lesson` is empty.");
    }
    let path = lessons_path(root, role);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("Couldn't create {}", dir.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("Couldn't open {}", path.display()))?;
    writeln!(file, "- {lesson} ({who})")
        .with_context(|| format!("Couldn't write {}", path.display()))?;
    Ok(())
}

/// `role`'s lessons, one per line; empty when there are none.
pub fn lessons(root: &Path, role: Role) -> String {
    std::fs::read_to_string(lessons_path(root, role))
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "bellona-record-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn mate(id: &str) -> FeedAuthor {
        FeedAuthor {
            role: Role::Coordinator,
            coordinator: Some(id.into()),
        }
    }

    fn draft(task: &str, status: FeedStatus, text: &str, replaces: Option<&str>) -> FeedDraft {
        FeedDraft {
            task: task.into(),
            status,
            text: text.into(),
            replaces: replaces.map(String::from),
        }
    }

    #[test]
    fn a_post_can_replace_only_its_own_and_the_board_takes_the_latest() {
        let root = dir();
        let first = post(
            &root,
            mate("web"),
            draft("dark-mode", FeedStatus::Planning, "Planning", None),
            10,
        )
        .unwrap();
        let other = post(
            &root,
            mate("api"),
            draft("sso", FeedStatus::Building, "Building", None),
            11,
        )
        .unwrap();
        assert!(
            post(
                &root,
                mate("api"),
                draft("dark-mode", FeedStatus::Review, "x", Some(&first.id)),
                12
            )
            .is_err()
        );
        assert!(
            post(
                &root,
                mate("web"),
                draft("dark-mode", FeedStatus::Review, "x", Some("nope")),
                12
            )
            .is_err()
        );
        assert!(
            post(
                &root,
                mate("web"),
                draft(" ", FeedStatus::Review, "x", None),
                12
            )
            .is_err()
        );
        let second = post(
            &root,
            mate("web"),
            draft("dark-mode", FeedStatus::PrOpen, "PR open", Some(&first.id)),
            13,
        )
        .unwrap();

        let posts = read_feed(&root);
        assert_eq!(posts.len(), 3);
        let now: Vec<&str> = current(&posts).iter().map(|p| p.id.as_str()).collect();
        assert_eq!(now, [second.id.as_str(), other.id.as_str()]);
        assert_eq!(
            task_statuses(&posts),
            [
                ("dark-mode", FeedStatus::PrOpen),
                ("sso", FeedStatus::Building)
            ]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn statuses_parse_loosely_and_map_to_board_columns() {
        assert_eq!(FeedStatus::parse("PR open"), Some(FeedStatus::PrOpen));
        assert_eq!(FeedStatus::parse("needs-you"), Some(FeedStatus::NeedsYou));
        assert_eq!(FeedStatus::parse("shipping"), None);
        assert_eq!(FeedStatus::Done.stage(), Some(Stage::Merged));
        assert_eq!(FeedStatus::Blocked.stage(), None);
    }

    #[test]
    fn the_board_follows_each_tasks_latest_post() {
        use crate::model::{Quest, SideState, Snapshot, SourceKind};
        let quest = |id: &str, stage| Quest {
            id: id.into(),
            title: id.into(),
            source: String::new(),
            source_kind: SourceKind::Text,
            projects: vec!["p1".into()],
            coordinators: Vec::new(),
            stage,
            side: None,
            paused: false,
            prs: Vec::new(),
            events: Vec::new(),
            spend_usd: 0.0,
            estimate_usd: None,
        };
        let post = |id: &str, task: &str, status, at| FeedPost {
            id: id.into(),
            project: "p1".into(),
            task: task.into(),
            status,
            text: "x".into(),
            author: mate("api"),
            replaces: None,
            at,
        };
        let mut s = Snapshot {
            quests: vec![
                quest("p1:e1", Stage::Intake),
                quest("p1:e2", Stage::Building),
            ],
            feed: vec![
                post("a", "p1:e1", FeedStatus::Building, 1),
                post("b", "e1", FeedStatus::Review, 2),
                post("c", "p1:e2", FeedStatus::Blocked, 3),
            ],
            ..Snapshot::default()
        };
        apply_statuses(&mut s);
        assert_eq!(s.quests[0].stage, Stage::Review);
        assert_eq!(s.quests[1].stage, Stage::Building);
        assert_eq!(s.quests[1].side, Some(SideState::Blocked));
        // Unblocked: the mark goes, the column is the status's.
        s.feed.push(post("d", "p1:e2", FeedStatus::Ci, 4));
        apply_statuses(&mut s);
        assert_eq!((s.quests[1].stage, s.quests[1].side), (Stage::Ci, None));
        let t = threads(&s.feed);
        // e1 and p1:e1 are separate threads as written; the board reads both.
        assert_eq!(t.len(), 3);
        assert_eq!(
            t[0].iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["c", "d"]
        );
        assert!(is_about("e1", "p1:e1") && is_about("p1:e1", "p1:e1") && !is_about("e", "p1:e1"));
        // Agents read the latest post per task, with the id to replace.
        let brief = feed_brief(&s.feed, Some("p1"), Some("api"), 10);
        assert!(
            brief.starts_with("- [ci] p1:e2: x (by api, id d)"),
            "{brief}"
        );
        assert!(!brief.contains("id c"));
        assert_eq!(feed_brief(&s.feed, None, Some("web"), 10), "(no posts yet)");
    }

    #[test]
    fn a_roll_up_leads_its_card_and_loose_tasks_get_cards_of_their_own() {
        use crate::model::{Quest, Snapshot, SourceKind};
        let quest = Quest {
            id: "p1:sso".into(),
            title: "SSO".into(),
            source: String::new(),
            source_kind: SourceKind::Text,
            projects: vec!["p1".into()],
            coordinators: vec!["api".into(), "web".into()],
            stage: Stage::Intake,
            side: None,
            paused: false,
            prs: Vec::new(),
            events: Vec::new(),
            spend_usd: 0.0,
            estimate_usd: None,
        };
        let post = |id: &str, task: &str, status, author: FeedAuthor, at| FeedPost {
            id: id.into(),
            project: "p1".into(),
            task: task.into(),
            status,
            text: format!("{id} text\nmore"),
            author,
            replaces: None,
            at,
        };
        let captain = FeedAuthor::default();
        let mut s = Snapshot {
            quests: vec![quest],
            feed: vec![
                post("a", "p1:sso", FeedStatus::Done, mate("api"), 1),
                post("r", "p1:sso", FeedStatus::Building, captain.clone(), 2),
                // Web's newer post doesn't move the card: the roll-up speaks for it.
                post("b", "p1:sso", FeedStatus::Review, mate("web"), 3),
                post("x", "flaky-tests", FeedStatus::Building, mate("api"), 4),
                post("y", "flaky-tests", FeedStatus::Blocked, mate("api"), 5),
            ],
            ..Snapshot::default()
        };
        apply_statuses(&mut s);
        assert_eq!(s.quests[0].stage, Stage::Building);

        // The task no quest is about is a card of its own, in its last column, marked.
        let cards = board_posts(&s);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!(
            (c.task.as_str(), c.stage, c.status, c.updates),
            ("flaky-tests", Stage::Building, FeedStatus::Blocked, 2)
        );
        assert_eq!((c.id.as_str(), c.text.as_str()), ("feed:p1:x", "y text"));
        assert_eq!(c.author.as_deref(), Some("api"));
    }

    #[test]
    fn lessons_are_kept_per_role() {
        let root = dir();
        assert_eq!(lessons(&root, Role::Coordinator), "");
        remember(
            &root,
            Role::Coordinator,
            "sso",
            "New SSH machines need  `gh auth setup-git`.",
        )
        .unwrap();
        assert!(remember(&root, Role::Coordinator, "sso", "  ").is_err());
        assert_eq!(
            lessons(&root, Role::Coordinator),
            "- New SSH machines need `gh auth setup-git`. (sso)"
        );
        assert_eq!(lessons(&root, Role::Orchestrator), "");
        let _ = std::fs::remove_dir_all(root);
    }
}
