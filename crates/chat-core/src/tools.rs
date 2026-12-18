//! How tool calls read on screen: a kind (for the icon), a verb and a subject ("Ran
//! `cargo test`", "Edited src/main.rs"), and for file edits a unified diff.
//!
//! These are the chat's tool names: Claude Code's built-in tools, which other backends
//! translate their calls into (see [`crate::agent`]), plus `FileChange`. MCP tools
//! (`mcp__server__tool`) show their server and tool; anything else shows its name and
//! first string argument.

use std::path::Path;

use serde_json::Value;

use super::env;

/// What kind of tool, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Write,
    Bash,
    Search,
    Web,
    Agent,
    Todo,
    Plan,
    Question,
    Mcp,
    Other,
}

/// A tool call as one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolSummary {
    pub kind: ToolKind,
    /// "Read", "Ran", "Edited" (past tense once finished: see [`summarize`]).
    pub verb: String,
    /// The file, command, pattern or URL.
    pub subject: String,
    /// Shown as code (a command, a pattern).
    pub subject_is_code: bool,
    /// More, quieter: line ranges, the search folder, Bash's description.
    pub detail: Option<String>,
}

fn s<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
}

/// A path as the user thinks of it: relative to the project when inside it.
pub fn display_path(path: &str, cwd: &Path) -> String {
    let p = Path::new(path);
    match p.strip_prefix(cwd) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => env::tildify(p),
    }
}

/// Splits `mcp__server__tool`.
pub fn mcp_parts(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    Some((server, tool))
}

/// Describes a call. `finished` picks the past tense.
/// `"Question?"="Answer"` pairs from an AskUserQuestion result.
pub fn question_answers(result: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut rest = result;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(q_end) = after.find("\"=\"") else {
            break;
        };
        let question = &after[..q_end];
        let tail = &after[q_end + 3..];
        let Some(a_end) = tail.find('"') else { break };
        pairs.push((question.to_string(), tail[..a_end].to_string()));
        rest = &tail[a_end + 1..];
    }
    pairs
}

/// The plain verb, for a call that is waiting, was denied or was stopped ("Run", not
/// "Running" or "Ran"). `None` keeps the summary's own (MCP and unknown tools).
pub fn base_verb(kind: ToolKind) -> Option<&'static str> {
    Some(match kind {
        ToolKind::Read => "Read",
        ToolKind::Edit => "Edit",
        ToolKind::Write => "Write",
        ToolKind::Bash => "Run",
        ToolKind::Search => "Search",
        ToolKind::Web => "Fetch",
        ToolKind::Agent => "Task",
        ToolKind::Todo => "Update tasks",
        ToolKind::Plan => "Plan",
        ToolKind::Question => "Ask",
        ToolKind::Mcp | ToolKind::Other => return None,
    })
}

pub fn summarize(name: &str, input: &Value, cwd: &Path, finished: bool) -> ToolSummary {
    let verb = |now: &str, done: &str| {
        if finished {
            done.to_string()
        } else {
            now.to_string()
        }
    };
    let path = |key: &str| {
        s(input, key)
            .map(|p| display_path(p, cwd))
            .unwrap_or_default()
    };
    let plain = |kind, verb: String, subject: String, detail: Option<String>| ToolSummary {
        kind,
        verb,
        subject,
        subject_is_code: false,
        detail,
    };
    let code = |kind, verb: String, subject: String, detail: Option<String>| ToolSummary {
        kind,
        verb,
        subject,
        subject_is_code: true,
        detail,
    };
    match name {
        "Read" | "NotebookRead" => {
            let detail = match (
                input.get("offset").and_then(Value::as_u64),
                input.get("limit").and_then(Value::as_u64),
            ) {
                (Some(o), Some(l)) => Some(format!("lines {o}–{}", o + l.saturating_sub(1))),
                (Some(o), None) => Some(format!("from line {o}")),
                (None, Some(l)) => Some(format!("first {l} lines")),
                _ => None,
            };
            plain(
                ToolKind::Read,
                verb("Reading", "Read"),
                path(if name == "Read" {
                    "file_path"
                } else {
                    "notebook_path"
                }),
                detail,
            )
        }
        "Edit" | "MultiEdit" | "NotebookEdit" => {
            let key = if name == "NotebookEdit" {
                "notebook_path"
            } else {
                "file_path"
            };
            plain(ToolKind::Edit, verb("Editing", "Edited"), path(key), None)
        }
        "Write" => plain(
            ToolKind::Write,
            verb("Writing", "Wrote"),
            path("file_path"),
            None,
        ),
        // A change an agent reports without its text (Codex, ACP): `kind` is `add`,
        // `update` or `delete`.
        "FileChange" => {
            let (kind, now, done) = match s(input, "kind") {
                Some("add") => (ToolKind::Write, "Creating", "Created"),
                Some("delete") => (ToolKind::Edit, "Deleting", "Deleted"),
                _ => (ToolKind::Edit, "Editing", "Edited"),
            };
            plain(kind, verb(now, done), path("file_path"), None)
        }
        "Bash" | "BashOutput" | "KillShell" | "KillBash" => {
            let command = s(input, "command").unwrap_or_default().to_string();
            let detail = s(input, "description").map(str::to_string);
            match name {
                "Bash" => code(ToolKind::Bash, verb("Running", "Ran"), command, detail),
                "BashOutput" => plain(
                    ToolKind::Bash,
                    verb("Reading output", "Read output"),
                    s(input, "bash_id").unwrap_or_default().into(),
                    None,
                ),
                _ => plain(
                    ToolKind::Bash,
                    verb("Stopping", "Stopped"),
                    s(input, "shell_id")
                        .or(s(input, "bash_id"))
                        .unwrap_or_default()
                        .into(),
                    None,
                ),
            }
        }
        "Grep" => {
            let mut detail = Vec::new();
            if let Some(p) = s(input, "path") {
                detail.push(format!("in {}", display_path(p, cwd)));
            }
            if let Some(g) = s(input, "glob").or(s(input, "type")) {
                detail.push(g.to_string());
            }
            code(
                ToolKind::Search,
                verb("Searching", "Searched"),
                s(input, "pattern").unwrap_or_default().into(),
                (!detail.is_empty()).then(|| detail.join(" · ")),
            )
        }
        "Glob" | "LS" => {
            let detail = s(input, "path").map(|p| format!("in {}", display_path(p, cwd)));
            let subject = s(input, "pattern")
                .map(str::to_string)
                .unwrap_or_else(|| path("path"));
            code(ToolKind::Search, verb("Finding", "Found"), subject, detail)
        }
        "WebFetch" => plain(
            ToolKind::Web,
            verb("Fetching", "Fetched"),
            s(input, "url").unwrap_or_default().into(),
            None,
        ),
        "WebSearch" => plain(
            ToolKind::Web,
            verb("Searching the web", "Searched the web"),
            s(input, "query").unwrap_or_default().into(),
            None,
        ),
        "Task" | "Agent" => {
            let agent = s(input, "subagent_type").map(str::to_string);
            plain(
                ToolKind::Agent,
                verb("Running agent", "Agent"),
                s(input, "description").unwrap_or("task").into(),
                agent,
            )
        }
        "TodoWrite" => plain(
            ToolKind::Todo,
            verb("Updating", "Updated"),
            "the task list".into(),
            None,
        ),
        "ExitPlanMode" => plain(
            ToolKind::Plan,
            verb("Proposing", "Proposed"),
            "a plan".into(),
            None,
        ),
        "AskUserQuestion" => {
            let first = input
                .pointer("/questions/0/question")
                .and_then(Value::as_str)
                .unwrap_or("a question");
            plain(
                ToolKind::Question,
                verb("Asking", "Asked"),
                first.into(),
                None,
            )
        }
        "Skill" => plain(
            ToolKind::Other,
            verb("Using skill", "Used skill"),
            s(input, "skill")
                .or(s(input, "command"))
                .unwrap_or_default()
                .into(),
            None,
        ),
        "SlashCommand" => code(
            ToolKind::Other,
            verb("Running", "Ran"),
            s(input, "command").unwrap_or_default().into(),
            None,
        ),
        _ => {
            if let Some((server, tool)) = mcp_parts(name) {
                return plain(
                    ToolKind::Mcp,
                    tool.replace('_', " "),
                    first_string(input).unwrap_or_default(),
                    Some(server.to_string()),
                );
            }
            plain(
                ToolKind::Other,
                name.to_string(),
                first_string(input).unwrap_or_default(),
                None,
            )
        }
    }
}

/// The first short string argument, as a hint of what a call is about.
fn first_string(input: &Value) -> Option<String> {
    let obj = input.as_object()?;
    obj.values().find_map(|v| {
        v.as_str()
            .filter(|s| !s.is_empty() && s.len() < 200)
            .map(|s| s.lines().next().unwrap_or(s).to_string())
    })
}

/// A file change as a unified diff (for the diff view), from Claude Code's structured
/// patch when the result has one, else from the call's input.
pub fn file_diff(name: &str, input: &Value, details: Option<&Value>, cwd: &Path) -> Option<String> {
    let path = s(input, "file_path").or(s(input, "notebook_path"))?;
    let shown = display_path(path, cwd);
    let shown = shown.trim_start_matches("~/").trim_start_matches('/');
    if let Some(patch) = details
        .and_then(|d| d.get("structuredPatch"))
        .and_then(Value::as_array)
        .filter(|p| !p.is_empty())
    {
        let mut out = format!("--- a/{shown}\n+++ b/{shown}\n");
        for hunk in patch {
            let n = |k: &str| hunk.get(k).and_then(Value::as_u64).unwrap_or(0);
            out.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                n("oldStart"),
                n("oldLines"),
                n("newStart"),
                n("newLines")
            ));
            for line in hunk
                .get("lines")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                out.push_str(line.as_str().unwrap_or(""));
                out.push('\n');
            }
        }
        return Some(out);
    }
    match name {
        "Edit" => Some(diff_texts(
            shown,
            s(input, "old_string").unwrap_or(""),
            s(input, "new_string").unwrap_or(""),
        )),
        "MultiEdit" => {
            let edits = input.get("edits")?.as_array()?;
            let mut out = String::new();
            for (i, e) in edits.iter().enumerate() {
                let d = diff_texts(
                    shown,
                    s(e, "old_string").unwrap_or(""),
                    s(e, "new_string").unwrap_or(""),
                );
                // One header for the file.
                out.push_str(if i == 0 {
                    &d
                } else {
                    d.split_once("+++")
                        .and_then(|(_, r)| r.split_once('\n'))
                        .map_or("", |(_, r)| r)
                });
            }
            Some(out)
        }
        "Write" => {
            let content = s(input, "content").unwrap_or("");
            let lines = content.lines().count();
            let mut out = format!("--- /dev/null\n+++ b/{shown}\n@@ -0,0 +1,{lines} @@\n");
            for line in content.lines() {
                out.push('+');
                out.push_str(line);
                out.push('\n');
            }
            Some(out)
        }
        _ => None,
    }
}

/// A unified diff between two snippets (line numbers are relative to the snippet).
pub fn diff_texts(path: &str, old: &str, new: &str) -> String {
    let diff = similar::TextDiff::from_lines(old, new);
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
        let text = hunk.to_string();
        out.push_str(&text);
        if !text.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// Lines added and removed in a unified diff.
pub fn diff_stats(patch: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in patch.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// What a Bash call printed: (stdout, stderr), from the structured result when there is
/// one.
pub fn bash_output(text: &str, details: Option<&Value>) -> (String, String) {
    if let Some(d) = details
        && let Some(out) = d.get("stdout").and_then(Value::as_str)
    {
        return (
            out.to_string(),
            d.get("stderr")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
    }
    (text.to_string(), String::new())
}

/// A code-block language for a file, by extension (for showing file contents).
pub fn language_for(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
    {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "json" => "javascript",
        "md" => "markdown",
        "html" | "htm" => "html",
        "css" => "css",
        "sh" | "bash" | "zsh" => "bash",
        _ => "",
    }
}

/// Strips the `cat -n` style line numbers Claude Code's Read tool adds (`   12\tcode`).
pub fn strip_line_numbers(text: &str) -> String {
    let numbered = text.lines().take(5).all(|l| {
        l.trim_start()
            .split_once('\t')
            .is_some_and(|(n, _)| n.trim().chars().all(|c| c.is_ascii_digit()))
    });
    if !numbered {
        return text.to_string();
    }
    text.lines()
        .map(|l| l.split_once('\t').map_or(l, |(_, rest)| rest))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_answers() {
        let text = r#"Your questions have been answered: "Which fruit?"="Pear", "Size?"="Big, small". You can now continue."#;
        assert_eq!(
            question_answers(text),
            vec![
                ("Which fruit?".into(), "Pear".into()),
                ("Size?".into(), "Big, small".into())
            ]
        );
        assert!(question_answers("nothing here").is_empty());
    }

    #[test]
    fn summarizes_calls() {
        let cwd = Path::new("/p");
        let read = summarize(
            "Read",
            &json!({"file_path": "/p/src/a.rs", "offset": 10, "limit": 5}),
            cwd,
            true,
        );
        assert_eq!(
            (
                read.verb.as_str(),
                read.subject.as_str(),
                read.detail.as_deref()
            ),
            ("Read", "src/a.rs", Some("lines 10–14"))
        );
        let bash = summarize(
            "Bash",
            &json!({"command": "cargo test", "description": "Run tests"}),
            cwd,
            false,
        );
        assert_eq!(
            (
                bash.verb.as_str(),
                bash.subject.as_str(),
                bash.subject_is_code
            ),
            ("Running", "cargo test", true)
        );
        let mcp = summarize(
            "mcp__gpui-ide__read_file",
            &json!({"path": "a.rs"}),
            cwd,
            true,
        );
        assert_eq!(
            (
                mcp.kind,
                mcp.verb.as_str(),
                mcp.subject.as_str(),
                mcp.detail.as_deref()
            ),
            (ToolKind::Mcp, "read file", "a.rs", Some("gpui-ide"))
        );
        assert_eq!(
            summarize(
                "Grep",
                &json!({"pattern": "fn main", "path": "/p/src"}),
                cwd,
                true
            )
            .detail
            .as_deref(),
            Some("in src")
        );
    }

    #[test]
    fn diffs_edits() {
        let cwd = Path::new("/p");
        let d = file_diff(
            "Edit",
            &json!({"file_path": "/p/a.rs", "old_string": "a\nb\n", "new_string": "a\nc\n"}),
            None,
            cwd,
        )
        .unwrap();
        assert!(d.starts_with("--- a/a.rs\n+++ b/a.rs\n@@"));
        assert!(d.contains("-b\n+c\n"));
        assert_eq!(diff_stats(&d), (1, 1));

        let details = json!({"structuredPatch": [{"oldStart": 7, "oldLines": 2, "newStart": 7, "newLines": 2, "lines": [" x", "-y", "+z"]}]});
        let d = file_diff(
            "Edit",
            &json!({"file_path": "/p/a.rs"}),
            Some(&details),
            cwd,
        )
        .unwrap();
        assert_eq!(d, "--- a/a.rs\n+++ b/a.rs\n@@ -7,2 +7,2 @@\n x\n-y\n+z\n");

        let w = file_diff(
            "Write",
            &json!({"file_path": "/p/new.txt", "content": "one\ntwo\n"}),
            None,
            cwd,
        )
        .unwrap();
        assert_eq!(
            w,
            "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n"
        );

        let m = file_diff("MultiEdit", &json!({"file_path": "/p/a.rs", "edits": [{"old_string": "a", "new_string": "b"}, {"old_string": "c", "new_string": "d"}]}), None, cwd).unwrap();
        assert_eq!(m.matches("+++").count(), 1);
        assert_eq!(diff_stats(&m), (2, 2));
    }

    #[test]
    fn strips_read_line_numbers() {
        assert_eq!(
            strip_line_numbers("     1\tfn a() {\n     2\t}\n"),
            "fn a() {\n}"
        );
        assert_eq!(strip_line_numbers("plain\ntext"), "plain\ntext");
    }
}
