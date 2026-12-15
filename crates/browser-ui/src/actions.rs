//! Actions, key bindings and the native menu bar.

use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

actions!(app, [Quit, NewWindow]);

actions!(
    browser,
    [
        NewTab,
        CloseTab,
        ReopenClosedTab,
        NextTab,
        PrevTab,
        FocusAddress,
        Reload,
        StopLoading,
        GoBack,
        GoForward,
        GoHome,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        Find,
        CloseFind,
        ToggleDevtools,
        ToggleBookmark,
        ToggleBookmarksBar,
        OpenSettings,
        SuggestionDown,
        SuggestionUp,
        DismissSuggestions,
    ]
);

/// The key context around the address field, for suggestion navigation.
pub const OMNIBOX_CONTEXT: &str = "Omnibox";

/// The key context of the browser window's root element.
pub const BROWSER_CONTEXT: &str = "Browser";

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
    cx.bind_keys([
        KeyBinding::new(key!("q"), Quit, None),
        KeyBinding::new(key!("n"), NewWindow, None),
        KeyBinding::new(key!("t"), NewTab, None),
        KeyBinding::new(key!("w"), CloseTab, None),
        KeyBinding::new(key!("shift-t"), ReopenClosedTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new(key!("shift-]"), NextTab, None),
        KeyBinding::new(key!("shift-["), PrevTab, None),
        KeyBinding::new(key!("l"), FocusAddress, None),
        KeyBinding::new(key!("r"), Reload, None),
        KeyBinding::new(key!("["), GoBack, None),
        KeyBinding::new(key!("]"), GoForward, None),
        KeyBinding::new(key!("shift-h"), GoHome, None),
        KeyBinding::new(key!("="), ZoomIn, None),
        KeyBinding::new(key!("+"), ZoomIn, None),
        KeyBinding::new(key!("-"), ZoomOut, None),
        KeyBinding::new(key!("0"), ZoomReset, None),
        KeyBinding::new(key!("f"), Find, None),
        KeyBinding::new("escape", CloseFind, Some(BROWSER_CONTEXT)),
        KeyBinding::new(key!("alt-i"), ToggleDevtools, None),
        KeyBinding::new(key!("d"), ToggleBookmark, None),
        KeyBinding::new(key!("shift-b"), ToggleBookmarksBar, None),
        KeyBinding::new(key!(","), OpenSettings, None),
        // Registered after the text input's own bindings, so these win inside the
        // address field (where the input would otherwise move the cursor).
        KeyBinding::new("down", SuggestionDown, Some("Omnibox > Input")),
        KeyBinding::new("up", SuggestionUp, Some("Omnibox > Input")),
        KeyBinding::new("escape", DismissSuggestions, Some("Omnibox > Input")),
    ]);
}

/// Maps a shortcut forwarded by the page script (`KeyboardEvent.code` with modifiers)
/// to the action it stands for.
pub fn page_shortcut(code: &str) -> Option<Box<dyn Action>> {
    Some(match code {
        "KeyT" => Box::new(NewTab),
        "KeyW" => Box::new(CloseTab),
        "shift-KeyT" => Box::new(ReopenClosedTab),
        "KeyL" => Box::new(FocusAddress),
        "KeyR" => Box::new(Reload),
        "BracketLeft" => Box::new(GoBack),
        "BracketRight" => Box::new(GoForward),
        "shift-BracketLeft" => Box::new(PrevTab),
        "shift-BracketRight" => Box::new(NextTab),
        "Equal" | "shift-Equal" => Box::new(ZoomIn),
        "Minus" => Box::new(ZoomOut),
        "Digit0" => Box::new(ZoomReset),
        "KeyF" => Box::new(Find),
        "KeyD" => Box::new(ToggleBookmark),
        "alt-KeyI" => Box::new(ToggleDevtools),
        "shift-KeyB" => Box::new(ToggleBookmarksBar),
        "shift-KeyH" => Box::new(GoHome),
        "Comma" => Box::new(OpenSettings),
        _ => return None,
    })
}

/// The browser's menu bar, with `app_name` in the app menu. Pass it to `cx.set_menus`,
/// or merge its menus into your own.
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
            "File",
            vec![
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Open Location…", FocusAddress),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::action("Undo", Undo),
                MenuItem::action("Redo", Redo),
                MenuItem::separator(),
                MenuItem::action("Cut", Cut),
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::action("Select All", SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find…", Find),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Reload Page", Reload),
                MenuItem::action("Stop", StopLoading),
                MenuItem::separator(),
                MenuItem::action("Zoom In", ZoomIn),
                MenuItem::action("Zoom Out", ZoomOut),
                MenuItem::action("Actual Size", ZoomReset),
                MenuItem::separator(),
                MenuItem::action("Show/Hide Bookmarks Bar", ToggleBookmarksBar),
                MenuItem::action("Developer Tools", ToggleDevtools),
            ],
        ),
        menu(
            "History",
            vec![
                MenuItem::action("Back", GoBack),
                MenuItem::action("Forward", GoForward),
                MenuItem::action("Home", GoHome),
                MenuItem::separator(),
                MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
            ],
        ),
        menu(
            "Bookmarks",
            vec![MenuItem::action("Bookmark This Page", ToggleBookmark)],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Previous Tab", PrevTab),
            ],
        ),
    ]
}
