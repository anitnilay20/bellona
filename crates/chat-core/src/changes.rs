//! The files Claude changed in a conversation, from its Edit, MultiEdit and Write calls.
//!
//! Claude Code's result for each edit carries the file as it was before (`originalFile`;
//! `null` when the call created the file). The first edit of a file gives what it was
//! before the conversation, so each file can be compared with that and put back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::tools;
use super::transcript::{Entry, ToolCall, ToolState};

/// What a file was before the conversation changed it.
#[derive(Clone, Debug, PartialEq)]
pub enum Before {
    /// Its contents.
    Text(String),
    /// It didn't exist: Claude made it.
    Missing,
    /// Not known (an older session, or a tool that doesn't say).
    Unknown,
}

/// One changed file.
#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub path: String,
    pub before: Before,
    /// Edits made to it in the conversation.
    pub edits: usize,
    /// The edits' own diffs, for when the file can't be read.
    pub tool_diffs: Vec<String>,
}

/// A changed file compared with what's on disk now.
#[derive(Clone, Debug, PartialEq)]
pub struct FileState {
    pub change: FileChange,
    /// The whole change as a unified diff.
    pub diff: String,
    pub added: usize,
    pub removed: usize,
    /// The file is back as it was (or gone again, if Claude made it).
    pub unchanged: bool,
}

/// The files edited in `entries` (subagents' edits too), in the order first changed.
pub fn collect(entries: &[Entry], cwd: &Path) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut visit = |tool: &ToolCall| {
        if !matches!(
            tool.name.as_str(),
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit"
        ) || tool.state != ToolState::Done
        {
            return;
        }
        let details = tool.output.as_ref().and_then(|o| o.details.as_ref());
        let Some(path) = details
            .and_then(|d| d.get("filePath"))
            .and_then(Value::as_str)
            .or_else(|| tool.input.get("file_path").and_then(Value::as_str))
            .or_else(|| tool.input.get("notebook_path").and_then(Value::as_str))
        else {
            return;
        };
        let path = absolute(path, cwd);
        let diff = tools::file_diff(&tool.name, &tool.input, details, cwd);
        match index.get(&path) {
            Some(&i) => {
                out[i].edits += 1;
                out[i].tool_diffs.extend(diff);
            }
            None => {
                let before = match details.and_then(|d| d.get("originalFile")) {
                    Some(Value::String(s)) => Before::Text(s.clone()),
                    Some(Value::Null) => Before::Missing,
                    _ => Before::Unknown,
                };
                index.insert(path.clone(), out.len());
                out.push(FileChange {
                    path,
                    before,
                    edits: 1,
                    tool_diffs: diff.into_iter().collect(),
                });
            }
        }
    };
    for entry in entries {
        if let Entry::Tool(tool) = entry {
            visit(tool);
            for child in &tool.children {
                if let Entry::Tool(t) = child {
                    visit(t);
                }
            }
        }
    }
    out
}

fn absolute(path: &str, cwd: &Path) -> String {
    let p = Path::new(path);
    if p.is_absolute() {
        path.to_string()
    } else {
        cwd.join(p).to_string_lossy().into_owned()
    }
}

/// Reads a file's text (`None` if it's gone).
pub type ReadFile<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Compares each file with what's on disk. `read` is `None` when the files can't be read
/// from here (an SSH session): the edits' own diffs are shown instead.
pub fn compare(changes: Vec<FileChange>, cwd: &Path, read: Option<ReadFile>) -> Vec<FileState> {
    changes
        .into_iter()
        .map(|change| {
            let shown = tools::display_path(&change.path, cwd);
            let shown = shown
                .trim_start_matches("~/")
                .trim_start_matches('/')
                .to_string();
            let now = read.map(|read| read(&change.path));
            let (diff, unchanged) = match (&change.before, now) {
                (Before::Text(old), Some(now)) => {
                    let now = now.unwrap_or_default();
                    (tools::diff_texts(&shown, old, &now), *old == now)
                }
                (Before::Missing, Some(Some(now))) => (
                    tools::diff_texts(&shown, "", &now).replacen(
                        &format!("--- a/{shown}"),
                        "--- /dev/null",
                        1,
                    ),
                    false,
                ),
                (Before::Missing, Some(None)) => (String::new(), true),
                _ => (change.tool_diffs.join(""), false),
            };
            let (added, removed) = tools::diff_stats(&diff);
            FileState {
                change,
                diff,
                added,
                removed,
                unchanged,
            }
        })
        .collect()
}

/// Puts a file back as it was before the conversation: its old contents, or, if Claude
/// made it, removes it.
pub fn revert(change: &FileChange) -> std::io::Result<()> {
    match &change.before {
        Before::Text(old) => std::fs::write(&change.path, old),
        Before::Missing => match std::fs::remove_file(&change.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
        Before::Unknown => Err(std::io::Error::other(
            "what the file was before isn't known",
        )),
    }
}

/// Reads a file as text (for [`compare`]).
pub fn read_file(path: &str) -> Option<String> {
    std::fs::read_to_string(PathBuf::from(path)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::ToolOutput;
    use serde_json::json;

    fn edit(name: &str, path: &str, original: Value) -> Entry {
        Entry::Tool(ToolCall {
            id: format!("t-{path}-{original}"),
            name: name.into(),
            input: json!({"file_path": path}),
            input_json: String::new(),
            state: ToolState::Done,
            output: Some(ToolOutput {
                text: String::new(),
                is_error: false,
                images: 0,
                details: Some(json!({"filePath": path, "originalFile": original})),
            }),
            children: Vec::new(),
        })
    }

    #[test]
    fn collects_and_compares() {
        let dir = std::env::temp_dir().join(format!("gpui-chat-changes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt").to_string_lossy().into_owned();
        let b = dir.join("b.txt").to_string_lossy().into_owned();
        std::fs::write(&a, "one\nthree\n").unwrap();
        std::fs::write(&b, "new\n").unwrap();
        let entries = vec![
            edit("Edit", &a, json!("one\ntwo\n")),
            edit("Write", &b, Value::Null),
            edit("Edit", &a, json!("one\nthree-ish\n")),
        ];
        let changes = collect(&entries, &dir);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].edits, 2);
        assert_eq!(changes[0].before, Before::Text("one\ntwo\n".into()));
        assert_eq!(changes[1].before, Before::Missing);

        let states = compare(changes.clone(), &dir, Some(&read_file));
        assert_eq!((states[0].added, states[0].removed), (1, 1));
        assert!(states[1].diff.starts_with("--- /dev/null"));

        revert(&changes[0]).unwrap();
        revert(&changes[1]).unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "one\ntwo\n");
        assert!(!Path::new(&b).exists());
        let states = compare(changes, &dir, Some(&read_file));
        assert!(states.iter().all(|s| s.unchanged));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
