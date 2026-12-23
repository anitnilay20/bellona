//! Agents that run once per message: a runner ([`Turns`]) that starts the program for
//! each message and feeds its stdout lines to a [`TurnProtocol`], and the plain-program
//! backend ([`AgentKind::Cli`](super::AgentKind::Cli)), whose output shows as text.

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow};
use futures::channel::mpsc;
use parking_lot::Mutex;

use super::child::{self, Blocks, Tail, Tx};
use super::event::{AgentEvent, ImageData, NoticeKind, TurnResult};
use super::{Agent, AgentOptions, Reply, Updates, reply_now};

/// How a once-per-message agent is run and read.
pub(super) trait TurnProtocol: Send + 'static {
    /// The command for a message, and what to write on its stdin.
    fn command(&mut self, text: &str) -> Result<(Command, Option<String>)>;
    /// A run started.
    fn started(&mut self, tx: &Tx) {
        let _ = tx;
    }
    /// A line on stdout.
    fn line(&mut self, tx: &Tx, line: &str);
    /// The program ended (`interrupted`: the user stopped it): the turn's end, or a
    /// command to keep following it.
    fn finished(&mut self, tx: &Tx, code: Option<i32>, stderr: &Tail, interrupted: bool) -> Finish;
    /// The user stopped the turn (the running program is killed too).
    fn interrupt(&mut self) {}
}

/// What follows a run of the program.
pub(super) enum Finish {
    /// The turn ended.
    Done(TurnResult),
    /// More of the same turn: run this (with this on stdin).
    Follow(Command, Option<String>),
}

/// Runs a [`TurnProtocol`]'s program, one message at a time.
pub(super) struct Turns<P: TurnProtocol> {
    name: String,
    protocol: Arc<Mutex<P>>,
    tx: Tx,
    child: Arc<Mutex<Option<Child>>>,
    running: Arc<AtomicBool>,
    interrupted: Arc<AtomicBool>,
    dead: Arc<AtomicBool>,
}

impl<P: TurnProtocol> Turns<P> {
    pub fn new(name: String, protocol: P, tx: Tx) -> Self {
        Self {
            name,
            protocol: Arc::new(Mutex::new(protocol)),
            tx,
            child: Arc::default(),
            running: Arc::default(),
            interrupted: Arc::default(),
            dead: Arc::default(),
        }
    }

    pub fn send(&self, text: &str) -> Result<()> {
        if self.dead.load(Ordering::SeqCst) {
            return Err(anyhow!("{} was stopped", self.name));
        }
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(anyhow!(
                "{} is still working on the last message. Send this when it's done.",
                self.name
            ));
        }
        self.interrupted.store(false, Ordering::SeqCst);
        let first = self.protocol.lock().command(text);
        match first {
            Ok(first) => {
                self.run(first);
                Ok(())
            }
            Err(e) => {
                self.running.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    fn run(&self, first: (Command, Option<String>)) {
        let protocol = self.protocol.clone();
        let tx = self.tx.clone();
        let slot = self.child.clone();
        let running = self.running.clone();
        let interrupted = self.interrupted.clone();
        let dead = self.dead.clone();
        let _ = std::thread::Builder::new()
            .name("agent-turn".into())
            .spawn(move || {
                let tail = Tail::default();
                let mut next = Some(first);
                let mut end = None;
                while let Some((mut command, stdin)) = next.take() {
                    if dead.load(Ordering::SeqCst) {
                        break;
                    }
                    let spawned = command
                        .stdin(if stdin.is_some() {
                            Stdio::piped()
                        } else {
                            Stdio::null()
                        })
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .spawn()
                        .with_context(|| {
                            format!("couldn't start {}", command.get_program().to_string_lossy())
                        });
                    let mut process = match spawned {
                        Ok(p) => p,
                        Err(e) => {
                            end = Some(child::result(Instant::now(), Some(format!("{e:#}"))));
                            break;
                        }
                    };
                    if let (Some(text), Some(mut input)) = (stdin, process.stdin.take()) {
                        let _ = input.write_all(text.as_bytes());
                        // Dropping it closes stdin: the program reads to the end.
                    }
                    let stdout = process.stdout.take();
                    if let Some(stderr) = process.stderr.take() {
                        child::forward_stderr(stderr, tx.clone(), tail.clone());
                    }
                    *slot.lock() = Some(process);
                    protocol.lock().started(&tx);
                    if let Some(stdout) = stdout {
                        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                            protocol.lock().line(&tx, &line);
                        }
                    }
                    let code = slot
                        .lock()
                        .take()
                        .and_then(|mut p| p.wait().ok())
                        .and_then(|s| s.code());
                    // Let the stderr thread catch up before reading the tail.
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    let stopped = interrupted.load(Ordering::SeqCst);
                    match protocol.lock().finished(&tx, code, &tail, stopped) {
                        Finish::Follow(command, stdin) if !stopped => next = Some((command, stdin)),
                        Finish::Follow(..) => {
                            end = Some(child::result(Instant::now(), Some("Interrupted".into())))
                        }
                        Finish::Done(result) => end = Some(result),
                    }
                    tail.clear();
                }
                // Free before the turn's end goes out, so a queued message can be sent.
                running.store(false, Ordering::SeqCst);
                if let Some(result) = end {
                    child::send(&tx, AgentEvent::TurnEnd(result));
                }
            });
    }

    pub fn interrupt(&self) -> Reply {
        if self.running.load(Ordering::SeqCst) {
            self.interrupted.store(true, Ordering::SeqCst);
            self.protocol.lock().interrupt();
            if let Some(p) = self.child.lock().as_mut() {
                let _ = p.kill();
            }
        }
        reply_now(Ok(serde_json::Value::Null))
    }

    pub fn kill(&self) {
        self.dead.store(true, Ordering::SeqCst);
        self.interrupted.store(true, Ordering::SeqCst);
        if let Some(p) = self.child.lock().as_mut() {
            let _ = p.kill();
        }
    }
}

impl<P: TurnProtocol> Drop for Turns<P> {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The arguments for a message: `{prompt}` replaced by it, or it last.
pub(super) fn with_prompt(args: &[String], text: &str) -> Vec<String> {
    if args.iter().any(|a| a.contains("{prompt}")) {
        args.iter().map(|a| a.replace("{prompt}", text)).collect()
    } else {
        let mut args = args.to_vec();
        args.push(text.to_string());
        args
    }
}

/// A plain program: the message as an argument, stdout as the reply.
struct Plain {
    options: AgentOptions,
    turn: u64,
    blocks: Blocks,
    started: Instant,
}

impl TurnProtocol for Plain {
    fn command(&mut self, text: &str) -> Result<(Command, Option<String>)> {
        let mut command = child::command(&self.options, "")?;
        command.args(with_prompt(&self.options.extra_args, text));
        let command = child::placed(command, &self.options)?;
        self.turn += 1;
        self.blocks = Blocks::new(format!("cli-{}", self.turn));
        self.started = Instant::now();
        Ok((command, None))
    }

    fn started(&mut self, tx: &Tx) {
        self.blocks.start(tx);
    }

    fn line(&mut self, tx: &Tx, line: &str) {
        let mut line = crate::transcript::strip_ansi(line);
        line.push('\n');
        self.blocks.text(tx, &line);
    }

    fn finished(&mut self, tx: &Tx, code: Option<i32>, stderr: &Tail, interrupted: bool) -> Finish {
        self.blocks.close(tx);
        let error = match code {
            Some(0) => None,
            _ if interrupted => Some("Interrupted".into()),
            code => {
                let mut text = match code {
                    Some(c) => format!("{} exited with code {c}.", self.options.display_name()),
                    None => format!("{} stopped.", self.options.display_name()),
                };
                let tail = stderr.text();
                if !tail.is_empty() {
                    text.push_str("\n\n");
                    text.push_str(&tail);
                }
                Some(text)
            }
        };
        Finish::Done(child::result(self.started, error))
    }
}

struct Cli {
    turns: Turns<Plain>,
}

pub(super) fn spawn(options: &AgentOptions) -> Result<(Arc<dyn Agent>, Updates)> {
    if options.program.is_none() {
        return Err(anyhow!("The agent has no program."));
    }
    // Fails early when the program or folder is missing.
    child::command(options, "")?;
    let (tx, rx) = mpsc::unbounded();
    child::started(&tx, options, "");
    child::notice(
        &tx,
        NoticeKind::Info,
        format!(
            "{} runs once for each message and doesn't see earlier ones.",
            options.display_name()
        ),
    );
    let plain = Plain {
        options: options.clone(),
        turn: 0,
        blocks: Blocks::new("cli-0"),
        started: Instant::now(),
    };
    Ok((
        Arc::new(Cli {
            turns: Turns::new(options.display_name(), plain, tx),
        }),
        rx,
    ))
}

impl Agent for Cli {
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

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;

    use super::super::{AgentKind, AgentUpdate};
    use super::*;

    #[test]
    fn prompt_goes_last_or_in_place() {
        let args = vec!["exec".to_string()];
        assert_eq!(with_prompt(&args, "hi"), ["exec", "hi"]);
        let args = vec!["-p".to_string(), "say: {prompt}".to_string()];
        assert_eq!(with_prompt(&args, "hi"), ["-p", "say: hi"]);
    }

    /// Over SSH the program runs on that computer, in the folder there, without this
    /// computer's environment variables.
    #[cfg(unix)]
    #[test]
    fn a_program_runs_over_ssh_in_the_folder_there() {
        let mut options = AgentOptions::new("~/work/shop");
        options.kind = AgentKind::Cli;
        options.program = Some("/opt/tools/bin/echo".into());
        options.env = vec![("SECRET".into(), "x".into())];
        options.extra_args = vec!["you said:".into()];
        options.environment = crate::Environment::Ssh {
            host: "me@box".into(),
        };
        if crate::env::find_program("ssh").is_none() {
            return;
        }
        let mut plain = Plain {
            options,
            turn: 0,
            blocks: Blocks::new("t"),
            started: Instant::now(),
        };
        let (command, _) = plain.command("hi there").unwrap();
        assert!(command.get_program().to_string_lossy().ends_with("ssh"));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"me@box".to_string()));
        let remote = args.last().unwrap();
        assert!(remote.contains("cd \"$HOME\"/work/shop &&"), "{remote}");
        assert!(remote.contains("exec echo"), "{remote}");
        assert!(remote.contains("hi there"), "{remote}");
        assert!(!command.get_envs().any(|(k, _)| k == "SECRET"));

        plain.options.sandbox_profile = Some("(version 1)".into());
        assert!(plain.command("hi").is_err());
    }

    /// `echo` as an agent: the message comes back as the reply.
    #[cfg(unix)]
    #[test]
    fn runs_a_program_per_message() {
        let mut options = AgentOptions::new(std::env::temp_dir());
        options.kind = AgentKind::Cli;
        options.program = Some("/bin/echo".into());
        options.extra_args = vec!["you said:".into()];
        let (agent, mut updates) = spawn(&options).unwrap();
        agent.send_user("hello", &[]).unwrap();
        let mut text = String::new();
        futures::executor::block_on(async {
            while let Some(u) = updates.next().await {
                match u {
                    AgentUpdate::Event(AgentEvent::BlockDelta {
                        delta: crate::protocol::Delta::Text(t),
                        ..
                    }) => text.push_str(&t),
                    AgentUpdate::Event(AgentEvent::TurnEnd(r)) => {
                        assert!(!r.is_error);
                        break;
                    }
                    _ => {}
                }
            }
        });
        assert_eq!(text, "you said: hello\n");
    }
}
