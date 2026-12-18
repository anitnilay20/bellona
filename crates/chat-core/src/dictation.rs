//! Voice input through a helper program.
//!
//! The helper records from the microphone and writes what it hears as JSON lines:
//! `{"type":"listening"}`, then `{"type":"partial","text":…}` as the words firm up, and
//! `{"type":"final","text":…}` and `{"type":"end"}` once `stop` arrives on its stdin (or
//! stdin closes). `{"type":"error","text":…}` reports a problem. Any program that speaks
//! this works; `gpui-chat-app` builds one on macOS with Apple's speech recognizer.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use futures::channel::mpsc;
use parking_lot::Mutex;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum DictationEvent {
    Listening,
    /// The words so far (replaces the last partial).
    Partial(String),
    Final(String),
    Error(String),
    Ended,
}

pub fn parse_line(line: &str) -> Option<DictationEvent> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let text = || {
        v.get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Some(match v.get("type")?.as_str()? {
        "listening" => DictationEvent::Listening,
        "partial" => DictationEvent::Partial(text()),
        "final" => DictationEvent::Final(text()),
        "error" => DictationEvent::Error(text()),
        "end" => DictationEvent::Ended,
        _ => return None,
    })
}

/// A recording. Dropping it cancels.
pub struct Dictation {
    child: Arc<Mutex<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
}

impl Dictation {
    pub fn start(
        program: &Path,
        args: &[String],
    ) -> Result<(Self, mpsc::UnboundedReceiver<DictationEvent>)> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("couldn't start {}", program.display()))?;
        let stdout = child.stdout.take().context("no stdout")?;
        let stdin = child.stdin.take();
        let child = Arc::new(Mutex::new(child));
        let (tx, rx) = mpsc::unbounded();
        let wait_child = child.clone();
        std::thread::Builder::new()
            .name("dictation".into())
            .spawn(move || {
                let mut ended = false;
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(event) = parse_line(&line) {
                        ended |= event == DictationEvent::Ended;
                        if tx.unbounded_send(event).is_err() {
                            break;
                        }
                    }
                }
                let _ = wait_child.lock().wait();
                if !ended {
                    let _ = tx.unbounded_send(DictationEvent::Ended);
                }
            })?;
        Ok((
            Self {
                child,
                stdin: Mutex::new(stdin),
            },
            rx,
        ))
    }

    /// Stops recording; the last words and `Ended` follow.
    pub fn stop(&self) {
        if let Some(mut stdin) = self.stdin.lock().take() {
            let _ = stdin.write_all(b"stop\n");
        }
    }

    pub fn cancel(&self) {
        self.stdin.lock().take();
        let _ = self.child.lock().kill();
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Puts dictated words after what was typed before recording began.
pub fn join(prefix: &str, words: &str) -> String {
    if prefix.is_empty() || words.is_empty() || prefix.ends_with(char::is_whitespace) {
        format!("{prefix}{words}")
    } else {
        format!("{prefix} {words}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_helper_lines() {
        assert_eq!(
            parse_line(r#"{"type":"partial","text":"add a"}"#),
            Some(DictationEvent::Partial("add a".into()))
        );
        assert_eq!(parse_line(r#"{"type":"end"}"#), Some(DictationEvent::Ended));
        assert_eq!(parse_line("noise"), None);
        assert_eq!(join("Fix", "the bug"), "Fix the bug");
        assert_eq!(join("Fix\n", "it"), "Fix\nit");
        assert_eq!(join("", "hi"), "hi");
    }

    /// A fake helper: the events, `stop` on stdin, and the end.
    #[cfg(unix)]
    #[test]
    fn runs_a_helper() {
        use futures::StreamExt as _;
        let script = std::env::temp_dir().join(format!("gpui-chat-dictate-{}", std::process::id()));
        std::fs::write(
            &script,
            "#!/bin/sh\necho '{\"type\":\"listening\"}'\necho '{\"type\":\"partial\",\"text\":\"hello\"}'\nread cmd\necho \"{\\\"type\\\":\\\"final\\\",\\\"text\\\":\\\"$cmd\\\"}\"\necho '{\"type\":\"end\"}'\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (d, mut rx) = Dictation::start(&script, &[]).unwrap();
        futures::executor::block_on(async {
            assert_eq!(rx.next().await, Some(DictationEvent::Listening));
            assert_eq!(
                rx.next().await,
                Some(DictationEvent::Partial("hello".into()))
            );
            d.stop();
            assert_eq!(rx.next().await, Some(DictationEvent::Final("stop".into())));
            assert_eq!(rx.next().await, Some(DictationEvent::Ended));
        });
        std::fs::remove_file(&script).unwrap();
    }
}
