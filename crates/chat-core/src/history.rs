//! Past conversations: the transcripts Claude Code saves under
//! `~/.claude/projects/<folder>/<session id>.jsonl`, where `<folder>` is the project path
//! with every character but letters and digits replaced by `-`.
//!
//! The same folder holds sessions started from the terminal, the desktop app and this
//! screen, so all of them can be continued here (`--resume <id>`).

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::env;
use super::protocol::{self, Event};

/// A saved conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    /// Its title (set by the user or Claude Code), else its last prompt.
    pub title: String,
    pub modified: SystemTime,
    pub path: PathBuf,
}

/// Claude Code's settings folder (`$CLAUDE_CONFIG_DIR`, else `~/.claude`).
pub fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home().map(|h| h.join(".claude")))
}

/// The folder name Claude Code files a project's sessions under.
pub fn encode_project(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub fn project_dir(cwd: &Path) -> Option<PathBuf> {
    Some(claude_dir()?.join("projects").join(encode_project(cwd)))
}

/// The settings folder of an agent started with `vars` (its own `CLAUDE_CONFIG_DIR`, else
/// [`claude_dir`]).
pub fn claude_dir_for(vars: &[(String, String)]) -> Option<PathBuf> {
    vars.iter()
        .rev()
        .find(|(k, v)| k == "CLAUDE_CONFIG_DIR" && !v.is_empty())
        .map(|(_, v)| env::expand_tilde(v))
        .or_else(claude_dir)
}

/// Where an agent started with `vars` keeps the project's sessions.
pub fn project_dir_for(vars: &[(String, String)], cwd: &Path) -> Option<PathBuf> {
    Some(
        claude_dir_for(vars)?
            .join("projects")
            .join(encode_project(cwd)),
    )
}

/// The project's sessions, newest first (at most `limit`).
pub fn list_sessions(cwd: &Path, limit: usize) -> Vec<SessionSummary> {
    let Some(dir) = project_dir(cwd) else {
        return Vec::new();
    };
    list_sessions_in(&dir, limit)
}

/// Where Bellona stores local chat transcripts for non-Claude agents (Codex, ACP, etc.).
pub fn bellona_sessions_dir_for(cwd: &Path) -> Option<PathBuf> {
    Some(
        env::home()?
            .join(".bellona")
            .join("chat-sessions")
            .join(encode_project(cwd)),
    )
}

/// Lists saved sessions across both Claude's project dir and Bellona's local session store.
pub fn list_all_sessions_for_project(
    vars: &[(String, String)],
    cwd: &Path,
    limit: usize,
) -> Vec<SessionSummary> {
    let mut all = Vec::new();
    if let Some(dir) = project_dir_for(vars, cwd) {
        all.extend(list_sessions_in(&dir, limit));
    }
    if let Some(dir) = bellona_sessions_dir_for(cwd) {
        all.extend(list_sessions_in(&dir, limit));
    }
    all.sort_by_key(|s| std::cmp::Reverse(s.modified));
    let mut seen = std::collections::HashSet::new();
    all.retain(|s| seen.insert(s.id.clone()));
    all.truncate(limit);
    all
}

/// Appends a user or assistant message line to Bellona's local JSONL session store.
pub fn append_bellona_session_message(cwd: &Path, session_id: &str, role: &str, text: &str) {
    if session_id.trim().is_empty() || text.trim().is_empty() {
        return;
    }
    let Some(dir) = bellona_sessions_dir_for(cwd) else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{session_id}.jsonl"));
    let record = serde_json::json!({
        "type": if role == "user" { "user" } else { "assistant" },
        "message": {
            "role": role,
            "content": [{"type": "text", "text": text}],
        },
        "isSidechain": false,
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write as _;
        let _ = writeln!(file, "{record}");
    }
}

pub fn list_sessions_in(dir: &Path, limit: usize) -> Vec<SessionSummary> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .into_iter()
        .filter_map(|(modified, path)| {
            let id = path.file_stem()?.to_string_lossy().into_owned();
            let title = session_title(&path)?;
            Some(SessionSummary {
                id,
                title,
                modified,
                path,
            })
        })
        .take(limit)
        .collect()
}

/// A session's title, or `None` for a file with no conversation in it (Claude Code
/// leaves some behind, holding only metadata).
fn session_title(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let (mut custom, mut ai, mut last_prompt, mut first_prompt) = (None, None, None, None);
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        // Cheap checks first: transcripts can be large.
        let wanted = ["\"custom-title\"", "\"ai-title\"", "\"last-prompt\""]
            .iter()
            .any(|k| line.contains(k))
            || (first_prompt.is_none() && line.contains("\"type\":\"user\""));
        if !wanted {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let get = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty())
        };
        match v.get("type").and_then(Value::as_str) {
            Some("custom-title") => custom = get("customTitle").or(custom),
            Some("ai-title") => ai = get("aiTitle").or(ai),
            Some("last-prompt") => last_prompt = get("lastPrompt").or(last_prompt),
            Some("user") if first_prompt.is_none() && !is_side(&v) => {
                if let Some(text) = v.pointer("/message/content").and_then(Value::as_str)
                    && !text.starts_with('<')
                {
                    first_prompt = Some(text.to_string());
                }
            }
            _ => {}
        }
    }
    let title = custom.or(ai).or(first_prompt).or(last_prompt)?;
    let line = title
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    Some(truncate(line, 80))
}

fn is_side(v: &Value) -> bool {
    v.get("isSidechain")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || v.get("isMeta").and_then(Value::as_bool).unwrap_or(false)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Folders with saved sessions in a settings folder ([`claude_dir_for`]), the most recently used first (at most `limit`, only ones
/// that still exist). Read from the `cwd` Claude Code records in each transcript, since
/// the folder names under `projects/` can't be turned back into paths.
pub fn recent_projects(claude: Option<PathBuf>, limit: usize) -> Vec<PathBuf> {
    let Some(dir) = claude.map(|d| d.join("projects")) else {
        return Vec::new();
    };
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut newest: Vec<(SystemTime, PathBuf)> = read
        .filter_map(Result::ok)
        .filter_map(|e| {
            let files = std::fs::read_dir(e.path()).ok()?;
            files
                .filter_map(Result::ok)
                .map(|f| f.path())
                .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
                .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
                .max_by_key(|f| f.0)
        })
        .collect();
    newest.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut out: Vec<PathBuf> = Vec::new();
    for (_, file) in newest {
        if out.len() >= limit {
            break;
        }
        if let Some(cwd) = recorded_cwd(&file).filter(|c| c.is_dir() && !out.contains(c)) {
            out.push(cwd);
        }
    }
    out
}

/// The first `cwd` a transcript records.
fn recorded_cwd(path: &Path) -> Option<PathBuf> {
    let file = std::fs::File::open(path).ok()?;
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .take(200)
        .find_map(|line| {
            if !line.contains("\"cwd\"") {
                return None;
            }
            let v: Value = serde_json::from_str(&line).ok()?;
            v.get("cwd")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(PathBuf::from)
        })
}

/// A saved session as events (user and assistant messages, in order), for
/// [`super::transcript::Transcript::from_history`].
pub fn load_events(path: &Path) -> std::io::Result<Vec<Event>> {
    let file = std::fs::File::open(path)?;
    let mut events = Vec::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if !line.contains("\"type\":\"user\"")
            && !line.contains("\"type\":\"assistant\"")
            && !line.contains("compact_boundary")
        {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if is_side(&v) && v.get("type").and_then(Value::as_str) != Some("system") {
            continue;
        }
        if let e @ (Event::User { .. } | Event::Assistant { .. } | Event::CompactBoundary) =
            protocol::parse_value(&v)
        {
            events.push(e);
        }
    }
    Ok(events)
}

/// Renames a session the way Claude Code's `/rename` does: a `custom-title` line at the
/// end of its transcript.
pub fn rename_session(session: &SessionSummary, title: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let line = serde_json::json!({ "type": "custom-title", "customTitle": title.trim(), "sessionId": session.id });
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&session.path)?;
    writeln!(file, "{line}")
}

/// Moves a session's transcript to the Trash (on macOS; elsewhere it's deleted).
pub fn trash_session(session: &SessionSummary) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    if let Some(trash) = env::home().map(|h| h.join(".Trash")).filter(|t| t.is_dir()) {
        let name = session
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{}.jsonl", session.id));
        let mut target = trash.join(&name);
        let mut n = 1;
        while target.exists() {
            target = trash.join(format!("{} {n}.jsonl", name.trim_end_matches(".jsonl")));
            n += 1;
        }
        return std::fs::rename(&session.path, target)
            .or_else(|_| std::fs::remove_file(&session.path));
    }
    std::fs::remove_file(&session.path)
}

/// The sessions whose title or messages contain `query` (ignoring case), best first:
/// title matches, then the rest in the order given.
pub fn search_sessions(sessions: &[SessionSummary], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return sessions.iter().map(|s| s.id.clone()).collect();
    }
    let mut titles = Vec::new();
    let mut bodies = Vec::new();
    for s in sessions {
        if s.title.to_lowercase().contains(&query) {
            titles.push(s.id.clone());
        } else if session_mentions(&s.path, &query) {
            bodies.push(s.id.clone());
        }
    }
    titles.extend(bodies);
    titles
}

/// Whether a user or assistant message in the transcript contains `query` (lowercase).
fn session_mentions(path: &Path, query: &str) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if !(line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\""))
            || !line.to_lowercase().contains(query)
        {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let text = match v.pointer("/message/content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(blocks)) => blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" "),
            _ => continue,
        };
        if text.to_lowercase().contains(query) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::transcript::{Entry, Transcript};
    use super::*;

    #[test]
    fn encodes_project_paths() {
        assert_eq!(
            encode_project(Path::new("/Users/me/Application Support/x.y")),
            "-Users-me-Application-Support-x-y"
        );
    }

    #[test]
    fn lists_and_loads_sessions() {
        let dir = std::env::temp_dir().join(format!("gpui-chat-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"},"isSidechain":false}"#,
            r#"{"type":"user","message":{"role":"user","content":"Fix the parser\nplease"},"isSidechain":false}"#,
            r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/p/a.rs"}}]},"isSidechain":false}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"fn a() {}"}]},"toolUseResult":{"type":"text"},"isSidechain":false}"#,
            r#"{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"Fixed."}]},"isSidechain":false}"#,
            r#"{"type":"user","message":{"role":"user","content":"side"},"isSidechain":true}"#,
            r#"{"type":"ai-title","aiTitle":"Parser fix","sessionId":"s1"}"#,
        ];
        std::fs::write(dir.join("s1.jsonl"), lines.join("\n")).unwrap();
        std::fs::write(
            dir.join("empty.jsonl"),
            r#"{"type":"last-prompt","sessionId":"x"}"#,
        )
        .unwrap();
        let sessions = list_sessions_in(&dir, 10);
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            (sessions[0].id.as_str(), sessions[0].title.as_str()),
            ("s1", "Parser fix")
        );

        let t = Transcript::from_history(load_events(&dir.join("s1.jsonl")).unwrap());
        let kinds: Vec<String> = t
            .entries()
            .iter()
            .map(|e| match e {
                Entry::User { text, .. } => format!("user:{text}"),
                Entry::Tool(tool) => format!("tool:{}:{:?}", tool.name, tool.state),
                Entry::Text { text, .. } => format!("text:{text}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "user:/clear",
                "user:Fix the parser\nplease",
                "tool:Read:Done",
                "text:Fixed."
            ]
        );
        assert!(!t.is_busy());
        std::fs::write(
            dir.join("c.jsonl"),
            "{\"type\":\"summary\"}\n{\"type\":\"user\",\"cwd\":\"/srv/app\"}\n",
        )
        .unwrap();
        assert_eq!(
            recorded_cwd(&dir.join("c.jsonl")),
            Some(PathBuf::from("/srv/app"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renames_and_searches() {
        let dir = std::env::temp_dir().join(format!("gpui-chat-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s1.jsonl");
        std::fs::write(&path, "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"fix the Parser bug\"}}\n").unwrap();
        let mut s = SessionSummary {
            id: "s1".into(),
            title: session_title(&path).unwrap(),
            modified: std::time::SystemTime::now(),
            path: path.clone(),
        };
        assert_eq!(s.title, "fix the Parser bug");
        rename_session(&s, "Parser work").unwrap();
        assert_eq!(session_title(&path).unwrap(), "Parser work");
        s.title = "Parser work".into();
        assert_eq!(
            search_sessions(std::slice::from_ref(&s), "BUG"),
            vec!["s1".to_string()]
        );
        assert!(search_sessions(std::slice::from_ref(&s), "nothing like this").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
