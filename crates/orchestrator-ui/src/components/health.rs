//! The health line (spec §4, §5 main island 1): counts on the left, the orchestrator's
//! state on the right, or the neutral paused line while the workspace is paused.

use bellona_components::DesignButton as _;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{derive, derive::Token, model::Snapshot, model::UnixSecs, text};

use super::{Handler, color, pill, theme};

#[derive(IntoElement)]
pub struct HealthLine {
    agents: usize,
    working: usize,
    needs: usize,
    needs_tone: Token,
    failing: usize,
    failing_tone: Token,
    spend: f64,
    limit: Option<String>,
    since_looked: usize,
    paused: Option<String>,
    routing: usize,
    on_since_looked: Option<Handler>,
    on_resume: Option<Handler>,
}

impl HealthLine {
    pub fn new(s: &Snapshot, now: UnixSecs) -> Self {
        let h = derive::health(s, now);
        Self {
            agents: h.agents,
            working: h.working,
            needs: h.needs,
            needs_tone: h.needs_tone(),
            failing: h.failing,
            failing_tone: h.failing_tone(),
            spend: h.spend_usd,
            limit: h
                .limit
                .as_ref()
                .map(|l| l.text(text::agent_name(&l.account.agent))),
            since_looked: h.since_looked,
            paused: h.paused_text(),
            routing: derive::dispatcher_routing(s),
            on_since_looked: None,
            on_resume: None,
        }
    }

    /// The `+n since you looked` chip opens the feed.
    pub fn on_since_looked(mut self, f: Handler) -> Self {
        self.on_since_looked = Some(f);
        self
    }

    /// Shows Resume at the end of the paused line.
    pub fn on_resume(mut self, f: Handler) -> Self {
        self.on_resume = Some(f);
        self
    }
}

impl RenderOnce for HealthLine {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let row = h_flex()
            .id("health-line")
            .h(px(36.))
            .min_w_0()
            .gap_1()
            .items_center()
            .text_sm()
            .whitespace_nowrap()
            .overflow_hidden();
        if let Some(paused) = self.paused {
            return row
                .text_color(theme.muted_foreground)
                .child(paused)
                .when_some(self.on_resume, |el, f| {
                    el.child(
                        Button::new("health-resume")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Resume")
                            .cursor_pointer()
                            .on_click(move |_, w, cx| f(w, cx)),
                    )
                });
        }
        let since = self.since_looked;
        row.child(format!("{} agents ·", self.agents))
            .child(format!("{} working ·", self.working))
            .child(
                div()
                    .text_color(color(self.needs_tone, &theme))
                    .child(format!("{} waiting on you", self.needs)),
            )
            .child("·")
            .child(
                div()
                    .text_color(color(self.failing_tone, &theme))
                    .child(format!("{} failing", self.failing)),
            )
            .child(format!("· ${:.0} today", self.spend))
            .when_some(self.limit, |el, limit| {
                el.child(
                    div()
                        .ml_1()
                        .child(pill(limit, Token::MutedForeground, &theme)),
                )
            })
            .when(since > 0, |el| {
                let chip = div()
                    .id("since-looked")
                    .ml_1()
                    .px_1p5()
                    .rounded(px(6.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .child(format!("+{since} since you looked"));
                el.child(match self.on_since_looked {
                    Some(f) => chip
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.muted))
                        .on_click(move |_, w, cx| f(w, cx)),
                    None => chip,
                })
            })
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().size(px(6.)).rounded_full().bg(theme.success))
                    .child(if self.routing > 0 {
                        format!(
                            "{} · free · dispatcher routing {}",
                            crate::words::words().captain,
                            self.routing
                        )
                    } else {
                        format!("{} · free", crate::words::words().captain)
                    }),
            )
    }
}
