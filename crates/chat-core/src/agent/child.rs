//! Pieces the backends share: starting a local program, collecting its stderr, and
//! streaming text into blocks.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read};
use std::process::Command;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use futures::channel::mpsc::UnboundedSender;
use parking_lot::Mutex;

use super::event::{AgentEvent, Block, Delta, Init, NoticeKind, TurnResult};
use super::{AgentOptions, AgentUpdate};
use crate::env;

pub(super) type Tx = UnboundedSender<AgentUpdate>;

pub(super) fn send(tx: &Tx, event: AgentEvent) {
    let _ = tx.unbounded_send(AgentUpdate::Event(event));
}

pub(super) fn notice(tx: &Tx, kind: NoticeKind, text: impl Into<String>) {
    send(
        tx,
        AgentEvent::Notice {
            kind,
            text: text.into(),
        },
    );
}

/// The agent's program, ready to run in the project folder with the agent's
/// environment variables. `default` is the program when the options name none.
///
/// Over SSH it's only the program's name and arguments, run there by [`placed`]: the
/// folder is on that computer, and this computer's environment variables stay here.
pub(super) fn command(options: &AgentOptions, default: &str) -> Result<Command> {
    if let crate::Environment::Ssh { .. } = &options.environment {
        let name = options
            .remote_program
            .clone()
            .filter(|p| !p.trim().is_empty())
            .or_else(|| {
                options
                    .program
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| default.to_string());
        if name.is_empty() {
            return Err(anyhow!("The agent has no program."));
        }
        // Never run it without the protection it was meant to have.
        if options.sandbox_profile.is_some() {
            return Err(anyhow!(
                "{} can't keep folders protected over SSH: macOS's sandbox only works on \
                 this computer.",
                options.display_name()
            ));
        }
        return Ok(Command::new(name));
    }
    if !options.cwd.is_dir() {
        return Err(anyhow!(
            "The folder {} doesn't exist.",
            env::tildify(&options.cwd)
        ));
    }
    let name = options
        .program
        .as_ref()
        .map_or_else(|| default.to_string(), |p| p.to_string_lossy().into_owned());
    let program = env::find_program(&name)
        .ok_or_else(|| anyhow!("`{name}` wasn't found. Check the agent's program."))?;
    let mut command = match &options.sandbox_profile {
        None => Command::new(program),
        Some(profile) if cfg!(target_os = "macos") => {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            command.arg("-p").arg(profile).arg(program);
            command
        }
        // Never run it without the protection it was meant to have.
        Some(_) => return Err(anyhow!("{name} needs macOS's sandbox to run here.")),
    };
    command
        .current_dir(&options.cwd)
        .envs(options.env.iter().map(|(k, v)| (k, v)))
        .env("PATH", env::path_var())
        // Set when started from inside Claude Code; nested agents may refuse to run.
        .env_remove("CLAUDECODE");
    Ok(command)
}

/// `command` as it runs: unchanged on this computer; over SSH, `ssh` running it on that
/// computer, from its login shell, in the folder the options name there.
pub(super) fn placed(command: Command, options: &AgentOptions) -> Result<Command> {
    let crate::Environment::Ssh { host } = &options.environment else {
        return Ok(command);
    };
    let ssh = env::find_program("ssh").ok_or_else(|| anyhow!("`ssh` wasn't found."))?;
    let program = command.get_program().to_string_lossy().into_owned();
    let args: Vec<String> = command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let remote =
        crate::environment::remote_command(&options.cwd.to_string_lossy(), &program, &args);
    let mut out = Command::new(ssh);
    out.args(crate::environment::ssh_args(host, remote))
        .env("PATH", env::path_var());
    if let Some(home) = env::home() {
        out.current_dir(home);
    }
    Ok(out)
}

/// The last lines a program wrote on stderr (for error messages).
#[derive(Clone, Default)]
pub(super) struct Tail(Arc<Mutex<VecDeque<String>>>);

impl Tail {
    pub fn push(&self, line: String) {
        let mut lines = self.0.lock();
        lines.push_back(line);
        while lines.len() > 20 {
            lines.pop_front();
        }
    }

    pub fn clear(&self) {
        self.0.lock().clear();
    }

    pub fn text(&self) -> String {
        self.0.lock().iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

/// Forwards stderr lines as [`AgentUpdate::Stderr`] and keeps the last ones in `tail`.
pub(super) fn forward_stderr(stderr: impl Read + Send + 'static, tx: Tx, tail: Tail) {
    let _ = std::thread::Builder::new()
        .name("agent-stderr".into())
        .spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let line = crate::transcript::strip_ansi(&line);
                if line.trim().is_empty() {
                    continue;
                }
                tail.push(line.clone());
                let _ = tx.unbounded_send(AgentUpdate::Stderr(line));
            }
        });
}

/// The session a backend without its own handshake reports when it starts.
pub(super) fn started(tx: &Tx, options: &AgentOptions, session_id: &str) {
    send(
        tx,
        AgentEvent::SessionStarted(Init {
            session_id: session_id.to_string(),
            cwd: options.cwd.to_string_lossy().into_owned(),
            ..Init::default()
        }),
    );
}

/// The end of a turn that began at `started`.
pub(super) fn result(started: std::time::Instant, error: Option<String>) -> TurnResult {
    TurnResult {
        subtype: if error.is_some() {
            "error_during_execution".into()
        } else {
            "success".into()
        },
        is_error: error.is_some(),
        result: error,
        duration_ms: started.elapsed().as_millis() as u64,
        ..TurnResult::default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Text,
    Thinking,
}

/// Streams text and thinking of one message as blocks: a new block starts when the kind
/// changes or after [`Blocks::close`] (a tool call in between).
pub(super) struct Blocks {
    message_id: String,
    started: bool,
    index: usize,
    open: Option<Open>,
}

impl Blocks {
    pub fn new(message_id: impl Into<String>) -> Self {
        Self {
            message_id: message_id.into(),
            started: false,
            index: 0,
            open: None,
        }
    }

    /// Marks the agent busy (once per message).
    pub fn start(&mut self, tx: &Tx) {
        if !self.started {
            self.started = true;
            send(
                tx,
                AgentEvent::MessageStart {
                    message_id: self.message_id.clone(),
                    model: None,
                    parent: None,
                },
            );
        }
    }

    pub fn text(&mut self, tx: &Tx, text: &str) {
        self.push(tx, Open::Text, text);
    }

    pub fn thinking(&mut self, tx: &Tx, text: &str) {
        self.push(tx, Open::Thinking, text);
    }

    fn push(&mut self, tx: &Tx, kind: Open, text: &str) {
        if text.is_empty() {
            return;
        }
        self.start(tx);
        if self.open != Some(kind) {
            self.close(tx);
            self.open = Some(kind);
            send(
                tx,
                AgentEvent::BlockStart {
                    message_id: self.message_id.clone(),
                    index: self.index,
                    block: match kind {
                        Open::Text => Block::Text(String::new()),
                        Open::Thinking => Block::Thinking(String::new()),
                    },
                    parent: None,
                },
            );
        }
        send(
            tx,
            AgentEvent::BlockDelta {
                message_id: self.message_id.clone(),
                index: self.index,
                delta: match kind {
                    Open::Text => Delta::Text(text.to_string()),
                    Open::Thinking => Delta::Thinking(text.to_string()),
                },
            },
        );
    }

    /// Ends the open block, if any.
    pub fn close(&mut self, tx: &Tx) {
        if self.open.take().is_some() {
            send(
                tx,
                AgentEvent::BlockStop {
                    message_id: self.message_id.clone(),
                    index: self.index,
                },
            );
            self.index += 1;
        }
    }
}
