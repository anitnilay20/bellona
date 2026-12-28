//! Codex: `codex exec --json` for the first message, `codex exec --json resume <thread>`
//! for the next ones (the message goes on stdin). Its JSONL events become the chat's:
//! messages and reasoning as text and thinking, commands as `Bash` calls, file changes,
//! MCP calls, web searches and the to-do list as their tool cards.
//!
//! The events, as of codex-cli 0.177: `thread.started` (`thread_id`), `turn.started`,
//! `item.started` / `item.updated` / `item.completed` (an `item` with `id` and `type`:
//! `agent_message`, `reasoning`, `command_execution`, `file_change`, `mcp_tool_call`,
//! `web_search`, `todo_list`, `error`), `turn.completed` (`usage`), `turn.failed`
//! (`error.message`) and `error` (`message`).
//!
//! Slash commands: `/review` runs `codex exec review` (the uncommitted changes, `base
//! <branch>`, `commit <sha>` or custom instructions), and each skill Codex can see
//! (`SKILL.md` folders in the project's `.codex/skills` or `.agents/skills`,
//! `$CODEX_HOME/skills` and `~/.agents/skills`) is offered by name and sent as a
//! `$skill` mention.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use futures::channel::mpsc;
use serde_json::{Value, json};

use super::child::{self, Tail, Tx};
use super::cli::{Finish, TurnProtocol, Turns};
use super::event::{
    AgentEvent, Block, ImageData, NoticeKind, SlashCommand, TurnResult, Usage, UserBlock,
};
use super::{Agent, AgentOptions, Reply, Updates, skills, slash_command};

struct Codex {
    turns: Turns<CodexTurns>,
}

pub(super) struct CodexTurns {
    options: AgentOptions,
    /// The thread to continue.
    thread: Option<String>,
    turn: u64,
    started: Instant,
    end: Option<TurnResult>,
    /// Tool calls already shown (by our id).
    shown: HashSet<String>,
    last_error: Option<String>,
    /// The skills' names (`/name` is sent as `$name`).
    skills: HashSet<String>,
    /// This run is a review: its own thread, not the conversation's.
    reviewing: bool,
    /// Warnings already shown. Codex runs again for every turn and repeats its config
    /// warnings each time; each is shown once per conversation.
    warned: HashSet<String>,
}

pub(super) fn spawn(options: &AgentOptions) -> Result<(Arc<dyn Agent>, Updates)> {
    child::command(options, "codex")?;
    let (tx, rx) = mpsc::unbounded();
    let thread = options.resume.clone().filter(|r| !r.is_empty());
    child::started(&tx, options, thread.as_deref().unwrap_or(""));
    let mut turns = CodexTurns::new(options.clone(), thread);
    let commands = commands(options);
    turns.skills = commands.iter().skip(1).map(|c| c.name.clone()).collect();
    child::send(&tx, AgentEvent::Commands(commands));
    Ok((
        Arc::new(Codex {
            turns: Turns::new(options.display_name(), turns, tx),
        }),
        rx,
    ))
}

impl Agent for Codex {
    fn send_user(&self, text: &str, _images: &[ImageData]) -> Result<()> {
        self.turns.send(text)
    }

    fn interrupt(&self) -> Reply {
        self.turns.interrupt()
    }

    fn kill(&self) {
        self.turns.kill();
    }
}

impl CodexTurns {
    fn new(options: AgentOptions, thread: Option<String>) -> Self {
        Self {
            options,
            thread,
            turn: 0,
            started: Instant::now(),
            end: None,
            shown: HashSet::new(),
            warned: HashSet::new(),
            last_error: None,
            skills: HashSet::new(),
            reviewing: false,
        }
    }

    fn tool(&mut self, tx: &Tx, id: &str, name: &str, input: Value) {
        self.shown.insert(id.to_string());
        child::send(
            tx,
            AgentEvent::Message {
                message_id: id.to_string(),
                model: None,
                blocks: vec![Block::ToolUse {
                    id: id.to_string(),
                    name: name.to_string(),
                    input,
                }],
                parent: None,
                error: None,
            },
        );
    }

    fn result(&self, tx: &Tx, id: &str, content: String, is_error: bool) {
        child::send(
            tx,
            AgentEvent::UserMessage {
                blocks: vec![UserBlock::ToolResult {
                    tool_use_id: id.to_string(),
                    content,
                    is_error,
                    images: 0,
                }],
                parent: None,
                details: None,
                meta: false,
                uuid: None,
                replay: false,
            },
        );
    }

    fn text(&self, tx: &Tx, id: &str, block: Block) {
        child::send(
            tx,
            AgentEvent::Message {
                message_id: id.to_string(),
                model: None,
                blocks: vec![block],
                parent: None,
                error: None,
            },
        );
    }

    fn item(&mut self, tx: &Tx, phase: &str, item: &Value) {
        let s = |k: &str| {
            item.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        // Item ids start again in each run: one per turn.
        let id = format!("codex-{}-{}", self.turn, s("id"));
        let done = phase == "completed";
        let failed = s("status") == "failed";
        match s("type").as_str() {
            "agent_message" if done => self.text(tx, &id, Block::Text(s("text"))),
            "reasoning" if done => self.text(tx, &id, Block::Thinking(s("text"))),
            "command_execution" => {
                if !self.shown.contains(&id) || phase != "updated" {
                    let command = unwrap_shell(&s("command"));
                    self.tool(tx, &id, "Bash", json!({ "command": command }));
                }
                if done {
                    let code = item.get("exit_code").and_then(Value::as_i64);
                    self.result(
                        tx,
                        &id,
                        s("aggregated_output"),
                        failed || code.is_some_and(|c| c != 0),
                    );
                }
            }
            "file_change" => {
                let changes = item
                    .get("changes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (i, change) in changes.iter().enumerate() {
                    let cid = format!("{id}-{i}");
                    let path = change.get("path").and_then(Value::as_str).unwrap_or("");
                    let kind = change
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("update");
                    self.tool(
                        tx,
                        &cid,
                        "FileChange",
                        json!({ "file_path": path, "kind": kind }),
                    );
                    if done {
                        self.result(tx, &cid, String::new(), failed);
                    }
                }
            }
            "mcp_tool_call" => {
                let name = format!("mcp__{}__{}", s("server"), s("tool"));
                let input = item
                    .get("arguments")
                    .cloned()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                self.tool(tx, &id, &name, input);
                if done {
                    let error = item
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str);
                    let text = match error {
                        Some(e) => e.to_string(),
                        None => content_text(item.get("result").unwrap_or(&Value::Null)),
                    };
                    self.result(tx, &id, text, failed || error.is_some());
                }
            }
            "web_search" => {
                self.tool(tx, &id, "WebSearch", json!({ "query": s("query") }));
                if done {
                    self.result(tx, &id, String::new(), failed);
                }
            }
            "todo_list" => {
                let todos: Vec<Value> = item
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|t| {
                        let text = t.get("text").and_then(Value::as_str).unwrap_or("");
                        let completed = t.get("completed").and_then(Value::as_bool) == Some(true);
                        json!({
                            "content": text,
                            "activeForm": text,
                            "status": if completed { "completed" } else { "pending" },
                        })
                    })
                    .collect();
                let first = !self.shown.contains(&id);
                self.tool(tx, &id, "TodoWrite", json!({ "todos": todos }));
                if first {
                    self.result(tx, &id, String::new(), false);
                }
            }
            "error" => {
                let message = s("message");
                if self.warned.insert(message.clone()) {
                    child::notice(tx, NoticeKind::Warning, message);
                }
            }
            _ => {}
        }
    }
}

impl TurnProtocol for CodexTurns {
    fn command(&mut self, text: &str) -> Result<(Command, Option<String>)> {
        let mut command = child::command(&self.options, "codex")?;
        command.arg("exec");
        if let Some(model) = self
            .options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty() && *m != "default")
        {
            command.args(["--model", model]);
        }
        if let Some(effort) = self
            .options
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
        {
            command.args(["-c", &format!("model_reasoning_effort={effort}")]);
        }
        match self.options.permission_mode.as_deref() {
            Some("acceptEdits" | "auto") => {
                command.arg("--full-auto");
            }
            Some("bypassPermissions" | "dontAsk") => {
                command.arg("--dangerously-bypass-approvals-and-sandbox");
            }
            Some("plan") => {
                command.args(["--sandbox", "read-only"]);
            }
            _ => {}
        }
        if self.options.environment == crate::Environment::Local {
            for (key, value) in mcp_overrides(self.options.mcp_config.as_deref()) {
                command.args(["-c", &format!("{key}={value}")]);
            }
        }
        command.args(&self.options.extra_args);
        command.arg("--json");
        let mut prompt = Some(text.to_string());
        self.reviewing = false;
        match slash_command(text) {
            Some(("review", rest)) => {
                self.reviewing = true;
                command.arg("review");
                prompt = review_args(&mut command, rest);
            }
            Some((name, rest)) if self.skills.contains(name) => {
                prompt = Some(format!("${name} {rest}").trim_end().to_string());
            }
            _ => {}
        }
        if !self.reviewing
            && let Some(thread) = &self.thread
        {
            command.arg("resume").arg(thread);
        }
        // The message on stdin: no length limit, and a leading `-` isn't read as a flag.
        if prompt.is_some() {
            command.arg("-");
        }
        self.turn += 1;
        self.started = Instant::now();
        self.end = None;
        self.last_error = None;
        Ok((child::placed(command, &self.options)?, prompt))
    }

    fn line(&mut self, tx: &Tx, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            return;
        };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "thread.started" => {
                // A review runs in its own thread: the conversation keeps its own.
                if let Some(id) = v.get("thread_id").and_then(Value::as_str)
                    && self.thread.as_deref() != Some(id)
                    && !(self.reviewing && self.thread.is_some())
                {
                    self.thread = Some(id.to_string());
                    child::started(tx, &self.options, id);
                }
            }
            "turn.started" => child::send(
                tx,
                AgentEvent::MessageStart {
                    message_id: format!("codex-{}", self.turn),
                    model: None,
                    parent: None,
                },
            ),
            "item.started" | "item.updated" | "item.completed" => {
                if let Some(item) = v.get("item") {
                    let phase = kind.trim_start_matches("item.");
                    self.item(tx, phase, item);
                }
            }
            "turn.completed" => {
                let usage = v.get("usage").cloned().unwrap_or(Value::Null);
                let n = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
                let mut result = child::result(self.started, None);
                result.usage = Usage {
                    input_tokens: n("input_tokens").saturating_sub(n("cached_input_tokens")),
                    cache_read_input_tokens: n("cached_input_tokens"),
                    output_tokens: n("output_tokens"),
                    cache_creation_input_tokens: 0,
                };
                child::send(
                    tx,
                    AgentEvent::MessageEnd {
                        message_id: format!("codex-{}", self.turn),
                        stop_reason: None,
                        usage: result.usage,
                    },
                );
                self.end = Some(result);
            }
            "turn.failed" => {
                let message = v
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("The turn failed.");
                self.end = Some(child::result(self.started, Some(message.to_string())));
            }
            "error" => {
                let message = v
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                child::send(tx, AgentEvent::Activity(Some(message.clone())));
                self.last_error = Some(message);
            }
            _ => {}
        }
    }

    fn finished(
        &mut self,
        _tx: &Tx,
        code: Option<i32>,
        stderr: &Tail,
        interrupted: bool,
    ) -> Finish {
        if let Some(end) = self.end.take() {
            return Finish::Done(end);
        }
        let error = if interrupted {
            "Interrupted".to_string()
        } else {
            let mut text = match code {
                Some(c) => format!("Codex stopped (exit code {c})."),
                None => "Codex stopped.".to_string(),
            };
            for more in [self.last_error.take().unwrap_or_default(), stderr.text()] {
                if !more.is_empty() {
                    text.push_str("\n\n");
                    text.push_str(&more);
                }
            }
            text
        };
        Finish::Done(child::result(self.started, Some(error)))
    }
}

/// `bash -lc 'cmd'` as just `cmd`.
fn unwrap_shell(command: &str) -> String {
    for prefix in [
        "/bin/bash -lc ",
        "bash -lc ",
        "/bin/zsh -lc ",
        "zsh -lc ",
        "/bin/sh -c ",
        "sh -c ",
    ] {
        if let Some(rest) = command.strip_prefix(prefix) {
            let rest = rest.trim();
            for q in ['\'', '"'] {
                if rest.len() >= 2 && rest.starts_with(q) && rest.ends_with(q) {
                    return rest[1..rest.len() - 1].to_string();
                }
            }
            return rest.to_string();
        }
    }
    command.to_string()
}

/// The text of an MCP result (`content` blocks), or the result as JSON.
pub(super) fn content_text(result: &Value) -> String {
    let blocks = result
        .get("content")
        .and_then(Value::as_array)
        .or(result.as_array());
    match blocks {
        Some(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        None if result.is_null() => String::new(),
        None => result.to_string(),
    }
}

/// The host's MCP servers (`--mcp-config` JSON) as `codex -c` overrides: each stdio
/// server's `command` and `args`, as TOML. A server with environment variables is left
/// out: they'd be on the command line, where other programs can read them.
fn mcp_overrides(config: Option<&str>) -> Vec<(String, String)> {
    let Some(config) = config.and_then(|c| serde_json::from_str::<Value>(c).ok()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let servers = config.get("mcpServers").and_then(Value::as_object);
    for (name, server) in servers.into_iter().flatten() {
        let Some(command) = server.get("command").and_then(Value::as_str) else {
            continue;
        };
        if server
            .get("env")
            .and_then(Value::as_object)
            .is_some_and(|env| !env.is_empty())
        {
            continue;
        }
        let key = if !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            format!("mcp_servers.{name}")
        } else {
            format!("mcp_servers.{}", Value::from(name.as_str()))
        };
        // JSON strings and arrays of strings are TOML too.
        out.push((format!("{key}.command"), Value::from(command).to_string()));
        let args: Vec<Value> = server
            .get("args")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(Value::from))
            .collect();
        if !args.is_empty() {
            out.push((format!("{key}.args"), Value::Array(args).to_string()));
        }
    }
    out
}

/// The commands Codex offers: `/review`, then its skills.
fn commands(options: &AgentOptions) -> Vec<SlashCommand> {
    let mut commands = vec![SlashCommand {
        name: "review".into(),
        description: "Review the uncommitted changes, a branch's or a commit's".into(),
        argument_hint: "[base <branch> | commit <sha> | instructions]".into(),
    }];
    let disabled = &options.disabled_skills;
    commands.extend(
        skills::scan(&skill_dirs(options))
            .into_iter()
            .map(|s| s.command)
            .filter(|c| {
                c.name != "review" && !disabled.iter().any(|d| d.eq_ignore_ascii_case(&c.name))
            }),
    );
    commands
}

/// Where Codex finds skills, the project's first.
fn skill_dirs(options: &AgentOptions) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in skills::up_to_repo(&options.cwd) {
        dirs.push(dir.join(".codex").join("skills"));
        dirs.push(dir.join(".agents").join("skills"));
    }
    let home = crate::env::home();
    let codex_home = options
        .env
        .iter()
        .find(|(k, _)| k == "CODEX_HOME")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
        .or_else(|| home.as_ref().map(|h| h.join(".codex")));
    dirs.extend(codex_home.map(|h| h.join("skills")));
    dirs.extend(home.map(|h| h.join(".agents").join("skills")));
    dirs
}

/// `/review`'s arguments as `codex exec review`'s: nothing (the uncommitted changes),
/// `uncommitted`, `base <branch>`, `commit <sha>`, or instructions (returned, for stdin).
fn review_args(command: &mut Command, rest: &str) -> Option<String> {
    let mut words = rest.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (None, ..) | (Some("uncommitted"), None, _) => {
            command.arg("--uncommitted");
            None
        }
        (Some("base"), Some(branch), None) => {
            command.args(["--base", branch]);
            None
        }
        (Some("commit"), Some(sha), None) => {
            command.args(["--commit", sha]);
            None
        }
        _ => Some(rest.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;

    use super::super::AgentUpdate;
    use super::*;

    #[test]
    fn mcp_servers_become_codex_overrides_without_secrets() {
        let config = r#"{"mcpServers":{
            "bellona":{"type":"stdio","command":"/Apps/Bellona","args":["--mcp-bridge","/p/.bellona/workers.sock","--worker","t1"]},
            "with key":{"command":"npx","args":[]},
            "github":{"command":"gh-mcp","env":{"TOKEN":"secret"}}
        }}"#;
        let got = mcp_overrides(Some(config));
        assert_eq!(
            got,
            vec![
                (
                    "mcp_servers.bellona.command".to_string(),
                    r#""/Apps/Bellona""#.to_string()
                ),
                (
                    "mcp_servers.bellona.args".to_string(),
                    r#"["--mcp-bridge","/p/.bellona/workers.sock","--worker","t1"]"#.to_string()
                ),
                (
                    r#"mcp_servers."with key".command"#.to_string(),
                    r#""npx""#.to_string()
                ),
            ]
        );
        assert!(!format!("{got:?}").contains("secret"));
        assert!(mcp_overrides(None).is_empty());
    }

    fn run(lines: &[&str]) -> Vec<AgentEvent> {
        let (tx, mut rx) = mpsc::unbounded();
        let mut t = CodexTurns::new(AgentOptions::new("/p"), None);
        t.turn = 1;
        for l in lines {
            t.line(&tx, l);
        }
        if let Finish::Done(end) = t.finished(&tx, Some(0), &Tail::default(), false) {
            child::send(&tx, AgentEvent::TurnEnd(end));
        }
        drop(tx);
        futures::executor::block_on(async {
            let mut out = Vec::new();
            while let Some(AgentUpdate::Event(e)) = rx.next().await {
                out.push(e);
            }
            out
        })
    }

    #[test]
    fn slash_commands_become_reviews_and_skill_mentions() {
        let mut options = AgentOptions::new(std::env::temp_dir());
        options.program = Some("/bin/echo".into());
        let mut t = CodexTurns::new(options, Some("th_1".into()));
        t.skills.insert("imagegen".into());
        let mut run = |text: &str| {
            let (command, stdin) = t.command(text).unwrap();
            let args: Vec<String> = command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            (args.join(" "), stdin)
        };
        assert_eq!(
            run("hello"),
            ("exec --json resume th_1 -".into(), Some("hello".into()))
        );
        assert_eq!(
            run("/imagegen a red fox"),
            (
                "exec --json resume th_1 -".into(),
                Some("$imagegen a red fox".into())
            )
        );
        assert_eq!(
            run("/review"),
            ("exec --json review --uncommitted".into(), None)
        );
        assert_eq!(
            run("/review base main"),
            ("exec --json review --base main".into(), None)
        );
        assert_eq!(
            run("/review look at error handling"),
            (
                "exec --json review -".into(),
                Some("look at error handling".into())
            )
        );
        // Not a skill: sent as typed.
        assert_eq!(run("/nope x").1, Some("/nope x".into()));
    }

    #[test]
    fn reads_codex_events() {
        let events = run(&[
            r#"{"type":"thread.started","thread_id":"th_1"}"#,
            r#"{"type":"turn.started"}"#,
            r#"{"type":"item.started","item":{"id":"item_0","type":"command_execution","command":"bash -lc 'ls -la'","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"item_0","type":"command_execution","command":"bash -lc 'ls -la'","aggregated_output":"a\nb\n","exit_code":0,"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"item_1","type":"file_change","changes":[{"path":"/p/src/main.rs","kind":"update"}],"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":"Done."}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":7}}"#,
        ]);
        let mut t = crate::Transcript::new();
        for e in events {
            t.apply(e);
        }
        assert_eq!(t.info().init.session_id, "th_1");
        let tools: Vec<_> = t
            .entries()
            .iter()
            .filter_map(|e| match e {
                crate::Entry::Tool(tool) => {
                    Some((tool.name.clone(), tool.input.clone(), tool.state))
                }
                _ => None,
            })
            .collect();
        assert_eq!(tools[0].0, "Bash");
        assert_eq!(tools[0].1["command"], "ls -la");
        assert_eq!(tools[0].2, crate::ToolState::Done);
        assert_eq!(tools[1].0, "FileChange");
        assert!(
            t.entries()
                .iter()
                .any(|e| matches!(e, crate::Entry::Text { text, .. } if text == "Done."))
        );
        assert!(matches!(t.entries().last(), Some(crate::Entry::TurnEnd(end)) if !end.is_error));
    }

    #[test]
    fn a_failed_turn_says_why() {
        let events = run(&[r#"{"type":"turn.failed","error":{"message":"Not signed in"}}"#]);
        assert!(
            matches!(events.last(), Some(AgentEvent::TurnEnd(r)) if r.is_error && r.result.as_deref() == Some("Not signed in"))
        );
    }

    #[test]
    fn a_repeated_warning_shows_once() {
        let warn = r#"{"type":"item.completed","item":{"id":"w1","type":"error","message":"[features].multi_agent is deprecated."}}"#;
        let events = run(&[warn, warn]);
        let warnings = events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    AgentEvent::Notice {
                        kind: NoticeKind::Warning,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(warnings, 1);
    }
}
