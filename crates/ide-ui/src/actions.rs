//! Actions, key bindings and menus. IDE keys are bound in the [`IDE_CONTEXT`] key
//! context, so they apply only inside an IDE (a window or a panel) and leave the host
//! app's own bindings alone elsewhere.

use gpui_kit::component::input::{GoToDefinition, Replace, ShowCompletions, ShowHover};
use gpui_kit::*;

actions!(
    ide,
    [
        Quit,
        /// Picks a folder and opens it in a new window.
        OpenFolder,
        Save,
        SaveAll,
        CloseTab,
        NextTab,
        PrevTab,
        /// ⌘P: go to a file by name.
        QuickOpen,
        /// ⌘⇧F: search text in the project.
        FindInProject,
        ToggleSidebar,
        /// Shows the file tree.
        ShowFiles,
        ToggleTerminal,
        /// Opens the settings tab (language servers).
        OpenSettings,
        /// Lists the project's files again (after changes outside the IDE).
        RefreshProject,
        /// Shows the current file in the file tree.
        RevealInTree,
        /// Turns the MCP server for AI agents on or off.
        ToggleAgentServer,
        AgentReadOnly,
        AgentAskFirst,
        AgentFullAccess,
        /// Copies the command that adds the IDE to Claude Code.
        CopyAgentSetup,
        /// Copies an `mcpServers` JSON entry.
        CopyAgentJson,
        /// Makes a new access token; agents must be set up again.
        ResetAgentToken,
        /// Allows the agent edit the approval card shows (⌘↵).
        AllowAgentEdit,
        /// Allows it and every later edit until the IDE quits (⌘⇧↵).
        AllowAllAgentEdits,
        /// Denies the agent edit the approval card shows (Esc in the editor).
        DenyAgentEdit,
    ]
);

/// Set on the IDE's key context while an agent's edit waits for the user, so the card's
/// shortcuts apply only then.
pub const AGENT_WAITING_CONTEXT: &str = "agent_waiting";

/// The key context of an IDE (window or panel).
pub const IDE_CONTEXT: &str = "Ide";

/// `cmd-` on macOS, `ctrl-` elsewhere.
macro_rules! key {
    ($k:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $k)
        } else {
            concat!("ctrl-", $k)
        }
    };
}

pub fn bind_keys(cx: &mut App) {
    let ide = Some(IDE_CONTEXT);
    // The editor's own context, inside an IDE: these win over the editor's defaults.
    let editor = Some("Ide > Input");
    // While an edit waits. In the editor, ⌘↵ and Esc arrive as the editor's own actions
    // and the workspace catches them; elsewhere these bindings apply.
    let waiting = Some(AGENT_WAITING_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(key!("q"), Quit, None),
        KeyBinding::new(key!("o"), OpenFolder, ide),
        KeyBinding::new(key!("s"), Save, ide),
        KeyBinding::new(key!("alt-s"), SaveAll, ide),
        KeyBinding::new(key!("w"), CloseTab, ide),
        KeyBinding::new("ctrl-tab", NextTab, ide),
        KeyBinding::new("ctrl-shift-tab", PrevTab, ide),
        KeyBinding::new(key!("shift-]"), NextTab, ide),
        KeyBinding::new(key!("shift-["), PrevTab, ide),
        KeyBinding::new(key!("p"), QuickOpen, ide),
        KeyBinding::new(key!("enter"), AllowAgentEdit, waiting),
        KeyBinding::new(key!("shift-enter"), AllowAllAgentEdits, waiting),
        KeyBinding::new("escape", DenyAgentEdit, waiting),
        KeyBinding::new(key!("shift-f"), FindInProject, ide),
        KeyBinding::new(key!("shift-f"), FindInProject, editor),
        KeyBinding::new(key!("alt-f"), Replace, editor),
        KeyBinding::new(key!("b"), ToggleSidebar, ide),
        KeyBinding::new(key!("shift-e"), ShowFiles, ide),
        KeyBinding::new(key!("j"), ToggleTerminal, ide),
        KeyBinding::new("ctrl-`", ToggleTerminal, ide),
        KeyBinding::new(key!(","), OpenSettings, ide),
        KeyBinding::new("f12", GoToDefinition, editor),
        KeyBinding::new("ctrl-space", ShowCompletions, editor),
        KeyBinding::new(key!("k"), ShowHover, editor),
    ]);
}

/// The IDE's menu bar, for hosts that merge it into their own.
pub fn menus(app_name: &str) -> Vec<Menu> {
    menus_with(app_name, &crate::ide_core::AgentConfig::default())
}

/// [`menus`], with the Agent menu checked to match `agent`.
pub fn menus_with(app_name: &str, agent: &crate::ide_core::AgentConfig) -> Vec<Menu> {
    use crate::agent::Permission;
    vec![
        Menu::new(app_name.to_string()).items([
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {app_name}"), Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Open Folder…", OpenFolder),
            MenuItem::action("Go to File…", QuickOpen),
            MenuItem::separator(),
            MenuItem::action("Save", Save),
            MenuItem::action("Save All", SaveAll),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Find in Project", FindInProject),
            MenuItem::action("Go to Definition", GoToDefinition),
            MenuItem::action("Show Completions", ShowCompletions),
            MenuItem::action("Show Hover", ShowHover),
        ]),
        Menu::new("View").items([
            MenuItem::action("Files", ShowFiles),
            MenuItem::action("Reveal in Files", RevealInTree),
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Terminal", ToggleTerminal),
            MenuItem::separator(),
            MenuItem::action("Refresh Project", RefreshProject),
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PrevTab),
        ]),
        Menu::new("Agent").items([
            MenuItem::action("Allow AI Agents (MCP Server)", ToggleAgentServer)
                .checked(agent.enabled),
            MenuItem::separator(),
            MenuItem::action("Read Only", AgentReadOnly)
                .checked(agent.permission == Permission::ReadOnly),
            MenuItem::action("Ask Before Edits", AgentAskFirst)
                .checked(agent.permission == Permission::Ask),
            MenuItem::action("Full Access", AgentFullAccess)
                .checked(agent.permission == Permission::Full),
            MenuItem::separator(),
            MenuItem::action("Copy Claude Code Setup Command", CopyAgentSetup),
            MenuItem::action("Copy MCP JSON Config", CopyAgentJson),
            MenuItem::action("Reset Access Token", ResetAgentToken),
        ]),
    ]
}

/// Handles the Agent menu's actions.
pub(crate) fn handle_agent_actions(cx: &mut App) {
    use crate::agent::{self, Permission};
    cx.on_action(|_: &ToggleAgentServer, cx| {
        let on = !crate::LspStore::global(cx).read(cx).config().agent.enabled;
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
