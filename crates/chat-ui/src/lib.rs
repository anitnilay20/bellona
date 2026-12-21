//! A coding-agent chat screen for GPUI Kit apps, driving the Claude Code CLI over its
//! stream-json protocol (the same transport the Agent SDK uses), so it runs with the
//! user's own sign-in, tools, settings and permissions.
//!
//! - [`chat_core`] has no UI: the process, the protocol parser, the transcript model,
//!   saved sessions and tool summaries. Use it on its own for a different look.
//! - [`ChatView`] is the screen: a whole window ([`open_window`]) or a panel inside one of
//!   your views ([`panel`]). It emits [`ChatEvent`]s (files to open, commands Claude ran,
//!   local servers it started) for a host with its own editor, terminal or browser.
//!
//! The host should register `gpui_kit::assets::AllAssets` (the full Lucide icon set).

pub mod actions;
pub use chat_core;
pub mod settings;
pub mod ui;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

pub use chat_core::AgentOptions;
pub use settings::{ChatSettings, update_settings};
pub use ui::{
    AttachedAgent, ChatEvent, ChatOptions, ChatView, ConfiguredEnvironment, ConnectAgent,
    ContextUsage, ProviderModels, default_models_for,
};

#[derive(Clone, Debug)]
pub struct Options {
    pub app_name: SharedString,
    pub key_bindings: bool,
    pub menus: bool,
    /// Used for windows opened from the menu (⌘O): which `claude`, extra flags, and so on.
    pub agent: Option<AgentOptions>,
    /// A voice input helper (see [`chat_core::dictation`]); no microphone button without.
    pub dictation: Option<PathBuf>,
    /// Where [`ChatSettings`] are saved (`settings.json`); not saved when `None`.
    pub data_dir: Option<PathBuf>,
    /// The app's mark (an image asset path), shown on a new chat.
    pub logo: Option<SharedString>,
}

impl Options {
    pub fn new(app_name: impl Into<SharedString>) -> Self {
        Self {
            app_name: app_name.into(),
            key_bindings: true,
            menus: true,
            agent: None,
            dictation: None,
            data_dir: None,
            logo: None,
        }
    }

    pub fn key_bindings(mut self, on: bool) -> Self {
        self.key_bindings = on;
        self
    }

    pub fn menus(mut self, on: bool) -> Self {
        self.menus = on;
        self
    }

    pub fn agent(mut self, agent: AgentOptions) -> Self {
        self.agent = Some(agent);
        self
    }

    pub fn dictation(mut self, program: Option<PathBuf>) -> Self {
        self.dictation = program;
        self
    }

    /// Saves [`ChatSettings`] in this folder.
    pub fn data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(dir.into());
        self
    }

    /// Shows this image (an asset path) on a new chat.
    pub fn logo(mut self, logo: impl Into<SharedString>) -> Self {
        self.logo = Some(logo.into());
        self
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::new("GPUI Chat")
    }
}

struct Template {
    agent: Option<AgentOptions>,
    dictation: Option<PathBuf>,
    logo: Option<SharedString>,
}

/// The app's mark (an image asset path), from [`Options::logo`].
pub(crate) fn logo(cx: &App) -> Option<SharedString> {
    cx.try_global::<Template>().and_then(|t| t.logo.clone())
}

impl Global for Template {}

/// Binds keys and menus. Call once, after `gpui_kit::init`.
pub fn init(options: Options, cx: &mut App) {
    if let Some(dir) = &options.data_dir {
        cx.set_global(ChatSettings::load(dir));
    }
    cx.set_global(Template {
        agent: options.agent.clone(),
        dictation: options.dictation.clone(),
        logo: options.logo.clone(),
    });
    if options.key_bindings {
        actions::bind_keys(cx);
    }
    if options.menus {
        cx.set_menus(actions::menus(&options.app_name));
    }
    if options.key_bindings || options.menus {
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        // With no chat window focused, ⌘O still opens a folder in a new window.
        cx.on_action(|_: &actions::OpenFolder, cx| {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: None,
            });
            cx.spawn(async move |cx| {
                if let Ok(Ok(Some(paths))) = paths.await
                    && let Some(path) = paths.into_iter().next()
                {
                    cx.update(|cx| open_window(path, cx));
                }
            })
            .detach();
        });
    }
}

/// Opens a chat window on `cwd`.
pub fn open_window(cwd: impl Into<PathBuf>, cx: &mut App) {
    let cwd = cwd.into();
    let mut options = ChatOptions::new(cwd.clone());
    if let Some(template) = cx.try_global::<Template>() {
        if let Some(agent) = template.agent.clone() {
            options.agent = AgentOptions { cwd, ..agent };
        }
        options.dictation = template.dictation.clone();
    }
    open_window_with(options, cx);
}

/// A chat to place inside one of your views (next to an editor, in a dock, …). It draws
/// no title bar: put [`ChatView::title_controls`] in yours if you want its buttons.
/// Subscribe to its [`ChatEvent`]s to open files, show commands or preview local servers
/// in your own panes (set [`ChatOptions::file_links`] for file clicks).
///
/// ```ignore
/// let mut options = chat_ui::ChatOptions::new(project_dir);
/// options.file_links = true;
/// let chat = chat_ui::panel(options, window, cx);
/// cx.subscribe_in(&chat, window, |this, _, event: &chat_ui::ChatEvent, window, cx| { /* … */ }).detach();
/// ```
pub fn panel(mut options: ChatOptions, window: &mut Window, cx: &mut App) -> Entity<ChatView> {
    options.title_bar = false;
    if let Some(template) = cx.try_global::<Template>()
        && options.dictation.is_none()
    {
        options.dictation = template.dictation.clone();
    }
    cx.new(|cx| ChatView::new(options, window, cx))
}

/// Opens a chat window with full options (resume a session, a custom `claude`, …).
pub fn open_window_with(options: ChatOptions, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1180.), px(820.)), cx)),
        window_min_size: Some(size(px(560.), px(420.))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(window_options, cx, move |window, cx| {
        let chat = cx.new(|cx| ChatView::new(options, window, cx));
        chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
        chat
    })
    .detach_and_log_err(cx);
}
