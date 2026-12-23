//! The browser tools an agent can call, their JSON schemas and argument parsing.
//!
//! Parsing turns a `tools/call` into a [`Command`]; the app carries it out and answers
//! with a [`ToolOutput`].

use serde::Deserialize;
use serde_json::{Value, json};

/// A tab, as the agent names it. Omitted means the active tab of the front window.
pub type TabRef = Option<u64>;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    ListTabs,
    NewTab {
        url: Option<String>,
        background: bool,
        /// Why the agent opens it, in its own words, shown to the user on the tab.
        reason: Option<String>,
        /// Who asked, as the app that serves the tools knows them ("Chat · Claude"); never
        /// the agent's to give.
        by: Option<String>,
    },
    CloseTab {
        tab: TabRef,
    },
    SelectTab {
        tab: u64,
    },
    /// `url` is an address, search text, or one of `back`, `forward`, `reload`.
    Navigate {
        tab: TabRef,
        url: String,
        /// As for [`Command::NewTab`].
        reason: Option<String>,
        by: Option<String>,
    },
    ReadPage {
        tab: TabRef,
        max_chars: usize,
    },
    GetText {
        tab: TabRef,
        max_chars: usize,
    },
    Click {
        tab: TabRef,
        element: String,
    },
    Type {
        tab: TabRef,
        element: String,
        text: String,
        submit: bool,
        clear: bool,
    },
    PressKey {
        tab: TabRef,
        key: String,
        element: Option<String>,
    },
    Scroll {
        tab: TabRef,
        direction: ScrollDirection,
        amount: Option<f64>,
        element: Option<String>,
    },
    WaitFor {
        tab: TabRef,
        text: Option<String>,
        timeout_ms: u64,
    },
    Screenshot {
        tab: TabRef,
    },
    Evaluate {
        tab: TabRef,
        script: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

impl ScrollDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// The `reason` argument: shown to the user, so a few plain words.
fn reason() -> Value {
    json!({ "type": "string", "description": "Why you're opening this page, in a few plain words \
        the user will see on the tab (\"to check the sign-in page renders\")." })
}

/// A reason as said, trimmed and kept short; `None` when blank.
fn said(reason: Option<String>) -> Option<String> {
    let reason = reason?;
    let reason = reason.trim();
    if reason.is_empty() {
        return None;
    }
    let mut kept: String = reason.chars().take(160).collect();
    if kept.len() < reason.len() {
        kept.push('…');
    }
    Some(kept)
}

impl Command {
    /// Records who asked for this command, for the commands that show it.
    pub fn set_by(&mut self, who: &str) {
        if let Self::NewTab { by, .. } | Self::Navigate { by, .. } = self {
            *by = Some(who.to_string());
        }
    }

    /// The tab this command acts on, if it names one.
    pub fn tab(&self) -> TabRef {
        match self {
            Self::ListTabs | Self::NewTab { .. } => None,
            Self::SelectTab { tab } => Some(*tab),
            Self::CloseTab { tab }
            | Self::Navigate { tab, .. }
            | Self::ReadPage { tab, .. }
            | Self::GetText { tab, .. }
            | Self::Click { tab, .. }
            | Self::Type { tab, .. }
            | Self::PressKey { tab, .. }
            | Self::Scroll { tab, .. }
            | Self::WaitFor { tab, .. }
            | Self::Screenshot { tab }
            | Self::Evaluate { tab, .. } => *tab,
        }
    }
}

pub const DEFAULT_MAX_CHARS: usize = 30_000;
const MAX_WAIT_MS: u64 = 30_000;

/// One piece of a tool result.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    Image {
        data_base64: String,
        mime_type: &'static str,
    },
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

    pub fn image(data_base64: String, mime_type: &'static str, caption: impl Into<String>) -> Self {
        Self {
            content: vec![
                Content::Image {
                    data_base64,
                    mime_type,
                },
                Content::Text(caption.into()),
            ],
            is_error: false,
        }
    }

    pub fn to_json(&self) -> Value {
        let content: Vec<Value> = self
            .content
            .iter()
            .map(|c| match c {
                Content::Text(text) => json!({ "type": "text", "text": text }),
                Content::Image {
                    data_base64,
                    mime_type,
                } => {
                    json!({ "type": "image", "data": data_base64, "mimeType": mime_type })
                }
            })
            .collect();
        json!({ "content": content, "isError": self.is_error })
    }
}

// ---------------------------------------------------------------------- parsing

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TabArgs {
    tab_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTabArgs {
    url: Option<String>,
    #[serde(default)]
    background: bool,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectTabArgs {
    tab_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NavigateArgs {
    url: String,
    tab_id: Option<u64>,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    tab_id: Option<u64>,
    max_chars: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClickArgs {
    #[serde(rename = "ref")]
    element: String,
    tab_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeArgs {
    #[serde(rename = "ref")]
    element: String,
    text: String,
    #[serde(default)]
    submit: bool,
    #[serde(default = "yes")]
    clear: bool,
    tab_id: Option<u64>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyArgs {
    key: String,
    #[serde(rename = "ref")]
    element: Option<String>,
    tab_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrollArgs {
    direction: Option<ScrollDirection>,
    amount: Option<f64>,
    #[serde(rename = "ref")]
    element: Option<String>,
    tab_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    text: Option<String>,
    timeout_ms: Option<u64>,
    tab_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvaluateArgs {
    script: String,
    tab_id: Option<u64>,
}

fn args<T: for<'de> Deserialize<'de>>(value: &Value) -> Result<T, String> {
    let value = if value.is_null() {
        json!({})
    } else {
        value.clone()
    };
    serde_json::from_value(value).map_err(|err| format!("Invalid arguments: {err}"))
}

fn not_blank(value: String, what: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        Err(format!("`{what}` must not be empty"))
    } else {
        Ok(value)
    }
}

/// Turns a `tools/call` name and arguments into a command.
pub fn parse(name: &str, arguments: &Value) -> Result<Command, String> {
    let max = |m: Option<usize>| m.unwrap_or(DEFAULT_MAX_CHARS).clamp(500, 200_000);
    Ok(match name {
        "list_tabs" => {
            args::<Value>(arguments)?;
            Command::ListTabs
        }
        "new_tab" => {
            let a: NewTabArgs = args(arguments)?;
            Command::NewTab {
                url: a.url.filter(|u| !u.trim().is_empty()),
                background: a.background,
                reason: said(a.reason),
                by: None,
            }
        }
        "close_tab" => Command::CloseTab {
            tab: args::<TabArgs>(arguments)?.tab_id,
        },
        "select_tab" => Command::SelectTab {
            tab: args::<SelectTabArgs>(arguments)?.tab_id,
        },
        "navigate" => {
            let a: NavigateArgs = args(arguments)?;
            Command::Navigate {
                tab: a.tab_id,
                url: not_blank(a.url, "url")?,
                reason: said(a.reason),
                by: None,
            }
        }
        "read_page" => {
            let a: ReadArgs = args(arguments)?;
            Command::ReadPage {
                tab: a.tab_id,
                max_chars: max(a.max_chars),
            }
        }
        "get_text" => {
            let a: ReadArgs = args(arguments)?;
            Command::GetText {
                tab: a.tab_id,
                max_chars: max(a.max_chars),
            }
        }
        "click" => {
            let a: ClickArgs = args(arguments)?;
            Command::Click {
                tab: a.tab_id,
                element: not_blank(a.element, "ref")?,
            }
        }
        "type" => {
            let a: TypeArgs = args(arguments)?;
            Command::Type {
                tab: a.tab_id,
                element: not_blank(a.element, "ref")?,
                text: a.text,
                submit: a.submit,
                clear: a.clear,
            }
        }
        "press_key" => {
            let a: KeyArgs = args(arguments)?;
            Command::PressKey {
                tab: a.tab_id,
                key: not_blank(a.key, "key")?,
                element: a.element,
            }
        }
        "scroll" => {
            let a: ScrollArgs = args(arguments)?;
            if a.direction.is_none() && a.element.is_none() {
                return Err("Give a `direction`, or a `ref` to scroll into view".into());
            }
            Command::Scroll {
                tab: a.tab_id,
                direction: a.direction.unwrap_or(ScrollDirection::Down),
                amount: a.amount,
                element: a.element,
            }
        }
        "wait_for" => {
            let a: WaitArgs = args(arguments)?;
            Command::WaitFor {
                tab: a.tab_id,
                text: a.text.filter(|t| !t.is_empty()),
                timeout_ms: a.timeout_ms.unwrap_or(10_000).min(MAX_WAIT_MS),
            }
        }
        "screenshot" => Command::Screenshot {
            tab: args::<TabArgs>(arguments)?.tab_id,
        },
        "evaluate" => {
            let a: EvaluateArgs = args(arguments)?;
            Command::Evaluate {
                tab: a.tab_id,
                script: not_blank(a.script, "script")?,
            }
        }
        other => return Err(format!("Unknown tool: {other}")),
    })
}

// ---------------------------------------------------------------------- schemas

fn tab_id() -> Value {
    json!({ "type": "integer", "description": "Tab to act on (from list_tabs). Defaults to the active tab." })
}

fn element_ref() -> Value {
    json!({ "type": "string", "description": "Element reference from read_page, like \"e12\"." })
}

fn tool(
    name: &str,
    title: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": read_only, "openWorldHint": true },
    })
}

/// The `tools/list` result.
pub fn list() -> Value {
    json!({ "tools": [
        tool("list_tabs", "List tabs",
            "Lists the open tabs in every browser window with their ids, titles and addresses. \
             The active tab of the front window is marked.",
            json!({}), &[], true),
        tool("new_tab", "Open tab",
            "Opens a new tab, optionally loading an address or search text, and waits for it to load. \
             Returns the new tab's id.",
            json!({
                "url": { "type": "string", "description": "Address or search text. Empty opens the home page." },
                "background": { "type": "boolean", "description": "Open without switching to it. Default false." },
                "reason": reason(),
            }), &[], false),
        tool("close_tab", "Close tab", "Closes a tab.", json!({ "tab_id": tab_id() }), &[], false),
        tool("select_tab", "Switch tab", "Makes a tab the active one in its window.",
            json!({ "tab_id": { "type": "integer", "description": "Tab to switch to." } }), &["tab_id"], false),
        tool("navigate", "Navigate",
            "Loads an address or search text in a tab and waits for the page to finish loading. \
             Also accepts \"back\", \"forward\" and \"reload\".",
            json!({
                "url": { "type": "string", "description": "Address, search text, or back / forward / reload." },
                "tab_id": tab_id(),
                "reason": reason(),
            }), &["url"], false),
        tool("read_page", "Read page",
            "Returns an outline of the page: headings, text, and every interactive element (links, buttons, \
             fields, checkboxes) with a ref like e12 to pass to click, type, press_key or scroll. \
             Read the page again after it changes; refs from an old read may stop working.",
            json!({
                "tab_id": tab_id(),
                "max_chars": { "type": "integer", "description": "Longest outline to return. Default 30000." },
            }), &[], true),
        tool("get_text", "Get page text", "Returns the page's visible text, without element refs.",
            json!({
                "tab_id": tab_id(),
                "max_chars": { "type": "integer", "description": "Longest text to return. Default 30000." },
            }), &[], true),
        tool("click", "Click", "Scrolls an element into view and clicks it.",
            json!({ "ref": element_ref(), "tab_id": tab_id() }), &["ref"], false),
        tool("type", "Type text",
            "Focuses a text field and types into it, replacing what is there unless clear is false. \
             Set submit to press Enter afterwards (submits most forms).",
            json!({
                "ref": element_ref(),
                "text": { "type": "string", "description": "Text to type." },
                "submit": { "type": "boolean", "description": "Press Enter after typing. Default false." },
                "clear": { "type": "boolean", "description": "Replace the field's current text. Default true." },
                "tab_id": tab_id(),
            }), &["ref", "text"], false),
        tool("press_key", "Press key",
            "Presses a key on the focused element, or on ref if given: Enter, Escape, Tab, Backspace, \
             ArrowUp/Down/Left/Right, PageUp/PageDown, Home, End, Space, or a single character.",
            json!({
                "key": { "type": "string", "description": "Key name, like \"Enter\" or \"a\"." },
                "ref": element_ref(),
                "tab_id": tab_id(),
            }), &["key"], false),
        tool("scroll", "Scroll",
            "Scrolls the page in a direction, or scrolls an element into view when ref is given.",
            json!({
                "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                "amount": { "type": "number", "description": "Pixels to scroll. Default: most of a screen." },
                "ref": element_ref(),
                "tab_id": tab_id(),
            }), &[], false),
        tool("wait_for", "Wait",
            "Waits until text appears on the page, or until the page finishes loading when no text is given.",
            json!({
                "text": { "type": "string", "description": "Text to wait for." },
                "timeout_ms": { "type": "integer", "description": "Longest wait. Default 10000, at most 30000." },
                "tab_id": tab_id(),
            }), &[], true),
        tool("screenshot", "Screenshot", "Captures what the tab shows as an image.",
            json!({ "tab_id": tab_id() }), &[], true),
        tool("evaluate", "Run JavaScript",
            "Runs JavaScript in the page and returns the result as JSON. The script is a function body: \
             use `return` to send a value back; `await` works. A script without `return` returns its last \
             expression's value.",
            json!({
                "script": { "type": "string", "description": "JavaScript to run in the page." },
                "tab_id": tab_id(),
            }), &["script"], false),
    ]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_listed_tool() {
        let samples = [
            ("list_tabs", json!({})),
            ("new_tab", json!({ "url": "example.com" })),
            ("close_tab", json!({ "tab_id": 3 })),
            ("select_tab", json!({ "tab_id": 3 })),
            ("navigate", json!({ "url": "back" })),
            ("read_page", json!({})),
            ("get_text", json!({ "max_chars": 1000 })),
            ("click", json!({ "ref": "e4" })),
            ("type", json!({ "ref": "e5", "text": "hi", "submit": true })),
            ("press_key", json!({ "key": "Enter" })),
            ("scroll", json!({ "direction": "down" })),
            ("wait_for", json!({ "text": "Done" })),
            ("screenshot", json!(null)),
            ("evaluate", json!({ "script": "return 1" })),
        ];
        let listed: Vec<String> = list()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(listed.len(), samples.len());
        for (name, arguments) in samples {
            assert!(listed.contains(&name.to_string()), "{name} not listed");
            parse(name, &arguments).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse("click", &json!({})).is_err());
        assert!(parse("click", &json!({ "ref": "e1", "bogus": 1 })).is_err());
        assert!(parse("navigate", &json!({ "url": "  " })).is_err());
        assert!(parse("scroll", &json!({})).is_err());
        assert!(parse("teleport", &json!({})).is_err());
    }

    #[test]
    fn applies_defaults_and_limits() {
        assert_eq!(
            parse("type", &json!({ "ref": "e1", "text": "x" })).unwrap(),
            Command::Type {
                tab: None,
                element: "e1".into(),
                text: "x".into(),
                submit: false,
                clear: true
            }
        );
        assert_eq!(
            parse("wait_for", &json!({ "timeout_ms": 999_999 })).unwrap(),
            Command::WaitFor {
                tab: None,
                text: None,
                timeout_ms: MAX_WAIT_MS
            }
        );
        assert_eq!(
            parse("read_page", &json!({ "max_chars": 1, "tab_id": 2 })).unwrap(),
            Command::ReadPage {
                tab: Some(2),
                max_chars: 500
            }
        );
    }
}
