//! Actions, key bindings and the native menu bar for the Command Center.

use gpui_kit::*;

actions!(
    command_center,
    [
        // In this namespace, not `app`: browser-ui already declares `app::Quit`, and GPUI
        // panics at start when two crates in one app declare the same action.
        Quit,
        PauseAll,
        StopNewDispatches,
        Resume,
        OpenInbox,
        NextNeed,
        PrevNeed,
        PickOption1,
        PickOption2,
        PickOption3,
        SendAnswer,
        Reply,
        Snooze,
        DelegateToOrchestrator,
        ToggleAlways,
        /// Explains the selected waiting item: what it asks, why you, what each choice does.
        ExplainNeed,
        Undo,
        GoBack,
        ToggleMapBoard,
        FocusOrchestratorInput,
        Simulate,
        OpenSettings,
        /// Markdown in the orchestrator's input: bold (⌘B), italic (⌘I), code (⌘E),
        /// strikethrough (⌘⇧X) and link (⌘K).
        FormatBold,
        FormatItalic,
        FormatCode,
        FormatStrike,
        FormatLink,
    ]
);

/// Around the orchestrator's input (the format shortcuts).
pub const COMPOSER_CONTEXT: &str = "OrchestratorComposer";

/// The key context of the Command Center's root element.
pub const COMMAND_CENTER_CONTEXT: &str = "CommandCenter";

/// The key context of the list of waiting items. It holds no text field, so the
/// single-key shortcuts (`j`, `k`, `1`–`3`, `r`, `s`, `d`, `a`) never fire while typing.
pub const NEEDS_CONTEXT: &str = "Needs";

/// Prefixes a keystroke with `cmd-` on macOS and `ctrl-` elsewhere.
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
    let cc = Some(COMMAND_CENTER_CONTEXT);
    let needs = Some(NEEDS_CONTEXT);
    let composer = Some(COMPOSER_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(key!("b"), FormatBold, composer),
        KeyBinding::new(key!("i"), FormatItalic, composer),
        KeyBinding::new(key!("e"), FormatCode, composer),
        KeyBinding::new(key!("shift-x"), FormatStrike, composer),
        KeyBinding::new(key!("k"), FormatLink, composer),
        KeyBinding::new(key!("shift-i"), OpenInbox, None),
        KeyBinding::new(key!("k"), FocusOrchestratorInput, cc),
        KeyBinding::new(key!("shift-m"), ToggleMapBoard, cc),
        KeyBinding::new(key!("shift-p"), PauseAll, cc),
        KeyBinding::new(key!(","), OpenSettings, cc),
        KeyBinding::new(key!("z"), Undo, cc),
        KeyBinding::new(key!("["), GoBack, cc),
        KeyBinding::new("escape", GoBack, cc),
        KeyBinding::new("j", NextNeed, needs),
        KeyBinding::new("down", NextNeed, needs),
        KeyBinding::new("k", PrevNeed, needs),
        KeyBinding::new("up", PrevNeed, needs),
        KeyBinding::new("1", PickOption1, needs),
        KeyBinding::new("2", PickOption2, needs),
        KeyBinding::new("3", PickOption3, needs),
        KeyBinding::new("enter", SendAnswer, needs),
        KeyBinding::new("r", Reply, needs),
        KeyBinding::new("s", Snooze, needs),
        KeyBinding::new("d", DelegateToOrchestrator, needs),
        KeyBinding::new("a", ToggleAlways, needs),
        KeyBinding::new("e", ExplainNeed, needs),
    ]);
}

/// The Command Center's menu bar, with `app_name` in the app menu. Pass it to
/// `cx.set_menus`, or merge its menus into your own.
pub fn menus(app_name: &str) -> Vec<Menu> {
    let menu = |name: &str, items: Vec<MenuItem>| Menu {
        name: name.to_string().into(),
        items,
        disabled: false,
    };
    vec![
        menu(
            app_name,
            vec![
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action(format!("Quit {app_name}"), Quit),
            ],
        ),
        menu(
            "Agents",
            vec![
                MenuItem::action("Inbox", OpenInbox),
                MenuItem::action(
                    format!("Ask the {}…", crate::words::words().captain),
                    FocusOrchestratorInput,
                ),
                MenuItem::separator(),
                MenuItem::action("Stop New Dispatches", StopNewDispatches),
                MenuItem::action("Pause All", PauseAll),
                MenuItem::action("Resume", Resume),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Map / Board", ToggleMapBoard),
                MenuItem::action("Back", GoBack),
            ],
        ),
    ]
}
