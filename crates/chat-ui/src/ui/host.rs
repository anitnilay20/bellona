//! What a host app hears about: files to open, the commands Claude runs, and local web
//! servers it starts (see [`ChatEvent`]).

use std::path::{Path, PathBuf};

use gpui_kit::*;
use serde_json::Value;

use super::chat_view::{ChatEvent, ChatView};
use crate::chat_core::transcript::{Entry, ToolCall, ToolState};

/// Finds `http://localhost:PORT…`, `http://127.0.0.1:PORT…` and `http://0.0.0.0:PORT…`
/// addresses (0.0.0.0 comes back as localhost). Order kept, duplicates dropped.
pub fn local_urls(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for scheme in ["http://", "https://"] {
        let mut rest = text;
        while let Some(at) = rest.find(scheme) {
            let tail = &rest[at + scheme.len()..];
            let end = tail
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ')' | ']' | '>' | '<' | ',')
                })
                .unwrap_or(tail.len());
            let addr = tail[..end].trim_end_matches(['.', ';', ':']);
            rest = &tail[end..];
            let host_end = addr.find([':', '/']).unwrap_or(addr.len());
            let host = &addr[..host_end];
            if !matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]") {
                continue;
            }
            // A port is what makes it a dev server rather than a mention.
            let after = &addr[host_end..];
            let Some(port) = after.strip_prefix(':') else {
                continue;
            };
            let digits: String = port.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                continue;
            }
            let path = &port[digits.len()..];
            let host = if host == "0.0.0.0" { "localhost" } else { host };
            // Terminal colour codes sometimes stick to the end.
            let path: String = path.chars().take_while(|c| !c.is_control()).collect();
            let url = format!("{scheme}{host}:{digits}{path}");
            if !found.contains(&url) {
                found.push(url);
            }
        }
    }
    found
}

/// The file a Read, Edit, Write or NotebookEdit call is about, and the line a Read starts at.
pub fn tool_file(tool: &ToolCall, cwd: &Path) -> Option<(PathBuf, Option<u32>)> {
    if !matches!(
        tool.name.as_str(),
        "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit"
    ) {
        return None;
    }
    let input = tool.input_or_partial();
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))?
        .as_str()?;
    if path.is_empty() {
        return None;
    }
    let path = Path::new(path);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let line = (tool.name == "Read")
        .then(|| input.get("offset").and_then(Value::as_u64))
        .flatten()
        .map(|l| l.max(1) as u32);
    Some((path, line))
}

/// The text of a finished tool's output: Bash's stdout and stderr when it has them.
fn output_text(tool: &ToolCall) -> Option<String> {
    let output = tool.output.as_ref()?;
    if let Some(details) = &output.details {
        let stdout = details.get("stdout").and_then(Value::as_str).unwrap_or("");
        let stderr = details.get("stderr").and_then(Value::as_str).unwrap_or("");
        if !stdout.is_empty() || !stderr.is_empty() {
            let mut text = stdout.to_string();
            if !stderr.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(stderr);
            }
            return Some(text);
        }
    }
    Some(output.text.clone())
}

fn walk<'a>(entries: &'a [Entry], f: &mut impl FnMut(&'a Entry)) {
    for entry in entries {
        f(entry);
        if let Entry::Tool(tool) = entry {
            walk(&tool.children, f);
        }
    }
}

impl ChatView {
    /// Emits [`ChatEvent::Command`] for Bash calls that started or finished, and
    /// [`ChatEvent::LocalServer`] for local addresses new in tool output or replies.
    pub(crate) fn report_to_host(&mut self, cx: &mut Context<Self>) {
        let mut events = Vec::new();
        let mut text_ix = 0usize;
        let entries = self.transcript.entries();
        walk(entries, &mut |entry| match entry {
            Entry::Tool(tool) => {
                let finished = tool.is_finished();
                if tool.name == "Bash" {
                    let reported = self.host_commands.get(&tool.id).copied();
                    let command = tool
                        .input_or_partial()
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let started =
                        !command.is_empty() && !matches!(tool.state, ToolState::Streaming);
                    if reported.is_none() && started && !finished {
                        self.host_commands.insert(tool.id.clone(), false);
                        events.push(ChatEvent::Command {
                            id: tool.id.clone(),
                            command: command.clone(),
                            output: None,
                            failed: false,
                        });
                    }
                    if reported != Some(true) && finished && !command.is_empty() {
                        self.host_commands.insert(tool.id.clone(), true);
                        let failed = !matches!(tool.state, ToolState::Done)
                            || tool.output.as_ref().is_some_and(|o| o.is_error);
                        events.push(ChatEvent::Command {
                            id: tool.id.clone(),
                            command,
                            output: Some(output_text(tool).unwrap_or_default()),
                            failed,
                        });
                    }
                }
                if finished && self.host_scanned.insert(tool.id.clone()) {
                    for url in output_text(tool)
                        .map(|t| local_urls(&t))
                        .unwrap_or_default()
                    {
                        if self.host_urls.insert(url.clone()) {
                            events.push(ChatEvent::LocalServer(url));
                        }
                    }
                }
            }
            Entry::Text {
                text,
                streaming: false,
            } => {
                text_ix += 1;
                let key = format!("text-{text_ix}-{}", text.len());
                if self.host_scanned.insert(key) {
                    for url in local_urls(text) {
                        if self.host_urls.insert(url.clone()) {
                            events.push(ChatEvent::LocalServer(url));
                        }
                    }
                }
            }
            _ => {}
        });
        for event in events {
            cx.emit(event);
        }
    }

    /// Marks what's in the transcript as already reported (an opened session's history).
    pub(crate) fn mark_reported(&mut self) {
        self.host_commands.clear();
        self.host_scanned.clear();
        self.host_urls.clear();
        let mut text_ix = 0usize;
        let entries = self.transcript.entries();
        let (commands, scanned, urls) = (
            &mut self.host_commands,
            &mut self.host_scanned,
            &mut self.host_urls,
        );
        walk(entries, &mut |entry| match entry {
            Entry::Tool(tool) => {
                if tool.name == "Bash" {
                    commands.insert(tool.id.clone(), true);
                }
                scanned.insert(tool.id.clone());
                urls.extend(
                    output_text(tool)
                        .map(|t| local_urls(&t))
                        .unwrap_or_default(),
                );
            }
            Entry::Text { text, .. } => {
                text_ix += 1;
                scanned.insert(format!("text-{text_ix}-{}", text.len()));
                urls.extend(local_urls(text));
            }
            _ => {}
        });
    }

    /// Asks the host to open a file (when [`super::ChatOptions::file_links`] is on).
    pub(crate) fn open_file(&mut self, path: PathBuf, line: Option<u32>, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::OpenFile { path, line });
    }
}

#[cfg(test)]
mod tests {
    use super::local_urls;

    #[test]
    fn finds_local_servers() {
        let out = "  VITE v5.0  ready\n  ➜  Local:   http://localhost:5173/\n  ➜  Network: use --host\nAlso http://127.0.0.1:8000. and http://0.0.0.0:3000, see https://example.com:443 and http://localhost/docs";
        assert_eq!(
            local_urls(out),
            vec![
                "http://localhost:5173/",
                "http://127.0.0.1:8000",
                "http://localhost:3000"
            ]
        );
        assert_eq!(
            local_urls("open `http://localhost:5173/app?x=1`"),
            vec!["http://localhost:5173/app?x=1"]
        );
        assert!(local_urls("nothing here").is_empty());
    }
}
