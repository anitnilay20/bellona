//! The status line under the composer: model, tokens and timing.

use super::*;

impl ChatView {
    pub(super) fn render_status(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.transcript.is_busy();
        let mut left = h_flex().gap_2().min_w_0();
        if self.listening {
            left = left
                .child(div().size_3().text_color(theme.danger).child(Lucide::Mic))
                .child(ShimmerText::new("Listening…").id("listening"));
        } else if busy || self.starting {
            let elapsed = self
                .turn_started
                .map(|t| t.elapsed().as_secs())
                .unwrap_or(0);
            let label = if self.starting {
                format!("Starting {}…", self.agent_name())
            } else if !self.transcript.pending().is_empty() {
                "Waiting for you".to_string()
            } else {
                self.transcript
                    .activity()
                    .map(str::to_string)
                    .unwrap_or_else(|| "Working…".to_string())
            };
            left = left
                .child(ShimmerText::new(label).id("activity"))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(format_duration(elapsed)),
                )
                .when(self.transcript.thinking_tokens() > 0, |el| {
                    el.child(div().text_color(theme.muted_foreground).child(format!(
                        "· thinking {}",
                        tokens(self.transcript.thinking_tokens())
                    )))
                })
                .child(
                    div()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child("· Esc to stop"),
                );
        }
        let mut right = h_flex().gap_3().flex_none();
        if self.capabilities().context_usage {
            right = right.children(self.render_context_meter(cx));
        }
        let cost = self.transcript.cost_usd();
        if cost > 0.0 {
            right = right.child(div().child(format_cost(cost)));
        }
        if let Some(id) = &self.session_id {
            let id = id.clone();
            right = right.child(
                div()
                    .id("session-id")
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.foreground))
                    .child(id.chars().take(8).collect::<String>())
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(format!(
                            "Session {id}\nClick to copy `claude --resume {id}`"
                        ))
                        .build(window, cx)
                    })
                    .press()
                    .on_click({
                        let id = self.session_id.clone().unwrap_or_default();
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                "claude --resume {id}"
                            )))
                        }
                    }),
            );
        }
        h_flex()
            .min_h(px(24.))
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .children(
                        self.capabilities()
                            .environments
                            .then(|| self.render_environment_picker(cx)),
                    )
                    .when(self.project_picker, |el| {
                        el.child(self.render_project_picker(cx))
                    }),
            )
            .child(left)
            .child(div().flex_1())
            .child(right.pr_2())
    }
}

pub(crate) fn tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

pub(crate) fn ago(secs: u64) -> String {
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

pub(super) fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// `claude-sonnet-5-5` → `Sonnet 5.5`.
pub(super) fn short_model(id: &str) -> String {
    let rest = id.strip_prefix("claude-").unwrap_or(id);
    let mut parts = rest.split('-');
    let Some(family) = parts.next().filter(|f| !f.is_empty()) else {
        return "Model".into();
    };
    let version: Vec<&str> = parts.take_while(|p| p.len() <= 2).collect();
    format!("{} {}", capitalize(family), version.join("."))
        .trim()
        .to_string()
}
