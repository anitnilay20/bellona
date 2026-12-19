//! Actions, key bindings and menus. Chat keys are bound in the [`CHAT_CONTEXT`] key
//! context, so they apply only inside a chat and leave the host app's bindings alone.

use gpui_kit::*;

actions!(
    chat,
    [
        Quit,
        /// Starts a new conversation in the same folder (⌘N).
        NewChat,
        /// Picks a folder and opens a chat there in a new window (⌘O).
        OpenFolder,
        /// Stops the agent's current turn (Esc, ⌘.).
        Interrupt,
        /// Cycles the permission mode: ask, accept edits, plan (⇧Tab).
        CycleMode,
        /// Shows or hides past conversations (⌘\).
        ToggleSidebar,
        /// Puts the cursor in the message box (⌘L).
        FocusComposer,
        /// Allows the permission request on screen (⌘↵).
        AllowRequest,
        /// Allows it and keeps the rule Claude Code suggests (⌘⇧↵).
        AlwaysAllowRequest,
        /// Denies the permission request on screen (Esc while one waits).
        DenyRequest,
        /// Completes the highlighted slash command (Tab).
        CompleteCommand,
        /// Moves the slash command highlight.
        CommandUp,
        CommandDown,
        /// Adds files or photos to the message (⌘U).
        AttachImage,
        /// Gives Claude another folder to work in (`--add-dir`).
        AddFolder,
        /// Starts or stops voice input (⌘⇧D).
        Dictate,
        /// Moves the conversation to a Claude Code cloud session.
        ContinueInCloud,
        /// Shows or hides the files Claude changed (⌘⇧C).
        ToggleChanges,
        /// Searches the conversation (⌘F).
        Find,
        /// The next or previous match (⌘G, ⌘⇧G, Enter, ⇧Enter).
        FindNext,
        FindPrevious,
        /// Closes the search bar (Esc).
        CloseFind,
        /// Summarizes the conversation so far to free up context (`/compact`).
        Compact,
        /// Markdown in the message box: bold (⌘B), italic (⌘I), code (⌘E),
        /// strikethrough (⌘⇧X) and link (⌘K).
        FormatBold,
        FormatItalic,
        FormatCode,
        FormatStrike,
        FormatLink,
    ]
);

/// The key context of a chat.
pub const CHAT_CONTEXT: &str = "Chat";
/// Added while a permission request waits.
pub const REQUEST_CONTEXT: &str = "chat_request";
/// Added while the slash command list shows.
pub const COMMANDS_CONTEXT: &str = "chat_commands";
/// Added inside the search bar.
pub const FIND_CONTEXT: &str = "chat_find";
/// Added while the agent works on a turn.
pub const BUSY_CONTEXT: &str = "chat_busy";
/// Around the message box.
pub const COMPOSER_CONTEXT: &str = "chat_composer";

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
    let chat = Some(CHAT_CONTEXT);
    // In the message box too (the text input's context sits inside the chat's).
    let input = Some("Chat > Input");
    let request = Some("chat_request");
    let request_input = Some("chat_request > Input");
    let commands = Some("chat_commands > Input");
    let busy = Some("chat_busy");
    let busy_input = Some("chat_busy > Input");
    // Only the message box, not the other inputs in a chat.
    let composer = Some("chat_composer > Input");
    cx.bind_keys([
        KeyBinding::new(key!("q"), Quit, None),
        KeyBinding::new(key!("n"), NewChat, chat),
        KeyBinding::new(key!("o"), OpenFolder, chat),
        KeyBinding::new(key!("."), Interrupt, chat),
        KeyBinding::new("escape", Interrupt, busy),
        KeyBinding::new("escape", Interrupt, busy_input),
        KeyBinding::new("shift-tab", CycleMode, chat),
        KeyBinding::new("shift-tab", CycleMode, input),
        KeyBinding::new(key!("\\"), ToggleSidebar, chat),
        KeyBinding::new(key!("l"), FocusComposer, chat),
        KeyBinding::new(key!("u"), AttachImage, chat),
        KeyBinding::new(key!("shift-d"), Dictate, chat),
        // A waiting request wins over the message box's own keys.
        KeyBinding::new(key!("enter"), AllowRequest, request),
        KeyBinding::new(key!("enter"), AllowRequest, request_input),
        KeyBinding::new(key!("shift-enter"), AlwaysAllowRequest, request),
        KeyBinding::new(key!("shift-enter"), AlwaysAllowRequest, request_input),
        KeyBinding::new("escape", DenyRequest, request),
        KeyBinding::new("escape", DenyRequest, request_input),
        KeyBinding::new("tab", CompleteCommand, commands),
        KeyBinding::new("tab", CompleteCommand, Some("chat_commands > Input")),
        KeyBinding::new("enter", CompleteCommand, Some("chat_commands > Input")),
        KeyBinding::new("up", CommandUp, commands),
        KeyBinding::new("up", CommandUp, Some("chat_commands > Input")),
        KeyBinding::new("down", CommandDown, commands),
        KeyBinding::new("down", CommandDown, Some("chat_commands > Input")),
        KeyBinding::new("enter", CompleteCommand, Some("chat_mentions > Input")),
        KeyBinding::new(key!("shift-c"), ToggleChanges, chat),
        KeyBinding::new(key!("f"), Find, chat),
        KeyBinding::new(key!("g"), FindNext, chat),
        KeyBinding::new(key!("shift-g"), FindPrevious, chat),
        KeyBinding::new("enter", FindNext, Some("chat_find > Input")),
        KeyBinding::new("shift-enter", FindPrevious, Some("chat_find > Input")),
        KeyBinding::new("escape", CloseFind, Some("chat_find")),
        KeyBinding::new("escape", CloseFind, Some("chat_find > Input")),
        KeyBinding::new(key!("b"), FormatBold, composer),
        KeyBinding::new(key!("i"), FormatItalic, composer),
        KeyBinding::new(key!("e"), FormatCode, composer),
        KeyBinding::new(key!("shift-x"), FormatStrike, composer),
        KeyBinding::new(key!("k"), FormatLink, composer),
    ]);
}

pub fn menus(app_name: &str) -> Vec<Menu> {
    vec![
        Menu::new(app_name.to_string()).items([MenuItem::action(format!("Quit {app_name}"), Quit)]),
        Menu::new("File").items([
            MenuItem::action("New Chat", NewChat),
            MenuItem::action("Open Folder…", OpenFolder),
            MenuItem::separator(),
            MenuItem::action("Add Files or Photos…", AttachImage),
            MenuItem::action("Add Folder…", AddFolder),
            MenuItem::separator(),
            MenuItem::action("Continue in Cloud", ContinueInCloud),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Find…", Find),
            MenuItem::action("Find Next", FindNext),
            MenuItem::action("Find Previous", FindPrevious),
        ]),
        Menu::new("Chat").items([
            MenuItem::action("Stop", Interrupt),
            MenuItem::action("Change Permission Mode", CycleMode),
            MenuItem::action("Dictate", Dictate),
            MenuItem::action("Compact Conversation", Compact),
            MenuItem::separator(),
            MenuItem::action("Allow Request", AllowRequest),
            MenuItem::action("Always Allow Request", AlwaysAllowRequest),
            MenuItem::action("Deny Request", DenyRequest),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Changes", ToggleChanges),
            MenuItem::action("Focus Message Box", FocusComposer),
        ]),
    ]
}
