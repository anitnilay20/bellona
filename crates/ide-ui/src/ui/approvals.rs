//! The card that asks the user to allow an agent's edit, with its diff. One per IDE
//! (window or panel); requests wait in line and the card shows the first.

use bellona_components::DesignButton as _;
use std::collections::VecDeque;

use futures::channel::oneshot;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ide_core::edit::{FileDiff, LineKind};

/// Diff lines drawn at most; the rest are counted.
const MAX_LINES: usize = 600;

/// The user's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Allow this and every later edit until the IDE quits.
    AllowAlways,
    Deny,
}

struct Request {
    /// "Edit src/lib.rs".
    title: String,
    /// "+3 −1", "New file".
    detail: String,
    diff: FileDiff,
    reply: oneshot::Sender<Decision>,
}

pub struct Approvals {
    queue: VecDeque<Request>,
    /// Edits are allowed without asking (the user picked Allow all).
    trusted: bool,
    scroll: ScrollHandle,
}

impl Approvals {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            trusted: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    pub fn is_waiting(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Asks the user; the answer comes on the receiver (dropped unanswered when the IDE
    /// closes).
    pub fn request(
        &mut self,
        title: String,
        detail: String,
        diff: FileDiff,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Decision> {
        let (reply, answer) = oneshot::channel();
        if self.queue.is_empty() {
            self.scroll = ScrollHandle::new();
        }
        self.queue.push_back(Request {
            title,
            detail,
            diff,
            reply,
        });
        cx.notify();
        answer
    }

    /// Drops requests whose agent stopped waiting.
    pub fn prune(&mut self, cx: &mut Context<Self>) {
        let before = self.queue.len();
        self.queue.retain(|r| !r.reply.is_canceled());
        if self.queue.len() != before {
            cx.notify();
        }
    }

    /// Answers the request the card shows (nothing when none waits).
    pub fn answer(&mut self, decision: Decision, cx: &mut Context<Self>) {
        let Some(request) = self.queue.pop_front() else {
            return;
        };
        let _ = request.reply.send(decision);
        if decision == Decision::AllowAlways {
            self.trusted = true;
            // Everything waiting is allowed too.
            for request in self.queue.drain(..) {
                let _ = request.reply.send(Decision::Allow);
            }
        }
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    /// Asks before edits again (after Allow all).
    pub fn revoke_trust(&mut self, cx: &mut Context<Self>) {
        self.trusted = false;
        cx.notify();
    }
}

impl Default for Approvals {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for Approvals {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(request) = self.queue.front() else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let (added_bg, removed_bg, added_fg, removed_fg) = (
            theme.success.opacity(0.14),
            theme.danger.opacity(0.14),
            theme.success,
            theme.danger,
        );
        let waiting = self.queue.len();

        let mut lines: Vec<AnyElement> = Vec::new();
        let mut shown = 0;
        let total: usize = request.diff.hunks.iter().map(Vec::len).sum();
        for (hunk_ix, hunk) in request.diff.hunks.iter().enumerate() {
            if hunk_ix > 0 {
                lines.push(
                    div()
                        .px_2()
                        .py_0p5()
                        .text_color(muted)
                        .child("⋯")
                        .into_any_element(),
                );
            }
            for line in hunk {
                if shown == MAX_LINES {
                    break;
                }
                shown += 1;
                let (bg, sign, sign_color) = match line.kind {
                    LineKind::Added => (Some(added_bg), "+", added_fg),
                    LineKind::Removed => (Some(removed_bg), "−", removed_fg),
                    LineKind::Context => (None, " ", muted),
                };
                let number = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
                lines.push(
                    h_flex()
                        .w_full()
                        .when_some(bg, |el, bg| el.bg(bg))
                        .child(
                            div()
                                .w(px(40.))
                                .flex_shrink_0()
                                .text_right()
                                .pr_1()
                                .text_color(muted)
                                .child(number(line.old_line)),
                        )
                        .child(
                            div()
                                .w(px(40.))
                                .flex_shrink_0()
                                .text_right()
                                .pr_2()
                                .text_color(muted)
                                .child(number(line.new_line)),
                        )
                        .child(
                            div()
                                .w(px(14.))
                                .flex_shrink_0()
                                .text_color(sign_color)
                                .child(sign),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(fg)
                                .whitespace_nowrap()
                                .child(line.text.replace('\t', "    ")),
                        )
                        .into_any_element(),
                );
            }
        }
        if total > shown {
            lines.push(
                div()
                    .px_2()
                    .py_1()
                    .text_color(muted)
                    .child(format!("… {} more lines", total - shown))
                    .into_any_element(),
            );
        }
        if request.diff.is_empty() {
            lines.push(
                div()
                    .px_2()
                    .py_1()
                    .text_color(muted)
                    .child("No changes to the text.")
                    .into_any_element(),
            );
        }

        v_flex()
            .id("agent-approval")
            .flex_shrink_0()
            .m_2()
            .border_1()
            .border_color(theme.warning)
            .rounded_lg()
            .bg(theme.popover)
            .shadow_md()
            .overflow_hidden()
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(border)
                    .child(div().size_4().text_color(theme.warning).child(Lucide::Bot))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(fg).child(format!("An agent wants to {}", lowercase_first(&request.title))))
                    .child(div().text_xs().text_color(muted).child(request.detail.clone()))
                    .child(div().flex_1())
                    .when(waiting > 1, |el| el.child(div().text_xs().text_color(muted).child(format!("1 of {waiting}")))),
            )
            .child(
                div()
                    .id("agent-approval-diff")
                    .max_h(px(320.))
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .py_1()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .children(lines),
            )
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .items_center()
                    .border_t_1()
                    .border_color(border)
                    .child(div().text_xs().text_color(muted).child(format!("Lands in the editor, where {} undoes it.", shortcut("Z"))))
                    .child(div().flex_1())
                    .child(
                        Button::new("agent-deny").sm().quiet()
                            .ghost()
                            .label("Deny")
                            .tooltip("Esc in the editor")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.answer(Decision::Deny, cx))),
                    )
                    .child(
                        Button::new("agent-allow-all").sm().quiet()
                            .ghost()
                            .label("Allow all edits")
                            .tooltip(format!("Allow this and later edits without asking, until the IDE quits ({})", shortcut("⇧↵")))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.answer(Decision::AllowAlways, cx))),
                    )
                    .child(
                        Button::new("agent-allow").sm().strong()
                            .primary()
                            .label(format!("Allow  {}", shortcut("↵")))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.answer(Decision::Allow, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// `⌘↵` on macOS, `Ctrl+↵` elsewhere.
fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
