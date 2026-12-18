//! Actions and key bindings. Terminal keys are bound in the [`TERMINAL_CONTEXT`] key
//! context, so they apply only while a terminal has focus and win over app-wide
//! bindings for the same keys.

use gpui_kit::*;

actions!(
    terminal,
    [
        Quit,
        NewWindow,
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        NextWorktree,
        PrevWorktree,
        Copy,
        Paste,
        SelectAll,
        Clear,
        Find,
        FindNext,
        FindPrevious,
        CloseFind,
        ScrollPageUp,
        ScrollPageDown,
        ScrollToTop,
        ScrollToBottom,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
        /// Turns the MCP server for AI agents on or off.
        ToggleAgentServer,
        AgentReadOnly,
        AgentAskFirst,
        AgentFullAccess,
        /// Copies the `claude mcp add …` command (starting the server if needed).
        CopyAgentSetup,
        /// Copies an `mcpServers` JSON entry for other MCP clients.
        CopyAgentJson,
        /// Makes a new access token; agents must be set up again.
        ResetAgentToken,
    ]
);

/// The key context of a terminal view.
pub const TERMINAL_CONTEXT: &str = "Terminal";
/// The key context of a terminal panel (tabs and worktrees).
pub const PANEL_CONTEXT: &str = "TerminalPanel";
/// The key context of the find field.
pub const SEARCH_CONTEXT: &str = "TerminalSearch";

/// Prefixes a keystroke with `cmd-` on macOS and `ctrl-shift-` elsewhere (where plain
/// ctrl keys belong to the shell).
macro_rules! key {
    ($k:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $k)
        } else {
            concat!("ctrl-shift-", $k)
        }
    };
}

pub fn bind_keys(cx: &mut App) {
    let t = Some(TERMINAL_CONTEXT);
    let p = Some(PANEL_CONTEXT);
    let s = Some(SEARCH_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new(key!("n"), NewWindow, None),
        KeyBinding::new(key!("t"), NewTab, p),
        KeyBinding::new(key!("w"), CloseTab, p),
        KeyBinding::new(key!("}"), NextTab, p),
        KeyBinding::new(key!("{"), PrevTab, p),
        KeyBinding::new("ctrl-tab", NextTab, p),
        KeyBinding::new("ctrl-shift-tab", PrevTab, p),
        KeyBinding::new(key!("alt-down"), NextWorktree, p),
        KeyBinding::new(key!("alt-up"), PrevWorktree, p),
        KeyBinding::new(key!("c"), Copy, t),
        KeyBinding::new(key!("v"), Paste, t),
        KeyBinding::new(key!("a"), SelectAll, t),
        KeyBinding::new(key!("k"), Clear, t),
        // Next goes up, to older output (searches start at the bottom); Enter and
        // Shift-Enter in the find field do the same.
        KeyBinding::new(key!("f"), Find, t),
        KeyBinding::new(key!("g"), FindNext, t),
        KeyBinding::new(key!("shift-g"), FindPrevious, t),
        KeyBinding::new("escape", CloseFind, s),
        KeyBinding::new("shift-pageup", ScrollPageUp, t),
        KeyBinding::new("shift-pagedown", ScrollPageDown, t),
        KeyBinding::new(key!("up"), ScrollPageUp, t),
        KeyBinding::new(key!("down"), ScrollPageDown, t),
        KeyBinding::new(key!("home"), ScrollToTop, t),
        KeyBinding::new(key!("end"), ScrollToBottom, t),
        KeyBinding::new(key!("="), IncreaseFontSize, t),
        KeyBinding::new(key!("+"), IncreaseFontSize, t),
        KeyBinding::new(key!("-"), DecreaseFontSize, t),
        KeyBinding::new(key!("0"), ResetFontSize, t),
    ]);
}

/// The terminal's menu bar. [`crate::init`] installs it unless told not to (and keeps
/// the Agent menu's check marks current); to keep your own menus, merge these items into
/// them.
pub fn menus(app_name: &str) -> Vec<Menu> {
    menus_with(app_name, &crate::agent::AgentSettings::default())
}

/// [`menus`], with the Agent menu checked to match `agent`.
pub fn menus_with(app_name: &str, agent: &crate::agent::AgentSettings) -> Vec<Menu> {
    use crate::agent::Permission;
    let menu = |name: &str, items: Vec<MenuItem>| Menu {
        name: name.to_string().into(),
        items,
        disabled: false,
    };
    vec![
        menu(
            app_name,
            vec![MenuItem::action(format!("Quit {app_name}"), Quit)],
        ),
        menu(
            "Shell",
            vec![
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("New Window", NewWindow),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::action("Select All", SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find…", Find),
                MenuItem::action("Find Next", FindNext),
                MenuItem::action("Find Previous", FindPrevious),
                MenuItem::separator(),
                MenuItem::action("Clear Scrollback", Clear),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Bigger", IncreaseFontSize),
                MenuItem::action("Smaller", DecreaseFontSize),
                MenuItem::action("Actual Size", ResetFontSize),
            ],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Previous Tab", PrevTab),
                MenuItem::separator(),
                MenuItem::action("Next Worktree", NextWorktree),
                MenuItem::action("Previous Worktree", PrevWorktree),
            ],
        ),
        menu(
            "Agent",
            vec![
                MenuItem::action("Allow AI Agents (MCP Server)", ToggleAgentServer)
                    .checked(agent.enabled),
                MenuItem::separator(),
                MenuItem::action("Read Only", AgentReadOnly)
                    .checked(agent.permission == Permission::ReadOnly),
                MenuItem::action("Ask Before Running Commands", AgentAskFirst)
                    .checked(agent.permission == Permission::Ask),
                MenuItem::action("Full Access", AgentFullAccess)
                    .checked(agent.permission == Permission::Full),
                MenuItem::separator(),
                MenuItem::action("Copy Claude Code Setup Command", CopyAgentSetup),
                MenuItem::action("Copy MCP JSON Config", CopyAgentJson),
                MenuItem::action("Reset Access Token", ResetAgentToken),
            ],
        ),
    ]
}

/// Handles the Agent menu's actions.
pub(crate) fn handle_agent_actions(cx: &mut App) {
    use crate::agent::{self, Permission};
    cx.on_action(|_: &ToggleAgentServer, cx| {
        let on = !crate::TerminalSettings::get(cx).agent.enabled;
        agent::set_enabled(on, cx);
    });
    cx.on_action(|_: &AgentReadOnly, cx| agent::set_permission(Permission::ReadOnly, cx));
    cx.on_action(|_: &AgentAskFirst, cx| agent::set_permission(Permission::Ask, cx));
    cx.on_action(|_: &AgentFullAccess, cx| agent::set_permission(Permission::Full, cx));
    cx.on_action(|_: &CopyAgentSetup, cx| {
        agent::set_enabled(true, cx);
        if let Some(command) = agent::claude_code_command(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(command));
        }
    });
    cx.on_action(|_: &CopyAgentJson, cx| {
        agent::set_enabled(true, cx);
        if let Some(config) = agent::json_config(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(config));
        }
    });
    cx.on_action(|_: &ResetAgentToken, cx| {
        let _ = agent::reset_token(cx);
    });
}
