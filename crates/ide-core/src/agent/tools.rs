//! The IDE tools an agent can call, their JSON schemas and argument parsing.
//!
//! Parsing turns a `tools/call` into a [`Command`]; the app carries it out and answers
//! with a [`ToolOutput`]. Lines and columns are 1-based here (as agents count); the app
//! converts them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A project, as `list_projects` numbers it. Omitted means the one in front.
pub type ProjectRef = Option<u64>;

/// One replacement in `edit_file`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// Text to find; must match exactly once unless `replace_all`.
    pub old_text: String,
    pub new_text: String,
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    ListProjects,
    /// With a query: the best fuzzy matches; without: files in walk order.
    ListFiles {
        project: ProjectRef,
        query: Option<String>,
        limit: usize,
    },
    /// `offset`: the first line (1-based); `limit`: how many lines.
    ReadFile {
        path: String,
        offset: usize,
        limit: usize,
    },
    Search {
        project: ProjectRef,
        query: String,
        case_sensitive: bool,
        limit: usize,
    },
    /// For one file, or (no path) every file in the project.
    GetDiagnostics {
        project: ProjectRef,
        path: Option<String>,
    },
    Hover {
        path: String,
        line: u32,
        column: u32,
    },
    FindDefinition {
        path: String,
        line: u32,
        column: u32,
    },
    /// Shows the file to the user (at a place, when given).
    OpenFile {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
    EditFile {
        path: String,
        edits: Vec<Edit>,
        save: bool,
    },
    /// Creates the file or replaces all of it.
    WriteFile {
        path: String,
        content: String,
        save: bool,
    },
    /// One file, or (no path) every file with unsaved changes.
    SaveFile {
        path: Option<String>,
    },
}

/// How much an agent may do without asking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Read, search, ask the language servers and open files; no edits or saves.
    ReadOnly,
    /// Edits wait for the user to allow them, with a diff shown in the IDE.
    #[default]
    Ask,
    /// Anything, without asking.
    Full,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Read only",
            Self::Ask => "Ask before edits",
            Self::Full => "Full access",
        }
    }
}

/// What a command needs before it runs, under a [`Permission`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Allowed,
    /// The user must allow it in the IDE.
    Ask,
    Refused,
}

impl Command {
    /// Whether the command changes files (the rest only look, or show the user a file).
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Self::EditFile { .. } | Self::WriteFile { .. } | Self::SaveFile { .. }
        )
    }

    pub fn gate(&self, permission: Permission) -> Gate {
        match permission {
            Permission::Full => Gate::Allowed,
            Permission::ReadOnly if self.writes() => Gate::Refused,
            Permission::ReadOnly => Gate::Allowed,
            Permission::Ask => match self {
                // Saving writes the user's own text: no diff to look at.
                Self::EditFile { .. } | Self::WriteFile { .. } => Gate::Ask,
                _ => Gate::Allowed,
            },
        }
    }
}

const DEFAULT_FILES: usize = 500;
const MAX_FILES: usize = 5_000;
pub const DEFAULT_READ_LINES: usize = 2_000;
const MAX_READ_LINES: usize = 10_000;
const DEFAULT_MATCHES: usize = 100;
const MAX_MATCHES: usize = 1_000;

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
struct ListFilesArgs {
    project_id: Option<u64>,
    query: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: String,
    project_id: Option<u64>,
    #[serde(default)]
    case_sensitive: bool,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnosticsArgs {
    path: Option<String>,
    project_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PositionArgs {
    path: String,
    line: u32,
    column: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenArgs {
    path: String,
    line: Option<u32>,
    column: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditArgs {
    path: String,
    edits: Vec<Edit>,
    save: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    content: String,
    save: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveArgs {
    path: Option<String>,
}

fn args<T: for<'de> Deserialize<'de>>(arguments: &Value) -> Result<T, String> {
    let value = if arguments.is_null() {
        json!({})
    } else {
        arguments.clone()
    };
    serde_json::from_value(value).map_err(|err| format!("Invalid arguments: {err}"))
}

fn path(path: String) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("`path` is empty".into());
    }
    if path.contains('\0') {
        return Err("`path` has a NUL character".into());
    }
    Ok(path)
}

fn position(line: u32, column: u32) -> Result<(u32, u32), String> {
    if line == 0 || column == 0 {
        return Err("`line` and `column` start at 1".into());
    }
    Ok((line, column))
}

/// Turns a tool call into a command, or explains what's wrong with the arguments.
pub fn parse(name: &str, arguments: &Value) -> Result<Command, String> {
    Ok(match name {
        "list_projects" => {
            args::<NoArgs>(arguments)?;
            Command::ListProjects
        }
        "list_files" => {
            let a: ListFilesArgs = args(arguments)?;
            Command::ListFiles {
                project: a.project_id,
                query: a.query.filter(|q| !q.trim().is_empty()),
                limit: a.limit.unwrap_or(DEFAULT_FILES).clamp(1, MAX_FILES),
            }
        }
        "read_file" => {
            let a: ReadArgs = args(arguments)?;
            Command::ReadFile {
                path: path(a.path)?,
                offset: a.offset.unwrap_or(1).max(1),
                limit: a
                    .limit
                    .unwrap_or(DEFAULT_READ_LINES)
                    .clamp(1, MAX_READ_LINES),
            }
        }
        "search" => {
            let a: SearchArgs = args(arguments)?;
            if a.query.is_empty() {
                return Err("`query` is empty".into());
            }
            Command::Search {
                project: a.project_id,
                query: a.query,
                case_sensitive: a.case_sensitive,
                limit: a.limit.unwrap_or(DEFAULT_MATCHES).clamp(1, MAX_MATCHES),
            }
        }
        "get_diagnostics" => {
            let a: DiagnosticsArgs = args(arguments)?;
            Command::GetDiagnostics {
                project: a.project_id,
                path: a.path.map(path).transpose()?,
            }
        }
        "hover" | "find_definition" => {
            let a: PositionArgs = args(arguments)?;
            let (line, column) = position(a.line, a.column)?;
            let path = path(a.path)?;
            if name == "hover" {
                Command::Hover { path, line, column }
            } else {
                Command::FindDefinition { path, line, column }
            }
        }
        "open_file" => {
            let a: OpenArgs = args(arguments)?;
            if a.line == Some(0) || a.column == Some(0) {
                return Err("`line` and `column` start at 1".into());
            }
            Command::OpenFile {
                path: path(a.path)?,
                line: a.line,
                column: a.column,
            }
        }
        "edit_file" => {
            let a: EditArgs = args(arguments)?;
            if a.edits.is_empty() {
                return Err("`edits` is empty".into());
            }
            if a.edits.iter().any(|e| e.old_text.is_empty()) {
                return Err("An edit has an empty `old_text`; use write_file to create or replace a whole file".into());
            }
            if a.edits.iter().any(|e| e.old_text == e.new_text) {
                return Err("An edit's `new_text` is the same as its `old_text`".into());
            }
            Command::EditFile {
                path: path(a.path)?,
                edits: a.edits,
                save: a.save.unwrap_or(true),
            }
        }
        "write_file" => {
            let a: WriteArgs = args(arguments)?;
            Command::WriteFile {
                path: path(a.path)?,
                content: a.content,
                save: a.save.unwrap_or(true),
            }
        }
        "save_file" => Command::SaveFile {
            path: args::<SaveArgs>(arguments)?.path.map(path).transpose()?,
        },
        other => return Err(format!("Unknown tool: {other}")),
    })
}

// ---------------------------------------------------------------------- schemas

fn path_schema() -> Value {
    json!({ "type": "string", "description": "Relative to the project in front (or project_id's), or absolute inside an open project." })
}

fn project_id() -> Value {
    json!({ "type": "integer", "description": "From list_projects. Omit for the project in front." })
}

/// The `tools/list` result.
pub fn list() -> Value {
    let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });
    let position = |what: &str| {
        json!({ "type": "object", "properties": {
            "path": path_schema(),
            "line": { "type": "integer", "minimum": 1, "description": "1-based." },
            "column": { "type": "integer", "minimum": 1, "description": format!("1-based, in characters; any column inside the {what}.") },
        }, "required": ["path", "line", "column"], "additionalProperties": false })
    };
    json!({ "tools": [
        {
            "name": "list_projects",
            "title": "List projects",
            "description": "Lists the open IDE windows and panels: project id, root folder, open files (with unsaved changes or not), the file in front and its cursor, and which project is in front.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "list_files",
            "title": "List files",
            "description": "Lists the project's files (relative paths, .gitignore respected). With `query`, the best fuzzy matches for it, like the IDE's Go to File.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Part of a file name or path, e.g. \"wkspc.rs\" or \"ui/settings\"." },
                "project_id": project_id(),
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_FILES, "description": format!("Default {DEFAULT_FILES}.") },
            }, "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "read_file",
            "title": "Read file",
            "description": "Reads a text file with line numbers. For a file open in the IDE this is the editor's text, including unsaved changes (the reply says so).",
            "inputSchema": { "type": "object", "properties": {
                "path": path_schema(),
                "offset": { "type": "integer", "minimum": 1, "description": "First line, 1-based. Default 1." },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_READ_LINES, "description": format!("Lines to read. Default {DEFAULT_READ_LINES}.") },
            }, "required": ["path"], "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "search",
            "title": "Search project",
            "description": "Finds text in the project's files (plain text, not a regex; .gitignore respected). Files open with unsaved changes are searched as the editor shows them. Returns path:line:column and the line.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string" },
                "case_sensitive": { "type": "boolean", "description": "Default false." },
                "project_id": project_id(),
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_MATCHES, "description": format!("Default {DEFAULT_MATCHES}.") },
            }, "required": ["query"], "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "get_diagnostics",
            "title": "Get diagnostics",
            "description": "Errors and warnings the language servers report, for one file or (without `path`) the whole project. Servers only check files they know: some (rust-analyzer) check the whole project, others (clangd, pyright) only open files, so open_file a file first when it has none.",
            "inputSchema": { "type": "object", "properties": {
                "path": path_schema(),
                "project_id": project_id(),
            }, "additionalProperties": false },
            "annotations": read_only,
        },
        {
            "name": "hover",
            "title": "Hover",
            "description": "What the language server shows when hovering a symbol: its type, signature and docs. Opens the file in a background tab when it isn't open (servers answer for open files).",
            "inputSchema": position("symbol"),
            "annotations": read_only,
        },
        {
            "name": "find_definition",
            "title": "Find definition",
            "description": "Where a symbol is defined, from the language server: path:line:column and that line. Doesn't move the user's cursor.",
            "inputSchema": position("symbol"),
            "annotations": read_only,
        },
        {
            "name": "open_file",
            "title": "Open file",
            "description": "Shows a file to the user in the IDE, at a line (and column) when given.",
            "inputSchema": { "type": "object", "properties": {
                "path": path_schema(),
                "line": { "type": "integer", "minimum": 1 },
                "column": { "type": "integer", "minimum": 1 },
            }, "required": ["path"], "additionalProperties": false },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "edit_file",
            "title": "Edit file",
            "description": "Replaces text in a file. Each edit's `old_text` must match the file exactly (whitespace included) and only once, unless `replace_all`; include enough surrounding lines to make it unique. Edits apply in order. The user sees a diff in the IDE and may be asked to allow it. The change goes into the editor, where the user can undo it, and is saved unless save is false.",
            "inputSchema": { "type": "object", "properties": {
                "path": path_schema(),
                "edits": { "type": "array", "minItems": 1, "items": { "type": "object", "properties": {
                    "old_text": { "type": "string" },
                    "new_text": { "type": "string" },
                    "replace_all": { "type": "boolean", "description": "Replace every match. Default false." },
                }, "required": ["old_text", "new_text"], "additionalProperties": false } },
                "save": { "type": "boolean", "description": "Save the file afterwards. Default true." },
            }, "required": ["path", "edits"], "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "write_file",
            "title": "Write file",
            "description": "Creates a file (and its folders) or replaces all of an existing file's text. Prefer edit_file for changes to existing files. The user sees a diff in the IDE and may be asked to allow it.",
            "inputSchema": { "type": "object", "properties": {
                "path": path_schema(),
                "content": { "type": "string" },
                "save": { "type": "boolean", "description": "For an open file: save it afterwards. Default true. New files are always written." },
            }, "required": ["path", "content"], "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "save_file",
            "title": "Save file",
            "description": "Saves an open file, or (without `path`) every open file with unsaved changes, the user's included.",
            "inputSchema": { "type": "object", "properties": { "path": path_schema() }, "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
    ] })
}

#[cfg(test)]
mod tests {
    use super::{Command, Edit, Gate, MAX_READ_LINES, Permission, Value, json, list, parse};

    #[test]
    fn parses_tool_calls() {
        assert_eq!(
            parse("list_projects", &Value::Null),
            Ok(Command::ListProjects)
        );
        assert_eq!(
            parse(
                "read_file",
                &json!({ "path": "src/lib.rs", "limit": 99_999 })
            ),
            Ok(Command::ReadFile {
                path: "src/lib.rs".into(),
                offset: 1,
                limit: MAX_READ_LINES
            })
        );
        assert!(parse("read_file", &json!({ "path": " " })).is_err());
        assert!(parse("read_file", &json!({ "path": "a", "encoding": "utf8" })).is_err());
        assert!(parse("hover", &json!({ "path": "a", "line": 0, "column": 1 })).is_err());
        assert_eq!(
            parse(
                "find_definition",
                &json!({ "path": "a.rs", "line": 3, "column": 7 })
            ),
            Ok(Command::FindDefinition {
                path: "a.rs".into(),
                line: 3,
                column: 7
            })
        );
        assert!(parse("edit_file", &json!({ "path": "a", "edits": [] })).is_err());
        assert!(
            parse(
                "edit_file",
                &json!({ "path": "a", "edits": [{ "old_text": "", "new_text": "x" }] })
            )
            .is_err()
        );
        assert_eq!(
            parse(
                "edit_file",
                &json!({ "path": "a", "edits": [{ "old_text": "x", "new_text": "y" }] })
            ),
            Ok(Command::EditFile {
                path: "a".into(),
                edits: vec![Edit {
                    old_text: "x".into(),
                    new_text: "y".into(),
                    replace_all: false
                }],
                save: true,
            })
        );
        assert_eq!(
            parse("save_file", &json!({})),
            Ok(Command::SaveFile { path: None })
        );
        assert!(parse("search", &json!({ "query": "" })).is_err());
        assert!(parse("run_command", &json!({})).is_err());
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
                args[key] = match key {
                    "line" | "column" => json!(1),
                    "edits" => json!([{ "old_text": "a", "new_text": "b" }]),
                    _ => json!("x"),
                };
            }
            assert!(parse(name, &args).is_ok(), "{name}");
        }
    }

    #[test]
    fn gates_by_permission() {
        let edit = parse(
            "edit_file",
            &json!({ "path": "a", "edits": [{ "old_text": "a", "new_text": "b" }] }),
        )
        .unwrap();
        let save = Command::SaveFile { path: None };
        let read = Command::ReadFile {
            path: "a".into(),
            offset: 1,
            limit: 1,
        };
        let open = Command::OpenFile {
            path: "a".into(),
            line: None,
            column: None,
        };
        assert_eq!(edit.gate(Permission::ReadOnly), Gate::Refused);
        assert_eq!(save.gate(Permission::ReadOnly), Gate::Refused);
        assert_eq!(read.gate(Permission::ReadOnly), Gate::Allowed);
        assert_eq!(open.gate(Permission::ReadOnly), Gate::Allowed);
        assert_eq!(edit.gate(Permission::Ask), Gate::Ask);
        assert_eq!(save.gate(Permission::Ask), Gate::Allowed);
        assert_eq!(edit.gate(Permission::Full), Gate::Allowed);
    }

    #[test]
    fn permission_is_stored_in_snake_case() {
        assert_eq!(
            serde_json::to_value(Permission::ReadOnly).unwrap(),
            json!("read_only")
        );
        assert_eq!(
            serde_json::from_value::<Permission>(json!("full")).unwrap(),
            Permission::Full
        );
    }
}
