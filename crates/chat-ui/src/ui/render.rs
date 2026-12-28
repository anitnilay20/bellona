//! The screen around the transcript: title bar, sessions sidebar, permission and
//! question cards, the task list, the composer with its pickers, and the status line.

mod composer;
mod pickers;
mod requests;
mod status;

// Text helpers the split modules and the rest of the chat UI share.
#[cfg(test)]
use requests::always_label;
pub(super) use status::{ago, tokens};
use status::{capitalize, short_model};

use bellona_components::Pressable;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::message_scroller::MessageScroller;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, TitleBar,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::chat_view::{
    ChatView, CommandInfo, CommandKind, ConfiguredEnvironment, MODES, mode_label,
};
use super::entries::{format_cost, format_duration, markdown, render_todos};
use super::markdown_entry::ComposerResize;
use crate::actions::COMPOSER_CONTEXT;
use crate::chat_core::env;
use crate::chat_core::environment::Environment;
use crate::chat_core::tools;

/// `⌘` on macOS, `Ctrl+` elsewhere.
pub(crate) fn cmd(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let context = self.key_context(cx);
        let root = v_flex()
            .id("chat")
            .relative()
            .key_context(context.as_str())
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(bellona_components::DotGridCanvas);
        let root = self.register_actions(root, cx);
        let root = self.register_format_actions(root, cx);
        root.when(self.title_bar, |el| {
            el.child(TitleBar::new().child(self.render_title(cx)))
        })
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .when(
                    self.show_sidebar && self.capabilities().saved_sessions,
                    |el| el.child(self.render_sidebar(window, cx)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .children(self.render_find_bar(cx))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(self.render_transcript(window, cx)),
                        )
                        .children(self.render_banner(cx))
                        .child(self.render_bottom(window, cx)),
                )
                .when(self.show_changes, |el| el.child(self.render_changes(cx))),
        )
    }
}

impl ChatView {
    /// The title bar's contents (conversations toggle, title, Changes, the session menu,
    /// New chat), for a host that draws its own title bar with [`super::ChatOptions::title_bar`]
    /// off. Re-render when the chat notifies (`cx.observe`).
    pub fn title_controls(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.render_title(cx).into_any_element()
    }

    fn render_title(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let changed = self.changed_files();
        let changes_btn: AnyElement = if changed == 0 {
            bellona_components::IconButton::new(
                "toggle-changes",
                Lucide::GitCompare,
                format!("Changes ({})", cmd("⇧C")),
            )
            .icon_size(px(14.))
            .selected(self.show_changes)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)))
            .into_any_element()
        } else {
            Button::new("toggle-changes")
                .ghost()
                .xsmall()
                .icon(Lucide::GitCompare)
                .label(changed.to_string())
                .selected(self.show_changes)
                .cursor_pointer()
                .tooltip(format!("Changes ({})", cmd("⇧C")))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)))
                .into_any_element()
        };

        let right_controls = h_flex()
            .items_center()
            .gap_1()
            .child(changes_btn)
            .child(self.render_session_menu(cx))
            .child(
                Button::new("new-chat")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .label("New chat")
                    .cursor_pointer()
                    .tooltip(cmd("N"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
            );

        if !self.title_bar {
            return right_controls.into_any_element();
        }

        h_flex()
            .w_full()
            .pr_2()
            .gap_1()
            .when(
                self.conversations && self.capabilities().saved_sessions,
                |el| {
                    el.child(
                        bellona_components::IconButton::new(
                            "toggle-sidebar",
                            IconName::PanelLeft,
                            format!("Conversations ({})", cmd("\\")),
                        )
                        .icon_size(px(14.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_sidebar = !this.show_sidebar;
                            cx.notify();
                        })),
                    )
                },
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.title()),
            )
            .child(div().flex_1())
            .child(right_controls)
            .into_any_element()
    }

    fn render_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if self.transcript.entries().is_empty() {
            return self.render_welcome(window, cx);
        }
        let view = cx.entity().downgrade();
        MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, window, cx| {
                view.upgrade()
                    .map(|v| v.update(cx, |this, cx| this.render_row(ix, window, cx)))
                    .unwrap_or_else(|| div().into_any_element())
            },
        )
        .with_bottom_fade(theme.background)
        .into_any_element()
    }

    fn render_welcome(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let folder = self
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut col = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6();
        if let Some(error) = &self.startup_error {
            return col
                .child(
                    div()
                        .size_8()
                        .text_color(theme.danger)
                        .child(Lucide::CircleAlert),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{} didn't start", self.agent_name())),
                )
                .child(
                    div()
                        .max_w(px(560.))
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(error.clone()),
                )
                .child(
                    Button::new("retry")
                        .outline()
                        .small()
                        .label("Try again")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
                )
                .into_any_element();
        }
        col = col
            .child(match crate::logo(cx) {
                Some(logo) => img(logo)
                    .size_12()
                    .rounded(px(10.))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .size_10()
                    .text_color(theme.primary)
                    .child(Lucide::Sparkles)
                    .into_any_element(),
            })
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("What should we work on in {folder}?")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(if self.starting {
                        format!("Starting {}…", self.agent_name())
                    } else {
                        env::tildify(&self.cwd)
                    }),
            );
        let suggestions = [
            "Explain how this project is organized",
            "Find and fix a bug in the tests",
            "Review the uncommitted changes",
        ];
        let mut row = h_flex().gap_2().flex_wrap().justify_center().pt_2();
        for (i, s) in suggestions.iter().enumerate() {
            let text = s.to_string();
            row = row.child(
                Button::new(("suggestion", i))
                    .outline()
                    .small()
                    .label(*s)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_text(text.clone(), Vec::new(), cx)
                    })),
            );
        }
        col.child(row).into_any_element()
    }

    fn render_bottom(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let todos = self.transcript.todos().to_vec();
        let show_todos = !todos.is_empty()
            && todos.iter().any(|t| t.status != "completed")
            && self.is_open("todos", true);
        h_flex().w_full().justify_center().px_4().pb_3().child(
            v_flex()
                .w_full()
                .max_w(px(760.))
                .gap_2()
                .when(show_todos, |el| {
                    let done = todos.iter().filter(|t| t.status == "completed").count();
                    el.child(
                        v_flex()
                            .p_2()
                            .gap_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.popover)
                            .child(
                                h_flex()
                                    .id("todos-header")
                                    .gap_2()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().size_3p5().child(Lucide::ListTodo))
                                    .child(format!("Tasks · {done} of {} done", todos.len()))
                                    .child(div().flex_1())
                                    .child(div().size_3().cursor_pointer().child(Lucide::X))
                                    .pressable()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle("todos", cx)),
                                    ),
                            )
                            .child(render_todos(&todos, cx)),
                    )
                })
                .children(self.render_request(window, cx))
                .children(self.render_remote_folder(cx))
                .children(self.render_mentions(cx))
                .child(self.render_commands(cx))
                .child(self.render_composer(window, cx))
                .child(self.render_status(cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ago, always_label, short_model, tokens};
    use serde_json::json;

    #[test]
    fn labels() {
        assert_eq!(short_model("claude-sonnet-5-5"), "Sonnet 5.5");
        assert_eq!(short_model("claude-opus-4-8"), "Opus 4.8");
        assert_eq!(always_label(&[json!({"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "rm main.rs"}]})]).unwrap(), "Always allow Bash(rm main.rs)");
        let text = super::super::entries::hard_breaks("a\nb\n\n```\nx\ny\n```\n- c\n- d");
        assert_eq!(text, "a  \nb\n\n```\nx\ny\n```\n- c  \n- d");
        assert_eq!(
            always_label(&[json!({"type": "setMode", "mode": "acceptEdits"})]).unwrap(),
            "Allow all edits this session"
        );
        assert_eq!(always_label(&[]), None);
        assert_eq!(ago(7200), "2h ago");
        assert_eq!(tokens(12_345), "12.3k");
    }
}
