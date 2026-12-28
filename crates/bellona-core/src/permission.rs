//! The permission gate for background workers, whatever agent runs them.
//!
//! An agent asks before it runs a tool its own mode doesn't allow. The worker's backend
//! hands each ask to [`PermissionGate::decide`], with the tool's canonical name (`Read`,
//! `Edit`, `Write`, `Bash`, …) and input. The gate checks it against the worker's approval
//! mode ([`evaluate_tool_policy`]). When the mode asks, the request becomes a pending tool
//! approval in the project's state store, which the Command Center shows in the Inbox,
//! and the gate waits until it's answered there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;

use crate::gates::{ApprovalMode, RoleApprovalPolicy, ToolCheckOutcome, evaluate_tool_policy};
use crate::state::StateStore;

/// What the gate answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Refused, with a message for the agent.
    Deny(String),
}

/// What a tool call does, as the approval policy sees it: `read`, `write` or `shell`,
/// and its target (a path relative to the worktree, or a command). Anything it doesn't
/// know counts as `shell`, so it's asked about.
pub fn classify(tool: &str, input: &Value, worktree: &Path) -> (&'static str, String) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let path = |key: &str| {
        let p = Path::new(text(key));
        p.strip_prefix(worktree).unwrap_or(p).display().to_string()
    };
    match tool {
        "Read" | "Glob" | "Grep" | "LS" | "TodoWrite" | "WebSearch" => ("read", path("file_path")),
        "Edit" | "MultiEdit" | "Write" => ("write", path("file_path")),
        "NotebookEdit" => ("write", path("notebook_path")),
        "Bash" => ("shell", text("command").to_string()),
        other => match bellona_tool(other) {
            Some(name) => classify_bellona(name, input),
            None => ("shell", format!("{other} {input}")),
        },
    }
}

/// The name of one of Bellona's own MCP tools: `mcp__bellona__navigate` (how Claude Code
/// names them) or the bare name.
fn bellona_tool(tool: &str) -> Option<&str> {
    let name = match tool.strip_prefix("mcp__") {
        Some(rest) => rest.strip_prefix("bellona__")?,
        None => tool,
    };
    (name.starts_with("bellona_")
        || BROWSER_READS.contains(&name)
        || BROWSER_ACTS.contains(&name)
        || COMMAND_CENTER.contains(&name))
    .then_some(name)
}

/// The Command Center's tools a worker can get (setup workers get the ones that change
/// Bellona's setup). They act through Bellona, which asks the user where it should (adding
/// a machine), never on the worktree's files, so a coordinator's protected paths don't
/// apply to them.
const COMMAND_CENTER: &[&str] = &[
    "list_needs",
    "quest_status",
    "mate_brief",
    "list_mates",
    "list_environments",
    "create_mate",
    "add_environment",
    "get_settings",
    "post_feed",
    "read_feed",
    "submit_plan",
    "propose_plan",
    // Their older names.
    "coordinator_brief",
    "list_coordinators",
    "create_coordinator",
];

/// Browser tools that only look, or move around without acting on a page.
const BROWSER_READS: &[&str] = &[
    "list_tabs",
    "read_page",
    "get_text",
    "wait_for",
    "screenshot",
    "new_tab",
    "navigate",
    "scroll",
    "select_tab",
];

/// Browser tools that act on a live page, signed in as the user: these ask unless the
/// mode allows them.
const BROWSER_ACTS: &[&str] = &["click", "type", "press_key", "close_tab", "evaluate"];

fn classify_bellona(name: &str, input: &Value) -> (&'static str, String) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let short = |s: &str| {
        let mut out: String = s.chars().take(60).collect();
        if s.chars().count() > 60 {
            out.push('…');
        }
        out
    };
    // Bellona's reporting tools only record things for the user.
    if name.starts_with("bellona_")
        || BROWSER_READS.contains(&name)
        || COMMAND_CENTER.contains(&name)
    {
        let target = match name {
            "navigate" | "new_tab" => text("url").to_string(),
            _ => name.to_string(),
        };
        return ("read", target);
    }
    let target = match name {
        "click" => format!("click {}", text("ref")),
        "type" => format!("type \"{}\" into {}", short(text("text")), text("ref")),
        "press_key" => format!("press {}", text("key")),
        "close_tab" => match input.get("tab_id") {
            Some(tab) => format!("close tab {tab}"),
            None => "close the front tab".to_string(),
        },
        "evaluate" => format!("run JavaScript: {}", short(text("script"))),
        other => other.to_string(),
    };
    ("browser", target)
}

/// One worker's gate.
pub struct PermissionGate {
    pub store: StateStore,
    pub task_id: String,
    pub domain: String,
    /// The worker's domain globs: writes inside them are in scope.
    pub globs: Vec<String>,
    /// Globs it may never write, whatever the mode: refused without asking.
    pub protected: Vec<String>,
    pub mode: ApprovalMode,
    pub worktree: PathBuf,
    /// How often to look for an answer while one is pending.
    pub poll: Duration,
}

impl PermissionGate {
    /// The gate for a worker of the project whose state store is `store`.
    pub fn open(
        store: &Path,
        task_id: &str,
        domain: &str,
        globs: Vec<String>,
        mode: ApprovalMode,
        worktree: &Path,
    ) -> Result<Self> {
        Ok(Self {
            store: StateStore::open(store)?,
            task_id: task_id.into(),
            domain: domain.into(),
            globs,
            protected: Vec::new(),
            mode,
            worktree: worktree.into(),
            poll: Duration::from_millis(500),
        })
    }

    /// Whether `path` (relative to the worktree) is one it may never write.
    pub fn is_protected(&self, path: &str) -> bool {
        let globs: Vec<&str> = self.protected.iter().map(String::as_str).collect();
        !globs.is_empty()
            && crate::sandbox::GlobGate::new(&globs, &[]).is_ok_and(|g| g.allows(path))
    }

    /// The protected path a shell `command` names where it could change it, if any: as a
    /// redirect's target, or anywhere in a command that doesn't only read (`cat`, `grep`,
    /// `git diff`, `sed` without `-i`, …). Best effort: a script that writes a protected
    /// file without naming it gets through here, and the merge check catches it.
    pub fn shell_touches_protected(&self, command: &str) -> Option<String> {
        if self.protected.is_empty() {
            return None;
        }
        let worktree = self.worktree.display().to_string();
        let named = |token: &str, folders: bool| {
            let t = token.rsplit_once('=').map_or(token, |(_, v)| v);
            let t = t.strip_prefix(worktree.as_str()).unwrap_or(t);
            let t = t.trim_start_matches('/').trim_start_matches("./");
            let t = t.trim_end_matches('/');
            // For commands that move or delete folders, one that holds protected files
            // counts too (`rm -rf api`, but not `cargo test -p api`).
            let holds = |g: &String| {
                let fixed = g.split(['*', '?', '[', '{']).next().unwrap_or_default();
                fixed.starts_with(&format!("{t}/"))
            };
            (!t.is_empty()
                && (self.is_protected(t)
                    || folders
                        && (self.is_protected(&format!("{t}/x"))
                            || self.protected.iter().any(holds))))
            .then(|| t.to_string())
        };
        shell_hit(command, &named, 0)
    }

    /// Allowed by the mode, refused by it, or what the user answered in the Inbox. Blocks
    /// while the answer is pending; call it off the async runtime.
    pub fn decide(&self, tool: &str, input: &Value) -> Decision {
        self.decide_with(tool, input, |_, _| {})
    }

    /// [`decide`](Self::decide), calling `on_wait` with what it asks (`shell`, the command)
    /// when the answer has to come from the user in the Inbox.
    pub fn decide_with(
        &self,
        tool: &str,
        input: &Value,
        on_wait: impl FnOnce(&str, &str),
    ) -> Decision {
        let (kind, target) = classify(tool, input, &self.worktree);
        if kind == "write" && self.is_protected(&target) {
            return Decision::Deny(format!(
                "`{target}` is protected in this project: workers never change it. Leave it as \
                 it is, and say in your summary what should change there and why."
            ));
        }
        if kind == "shell"
            && let Some(path) = self.shell_touches_protected(&target)
        {
            return Decision::Deny(format!(
                "This command could change `{path}`, which is protected in this project: \
                 workers never change it. Reading it is fine; leave it as it is, and say in \
                 your summary what should change there and why."
            ));
        }
        let policy = RoleApprovalPolicy {
            project_mode: self.mode,
            ..Default::default()
        };
        let outcome = evaluate_tool_policy(
            &self.store,
            &policy,
            "worker",
            &self.task_id,
            &self.domain,
            &self.globs,
            kind,
            &target,
        );
        let rec = match outcome {
            Ok(ToolCheckOutcome::Allowed) => return Decision::Allow,
            Ok(ToolCheckOutcome::DeniedReadOnly(why)) => return Decision::Deny(why),
            Ok(ToolCheckOutcome::PendingPrompt(rec)) => rec,
            Err(e) => return Decision::Deny(format!("Bellona couldn't check: {e}")),
        };
        let _ = self
            .store
            .update_worker_status(&self.task_id, "waiting_approval", false);
        on_wait(kind, &target);
        let decision = loop {
            match self.store.tool_approval_status(&rec.approval_id) {
                Ok(Some(s)) if s == "pending" => std::thread::sleep(self.poll),
                Ok(Some(s)) if s.starts_with("allow") => break Decision::Allow,
                Ok(_) => {
                    break Decision::Deny(format!(
                        "The user declined {kind} `{target}` in Bellona. Don't retry it; find \
                         another way or say what you need."
                    ));
                }
                Err(e) => break Decision::Deny(format!("Bellona couldn't check: {e}")),
            }
        };
        // Answered either way: the worker goes on.
        let _ = self
            .store
            .update_worker_status(&self.task_id, "running", false);
        decision
    }
}

/// Commands that only read the paths they're given.
const READS: &[&str] = &[
    "cat",
    "less",
    "more",
    "head",
    "tail",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "ack",
    "ls",
    "tree",
    "wc",
    "diff",
    "cmp",
    "stat",
    "file",
    "du",
    "bat",
    "jq",
    "yq",
    "sort",
    "uniq",
    "cut",
    "nl",
    "od",
    "xxd",
    "hexdump",
    "md5",
    "md5sum",
    "shasum",
    "sha256sum",
    "echo",
    "printf",
    "test",
    "[",
    "true",
    "false",
    "cd",
    "pwd",
    "which",
    "type",
    "realpath",
    "readlink",
    "basename",
    "dirname",
];
/// Commands that move, copy over or delete whole folders.
const MOVES: &[&str] = &[
    "rm", "rmdir", "mv", "cp", "rsync", "chmod", "chown", "shred", "unlink", "ln", "install",
    "tar", "unzip", "ditto",
];
/// `git` subcommands that only read.
const GIT_READS: &[&str] = &[
    "diff",
    "log",
    "show",
    "blame",
    "status",
    "ls-files",
    "grep",
    "rev-parse",
    "cat-file",
];

/// A shell command cut into segments of words (quotes removed) at `;`, `|`, `&`,
/// newlines, parentheses and backticks, with the targets of its `>` redirects.
fn shell_words(command: &str) -> (Vec<Vec<String>>, Vec<String>) {
    let (mut segments, mut redirects) = (vec![Vec::new()], Vec::new());
    let (mut word, mut quote, mut redirect) = (String::new(), None::<char>, false);
    let mut chars = command.chars().peekable();
    let mut end_word = |word: &mut String, redirect: &mut bool, segments: &mut Vec<Vec<String>>| {
        if !word.is_empty() {
            let w = std::mem::take(word);
            if *redirect {
                redirects.push(w);
                *redirect = false;
            } else if let Some(last) = segments.last_mut() {
                last.push(w);
            }
        }
    };
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => word.extend(chars.next()),
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, '\\') => word.extend(chars.next()),
            (None, '>') => {
                end_word(&mut word, &mut redirect, &mut segments);
                if chars.peek() == Some(&'>') {
                    chars.next();
                }
                // `>&2` duplicates a descriptor: no file.
                if chars.peek() == Some(&'&') {
                    chars.next();
                    while chars
                        .peek()
                        .is_some_and(|c| c.is_ascii_digit() || *c == '-')
                    {
                        chars.next();
                    }
                } else {
                    redirect = true;
                }
            }
            (None, c) if c.is_whitespace() && c != '\n' => {
                end_word(&mut word, &mut redirect, &mut segments);
            }
            (None, ';' | '|' | '&' | '\n' | '(' | ')' | '`' | '<') => {
                end_word(&mut word, &mut redirect, &mut segments);
                if c != '<' {
                    segments.push(Vec::new());
                }
            }
            (None, '$') if chars.peek() == Some(&'(') => {}
            (None, c) => word.push(c),
        }
    }
    end_word(&mut word, &mut redirect, &mut segments);
    segments.retain(|s| !s.is_empty());
    (segments, redirects)
}

/// The first path `named` recognizes where `command` could change it.
fn shell_hit(
    command: &str,
    named: &dyn Fn(&str, bool) -> Option<String>,
    depth: u8,
) -> Option<String> {
    let (segments, redirects) = shell_words(command);
    if let Some(hit) = redirects.iter().find_map(|r| named(r, false)) {
        return Some(hit);
    }
    for words in &segments {
        // Past assignments and wrappers to the command itself.
        let mut rest = words
            .iter()
            .map(String::as_str)
            .skip_while(|w| {
                w.contains('=') && !w.starts_with('-')
                    || matches!(*w, "sudo" | "env" | "command" | "time" | "nohup" | "exec")
            })
            .peekable();
        let Some(verb) = rest.next() else { continue };
        let verb = verb.rsplit('/').next().unwrap_or(verb);
        let args: Vec<&str> = rest.collect();
        // A command run by a shell is checked as its own command line.
        if matches!(verb, "sh" | "bash" | "zsh" | "eval") && depth < 3 {
            let inner = match verb {
                "eval" => args.join(" "),
                _ => args
                    .iter()
                    .skip_while(|a| {
                        !(a.starts_with('-') && !a.starts_with("--") && a.contains('c'))
                    })
                    .nth(1)
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
            };
            if let Some(hit) = shell_hit(&inner, named, depth + 1) {
                return Some(hit);
            }
        }
        let reads = READS.contains(&verb)
            || (verb == "sed"
                && !args
                    .iter()
                    .any(|a| a.starts_with("-i") || *a == "--in-place"))
            || (verb == "find"
                && !args.iter().any(|a| {
                    matches!(*a, "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir")
                        || a.starts_with("-fprint")
                }))
            || (verb == "git"
                && args
                    .iter()
                    .find(|a| !a.starts_with('-'))
                    .is_some_and(|sub| GIT_READS.contains(sub)));
        // `tee` writes to every file it's given.
        if reads && verb != "tee" {
            continue;
        }
        let folders = MOVES.contains(&verb)
            || verb == "find"
            || (verb == "git"
                && args
                    .iter()
                    .find(|a| !a.starts_with('-'))
                    .is_some_and(|sub| matches!(*sub, "rm" | "mv" | "clean")));
        if let Some(hit) = args.iter().find_map(|a| named(a, folders)) {
            return Some(hit);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::WorkerRecord;
    use serde_json::json;
    use std::sync::Arc;

    fn gate(dir: &Path, mode: ApprovalMode) -> PermissionGate {
        let mut g = PermissionGate::open(
            &dir.join("bellona.db"),
            "t1",
            "api",
            vec!["api/**".into()],
            mode,
            Path::new("/wt/t1"),
        )
        .unwrap();
        g.poll = Duration::from_millis(20);
        g
    }

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bellona-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tool_calls_are_read_write_or_shell() {
        let wt = Path::new("/wt/t1");
        assert_eq!(
            classify("Edit", &json!({"file_path": "/wt/t1/api/a.rs"}), wt),
            ("write", "api/a.rs".into())
        );
        assert_eq!(
            classify("Bash", &json!({"command": "cargo test"}), wt),
            ("shell", "cargo test".into())
        );
        assert_eq!(classify("Read", &json!({"file_path": "/x"}), wt).0, "read");
        assert_eq!(classify("WebFetch", &json!({"url": "u"}), wt).0, "shell");
        // Bellona's MCP tools: reporting and looking pass, acting on a page asks.
        assert_eq!(
            classify("mcp__bellona__bellona_heartbeat", &json!({}), wt).0,
            "read"
        );
        assert_eq!(
            classify(
                "mcp__bellona__navigate",
                &json!({"url": "http://localhost:3000"}),
                wt
            ),
            ("read", "http://localhost:3000".to_string())
        );
        assert_eq!(
            classify("mcp__bellona__click", &json!({"ref": "e12"}), wt),
            ("browser", "click e12".to_string())
        );
        assert_eq!(
            classify("evaluate", &json!({"script": "1"}), wt).0,
            "browser"
        );
        // Another server's tool of the same name isn't Bellona's.
        assert_eq!(classify("mcp__other__navigate", &json!({}), wt).0, "shell");
        // The Command Center's tools act through Bellona, so even a worker kept off every
        // path can use them (a setup worker used to be refused all of them).
        assert_eq!(
            classify("mcp__bellona__list_mates", &json!({}), wt),
            ("read", "list_mates".to_string())
        );
        assert_eq!(
            classify("mcp__bellona__create_mate", &json!({"name": "sso"}), wt).0,
            "read"
        );
        let dir = temp();
        let mut g = gate(&dir, ApprovalMode::AskOnWriteShell);
        g.protected = vec!["**".into()];
        assert_eq!(
            g.decide("mcp__bellona__list_environments", &json!({})),
            Decision::Allow
        );
        assert!(matches!(
            g.decide("Edit", &json!({"file_path": "src/a.rs"})),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn a_pending_ask_waits_for_the_inbox_answer() {
        let dir = temp();
        let g = Arc::new(gate(&dir, ApprovalMode::AskOnWriteShell));
        g.store
            .upsert_worker(&WorkerRecord {
                task_id: "t1".into(),
                epic_id: "e1".into(),
                coordinator_id: "api".into(),
                code: "w1".into(),
                title: "w".into(),
                backend: "claude".into(),
                model: "default".into(),
                worktree_path: "/wt/t1".into(),
                status: "running".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
        assert_eq!(
            g.decide("Read", &json!({"file_path": "/wt/t1/api/a.rs"})),
            Decision::Allow
        );

        // The app answers from its own connection, as the Command Center does.
        let app = StateStore::open(dir.join("bellona.db")).unwrap();
        let next_pending = || loop {
            if let Some(p) = app.list_pending_tool_approvals().unwrap().pop() {
                break p;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let asking = {
            let g = g.clone();
            std::thread::spawn(move || g.decide("Bash", &json!({"command": "cargo test"})))
        };
        let pending = next_pending();
        assert_eq!(
            (pending.tool_kind.as_str(), pending.target.as_str()),
            ("shell", "cargo test")
        );
        assert_eq!(
            app.list_workers().unwrap().pop().unwrap().status,
            "waiting_approval"
        );
        app.resolve_tool_approval(&pending.approval_id, "allow_once", false)
            .unwrap();
        assert_eq!(asking.join().unwrap(), Decision::Allow);
        // Answered: back to running.
        assert_eq!(app.list_workers().unwrap().pop().unwrap().status, "running");

        let asking = {
            let g = g.clone();
            std::thread::spawn(move || g.decide("Write", &json!({"file_path": "/wt/t1/x"})))
        };
        let pending = next_pending();
        app.resolve_tool_approval(&pending.approval_id, "denied", false)
            .unwrap();
        assert!(matches!(asking.join().unwrap(), Decision::Deny(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn modes_decide_without_asking_where_they_can() {
        let dir = temp();
        let edit = json!({"file_path": "/wt/t1/api/a.rs"});
        let scoped = gate(&dir, ApprovalMode::ScopedAutoApprove);
        assert_eq!(scoped.decide("Edit", &edit), Decision::Allow);
        let full = gate(&dir, ApprovalMode::FullAccess);
        assert_eq!(
            full.decide("Bash", &json!({"command": "rm -rf x"})),
            Decision::Allow
        );
        let plan = gate(&dir, ApprovalMode::ReadOnlyPlan);
        assert!(matches!(plan.decide("Edit", &edit), Decision::Deny(_)));
        assert!(
            scoped
                .store
                .list_pending_tool_approvals()
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn protected_paths_are_refused_even_on_full_access() {
        let dir = temp();
        let mut full = gate(&dir, ApprovalMode::FullAccess);
        full.protected = vec!["api/migrations/**".into()];
        let migration = json!({"file_path": "/wt/t1/api/migrations/001.sql"});
        assert!(matches!(
            full.decide("Write", &migration),
            Decision::Deny(why) if why.contains("protected")
        ));
        // Reading it, or writing elsewhere, is as the mode says.
        assert_eq!(full.decide("Read", &migration), Decision::Allow);

        // Shell commands that could change it are refused; ones that only read it aren't.
        let bash = |c: &str| full.decide("Bash", &json!({ "command": c }));
        for changes in [
            "rm api/migrations/001.sql",
            "rm -rf api/migrations",
            "echo x >> api/migrations/001.sql",
            "cargo build && mv ./api/migrations/001.sql /tmp/",
            "sed -i '' 's/a/b/' /wt/t1/api/migrations/001.sql",
            "cat notes | tee api/migrations/002.sql",
            "bash -c \"truncate -s0 'api/migrations/001.sql'\"",
            "dd if=/dev/zero of=api/migrations/001.sql",
            "find api -name '*.sql' -delete",
        ] {
            assert!(
                matches!(bash(changes), Decision::Deny(why) if why.contains("protected")),
                "{changes}"
            );
        }
        for reads in [
            "cat api/migrations/001.sql",
            "grep -n users api/migrations/*.sql 2>&1 | head",
            "git diff -- api/migrations",
            "sed -n 1,20p api/migrations/001.sql > /tmp/out.txt",
            "find api/migrations -name '*.sql'",
            "cargo test 2>&1 >/dev/null",
            "rm api/a.rs",
            "cargo test -p api && npm --prefix api run build",
        ] {
            assert_eq!(bash(reads), Decision::Allow, "{reads}");
        }
        assert_eq!(
            full.decide("Edit", &json!({"file_path": "/wt/t1/api/a.rs"})),
            Decision::Allow
        );
        // An excluded folder is out of scope: scoped auto-approve asks instead.
        let mut scoped = gate(&dir, ApprovalMode::ScopedAutoApprove);
        scoped.globs = vec!["api/**".into(), "!api/vendor/**".into()];
        assert!(matches!(
            evaluate_tool_policy(
                &scoped.store,
                &RoleApprovalPolicy {
                    project_mode: ApprovalMode::ScopedAutoApprove,
                    ..Default::default()
                },
                "worker",
                "t1",
                "api",
                &scoped.globs,
                "write",
                "api/vendor/lib.rs",
            ),
            Ok(ToolCheckOutcome::PendingPrompt(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
