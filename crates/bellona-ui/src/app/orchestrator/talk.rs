//! The conversation with the orchestrator. A question is answered at once from what
//! Bellona knows ([`talk::status_reply`]), then by the project's own agent, run once and
//! read-only on a briefing ([`talk::briefing`]); nothing is started. Tasks get a line
//! saying where they went, and each finished worker a line saying what it found.
//!
//! Lines live in `<project>/.bellona/talk.jsonl`, one JSON object each; a later line with
//! the same id (an answer replacing "thinking") wins when they're read back.

use std::collections::HashSet;
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use orchestrator_ui::orchestrator_core::talk;

use super::*;

/// The Captain or a Mate may start work, make Mates or ask the user before it replies.
pub(super) const CAPTAIN_TIMEOUT: Duration = Duration::from_secs(600);
/// Lines kept from the file.
const KEEP: usize = 200;

fn talk_file(root: &Path) -> PathBuf {
    root.join(".bellona").join("talk.jsonl")
}

/// Appends `lines` to the project's conversation file.
pub(super) fn save_lines(root: &Path, lines: &[TalkLine]) {
    let path = talk_file(root);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    for l in lines {
        if let Ok(json) = serde_json::to_string(l) {
            let _ = writeln!(f, "{json}");
        }
    }
}

/// The project's saved conversation, newest [`KEEP`] lines. A reply left "thinking" by a
/// quit Bellona reads as finished.
pub(super) fn load_lines(root: &Path) -> Vec<TalkLine> {
    let Ok(text) = std::fs::read_to_string(talk_file(root)) else {
        return Vec::new();
    };
    let mut lines: Vec<TalkLine> = Vec::new();
    for l in text
        .lines()
        .filter_map(|l| serde_json::from_str::<TalkLine>(l).ok())
    {
        match lines.iter_mut().find(|x| x.id == l.id) {
            Some(slot) => *slot = l,
            None => lines.push(l),
        }
    }
    for l in &mut lines {
        l.pending = false;
    }
    let skip = lines.len().saturating_sub(KEEP);
    lines.split_off(skip)
}

fn line(project: Option<&str>, from: TalkFrom, text: String, at: UnixSecs) -> TalkLine {
    TalkLine {
        id: format!("talk-{}", uuid::Uuid::new_v4().simple()),
        at,
        from,
        text,
        project: project.map(str::to_string),
        quest: None,
        worker: None,
        pending: false,
        asked: None,
        coordinator: None,
        tasks: Vec::new(),
    }
}

/// What the user wrote, as a line of the conversation.
pub(super) fn user_line(project: Option<&str>, text: &str, at: UnixSecs) -> TalkLine {
    line(project, TalkFrom::User, text.trim().to_string(), at)
}

/// Something the orchestrator says.
pub(super) fn orchestrator_line(project: Option<&str>, text: String, at: UnixSecs) -> TalkLine {
    line(project, TalkFrom::Orchestrator, text, at)
}

/// An agent's answer, without the noise some CLIs print around it.
fn clean_answer(stdout: &str) -> String {
    let text = stdout.trim();
    // `codex exec` may echo a transcript; its answer is what follows the last `codex` header.
    let text = text
        .rsplit_once("\ncodex\n")
        .map_or(text, |(_, answer)| answer)
        .trim();
    text.lines()
        .filter(|l| !l.starts_with("tokens used"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Whether a finished worker's worktree has anything to merge: uncommitted changes, or
/// commits its epic branch doesn't have. `None` when git can't tell. Remembered per
/// worker, since a finished worktree doesn't change on its own.
pub(super) fn has_changes(task: &str, worktree: &Path, base: &str) -> Option<bool> {
    static SEEN: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(known) = seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(task)
    {
        return Some(*known);
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(worktree)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let dirty = !git(&["status", "--porcelain"])?.is_empty();
    let changed = dirty || {
        let range = format!("{base}..HEAD");
        git(&["rev-list", "--count", &range])?.parse::<u64>().ok()? > 0
    };
    seen.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(task.to_string(), changed);
    Some(changed)
}

/// What the orchestrator reports for each worker of `project` that finished or failed:
/// one line per worker, with stable ids so a reload doesn't repeat it.
pub(super) fn finished_lines(
    s: &Snapshot,
    project: &str,
    unchanged: &HashSet<String>,
    discovered: &HashMap<String, Vec<ProposedTask>>,
    at: UnixSecs,
) -> Vec<TalkLine> {
    s.workers()
        .filter(|(c, w)| {
            c.project == project
                && matches!(w.status, WorkerStatus::Completed | WorkerStatus::Failed)
        })
        .map(|(c, w)| {
            let quest = w.quest.as_deref().and_then(|q| s.quest(q));
            let changed = !unchanged.contains(&w.slug);
            // Discovery's line lists what it found, ready to hand out.
            let found = discovered
                .get(&w.slug)
                .filter(|_| w.status == WorkerStatus::Completed);
            let text = match found {
                Some(tasks) => talk::discovery_line(&w.slug, tasks),
                None => talk::finished_line(c, w, quest, changed),
            };
            TalkLine {
                id: format!("done:{}:{}", c.id, w.slug),
                at: w.last_activity_at.unwrap_or(at),
                from: TalkFrom::Orchestrator,
                text,
                project: Some(project.to_string()),
                quest: w.quest.clone(),
                worker: Some((c.id.clone(), w.slug.clone())),
                pending: false,
                asked: None,
                coordinator: None,
                tasks: found.cloned().unwrap_or_default(),
            }
        })
        .collect()
}

/// Keeps what was said before a reload: lines the reload didn't bring back (answers
/// still being written, lines from projects that failed to load).
pub(super) fn carry_talk(prev: &Snapshot, next: &mut Snapshot) {
    for o in &prev.talk {
        match next.talk.iter_mut().find(|n| n.id == o.id) {
            // Still being answered: what's on screen is newer than the file.
            Some(n) if o.pending => *n = o.clone(),
            Some(_) => {}
            None => next.talk.push(o.clone()),
        }
    }
    next.talk.sort_by_key(|l| l.at);
}

/// Who a one-shot agent is: one of Bellona's own agents, with its role's tools.
pub(super) type ToolScope = orchestrator_ui::orchestrator_core::agent::Caller;

/// Bellona's MCP server for a one-shot agent, scoped on the bridge to its role (`--scope
/// captain --project …`), so it lists and runs only that role's tools:
/// Claude Code gets it through `--mcp-config` with just those tools allowed, Codex
/// through `-c`. Other agents work from the prompt's text. Nothing when the project's
/// socket isn't up.
fn bellona_tools(argv: &mut Vec<String>, exe: &Path, socket: &Path, caller: &ToolScope) {
    if !socket.exists() || argv.len() < 2 {
        return;
    }
    let mut bridge = vec![
        "--mcp-bridge".to_string(),
        socket.display().to_string(),
        "--as".into(),
    ];
    bridge.extend([
        caller.role.name().to_string(),
        "--scope".into(),
        caller.role.as_str().into(),
    ]);
    if let Some(p) = &caller.project {
        bridge.extend(["--project".into(), p.clone()]);
    }
    if let Some(c) = &caller.coordinator {
        bridge.extend(["--coordinator".into(), c.clone()]);
    }
    let tools: &[&str] = caller.role.tools();
    let program = Path::new(&argv[0])
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let prompt = argv.pop().unwrap_or_default();
    match program.as_str() {
        "claude" => {
            let config = serde_json::json!({ "mcpServers": { "bellona": {
                "type": "stdio", "command": exe, "args": bridge,
            }}});
            let allowed: Vec<String> = tools.iter().map(|t| format!("mcp__bellona__{t}")).collect();
            // Both take several values; with `=` each takes just this one, so the
            // prompt after them stays the prompt and isn't read as another tool.
            argv.extend([
                format!("--mcp-config={config}"),
                format!("--allowedTools={}", allowed.join(",")),
            ]);
        }
        "codex" => {
            let quoted = |s: &str| serde_json::Value::String(s.into()).to_string();
            let args: Vec<String> = bridge.iter().map(|a| quoted(a)).collect();
            argv.extend([
                "-c".into(),
                format!(
                    "mcp_servers.bellona.command={}",
                    quoted(&exe.display().to_string())
                ),
                "-c".into(),
                format!("mcp_servers.bellona.args=[{}]", args.join(",")),
            ]);
        }
        _ => {}
    }
    argv.push(prompt);
}

/// What runs one of Bellona's one-shot agents (the Captain, a Mate, an answer): the
/// agent and its settings, in the project's folder. Kept, it builds the command later
/// (when a Bot ends) without the runtime.
#[derive(Clone)]
pub(super) struct AgentSpec {
    pub(super) options: chat_ui::chat_core::AgentOptions,
    pub(super) root: PathBuf,
}

impl AgentSpec {
    /// The command that runs it once on `prompt`, held to `mode`, with Bellona's tools
    /// for `scope`.
    pub(super) fn command(
        &self,
        prompt: &str,
        mode: bellona_core::ApprovalMode,
        scope: &ToolScope,
    ) -> Option<Command> {
        let options = &self.options;
        let program = options
            .program
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "claude".into());
        let bin = onboarding_core::path::which(&program)
            .map(|p| p.display().to_string())
            .unwrap_or(program);
        let mut argv = bellona_core::agent_command(&bin, prompt, mode).ok()?;
        if let Ok(exe) = std::env::current_exe() {
            bellona_tools(
                &mut argv,
                &exe,
                &crate::app::mcp::socket_path(&self.root),
                scope,
            );
        }
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .current_dir(&self.root)
            .env("PATH", onboarding_core::path::agent_path())
            .stdin(Stdio::null());
        for (k, v) in &options.env {
            cmd.env(k, v);
        }
        Some(cmd)
    }
}

/// Runs `command` (a one-shot agent) on a thread of its own, says what it answered in
/// place of `answer`'s placeholder (after `heading` when there is one), saves under
/// `root`, and calls `done`.
pub(super) fn run_turn_then(
    command: Command,
    timeout: Duration,
    mut answer: TalkLine,
    heading: Option<String>,
    root: Option<PathBuf>,
    events: UnboundedSender<Vec<Event>>,
    done: impl FnOnce() + Send + 'static,
) {
    std::thread::spawn(move || {
        let out = onboarding_core::process::run(
            command,
            timeout,
            &onboarding_core::process::Cancel::new(),
            |_| {},
        );
        match out {
            Ok(o)
                if matches!(
                    o.end,
                    onboarding_core::process::RunEnd::Exited { code: Some(0) }
                ) =>
            {
                let said = clean_answer(&o.stdout);
                if !said.is_empty() {
                    answer.text = said;
                }
            }
            Ok(o) => {
                let why = match o.end {
                    onboarding_core::process::RunEnd::TimedOut => "took too long".to_string(),
                    _ => o
                        .stderr
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("stopped")
                        .to_string(),
                };
                answer
                    .text
                    .push_str(&format!("\n\n(The agent couldn't add more: {why}.)"));
            }
            Err(e) => answer
                .text
                .push_str(&format!("\n\n(The agent couldn't start: {e}.)")),
        }
        if let Some(h) = heading {
            answer.text = format!("{h}\n\n{}", answer.text);
        }
        answer.pending = false;
        if let Some(root) = root {
            save_lines(&root, std::slice::from_ref(&answer));
        }
        let _ = events.send(vec![Event::Said(Box::new(answer))]);
        done();
    });
}

impl CoreRuntime {
    /// Says `lines` in the conversation and saves them with `project`'s.
    pub(super) fn say(&self, project: Option<&str>, lines: Vec<TalkLine>) {
        if let Some(root) =
            project.and_then(|p| self.index().projects.get(p).map(|p| p.root.clone()))
        {
            save_lines(&root, &lines);
        }
        self.send(lines.into_iter().map(|l| Event::Said(Box::new(l))));
    }

    /// Which agent runs once for `coordinator` (its workers' agent), else for `project`
    /// (its default agent), and where.
    pub(super) fn agent_spec(&self, project: &str, coordinator: Option<&str>) -> Option<AgentSpec> {
        let planned = coordinator
            .and_then(|c| self.plan_worker(project, c).ok())
            .map(|plan| plan.options);
        let ix = self.index();
        let p = ix.projects.get(project)?;
        let default = || {
            p.account
                .as_ref()
                .and_then(|(id, _)| ix.accounts.get(id))
                .and_then(|a| a.run.as_ref().ok())
                .cloned()
        };
        Some(AgentSpec {
            options: planned.or_else(default)?,
            root: p.root.clone(),
        })
    }

    /// Answers a question: at once from the snapshot, then from the project's agent.
    /// Answers a question, the orchestrator's or (in its chat) `coordinator`'s: at once
    /// from the snapshot, then from an agent.
    pub(super) fn ask_question(
        &self,
        request: DispatchRequest,
        coordinator: Option<&str>,
    ) -> anyhow::Result<()> {
        let text = request.text.trim().to_string();
        if text.is_empty() {
            bail!("Ask something first.");
        }
        let project = match coordinator {
            Some(c) => Some(
                self.index()
                    .project_of(c)
                    .ok_or_else(|| anyhow!("No coordinator {c}."))?,
            ),
            None => self.pick_project(&text),
        };
        let at = now();
        let (first, fallback) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let own = coordinator.and_then(|c| s.coordinator(c));
            // What to say at once: a note while an agent answers; with no agent, what
            // Bellona knows.
            let (first, fallback) = match own {
                Some(c) => {
                    let r = talk::coordinator_reply(&s, c, &text);
                    (r.clone(), r)
                }
                None => (
                    talk::first_reply(&s, project.as_deref(), &text),
                    talk::status_reply(&s, project.as_deref(), &text),
                ),
            };
            (first, fallback)
        };
        // A message to the orchestrator goes to the Captain, which decides what it means
        // and acts with its tools; one in a Mate's chat goes to that Mate.
        let prepared = match (project.as_deref(), coordinator) {
            (Some(p), None) => {
                self.keep_picks(p, &request.picks);
                let full_prompt = self.captain_prompt(Some(p), &text, &request.picks);
                let delta_prompt = self.captain_delta_prompt(Some(p), &text, &request.picks);
                let captain = orchestrator_ui::orchestrator_core::agent::Caller::orchestrator(
                    Some(p.to_string()),
                );
                self.agent_spec(p, None).and_then(|spec| {
                    let fallback = spec.command(
                        &full_prompt,
                        bellona_core::ApprovalMode::AskOnWriteShell,
                        &captain,
                    );
                    (fallback.is_some() || self.tokio.is_some()).then_some((
                        p.to_string(),
                        None,
                        spec,
                        captain,
                        delta_prompt,
                        full_prompt,
                        fallback,
                    ))
                })
            }
            // A message in a Mate's chat goes to that Mate, which acts with its tools.
            (Some(p), Some(c)) => self.mate_spec(p, c).and_then(|mspec| {
                let full_prompt = self.mate_prompt(c, &text);
                let delta_prompt = self.mate_delta_prompt(c, &text);
                let fallback = mspec.command(&full_prompt);
                (fallback.is_some() || self.tokio.is_some()).then_some((
                    p.to_string(),
                    Some(c.to_string()),
                    mspec.agent,
                    mspec.caller,
                    delta_prompt,
                    full_prompt,
                    fallback,
                ))
            }),
            (None, _) => None,
        };
        let (reply, quest) = if prepared.is_some() { first } else { fallback };
        // The newest worker on the quest it's about, for "Open its chat".
        let worker = quest.as_deref().and_then(|q| {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.workers()
                .filter(|(_, w)| w.quest.as_deref() == Some(q))
                .max_by_key(|(_, w)| w.last_activity_at)
                .map(|(c, w)| (c.id.clone(), w.slug.clone()))
        });
        let mut asked = user_line(project.as_deref(), &text, at);
        let mut answer = orchestrator_line(project.as_deref(), reply, at);
        answer.quest = quest;
        answer.worker = worker;
        answer.asked = Some(text);
        asked.coordinator = coordinator.map(str::to_string);
        answer.coordinator = coordinator.map(str::to_string);
        answer.pending = prepared.is_some();
        self.say(project.as_deref(), vec![asked, answer.clone()]);
        let Some((proj, coord, spec, caller, delta_prompt, full_prompt, fallback)) = prepared
        else {
            return Ok(());
        };
        // Roll-ups wait while the user's message to the Captain is answered.
        let busy: Box<dyn FnOnce() + Send> = match coord.as_deref() {
            None => Box::new(self.captain_busy(&proj)),
            Some(_) => Box::new(|| {}),
        };
        self.sessions.run(
            self.tokio,
            super::sessions::TurnRequest {
                project: proj,
                coordinator: coord,
                root: spec.root,
                options: spec.options,
                caller,
                delta_prompt,
                full_prompt,
                fallback,
                urgent: true,
                answer,
                heading: None,
                events: self.events.clone(),
                done: busy,
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_shot_agents_get_their_roles_tools() {
        let dir = std::env::temp_dir().join(format!("bellona-ro-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("mcp.sock");
        let exe = Path::new("/Applications/Bellona.app/bellona-ui");
        // The Captain: its role's tools, and who it is, on the bridge.
        let captain =
            orchestrator_ui::orchestrator_core::agent::Caller::orchestrator(Some("acme".into()));
        let mut none = vec!["claude".to_string(), "-p".into(), "hi".into()];
        bellona_tools(&mut none, exe, &socket, &captain);
        assert_eq!(none.len(), 3, "no socket, no tools");
        std::fs::write(&socket, "").unwrap();
        let mut codex = vec!["codex".to_string(), "exec".into(), "hi".into()];
        bellona_tools(&mut codex, exe, &socket, &captain);
        assert!(
            codex
                .iter()
                .any(|a| a.starts_with("mcp_servers.bellona.args=[") && a.contains("\"captain\""))
        );
        let mut agy = vec!["agy".to_string(), "-p".into(), "hi".into()];
        bellona_tools(&mut agy, exe, &socket, &captain);
        assert_eq!(agy.len(), 3);
        let mut claude = vec!["/bin/claude".to_string(), "-p".into(), "hi".into()];
        bellona_tools(&mut claude, exe, &socket, &captain);
        assert_eq!(claude.last().map(String::as_str), Some("hi"));
        let allowed = claude
            .iter()
            .find_map(|a| a.strip_prefix("--allowedTools="))
            .unwrap();
        assert!(allowed.contains("mcp__bellona__start_task"));
        assert!(allowed.contains("mcp__bellona__create_mate"));
        // One value each, so the prompt after them isn't taken as another tool.
        assert!(
            !claude
                .iter()
                .any(|a| a == "--allowedTools" || a == "--mcp-config")
        );
        let config = claude
            .iter()
            .find_map(|a| a.strip_prefix("--mcp-config="))
            .unwrap();
        assert!(
            config.contains(r#""--scope","captain","--project","acme""#),
            "{config}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn saved_lines_read_back_with_the_latest_of_each() {
        let dir = std::env::temp_dir().join(format!("bellona-talk-{}", uuid::Uuid::new_v4()));
        let mut a = orchestrator_line(Some("p"), "thinking".into(), 1);
        a.pending = true;
        save_lines(&dir, &[user_line(Some("p"), "status?", 0), a.clone()]);
        a.text = "Done.".into();
        a.pending = false;
        save_lines(&dir, &[a]);
        let lines = load_lines(&dir);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].text, "Done.");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_question_is_answered_and_starts_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("bellona-ask-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        // A stand-in agent: answers whatever it's asked.
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\necho 'Nothing has run yet.'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions {
                program: Some(fake),
                ..Default::default()
            }),
        };
        let (s, ix) = load(&[project], &[agent], 50);
        let shared = Arc::new(RwLock::new(s));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
        rt.ask(DispatchRequest {
            text: "what's going on?".into(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        })
        .unwrap();
        {
            let s = shared.read().unwrap();
            assert!(s.quests.is_empty(), "a question starts no work");
            assert_eq!(s.talk.len(), 2);
            assert_eq!(s.talk[0].from, TalkFrom::User);
            assert!(s.talk[1].pending);
            assert!(s.talk[1].text.contains("Nothing is going on yet"));
        }
        // The agent's answer replaces the first one.
        let events = rx.blocking_recv().unwrap();
        let Some(Event::Said(answer)) = events.into_iter().next() else {
            panic!("expected an answer");
        };
        assert!(!answer.pending);
        assert_eq!(answer.text, "Nothing has run yet.");
        assert_eq!(
            load_lines(&dir).last().unwrap().text,
            "Nothing has run yet."
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_coordinator_answers_in_its_own_chat() {
        let dir = std::env::temp_dir().join(format!("bellona-coord-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            ..Default::default()
        };
        // No agent: the answer from what Bellona knows is the whole answer.
        let (s, ix) = load(&[project], &[], 50);
        let shared = Arc::new(RwLock::new(s));
        let rt = CoreRuntime::new(
            shared.clone(),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            None,
        );
        rt.ask_coordinator(
            "api",
            DispatchRequest {
                text: "what are you working on?".into(),
                attachments: Vec::new(),
                source_kind: SourceKind::Text,
                picks: Default::default(),
            },
        )
        .unwrap();
        let s = shared.read().unwrap();
        assert_eq!(s.talk.len(), 2);
        assert!(
            s.talk
                .iter()
                .all(|l| l.coordinator.as_deref() == Some("api"))
        );
        assert!(!s.talk[1].pending);
        assert!(
            s.talk[1]
                .text
                .starts_with("I'm api and I look after api/**")
        );
        // Not in the orchestrator's conversation.
        assert!(!s.talk.iter().any(|l| talk::in_chat(l, None)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn codex_noise_is_trimmed() {
        assert_eq!(
            clean_answer("[ts] OpenAI Codex\nuser\nq\ncodex\nIt's already fixed.\ntokens used: 12"),
            "It's already fixed."
        );
        assert_eq!(clean_answer("  Plain answer.\n"), "Plain answer.");
    }
}
