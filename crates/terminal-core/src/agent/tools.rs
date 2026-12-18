//! The terminal tools an agent can call, their JSON schemas and argument parsing.
//!
//! Parsing turns a `tools/call` into a [`Command`]; the app carries it out and answers
//! with a [`ToolOutput`].

use serde::Deserialize;
use serde_json::{Value, json};

/// A terminal, as the agent names it. Omitted means the terminal in front.
pub type TerminalRef = Option<u64>;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    ListTerminals,
    /// `cwd`: a folder; the tab opens in the worktree group that holds it.
    NewTerminal {
        cwd: Option<String>,
    },
    CloseTerminal {
        terminal: u64,
    },
    RunCommand {
        terminal: TerminalRef,
        command: String,
        timeout_secs: u64,
    },
    /// Literal text and named keys (`enter`, `ctrl-c`, `up`…), sent in that order.
    SendKeys {
        terminal: TerminalRef,
        text: Option<String>,
        keys: Vec<String>,
    },
    Interrupt {
        terminal: TerminalRef,
    },
    ReadOutput {
        terminal: TerminalRef,
        lines: usize,
    },
    /// Waits for `text` to show, or with no text for the shell to be back at a prompt.
    WaitFor {
        terminal: TerminalRef,
        text: Option<String>,
        timeout_secs: u64,
    },
}

/// How much an agent may do without asking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Look only: list terminals, read output and wait.
    ReadOnly,
    /// Commands and keystrokes wait for the user to allow them in the terminal.
    #[default]
    Ask,
    /// Anything, without asking.
    Full,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Read only",
            Self::Ask => "Ask first",
            Self::Full => "Full access",
        }
    }
}

/// What a command needs before it runs, under a [`Permission`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Allowed,
    /// The user must allow it in the terminal.
    Ask,
    Refused,
}

impl Command {
    /// The terminal this command acts on, if it names one.
    pub fn terminal(&self) -> TerminalRef {
        match self {
            Self::ListTerminals | Self::NewTerminal { .. } => None,
            Self::CloseTerminal { terminal } => Some(*terminal),
            Self::RunCommand { terminal, .. }
            | Self::SendKeys { terminal, .. }
            | Self::Interrupt { terminal }
            | Self::ReadOutput { terminal, .. }
            | Self::WaitFor { terminal, .. } => *terminal,
        }
    }

    /// Whether the command changes anything (the rest only look).
    pub fn writes(&self) -> bool {
        !matches!(
            self,
            Self::ListTerminals | Self::ReadOutput { .. } | Self::WaitFor { .. }
        )
    }

    /// Whether this command may run. `busy`: a program is running in its terminal (so
    /// closing it would stop that program).
    pub fn gate(&self, permission: Permission, busy: bool) -> Gate {
        match permission {
            Permission::Full => Gate::Allowed,
            Permission::ReadOnly if self.writes() => Gate::Refused,
            Permission::ReadOnly => Gate::Allowed,
            Permission::Ask => match self {
                Self::RunCommand { .. } | Self::SendKeys { .. } => Gate::Ask,
                Self::CloseTerminal { .. } if busy => Gate::Ask,
                _ => Gate::Allowed,
            },
        }
    }

    /// What the user is asked to allow.
    pub fn describe(&self) -> String {
        match self {
            Self::RunCommand { command, .. } => command.clone(),
            Self::SendKeys { text, keys, .. } => {
                let mut parts = Vec::new();
                if let Some(text) = text {
                    parts.push(format!("{text:?}"));
                }
                parts.extend(keys.iter().map(|k| format!("<{k}>")));
                parts.join(" ")
            }
            Self::CloseTerminal { .. } => "close this terminal and stop what's running".into(),
            other => format!("{other:?}"),
        }
    }
}

pub const DEFAULT_LINES: usize = 100;
const MAX_LINES: usize = 5_000;
pub const DEFAULT_RUN_TIMEOUT: u64 = 60;
pub const MAX_RUN_TIMEOUT: u64 = 600;
const DEFAULT_WAIT_TIMEOUT: u64 = 30;
const MAX_WAIT_TIMEOUT: u64 = 300;

/// The bytes a named key sends (`enter`, `ctrl-c`, `up`, `f5`…), as a shell expects
/// them with the cursor keys in normal mode.
pub fn key_bytes(name: &str) -> Option<Vec<u8>> {
    let name = name.trim().to_ascii_lowercase();
    if let Some(letter) = name
        .strip_prefix("ctrl-")
        .or_else(|| name.strip_prefix("ctrl+"))
    {
        let mut chars = letter.chars();
        return match (chars.next(), chars.next()) {
            (Some(c @ 'a'..='z'), None) => Some(vec![c as u8 - b'a' + 1]),
            (Some('['), None) => Some(vec![0x1b]),
            (Some('\\'), None) => Some(vec![0x1c]),
            (Some(']'), None) => Some(vec![0x1d]),
            (Some(' ' | '@'), None) => Some(vec![0]),
            _ => None,
        };
    }
    if let Some(key) = name
        .strip_prefix("alt-")
        .or_else(|| name.strip_prefix("alt+"))
    {
        let mut bytes = vec![0x1b];
        bytes.extend(
            key_bytes(key)
                .or_else(|| (key.chars().count() == 1).then(|| key.as_bytes().to_vec()))?,
        );
        return Some(bytes);
    }
    let bytes: &[u8] = match name.as_str() {
        "enter" | "return" => b"\r",
        "tab" => b"\t",
        "shift-tab" | "backtab" => b"\x1b[Z",
        "escape" | "esc" => b"\x1b",
        "backspace" => b"\x7f",
        "delete" | "del" => b"\x1b[3~",
        "space" => b" ",
        "up" => b"\x1b[A",
        "down" => b"\x1b[B",
        "right" => b"\x1b[C",
        "left" => b"\x1b[D",
        "home" => b"\x1b[H",
        "end" => b"\x1b[F",
        "pageup" | "page_up" => b"\x1b[5~",
        "pagedown" | "page_down" => b"\x1b[6~",
        "insert" => b"\x1b[2~",
        "f1" => b"\x1bOP",
        "f2" => b"\x1bOQ",
        "f3" => b"\x1bOR",
        "f4" => b"\x1bOS",
        "f5" => b"\x1b[15~",
        "f6" => b"\x1b[17~",
        "f7" => b"\x1b[18~",
        "f8" => b"\x1b[19~",
        "f9" => b"\x1b[20~",
        "f10" => b"\x1b[21~",
        "f11" => b"\x1b[23~",
        "f12" => b"\x1b[24~",
        _ => return None,
    };
    Some(bytes.to_vec())
}

/// One piece of a tool result.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolOutput {
    pub content: Vec<Content>,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(text.into())],
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(text.into())],
            is_error: true,
        }
    }

    pub fn to_json(&self) -> Value {
        let content: Vec<Value> = self
            .content
            .iter()
            .map(|c| match c {
                Content::Text(text) => json!({ "type": "text", "text": text }),
            })
            .collect();
        json!({ "content": content, "isError": self.is_error })
    }
}

// ---------------------------------------------------------------------- parsing

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewArgs {
    cwd: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseArgs {
    terminal_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    command: String,
    terminal_id: Option<u64>,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeysArgs {
    text: Option<String>,
    #[serde(default)]
    keys: Vec<String>,
    terminal_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TerminalArgs {
    terminal_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    terminal_id: Option<u64>,
    lines: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    text: Option<String>,
    terminal_id: Option<u64>,
    timeout_secs: Option<u64>,
}

fn args<T: for<'de> Deserialize<'de>>(arguments: &Value) -> Result<T, String> {
    let value = if arguments.is_null() {
        json!({})
    } else {
        arguments.clone()
    };
    serde_json::from_value(value).map_err(|err| format!("Invalid arguments: {err}"))
}

/// Turns a tool call into a command, or explains what's wrong with the arguments.
pub fn parse(name: &str, arguments: &Value) -> Result<Command, String> {
    Ok(match name {
        "list_terminals" => {
            args::<NoArgs>(arguments)?;
            Command::ListTerminals
        }
        "new_terminal" => Command::NewTerminal {
            cwd: args::<NewArgs>(arguments)?.cwd,
        },
        "close_terminal" => Command::CloseTerminal {
            terminal: args::<CloseArgs>(arguments)?.terminal_id,
        },
        "run_command" => {
            let a: RunArgs = args(arguments)?;
            if a.command.trim().is_empty() {
                return Err("`command` is empty".into());
            }
            // What the user approves must be what gets typed: escape sequences could
            // drive the line editor unseen.
            if a.command
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                return Err("`command` has control characters; use send_keys for keys".into());
            }
            Command::RunCommand {
                terminal: a.terminal_id,
                command: a.command,
                timeout_secs: a
                    .timeout_secs
                    .unwrap_or(DEFAULT_RUN_TIMEOUT)
                    .clamp(1, MAX_RUN_TIMEOUT),
            }
        }
        "send_keys" => {
            let a: KeysArgs = args(arguments)?;
            if a.text.as_deref().is_none_or(str::is_empty) && a.keys.is_empty() {
                return Err("Give `text`, `keys` or both".into());
            }
            if let Some(bad) = a.keys.iter().find(|k| key_bytes(k).is_none()) {
                return Err(format!(
                    "Unknown key `{bad}`. Use names like enter, tab, esc, up, ctrl-c, alt-b, f5."
                ));
            }
            Command::SendKeys {
                terminal: a.terminal_id,
                text: a.text.filter(|t| !t.is_empty()),
                keys: a.keys,
            }
        }
        "interrupt" => Command::Interrupt {
            terminal: args::<TerminalArgs>(arguments)?.terminal_id,
        },
        "read_output" => {
            let a: ReadArgs = args(arguments)?;
            Command::ReadOutput {
                terminal: a.terminal_id,
                lines: a.lines.unwrap_or(DEFAULT_LINES).clamp(1, MAX_LINES),
            }
        }
        "wait_for" => {
            let a: WaitArgs = args(arguments)?;
            Command::WaitFor {
                terminal: a.terminal_id,
                text: a.text.filter(|t| !t.is_empty()),
                timeout_secs: a
                    .timeout_secs
                    .unwrap_or(DEFAULT_WAIT_TIMEOUT)
                    .clamp(1, MAX_WAIT_TIMEOUT),
            }
        }
        other => return Err(format!("Unknown tool: {other}")),
    })
}

// ---------------------------------------------------------------------- schemas

fn terminal_id() -> Value {
    json!({ "type": "integer", "description": "From list_terminals. Omit for the terminal in front." })
}

/// The `tools/list` result.
pub fn list() -> Value {
    let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });
    json!({ "tools": [
        {
            "name": "list_terminals",
            "title": "List terminals",
            "description": "Lists open terminals: id, title, worktree and branch, working directory, whether a program is running, and which one is in front.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "new_terminal",
            "title": "New terminal",
            "description": "Opens a terminal tab and returns its id. With `cwd`, it opens in the worktree group holding that folder.",
            "inputSchema": { "type": "object", "properties": {
                "cwd": { "type": "string", "description": "Absolute folder to start in. Default: the front worktree's folder." },
            }, "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
        },
        {
            "name": "close_terminal",
            "title": "Close terminal",
            "description": "Closes a terminal tab, stopping anything running in it.",
            "inputSchema": { "type": "object", "properties": { "terminal_id": { "type": "integer" } },
                "required": ["terminal_id"], "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": false },
        },
        {
            "name": "run_command",
            "title": "Run command",
            "description": "Types a shell command at the prompt, as the user would, waits for it to finish and returns its exit code and output (plain text). The user sees it run and may be asked to allow it first. Fails if a program is already running there: use another terminal, wait_for, or interrupt. If it outlasts timeout_secs it keeps running; you get the output so far. It runs in a real terminal, so pagers and prompts wait for input: use `git --no-pager`, `| cat`, or non-interactive flags.",
            "inputSchema": { "type": "object", "properties": {
                "command": { "type": "string", "description": "A shell command line." },
                "terminal_id": terminal_id(),
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": MAX_RUN_TIMEOUT, "description": format!("Default {DEFAULT_RUN_TIMEOUT}.") },
            }, "required": ["command"], "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
        },
        {
            "name": "send_keys",
            "title": "Send keys",
            "description": "Types into the terminal: `text` literally, then each of `keys` (enter, tab, esc, backspace, up, down, left, right, home, end, pageup, pagedown, f1-f12, ctrl-<letter>, alt-<key>). For interactive programs (prompts, REPLs, editors, pagers). The user may be asked to allow it first.",
            "inputSchema": { "type": "object", "properties": {
                "text": { "type": "string" },
                "keys": { "type": "array", "items": { "type": "string" } },
                "terminal_id": terminal_id(),
            }, "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
        },
        {
            "name": "interrupt",
            "title": "Interrupt",
            "description": "Sends Ctrl-C, to stop the running program.",
            "inputSchema": { "type": "object", "properties": { "terminal_id": terminal_id() }, "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
        },
        {
            "name": "read_output",
            "title": "Read output",
            "description": "The last lines of the terminal (scrollback and screen) as plain text.",
            "inputSchema": { "type": "object", "properties": {
                "terminal_id": terminal_id(),
                "lines": { "type": "integer", "minimum": 1, "maximum": MAX_LINES, "description": format!("Default {DEFAULT_LINES}.") },
            }, "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "wait_for",
            "title": "Wait for",
            "description": "Waits until `text` appears in the last 200 lines, or, without `text`, until the running program ends and the shell is back at a prompt. Returns the last lines.",
            "inputSchema": { "type": "object", "properties": {
                "text": { "type": "string" },
                "terminal_id": terminal_id(),
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": MAX_WAIT_TIMEOUT, "description": format!("Default {DEFAULT_WAIT_TIMEOUT}.") },
            }, "additionalProperties": false },
            "annotations": read_only,
        },
    ] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_calls() {
        assert_eq!(
            parse("list_terminals", &Value::Null),
            Ok(Command::ListTerminals)
        );
        assert_eq!(
            parse(
                "run_command",
                &json!({ "command": "ls", "timeout_secs": 9999 })
            ),
            Ok(Command::RunCommand {
                terminal: None,
                command: "ls".into(),
                timeout_secs: MAX_RUN_TIMEOUT
            })
        );
        assert!(parse("run_command", &json!({ "command": " " })).is_err());
        assert!(parse("run_command", &json!({ "command": "ls\x1b[D\x1b[Drm" })).is_err());
        assert!(parse("run_command", &json!({ "command": "ls\r" })).is_err());
        assert!(
            parse(
                "run_command",
                &json!({ "command": "for f in *; do\n\techo $f\ndone" })
            )
            .is_ok()
        );
        assert!(parse("run_command", &json!({ "command": "ls", "shell": "bash" })).is_err());
        assert!(parse("send_keys", &json!({})).is_err());
        assert!(parse("send_keys", &json!({ "keys": ["hyper-x"] })).is_err());
        assert_eq!(
            parse(
                "send_keys",
                &json!({ "text": "q", "keys": ["enter"], "terminal_id": 3 })
            ),
            Ok(Command::SendKeys {
                terminal: Some(3),
                text: Some("q".into()),
                keys: vec!["enter".into()]
            })
        );
        assert!(parse("close_terminal", &json!({})).is_err());
        assert!(parse("format_disk", &json!({})).is_err());
    }

    #[test]
    fn every_listed_tool_parses() {
        for tool in list()["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let required = tool["inputSchema"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut args = json!({});
            for key in required {
                let key = key.as_str().unwrap();
                args[key] = if key == "terminal_id" {
                    json!(1)
                } else {
                    json!("x")
                };
            }
            if name == "send_keys" {
                // Needs one of two optional fields.
                args["text"] = json!("x");
            }
            assert!(parse(name, &args).is_ok(), "{name}");
        }
    }

    #[test]
    fn gates_by_permission() {
        let run = Command::RunCommand {
            terminal: None,
            command: "ls".into(),
            timeout_secs: 5,
        };
        let read = Command::ReadOutput {
            terminal: None,
            lines: 5,
        };
        let close = Command::CloseTerminal { terminal: 1 };
        assert_eq!(run.gate(Permission::ReadOnly, false), Gate::Refused);
        assert_eq!(read.gate(Permission::ReadOnly, false), Gate::Allowed);
        assert_eq!(run.gate(Permission::Ask, false), Gate::Ask);
        assert_eq!(close.gate(Permission::Ask, false), Gate::Allowed);
        assert_eq!(close.gate(Permission::Ask, true), Gate::Ask);
        assert_eq!(run.gate(Permission::Full, true), Gate::Allowed);
    }

    #[test]
    fn named_keys() {
        assert_eq!(key_bytes("ctrl-c"), Some(vec![3]));
        assert_eq!(key_bytes("Enter"), Some(b"\r".to_vec()));
        assert_eq!(key_bytes("alt-b"), Some(b"\x1bb".to_vec()));
        assert_eq!(key_bytes("alt-left"), Some(b"\x1b\x1b[D".to_vec()));
        assert_eq!(key_bytes("ctrl-1"), None);
    }
}
