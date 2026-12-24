//! How full the context window is (a meter in the status line, with a breakdown and
//! Compact), the banner above the message box (Claude Code stopped, not signed in,
//! context nearly full), and notifications while the window is in the background.

use bellona_components::DesignButton as _;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::chat_view::ChatView;
use crate::chat_core::notify;
use crate::chat_core::transcript::Entry;

/// Past this share of the window, the banner suggests compacting.
const NEARLY_FULL: u64 = 80;

/// Claude Code's account of the context window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContextUsage {
    pub used: u64,
    pub max: u64,
    pub percent: u64,
    /// (name, tokens) of what takes up space.
    pub parts: Vec<(String, u64)>,
}

impl ChatView {
    /// How full the context window is, as of the last turn (`None` until Claude Code
    /// has reported it).
    pub fn context_usage(&self) -> Option<&ContextUsage> {
        self.context_usage.as_ref()
    }
}

impl ContextUsage {
    pub fn parse(reply: &Value) -> Option<Self> {
        let used = reply.get("totalTokens")?.as_u64()?;
        let max = reply.get("maxTokens").and_then(Value::as_u64).unwrap_or(0);
        let percent = reply
            .get("percentage")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| (used * 100).checked_div(max).unwrap_or(0));
        let parts = reply
            .get("categories")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|c| c.get("kind").and_then(Value::as_str) == Some("used"))
            .filter_map(|c| {
                Some((
                    c.get("name")?.as_str()?.to_string(),
                    c.get("tokens")?.as_u64()?,
                ))
            })
            .filter(|(_, t)| *t > 0)
            .collect();
        Some(Self {
            used,
            max,
            percent,
            parts,
        })
    }
}

/// What the banner says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Banner {
    /// Claude Code ended on its own.
    Stopped(String),
    /// It says it isn't signed in.
    SignedOut,
}

/// Whether Claude Code's words mean it isn't signed in.
pub(crate) fn means_signed_out(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "please run /login",
        "not logged in",
        "invalid api key",
        "oauth token has expired",
        "authentication_error",
        "run `claude` to sign in",
    ]
    .iter()
    .any(|k| t.contains(k))
}

impl ChatView {
    /// Asks Claude Code how full the context is.
    pub(crate) fn refresh_context(&mut self, cx: &mut Context<Self>) {
        if !self.capabilities().context_usage {
            return;
        }
        let Some(process) = self.process.clone() else {
            return;
        };
        let reply = process.context_usage();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(reply)) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.context_usage = ContextUsage::parse(&reply);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Summarizes the conversation so far to free up room (`/compact`).
    pub fn compact(&mut self, cx: &mut Context<Self>) {
        if self.transcript.is_busy()
            || !self
                .transcript
                .entries()
                .iter()
                .any(|e| matches!(e, Entry::User { .. }))
        {
            return;
        }
        self.context_banner_dismissed = true;
        self.send_text("/compact".into(), Vec::new(), cx);
    }

    /// Reconnects after Claude Code stopped, continuing the conversation.
    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        self.banner = None;
        let resume = self.session_id.clone().filter(|_| {
            self.transcript
                .entries()
                .iter()
                .any(|e| matches!(e, Entry::User { .. }))
        });
        self.start(resume, cx);
    }

    /// The window came to the front or went to the back.
    pub(crate) fn window_activation(&mut self, active: bool) {
        self.window_active = active;
        if active && self.attention {
            self.attention = false;
            if self.notifications {
                notify::set_badge(None);
            }
        }
    }

    /// Tells the user, if the window is in the background.
    pub(crate) fn call_attention(&mut self, title: &str, body: &str) {
        if self.window_active || !self.notifications {
            return;
        }
        notify::notify(title, body);
        if !self.attention {
            self.attention = true;
            notify::set_badge(Some("1"));
        }
    }

    /// The meter in the status line: click for the breakdown and Compact.
    pub(crate) fn render_context_meter(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let usage = self.context_usage.clone();
        let tokens = self.transcript.info().context_tokens;
        if usage.is_none() && tokens == 0 {
            return None;
        }
        let (percent, label) = match &usage {
            Some(u) => (u.percent, format!("{}% context", u.percent)),
            None => (0, format!("{} context", super::render::tokens(tokens))),
        };
        let color = if percent >= 90 {
            theme.danger
        } else if percent >= NEARLY_FULL {
            theme.warning
        } else {
            theme.muted_foreground
        };
        let can_compact = !self.transcript.is_busy()
            && self
                .transcript
                .entries()
                .iter()
                .any(|e| matches!(e, Entry::User { .. }));
        let weak = cx.entity().downgrade();
        let bar = div()
            .w(px(28.))
            .h(px(4.))
            .rounded_full()
            .bg(theme.muted_foreground.opacity(0.25))
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(color)
                    .w(relative((percent.min(100) as f32 / 100.).max(0.04))),
            );
        let trigger = Button::new("context-meter")
            .sm()
            .quiet()
            .ghost()
            .cursor_pointer()
            .child(
                h_flex()
                    .gap_1p5()
                    .text_xs()
                    .text_color(color)
                    .when(usage.is_some(), |el| el.child(bar))
                    .child(label),
            )
            .tooltip("Context window: what's in it, and Compact");

        Some(
            Popover::new("context-popover")
                .p(px(6.0))
                .anchor(Anchor::BottomRight)
                .trigger(trigger)
                .content(bellona_components::motion::menu_content(
                    "context-popover-in",
                    true,
                    move |_, _window, cx| {
                        let t = cx.theme();
                        let pop_state = cx.entity().clone();
                        let w = weak.clone();
                        let mut col = v_flex().min_w(px(260.0)).gap(px(2.0));
                        match &usage {
                            Some(u) => {
                                col = col.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.foreground)
                                        .child(format!(
                                            "{} of {} tokens ({}%)",
                                            super::render::tokens(u.used),
                                            super::render::tokens(u.max),
                                            u.percent
                                        )),
                                );
                                for (name, tok) in &u.parts {
                                    col = col.child(
                                        div()
                                            .px(px(12.0))
                                            .py(px(2.0))
                                            .text_xs()
                                            .text_color(t.muted_foreground)
                                            .child(format!(
                                                "{name}: {}",
                                                super::render::tokens(*tok)
                                            )),
                                    );
                                }
                            }
                            None => {
                                col = col.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .text_xs()
                                        .text_color(t.muted_foreground)
                                        .child(format!(
                                            "{} tokens in context",
                                            super::render::tokens(tokens)
                                        )),
                                );
                            }
                        }
                        col = col.child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border));
                        let compact_row = ListItem::new("context-compact")
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .when(can_compact, |item| {
                                item.cursor_pointer().on_click(move |_, window, cx| {
                                    pop_state.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| this.compact(cx));
                                })
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(Lucide::Minimize2)
                                            .size(px(13.0))
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(if can_compact {
                                                t.foreground
                                            } else {
                                                t.muted_foreground
                                            })
                                            .child("Compact now"),
                                    ),
                            );
                        col.child(compact_row).into_any_element()
                    },
                ))
                .into_any_element(),
        )
    }

    /// What the banner says when the agent isn't signed in: which agent, and where, since
    /// a sign-in on this computer doesn't reach another one.
    fn signed_out_text(&self) -> String {
        let name = self.agent_name();
        let program = self.agent_program();
        match &self.environment {
            chat_core::Environment::Ssh { host } => format!(
                "{name} isn't signed in on {host}. Your sign-in on this computer doesn't reach it: run `{program}` on {host} and sign in, then try again."
            ),
            _ => format!(
                "{name} isn't signed in. Run `{program}` in a terminal and sign in, then try again."
            ),
        }
    }

    /// A line above the message box when something needs attention.
    pub(crate) fn render_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let (icon, color, text, button): (Lucide, Hsla, String, Option<AnyElement>) = match self
            .banner
            .clone()
        {
            Some(Banner::Stopped(why)) => (
                Lucide::CircleAlert,
                theme.danger,
                why,
                Some(
                    Button::new("reconnect")
                        .sm()
                        .icon(Lucide::RefreshCw)
                        .label("Reconnect")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.reconnect(cx)))
                        .into_any_element(),
                ),
            ),
            Some(Banner::SignedOut) => (
                Lucide::KeyRound,
                theme.warning,
                self.signed_out_text(),
                Some(
                    Button::new("signin-retry")
                        .sm()
                        .label("Try again")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.reconnect(cx)))
                        .into_any_element(),
                ),
            ),
            None => {
                let usage = self.context_usage.as_ref()?;
                if usage.percent < NEARLY_FULL
                    || self.context_banner_dismissed
                    || self.transcript.is_busy()
                {
                    return None;
                }
                (
                    Lucide::Gauge,
                    theme.warning,
                    format!(
                        "Context is {}% full. Compacting summarizes earlier messages to make room.",
                        usage.percent
                    ),
                    Some(
                        Button::new("banner-compact")
                            .sm()
                            .icon(Lucide::Minimize2)
                            .label("Compact now")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.compact(cx)))
                            .into_any_element(),
                    ),
                )
            }
        };
        let dismissible = self.banner.is_none();
        Some(
            h_flex()
                .w_full()
                .justify_center()
                .px_4()
                .pb_2()
                .child(
                    h_flex()
                        .id("banner")
                        .test_support()
                        .w_full()
                        .max_w(px(760.))
                        .px_3()
                        .py_2()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(color.opacity(0.5))
                        .bg(color.opacity(0.08))
                        .text_sm()
                        .child(div().size_4().flex_none().text_color(color).child(icon))
                        .child(div().flex_1().min_w_0().child(text))
                        .children(button)
                        .when(dismissible, |el| {
                            el.child(
                                bellona_components::IconButton::new(
                                    "banner-close",
                                    IconName::Close,
                                    "Dismiss",
                                )
                                .icon_size(px(14.))
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.context_banner_dismissed = true;
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ContextUsage, means_signed_out};

    #[test]
    fn reads_usage() {
        let u = ContextUsage::parse(&serde_json::json!({
            "totalTokens": 45341, "maxTokens": 1000000, "percentage": 5,
            "categories": [{"name": "System prompt", "tokens": 3800, "kind": "used"}, {"name": "Free space", "tokens": 9, "kind": "free"}]
        }))
        .unwrap();
        assert_eq!((u.used, u.max, u.percent), (45341, 1000000, 5));
        assert_eq!(u.parts, vec![("System prompt".to_string(), 3800)]);
        assert!(means_signed_out("Invalid API key · Please run /login"));
        assert!(!means_signed_out("All good"));
    }
}
