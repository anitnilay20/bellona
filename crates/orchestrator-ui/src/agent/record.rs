//! The role tools that read and write the project's record: settings and lessons, the
//! feed. Who is calling comes from the connection ([`Caller`]).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use orchestrator_core::agent::{Caller, Command, Role, ToolOutput, role_settings};
use orchestrator_core::model::Snapshot;
use orchestrator_core::record::{self, FeedAuthor, FeedDraft};

use crate::store::Store;

/// Answers a role tool; `None` when `command` isn't one.
pub(super) fn answer(store: &Store, command: &Command) -> Option<ToolOutput> {
    let caller = match command {
        Command::GetSettings { caller }
        | Command::PostFeed { caller, .. }
        | Command::ReadFeed { caller, .. }
        | Command::Remember { caller, .. } => caller,
        _ => return None,
    };
    let s = store.read();
    let Some(root) = project_root(store, &s, caller) else {
        return Some(ToolOutput::error(
            "Bellona couldn't find your project's folder.",
        ));
    };
    Some(match command {
        Command::PostFeed { draft, .. } => {
            let project = caller.project_in(&s).unwrap_or_default();
            drop(s);
            post(store, &root, &project, caller, draft.clone())
        }
        Command::ReadFeed { task, .. } => feed_text(&root, task.as_deref()),
        Command::Remember { lesson, .. } => {
            match record::remember(&root, caller.role, &caller.who(), lesson) {
                Ok(()) => ToolOutput::text("Saved. It comes back in get_settings from now on."),
                Err(err) => ToolOutput::error(err.to_string()),
            }
        }
        _ => {
            let lessons = record::lessons(&root, caller.role);
            role_settings(&s, caller, role_names(&root), &lessons)
        }
    })
}

/// Saves the post, and tells the Command Center so the feed and board show it at once.
fn post(
    store: &Store,
    root: &Path,
    project: &str,
    caller: &Caller,
    draft: FeedDraft,
) -> ToolOutput {
    if caller.role == Role::Worker {
        return ToolOutput::error("Workers report to their coordinator: use bellona_heartbeat.");
    }
    let author = FeedAuthor {
        role: caller.role,
        coordinator: caller.coordinator.clone(),
    };
    match record::post(root, author, draft, store.now()) {
        Ok(post) => {
            let said = format!(
                "Posted {} ({}). To update it later, pass replaces: \"{}\".",
                post.id,
                post.status.as_str(),
                post.id
            );
            if let Some(runtime) = store.runtime() {
                runtime.feed_posted(record::FeedPost {
                    project: project.to_string(),
                    ..post
                });
            }
            ToolOutput::text(said)
        }
        Err(err) => ToolOutput::error(err.to_string()),
    }
}

fn project_root(store: &Store, s: &Snapshot, caller: &Caller) -> Option<PathBuf> {
    let project = caller.project_in(s)?;
    store.runtime()?.project_dir(&project)
}

/// The project's names for the three roles, from `.bellona/project.json`. Projects set up
/// before the name sets saved Bellona's old defaults (Orchestrator, Coordinator, Worker);
/// nobody picked those, so they read as the default names.
fn role_names(root: &Path) -> Option<[String; 3]> {
    let raw = std::fs::read_to_string(root.join(".bellona").join("project.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let roles = v.get("roles")?;
    let name = |key: &str| {
        roles
            .get(key)
            .and_then(|n| n.as_str())
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(String::from)
    };
    let names = [name("orchestrator")?, name("coordinator")?, name("worker")?];
    let old_defaults = ["Orchestrator", "Coordinator", "Worker"];
    (names != old_defaults).then_some(names)
}

fn feed_text(root: &Path, task: Option<&str>) -> ToolOutput {
    let posts = record::read_feed(root);
    let current = record::current(&posts);
    let shown: Vec<_> = current
        .into_iter()
        .filter(|p| task.is_none_or(|t| p.task == t))
        .collect();
    if shown.is_empty() {
        return ToolOutput::text("The feed is empty.");
    }
    let mut out = String::new();
    for p in shown {
        let by = p
            .author
            .coordinator
            .clone()
            .unwrap_or_else(|| p.author.role.as_str().to_string());
        let _ = writeln!(
            out,
            "- {} · task {} · {} · by {}: {}",
            p.id,
            p.task,
            p.status.as_str(),
            by,
            p.text
        );
    }
    ToolOutput::text(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use orchestrator_core::agent::tools;
    use orchestrator_core::model::{Coordinator, NeedAnswer, Project, UnixSecs};
    use orchestrator_core::runtime::{PauseScope, Runtime};
    use serde_json::json;

    use super::*;
    use crate::store::Clock;

    /// A runtime that only knows where the project lives.
    struct Folder(PathBuf);

    impl Runtime for Folder {
        fn answer(&self, _: &str, _: NeedAnswer, _: bool) -> anyhow::Result<()> {
            Ok(())
        }
        fn snooze(&self, _: &str, _: UnixSecs) -> anyhow::Result<()> {
            Ok(())
        }
        fn delegate(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn reopen(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn pause(&self, _: PauseScope) -> anyhow::Result<()> {
            Ok(())
        }
        fn resume(&self, _: PauseScope) -> anyhow::Result<()> {
            Ok(())
        }
        fn project_dir(&self, _: &str) -> Option<PathBuf> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn the_old_default_names_read_as_the_default() {
        let root = std::env::temp_dir().join(format!("bellona-ui-names-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".bellona")).unwrap();
        let write = |o: &str, c: &str, w: &str| {
            let roles = json!({ "roles": { "orchestrator": o, "coordinator": c, "worker": w } });
            std::fs::write(
                root.join(".bellona").join("project.json"),
                roles.to_string(),
            )
            .unwrap();
        };
        write("Orchestrator", "Coordinator", "Worker");
        assert_eq!(role_names(&root), None);
        write("Rex", "Legate", "Scout");
        assert_eq!(
            role_names(&root),
            Some(["Rex".into(), "Legate".into(), "Scout".into()])
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn coordinators_post_and_remember_and_everyone_reads_their_settings() {
        let root = std::env::temp_dir().join(format!("bellona-ui-record-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".bellona")).unwrap();
        std::fs::write(
            root.join(".bellona").join("project.json"),
            json!({ "roles": { "orchestrator": "King", "coordinator": "Knight", "worker": "Pawn" } })
                .to_string(),
        )
        .unwrap();
        let snapshot = Snapshot {
            projects: vec![Project {
                id: "acme".into(),
                name: "Acme".into(),
                ..Default::default()
            }],
            coordinators: vec![Coordinator {
                id: "sso".into(),
                title: "SSO".into(),
                project: "acme".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let store =
            Store::new(snapshot, Clock::Fixed(100)).with_runtime(Arc::new(Folder(root.clone())));
        let run = |caller: &Caller, name: &str, args: serde_json::Value| {
            let command = tools::parse(name, &args).unwrap().from_caller(caller);
            answer(&store, &command).expect("a role tool")
        };
        let mate = Caller::coordinator("sso");

        let posted = run(
            &mate,
            "post_feed",
            json!({ "task": "sso-login", "status": "building", "text": "Two workers are on it." }),
        );
        assert!(!posted.is_error, "{}", posted.text);
        let feed = run(&Caller::orchestrator(None), "read_feed", json!({}));
        assert!(
            feed.text
                .contains("task sso-login · building · by sso: Two workers are on it."),
            "{}",
            feed.text
        );
        let bot = Caller::worker("sso", "T1");
        assert!(
            run(
                &bot,
                "post_feed",
                json!({ "task": "x", "status": "done", "text": "y" })
            )
            .is_error
        );

        assert!(
            !run(
                &mate,
                "remember",
                json!({ "lesson": "New machines need gh auth setup-git." })
            )
            .is_error
        );
        let settings = run(&mate, "get_settings", json!({}));
        assert!(
            settings
                .text
                .contains("You are the Knight (Bellona's Mate) in project Acme"),
            "{}",
            settings.text
        );
        assert!(
            settings
                .text
                .ends_with("- New machines need gh auth setup-git. (sso)")
        );
        let captain = run(&Caller::orchestrator(None), "get_settings", json!({}));
        assert!(
            captain.text.contains("Lessons:\n- none yet"),
            "{}",
            captain.text
        );

        assert!(answer(&store, &orchestrator_core::agent::Command::ListNeeds).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
