//! Running Claude Code: `claude -p` in stream-json mode, one process per conversation.
//!
//! A reader thread parses stdout into [`Event`]s and a second thread collects stderr; both
//! feed one channel the UI drains. Writes (messages, answers, control requests) go
//! straight to stdin. Control requests the host sends get an id; their responses resolve
//! the receiver [`AgentProcess::request`] returned.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result, anyhow};
use futures::channel::{mpsc, oneshot};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::env;
use super::environment::{self, Environment};
use super::protocol::{self, Event, ImageData, PermissionAnswer};

/// How to start an agent. Most fields are Claude Code's; other backends use what they
/// understand (see [`crate::agent`]).
#[derive(Clone, Debug, Default)]
pub struct AgentOptions {
    /// Which backend drives it.
    pub kind: crate::agent::AgentKind,
    /// What to call the agent on screen ("Claude Code", "Codex CLI").
    pub name: Option<String>,
    /// The program: a path, or a name looked up on the login shell's `PATH` (`claude`
    /// when `None`).
    pub program: Option<PathBuf>,
    /// Environment variables for Claude Code in local and cloud sessions.
    pub env: Vec<(String, String)>,
    /// The project folder the agent works in.
    pub cwd: PathBuf,
    /// A model alias (`sonnet`, `opus`, `haiku`) or id; Claude Code's default when `None`.
    pub model: Option<String>,
    /// `default`, `acceptEdits`, `plan` or `bypassPermissions`.
    pub permission_mode: Option<String>,
    /// `low` … `max`.
    pub effort: Option<String>,
    /// A session id to continue.
    pub resume: Option<String>,
    /// More folders Claude may read and edit (`--add-dir`).
    pub add_dirs: Vec<PathBuf>,
    /// Where it runs. For SSH, `cwd` is the folder on that host (`~/…` works).
    pub environment: Environment,
    /// What to call a new cloud session (the first message, typically).
    pub cloud_description: Option<String>,
    /// The `claude` program on an SSH host (`claude` from its login shell when `None`).
    pub remote_program: Option<String>,
    /// Continue `resume` as a new session (`--fork-session`), leaving the original.
    pub fork: bool,
    /// More arguments for the program (for a plain program, all of them: `{prompt}`
    /// is replaced by the message, which otherwise goes last).
    pub extra_args: Vec<String>,
    /// MCP servers for local sessions only (`--mcp-config`, a JSON string or file), such
    /// as a host app's own tools. Added to the user's servers, not instead of them.
    pub mcp_config: Option<String>,
    /// Slash commands the chat offers on top of the agent's own (see
    /// [`ExtraCommands`](crate::agent::ExtraCommands)).
    pub commands: Vec<crate::agent::CustomCommand>,
    /// Folders of skills offered as slash commands (`~/…`, absolute, or in `cwd`).
    pub skill_dirs: Vec<String>,
    /// The host's shared skill folder, searched last and only for local sessions.
    pub global_skill_dir: Option<PathBuf>,
    /// Skill names disabled by the user (excluded from `/` menu and expansion).
    pub disabled_skills: Vec<String>,
    /// A macOS Seatbelt profile to run a local agent's program under (`sandbox-exec -p`),
    /// such as one that keeps it from writing protected files. Not for Claude Code, and
    /// not for agents that sandbox their own commands: sandboxes don't nest.
    pub sandbox_profile: Option<String>,
}

impl AgentOptions {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            ..Self::default()
        }
    }

    /// What to call the agent on screen.
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| self.kind.default_name().to_string())
    }

    /// The arguments after the program.
    pub fn args(&self) -> Vec<String> {
        let mut args: Vec<String> = [
            "-p",
            "--output-format",
            "stream-json",
            "--input-format",
            "stream-json",
            "--verbose",
            // Text and tool input as they're written.
            "--include-partial-messages",
            // Permission questions come to us as `can_use_tool` control requests.
            "--permission-prompt-tool",
            "stdio",
            // Readable summaries of thinking (empty by default).
            "--thinking-display",
            "summarized",
            // Lets the user pick "Bypass permissions" later; it doesn't bypass anything
            // by itself.
            "--allow-dangerously-skip-permissions",
            // Sent messages come back with their ids, which rewinding needs.
            "--replay-user-messages",
        ]
        .map(String::from)
        .into();
        let mut flag = |name: &str, value: &Option<String>| {
            if let Some(v) = value.as_ref().filter(|v| !v.is_empty()) {
                args.push(name.to_string());
                args.push(v.clone());
            }
        };
        flag("--model", &self.model);
        flag("--permission-mode", &self.permission_mode);
        flag("--effort", &self.effort);
        for dir in &self.add_dirs {
            args.push("--add-dir".into());
            args.push(dir.to_string_lossy().into_owned());
        }
        match self.environment {
            // A cloud session is named by `--cloud`: an id to attach to, or a description
            // for a new one.
            Environment::Cloud => {
                args.push("--cloud".into());
                args.push(
                    self.resume
                        .clone()
                        .or_else(|| self.cloud_description.clone())
                        .unwrap_or_else(|| "New session".into()),
                );
            }
            _ => {
                if let Some(id) = self.resume.as_ref().filter(|v| !v.is_empty()) {
                    args.push("--resume".into());
                    args.push(id.clone());
                    if self.fork {
                        args.push("--fork-session".into());
                    }
                }
            }
        }
        if self.environment == Environment::Local
            && let Some(config) = self.mcp_config.as_ref().filter(|c| !c.is_empty())
        {
            args.push("--mcp-config".into());
            args.push(config.clone());
        }
        // Last: `--mcp-config` takes several values.
        args.extend(self.extra_args.iter().cloned());
        args
    }
}

/// Makes Claude Code keep a copy of files before it edits them, so rewinding can put
/// them back.
pub const CHECKPOINTS: &str = "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING";

/// What the process says.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum ProcessEvent {
    Event(Event),
    /// A line on stderr.
    Stderr(String),
    /// The process ended (with its exit code, if it had one).
    Exited(Option<i32>),
}

type Waiting = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

/// A running Claude Code. Dropping it stops the process.
pub struct AgentProcess {
    child: Arc<Mutex<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    next_id: AtomicU64,
    waiting: Waiting,
    pid: u32,
}

impl AgentProcess {
    /// Starts Claude Code and sends `initialize`. Events arrive on the returned channel.
    pub fn spawn(options: &AgentOptions) -> Result<(Self, mpsc::UnboundedReceiver<ProcessEvent>)> {
        let mut command = match &options.environment {
            Environment::Ssh { host } => {
                let ssh = env::find_program("ssh").ok_or_else(|| anyhow!("`ssh` wasn't found."))?;
                let remote = environment::remote_command(
                    &options.cwd.to_string_lossy(),
                    options.remote_program.as_deref().unwrap_or("claude"),
                    &options.args(),
                );
                let mut command = Command::new(ssh);
                command.args(environment::ssh_args(host, remote));
                // The folder is on the other computer.
                if let Some(home) = env::home() {
                    command.current_dir(home);
                }
                command
            }
            Environment::Local | Environment::Cloud => {
                // Otherwise the spawn fails with "No such file", as if `claude` were missing.
                if !options.cwd.is_dir() {
                    return Err(anyhow!(
                        "The folder {} doesn't exist.",
                        env::tildify(&options.cwd)
                    ));
                }
                let name = options.program.as_ref().map_or_else(
                    || "claude".to_string(),
                    |p| p.to_string_lossy().into_owned(),
                );
                let program = env::find_program(&name).ok_or_else(|| {
                    if options.program.is_none() {
                        anyhow!("Claude Code (`claude`) wasn't found. Install it from https://claude.com/claude-code, then try again.")
                    } else {
                        anyhow!("`{name}` wasn't found. Check the agent's program.")
                    }
                })?;
                let mut command = Command::new(program);
                command
                    .args(options.args())
                    .current_dir(&options.cwd)
                    .envs(options.env.iter().map(|(k, v)| (k, v)))
                    .env(CHECKPOINTS, "1");
                command
            }
        };
        let program = command.get_program().to_string_lossy().into_owned();
        command
            .env("PATH", env::path_var())
            // Set when started from inside Claude Code; the child would refuse to run.
            .env_remove("CLAUDECODE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .with_context(|| format!("couldn't start {program}"))?;
        let pid = child.id();
        let stdout = child.stdout.take().context("no stdout")?;
        let stderr = child.stderr.take().context("no stderr")?;
        let stdin = child.stdin.take();
        let child = Arc::new(Mutex::new(child));
        let waiting: Waiting = Arc::default();
        let (tx, rx) = mpsc::unbounded();

        let err_tx = tx.clone();
        std::thread::Builder::new()
            .name("claude-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if !line.trim().is_empty() {
                        let _ = err_tx.unbounded_send(ProcessEvent::Stderr(line));
                    }
                }
            })?;

        let out_child = child.clone();
        let out_waiting = waiting.clone();
        std::thread::Builder::new()
            .name("claude-stdout".into())
            .spawn(move || {
                // Lines can be long (a big file read): read them whole.
                let mut reader = BufReader::with_capacity(1 << 16, stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let Some(event) = protocol::parse_line(&line) else {
                        continue;
                    };
                    if let Event::ControlResponse { request_id, result } = &event
                        && let Some(reply) = out_waiting.lock().remove(request_id)
                    {
                        let _ = reply.send(result.clone());
                    }
                    if tx.unbounded_send(ProcessEvent::Event(event)).is_err() {
                        break;
                    }
                }
                // Fail requests still waiting.
                for (_, reply) in out_waiting.lock().drain() {
                    let _ = reply.send(Err("Claude Code stopped".into()));
                }
                let code = out_child.lock().wait().ok().and_then(|s| s.code());
                let _ = tx.unbounded_send(ProcessEvent::Exited(code));
            })?;

        let process = Self {
            child,
            stdin: Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            waiting,
            pid,
        };
        Ok((process, rx))
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn write(&self, value: &Value) -> Result<()> {
        let mut stdin = self.stdin.lock();
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| anyhow!("Claude Code isn't running"))?;
        let mut line = serde_json::to_string(value)?;
        line.push('\n');
        stdin.write_all(line.as_bytes())?;
        stdin.flush()?;
        Ok(())
    }

    /// Sends a message.
    pub fn send_user(&self, text: &str, images: &[ImageData]) -> Result<()> {
        self.write(&protocol::user_message(text, images))
    }

    /// Sends a control request; the receiver gets its response.
    pub fn request(
        &self,
        subtype: &str,
        fields: Value,
    ) -> oneshot::Receiver<Result<Value, String>> {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("req_{n}_{:08x}", rand_suffix(n));
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().insert(id.clone(), tx);
        if let Err(e) = self.write(&protocol::control_request(&id, subtype, fields))
            && let Some(tx) = self.waiting.lock().remove(&id)
        {
            let _ = tx.send(Err(e.to_string()));
        }
        rx
    }

    /// The handshake: the reply lists models, commands and output styles.
    pub fn initialize(&self) -> oneshot::Receiver<Result<Value, String>> {
        self.request("initialize", json!({"hooks": null}))
    }

    /// Stops the current turn.
    pub fn interrupt(&self) -> oneshot::Receiver<Result<Value, String>> {
        self.request("interrupt", json!({}))
    }

    pub fn set_permission_mode(&self, mode: &str) -> oneshot::Receiver<Result<Value, String>> {
        self.request("set_permission_mode", json!({"mode": mode}))
    }

    pub fn set_model(&self, model: &str) -> oneshot::Receiver<Result<Value, String>> {
        self.request("set_model", json!({"model": model}))
    }

    /// The MCP servers and their status. The reply holds their configs too (with any
    /// secrets): read it with [`super::plugins::parse_mcp`].
    /// Puts files Claude changed back the way they were before the user message `uuid`.
    /// With `dry_run`, only says which files that would change (`filesChanged`,
    /// `insertions`, `deletions`, or `canRewind: false` and an `error`).
    pub fn rewind_files(
        &self,
        uuid: &str,
        dry_run: bool,
    ) -> oneshot::Receiver<Result<Value, String>> {
        self.request(
            "rewind_files",
            json!({ "user_message_id": uuid, "dry_run": dry_run }),
        )
    }

    /// Removes the user message `uuid` and everything after it from the conversation.
    /// The reply's `prefillText` is that message's text.
    pub fn rewind_conversation(&self, uuid: &str) -> oneshot::Receiver<Result<Value, String>> {
        self.request(
            "rewind_conversation",
            json!({ "target_message_uuid": uuid }),
        )
    }

    /// How full the context window is: `totalTokens`, `maxTokens`, `percentage` and
    /// `categories`.
    pub fn context_usage(&self) -> oneshot::Receiver<Result<Value, String>> {
        self.request("get_context_usage", json!({ "detail": "summary" }))
    }

    pub fn mcp_status(&self) -> oneshot::Receiver<Result<Value, String>> {
        self.request("mcp_status", json!({}))
    }

    pub fn mcp_toggle(
        &self,
        server: &str,
        enabled: bool,
    ) -> oneshot::Receiver<Result<Value, String>> {
        self.request(
            "mcp_toggle",
            json!({"serverName": server, "enabled": enabled}),
        )
    }

    pub fn mcp_reconnect(&self, server: &str) -> oneshot::Receiver<Result<Value, String>> {
        self.request("mcp_reconnect", json!({"serverName": server}))
    }

    /// Loads plugins again after one was turned on or off; the reply lists commands,
    /// agents, plugins and MCP servers.
    pub fn reload_plugins(&self) -> oneshot::Receiver<Result<Value, String>> {
        self.request("reload_plugins", json!({}))
    }

    /// Answers a permission request.
    pub fn answer(&self, request_id: &str, answer: &PermissionAnswer) -> Result<()> {
        self.write(&protocol::control_response(
            request_id,
            protocol::permission_response(answer),
        ))
    }

    /// Declines a request the host doesn't handle.
    pub fn refuse(&self, request_id: &str, error: &str) -> Result<()> {
        self.write(&protocol::control_error(request_id, error))
    }

    /// Stops the process.
    pub fn kill(&self) {
        self.stdin.lock().take();
        let _ = self.child.lock().kill();
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A few bits that differ between runs, so ids don't repeat across processes.
fn rand_suffix(n: u64) -> u32 {
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(n);
    h.finish() as u32
}

#[cfg(test)]
mod tests {
    #[test]
    fn mcp_config_is_for_local_sessions_only() {
        let mut o = super::AgentOptions::new("/tmp");
        o.mcp_config = Some(r#"{"mcpServers":{}}"#.into());
        o.extra_args = vec!["--debug".into()];
        let args = o.args();
        let at = args
            .iter()
            .position(|a| a == "--mcp-config")
            .expect("passed");
        // Before the extra arguments: it takes several values.
        assert_eq!(&args[at + 1..], [r#"{"mcpServers":{}}"#, "--debug"]);
        o.environment = super::Environment::Ssh { host: "box".into() };
        assert!(!o.args().contains(&"--mcp-config".to_string()));
    }

    use super::*;

    #[test]
    fn builds_arguments() {
        let mut o = AgentOptions::new("/p");
        o.model = Some("opus".into());
        o.resume = Some("abc".into());
        o.effort = Some(String::new());
        let args = o.args();
        assert!(args.windows(2).any(|w| w == ["--model", "opus"]));
        assert!(args.windows(2).any(|w| w == ["--resume", "abc"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-prompt-tool", "stdio"])
        );
        assert!(!args.contains(&"--effort".to_string()));

        o.add_dirs = vec!["/lib".into()];
        o.environment = Environment::Cloud;
        let args = o.args();
        assert!(args.windows(2).any(|w| w == ["--add-dir", "/lib"]));
        assert!(args.windows(2).any(|w| w == ["--cloud", "abc"]));
        assert!(!args.contains(&"--resume".to_string()));
    }

    /// Runs a fake `claude` (a shell script) to check the plumbing: events, control
    /// responses, stderr and the exit.
    #[cfg(unix)]
    #[test]
    fn talks_to_a_process() {
        use futures::StreamExt as _;
        let dir = std::env::temp_dir().join(format!("gpui-chat-fake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude");
        std::fs::write(
            &script,
            "#!/bin/sh\nread line\nid=$(printf '%s' \"$line\" | sed 's/.*\"request_id\":\"\\([^\"]*\\)\".*/\\1/')\n\
             printf '{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"%s\",\"response\":{\"models\":[]}}}\\n' \"$id\"\n\
             read line\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}'\necho oops >&2\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut options = AgentOptions::new(&dir);
        options.program = Some(script);
        let (process, mut events) = AgentProcess::spawn(&options).unwrap();
        let init = process.initialize();
        futures::executor::block_on(async {
            assert_eq!(init.await.unwrap(), Ok(json!({"models": []})));
            process.send_user("hi", &[]).unwrap();
            let mut seen = Vec::new();
            while let Some(e) = events.next().await {
                let done = matches!(e, ProcessEvent::Exited(_));
                seen.push(e);
                if done {
                    break;
                }
            }
            assert!(seen.iter().any(|e| matches!(e, ProcessEvent::Event(Event::Result(r)) if r.result.as_deref() == Some("ok"))));
            assert!(seen.contains(&ProcessEvent::Stderr("oops".into())));
            assert_eq!(seen.last(), Some(&ProcessEvent::Exited(Some(0))));
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
