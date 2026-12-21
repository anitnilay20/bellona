//! The chat as a panel inside a host's own window, the way an editor, a terminal or a
//! browser would embed it: the host draws the title bar (with the chat's buttons in it)
//! and listens to the chat's events. Here the "host pane" just lists them; a real host
//! would open the file in its editor, show the command in a terminal, or load the address
//! in a browser.
//!
//! ```text
//! cargo run -p gpui-chat --example embedded -- [folder] [--claude <path>]
//! ```

use chat_ui::{ChatEvent, ChatOptions, ChatView};
use gpui_kit::component::{ActiveTheme as _, TitleBar, h_flex, v_flex};
use gpui_kit::*;

struct Host {
    chat: Entity<ChatView>,
    events: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

impl Host {
    fn new(
        cwd: std::path::PathBuf,
        claude: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut options = ChatOptions::new(cwd);
        options.agent.program = claude;
        // File names in tool cards and the Changes panel send ChatEvent::OpenFile.
        options.file_links = true;
        options.show_sidebar = false;
        let chat = chat_ui::panel(options, window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&chat, window, Self::on_chat_event),
            // The title bar shows the chat's buttons, so redraw when the chat changes.
            cx.observe(&chat, |_, _, cx| cx.notify()),
        ];
        chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
        Self {
            chat,
            events: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    fn on_chat_event(
        &mut self,
        _: &Entity<ChatView>,
        event: &ChatEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line = match event {
            ChatEvent::TitleChanged => format!("title: {}", self.chat.read(cx).title()),
            // An editor: `open_at(path, line - 1, 0, 0, …)`.
            ChatEvent::OpenFile { path, line } => format!(
                "open {}{}",
                path.display(),
                line.map(|l| format!(":{l}")).unwrap_or_default()
            ),
            // A terminal: print the command, then its output when `output` arrives.
            ChatEvent::Command {
                command,
                output: None,
                ..
            } => format!("$ {command}"),
            ChatEvent::Command {
                command,
                output: Some(output),
                failed,
                ..
            } => {
                format!(
                    "{} {command} ({} lines)",
                    if *failed { "✗" } else { "✓" },
                    output.lines().count()
                )
            }
            // A browser: open the address in a tab.
            ChatEvent::LocalServer(url) => format!("server {url}"),
            ChatEvent::ProviderSelected(id) => format!("provider {id}"),
            ChatEvent::UsageLimit(info) => format!("usage {info}"),
        };
        self.events.push(line);
        cx.notify();
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let controls = self.chat.update(cx, |chat, cx| chat.title_controls(cx));
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(TitleBar::new().child(controls))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(div().flex_1().min_w_0().h_full().child(self.chat.clone()))
                    .child(
                        v_flex()
                            .id("host-pane")
                            .w(px(320.))
                            .h_full()
                            .p_3()
                            .gap_1()
                            .border_l_1()
                            .border_color(theme.border)
                            .overflow_y_scroll()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child("Events from the chat"),
                            )
                            .children(self.events.iter().map(|e| div().child(e.clone()))),
                    ),
            )
    }
}

fn main() {
    let mut folder = None;
    let mut claude = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--claude" {
            claude = args.next().map(std::path::PathBuf::from);
        } else {
            folder = Some(std::path::PathBuf::from(arg));
        }
    }
    let cwd = folder
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| ".".into());
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // The host owns the menu bar; the chat's keys stay in its own key context.
            chat_ui::init(chat_ui::Options::new("Embedded chat").menus(false), cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            if std::env::var_os("GPUI_CHAT_BACKGROUND").is_none() {
                cx.activate(true);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(800.)), cx)),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Host::new(cwd, claude, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
