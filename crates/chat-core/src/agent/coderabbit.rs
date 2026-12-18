//! CodeRabbit's cloud Coding Agent: the first message starts a task (`coderabbit code new
//! --agent --private --resume -`), later ones continue it (`coderabbit code resume --agent
//! <task> -m -`), and an answer to the agent's question goes back with `--answer -`, filled
//! into the question's `answerTemplate`. Messages go on stdin.
//!
//! The NDJSON records (the ones Bellona's review gate reads too): `status` with
//! `task_submitted` (`taskId`, `url`), `complete` / `turn_completed` (`turn.finalReply`),
//! `error` / `turn_failed` (`turn.errorMessage` or `message`), `answer_question`
//! (`message`, `answerTemplate`). Other records with a `message` show as the agent's
//! activity. Exit code 4 means the 9-minute watch ended: the turn is followed again.
//!
//! The task runs in CodeRabbit's cloud from the branch pushed to `origin`.
//!
//! Slash commands run the task's other commands, their output shown as the reply:
//! `/ask <question>` (a side question, `code ask`), `/plan [approve]`, `/goal [objective |
//! clear]` and `/push [stacked]`.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use futures::channel::mpsc;
use serde_json::Value;

use super::child::{self, Blocks, Tail, Tx};
use super::cli::{Finish, TurnProtocol, Turns};
use super::event::{AgentEvent, Block, ImageData, NoticeKind, SlashCommand, TurnResult};
use super::{Agent, AgentOptions, Reply, Updates, slash_command};

struct CodeRabbit {
    turns: Turns<Rabbit>,
}

struct Rabbit {
    options: AgentOptions,
    task: Option<String>,
    /// The pending question's answer template: the next message answers it.
    question: Option<Value>,
    turn: u64,
    started: Instant,
    end: Option<TurnResult>,
    /// This run is a task command (`/ask`, `/plan`…): its output is the reply.
    side: Option<Blocks>,
}

pub(super) fn spawn(options: &AgentOptions) -> Result<(Arc<dyn Agent>, Updates)> {
    child::command(options, "coderabbit")?;
    let (tx, rx) = mpsc::unbounded();
    let task = options.resume.clone().filter(|r| !r.is_empty());
    child::started(&tx, options, task.as_deref().unwrap_or(""));
    child::send(&tx, AgentEvent::Commands(commands()));
    let rabbit = Rabbit {
        options: options.clone(),
        task,
        question: None,
        turn: 0,
        started: Instant::now(),
        end: None,
        side: None,
    };
    Ok((
        Arc::new(CodeRabbit {
            turns: Turns::new(options.display_name(), rabbit, tx),
        }),
        rx,
    ))
}

impl Agent for CodeRabbit {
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

/// The task commands offered with a slash.
fn commands() -> Vec<SlashCommand> {
    let command = |name: &str, description: &str, hint: &str| SlashCommand {
        name: name.into(),
        description: description.into(),
        argument_hint: hint.into(),
    };
    vec![
        command(
            "ask",
            "Ask a side question about the task (it keeps running; billed)",
            "<question>",
        ),
        command(
            "goal",
            "Show, set or clear the task's goal",
            "[objective | clear]",
        ),
        command(
            "plan",
            "Show the task's plan, or approve it as a reviewer",
            "[approve]",
        ),
        command(
            "push",
            "Commit and push the task's changes, or open a new pull request",
            "[stacked]",
        ),
    ]
}

impl Rabbit {
    /// A task command's run, or `None` when the message isn't one.
    fn task_command(&self, text: &str) -> Option<Result<(Command, Option<String>)>> {
        let (name, rest) = slash_command(text)?;
        if !matches!(name, "ask" | "goal" | "plan" | "push") {
            return None;
        }
        let Some(task) = &self.task else {
            return Some(Err(anyhow!(
                "/{name} works on CodeRabbit's task: send a message first to start one."
            )));
        };
        Some((|| {
            let mut command = child::command(&self.options, "coderabbit")?;
            command.args(["code", name, task]);
            let stdin = match (name, rest) {
                ("ask", "") => return Err(anyhow!("Type the question after /ask.")),
                ("ask", question) => {
                    command.arg("-");
                    Some(question.to_string())
                }
                ("goal", "") | ("plan", "") | ("push", "") => None,
                ("goal", "clear") => {
                    command.arg("--clear");
                    None
                }
                ("goal", objective) => {
                    command.args(["--set", "-"]);
                    Some(objective.to_string())
                }
                ("plan", "approve") => {
                    command.arg("--approve");
                    None
                }
                ("push", "stacked") => {
                    command.arg("--stacked");
                    None
                }
                (_, other) => return Err(anyhow!("/{name} doesn't take \"{other}\".")),
            };
            Ok((command, stdin))
        })())
    }

    fn follow(&self, task: &str) -> Result<Command> {
        let mut command = child::command(&self.options, "coderabbit")?;
        command.args(["code", "resume", "--agent", task]);
        Ok(command)
    }

    fn say(&self, tx: &Tx, text: String) {
        child::send(
            tx,
            AgentEvent::Message {
                message_id: format!("coderabbit-{}-{}", self.turn, text.len()),
                model: None,
                blocks: vec![Block::Text(text)],
                parent: None,
                error: None,
            },
        );
    }
}

impl TurnProtocol for Rabbit {
    fn command(&mut self, text: &str) -> Result<(Command, Option<String>)> {
        self.side = None;
        if let Some(run) = self.task_command(text) {
            let run = run?;
            self.turn += 1;
            self.started = Instant::now();
            self.end = None;
            self.side = Some(Blocks::new(format!("coderabbit-side-{}", self.turn)));
            return Ok(run);
        }
        self.turn += 1;
        self.started = Instant::now();
        self.end = None;
        let question = self.question.take();
        let (command, stdin) = match (&self.task, question) {
            (None, _) => {
                let mut command = child::command(&self.options, "coderabbit")?;
                command.args(["code", "new", "--agent", "--resume"]);
                if !self.options.extra_args.iter().any(|a| a == "--private") {
                    command.arg("--private");
                }
                command.args(&self.options.extra_args);
                command.arg("-");
                (command, text.to_string())
            }
            (Some(task), Some(template)) => {
                let mut command = self.follow(task)?;
                command.args(["--answer", "-"]);
                (command, fill_answer(&template, text))
            }
            (Some(task), None) => {
                let mut command = self.follow(task)?;
                command.args(["-m", "-"]);
                (command, text.to_string())
            }
        };
        Ok((command, Some(stdin)))
    }

    fn started(&mut self, tx: &Tx) {
        if let Some(blocks) = &mut self.side {
            blocks.start(tx);
            return;
        }
        child::send(
            tx,
            AgentEvent::MessageStart {
                message_id: format!("coderabbit-{}", self.turn),
                model: None,
                parent: None,
            },
        );
    }

    fn line(&mut self, tx: &Tx, line: &str) {
        if let Some(blocks) = &mut self.side {
            let mut line = crate::transcript::strip_ansi(line);
            line.push('\n');
            blocks.text(tx, &line);
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            return;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let kind = s("type").unwrap_or_default();
        let status = s("status").unwrap_or_default();
        let turn = |k: &str| {
            v.get("turn")
                .and_then(|t| t.get(k))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        if status == "task_submitted" {
            if let Some(task) = s("taskId") {
                child::started(tx, &self.options, &task);
                self.task = Some(task);
            }
            if let Some(url) = s("url") {
                child::notice(tx, NoticeKind::Info, format!("Cloud task started: {url}"));
            }
        } else if kind == "complete" || status == "turn_completed" {
            if let Some(reply) = turn("finalReply")
                .or(s("message"))
                .filter(|r| !r.is_empty())
            {
                self.say(tx, reply);
            }
            self.end = Some(child::result(self.started, None));
        } else if kind == "error" || status == "turn_failed" {
            let error = turn("errorMessage")
                .or(s("message"))
                .unwrap_or_else(|| "The CodeRabbit turn failed.".into());
            self.end = Some(child::result(self.started, Some(error)));
        } else if status == "answer_question" {
            let template = match v.get("answerTemplate") {
                Some(Value::String(t)) => {
                    serde_json::from_str(t).unwrap_or(Value::String(t.clone()))
                }
                Some(t) => t.clone(),
                None => Value::Null,
            };
            self.question = Some(template);
            let question = s("message").unwrap_or_else(|| "CodeRabbit has a question.".into());
            self.say(tx, format!("{question}\n\n*Reply to answer.*"));
            self.end = Some(child::result(self.started, None));
        } else if let Some(message) = s("message").filter(|m| !m.is_empty()) {
            child::send(tx, AgentEvent::Activity(Some(message)));
        }
    }

    fn finished(
        &mut self,
        _tx: &Tx,
        code: Option<i32>,
        stderr: &Tail,
        interrupted: bool,
    ) -> Finish {
        if let Some(mut blocks) = self.side.take() {
            blocks.close(_tx);
            let error = match code {
                Some(0) => None,
                _ if interrupted => Some("Interrupted".to_string()),
                _ => Some(match stderr.text() {
                    tail if tail.is_empty() => "The CodeRabbit command failed.".to_string(),
                    tail => tail,
                }),
            };
            return Finish::Done(child::result(self.started, error));
        }
        if let Some(end) = self.end.take() {
            return Finish::Done(end);
        }
        if code == Some(4)
            && !interrupted
            && let Some(task) = &self.task
            && let Ok(command) = self.follow(task)
        {
            return Finish::Follow(command, None);
        }
        let error = if interrupted {
            "Interrupted".to_string()
        } else {
            let mut text = match code {
                Some(c) => format!("CodeRabbit stopped (exit code {c})."),
                None => "CodeRabbit stopped.".to_string(),
            };
            let tail = stderr.text();
            if !tail.is_empty() {
                text.push_str("\n\n");
                text.push_str(&tail);
            }
            text
        };
        Finish::Done(child::result(self.started, Some(error)))
    }

    fn interrupt(&mut self) {
        // Following is only a view: stop the task's turn too (not for a task command).
        if self.side.is_none()
            && let Some(task) = &self.task
            && let Ok(mut command) = child::command(&self.options, "coderabbit")
        {
            let _ = command
                .args(["code", "cancel", task])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

/// The user's reply as the answer the question's template asks for: JSON as typed, or
/// the template with its placeholders (empty strings, `<…>`) filled with the reply.
fn fill_answer(template: &Value, text: &str) -> String {
    if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(text.trim()) {
        return v.to_string();
    }
    fn fill(v: &mut Value, text: &str, filled: &mut bool) {
        match v {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() || (t.starts_with('<') && t.ends_with('>')) || t == "..." {
                    *s = text.to_string();
                    *filled = true;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| fill(i, text, filled)),
            Value::Object(map) => map.values_mut().for_each(|i| fill(i, text, filled)),
            _ => {}
        }
    }
    let mut answer = template.clone();
    let mut filled = false;
    fill(&mut answer, text, &mut filled);
    match answer {
        Value::Object(mut map) if !filled => {
            map.insert("answer".into(), Value::String(text.into()));
            Value::Object(map).to_string()
        }
        Value::Object(_) | Value::Array(_) => answer.to_string(),
        _ => serde_json::json!({ "answer": text }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use serde_json::json;

    use super::super::AgentUpdate;
    use super::*;

    #[test]
    fn fills_answer_templates() {
        let t = json!({"questionId": "q1", "answer": "<your answer>"});
        assert_eq!(
            serde_json::from_str::<Value>(&fill_answer(&t, "Use Postgres")).unwrap(),
            json!({"questionId": "q1", "answer": "Use Postgres"})
        );
        // JSON typed by the user goes as is.
        assert_eq!(fill_answer(&t, r#"{"answer":"x"}"#), r#"{"answer":"x"}"#);
        assert_eq!(fill_answer(&Value::Null, "yes"), r#"{"answer":"yes"}"#);
    }

    #[test]
    fn reads_a_task() {
        let (tx, rx) = mpsc::unbounded();
        let mut options = AgentOptions::new(std::env::temp_dir());
        // Any program: only the arguments are checked.
        options.program = Some("/bin/echo".into());
        let mut r = Rabbit {
            options,
            task: None,
            question: None,
            turn: 1,
            started: Instant::now(),
            end: None,
            side: None,
        };
        r.line(&tx, r#"{"type":"status","phase":"code","status":"task_submitted","taskId":"task-123","url":"https://app.coderabbit.ai/code/tasks/task-123","message":"Cloud task task-123 submitted."}"#);
        r.line(&tx, r#"{"type":"status","message":"Running tests"}"#);
        r.line(&tx, r#"{"type":"complete","phase":"code","status":"turn_completed","taskId":"task-123","turn":{"outcome":"completed","outputKind":"patch","finalReply":"Added regression test."}}"#);
        assert_eq!(r.task.as_deref(), Some("task-123"));
        let Finish::Done(end) = r.finished(&tx, Some(0), &Tail::default(), false) else {
            panic!("ended")
        };
        assert!(!end.is_error);
        drop(tx);
        let events: Vec<_> = futures::executor::block_on(rx.collect::<Vec<_>>());
        assert!(events.iter().any(|e| matches!(e, AgentUpdate::Event(AgentEvent::Activity(Some(a))) if a == "Running tests")));
        assert!(events.iter().any(|e| matches!(e, AgentUpdate::Event(AgentEvent::Message { blocks, .. }) if blocks == &vec![Block::Text("Added regression test.".into())])));
        // The next message continues the task.
        let (command, stdin) = r.command("Also update the docs").unwrap();
        let args: Vec<_> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["code", "resume", "--agent", "task-123", "-m", "-"]);
        assert_eq!(stdin.as_deref(), Some("Also update the docs"));
        // Slash commands run the task's commands, a pending question stays pending.
        r.question = Some(json!({"answer": ""}));
        let mut run = |text: &str| {
            r.command(text).map(|(command, stdin)| {
                let args: Vec<String> = command
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                (args.join(" "), stdin)
            })
        };
        assert_eq!(
            run("/ask why?").unwrap(),
            ("code ask task-123 -".into(), Some("why?".into()))
        );
        assert_eq!(
            run("/push stacked").unwrap().0,
            "code push task-123 --stacked"
        );
        assert_eq!(run("/goal clear").unwrap().0, "code goal task-123 --clear");
        assert!(r.side.is_some() && r.question.is_some());
        assert!(r.command("/ask").is_err());
        // Not a task command: an answer to the question.
        let (_, stdin) = r.command("/tmp is fine").unwrap();
        assert_eq!(stdin.as_deref(), Some(r#"{"answer":"/tmp is fine"}"#));
        assert!(r.side.is_none());
    }
}
