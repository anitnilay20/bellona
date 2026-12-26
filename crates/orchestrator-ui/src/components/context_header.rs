//! The context header: where something sits, as `project › coordinator › quest`, with the
//! coordinator in its identity color. [`WorkerHeader`] (spec §6F) puts it on top of a
//! worker's chat with the worktree, status, agent, context bar and Ask coordinator.

use bellona_components::DesignButton as _;
use gpui_kit::component::{button::Button, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Coordinator, Snapshot, Worker},
    text,
};

use super::{Handler, agent_color, bar, color, identity, mono_chip, pill, theme};

/// `project › coordinator › …`. A segment with an identity id is drawn in that color.
#[derive(IntoElement)]
pub struct ContextHeader {
    segments: Vec<(String, Option<String>)>,
    mono: bool,
}

impl ContextHeader {
    pub fn new() -> Self {
        Self {
            segments: Vec::new(),
            mono: false,
        }
    }

    /// `project › coordinator`, the coordinator colored.
    pub fn coordinator(c: &Coordinator) -> Self {
        Self::new()
            .segment(c.project.clone())
            .identity(c.id.clone())
    }

    pub fn segment(mut self, text: impl Into<String>) -> Self {
        self.segments.push((text.into(), None));
        self
    }

    /// A coordinator segment, in its identity color.
    pub fn identity(mut self, id: impl Into<String>) -> Self {
        let id = id.into();
        self.segments.push((id.clone(), Some(id)));
        self
    }

    /// In the mono face, as on waiting-item cards.
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
}

impl Default for ContextHeader {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for ContextHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let last = self.segments.len().saturating_sub(1);
        h_flex()
            .min_w_0()
            .gap_1()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .when(self.mono, |el| {
                el.font_family(theme.mono_font_family.clone())
            })
            .children(
                self.segments
                    .into_iter()
                    .enumerate()
                    .flat_map(|(ix, (label, id))| {
                        let fg = match &id {
                            Some(id) => identity(id, &theme),
                            None if ix == last => theme.foreground,
                            None => theme.muted_foreground,
                        };
                        let seg = div()
                            .text_color(fg)
                            .when(ix == last || id.is_some(), |el| {
                                el.font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(label)
                            .into_any_element();
                        let sep = (ix > 0).then(|| {
                            div()
                                .text_color(theme.muted_foreground)
                                .child("›")
                                .into_any_element()
                        });
                        sep.into_iter().chain([seg])
                    }),
            )
    }
}

/// The 40 px bar above a worker's chat.
#[derive(IntoElement)]
pub struct WorkerHeader {
    path: Vec<String>,
    coordinator: String,
    worktree: Option<String>,
    status: String,
    status_tone: Token,
    agent: String,
    model: Option<String>,
    ctx_pct: u8,
    on_ask: Option<Handler>,
}

impl WorkerHeader {
    pub fn new(s: &Snapshot, c: &Coordinator, w: &Worker) -> Self {
        let status = derive::effective_status(s, c, w);
        let style = derive::unit_style(status);
        Self {
            path: text::worker_path(s, c, w),
            coordinator: c.id.clone(),
            worktree: w.worktree.clone(),
            status: status.label().to_string(),
            status_tone: style.ring.unwrap_or(Token::MutedForeground),
            agent: w.agent.clone(),
            model: w.model.clone(),
            ctx_pct: w.ctx_pct,
            on_ask: None,
        }
    }

    pub fn on_ask_coordinator(mut self, f: Handler) -> Self {
        self.on_ask = Some(f);
        self
    }
}

impl RenderOnce for WorkerHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let mut header = ContextHeader::new();
        for seg in &self.path {
            header = if *seg == self.coordinator {
                header.identity(seg.clone())
            } else {
                header.segment(seg.clone())
            };
        }
        let ctx_fill = if self.ctx_pct >= 80 {
            color(Token::Warn, &theme)
        } else {
            theme.sidebar_foreground
        };
        let agent = text::agent_name(&self.agent).to_string();
        h_flex()
            .h(px(40.))
            .px_3()
            .gap_2()
            .items_center()
            .bg(theme.sidebar)
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(div().flex_1().min_w_0().child(header))
            // Worktrees live deep in the project: show from the worktrees folder on, and let
            // the rest of the header keep its room.
            .when_some(self.worktree, |el, wt| {
                let short = wt
                    .split_once("/worktrees/")
                    .map_or(wt.as_str(), |(_, rest)| rest)
                    .to_string();
                el.child(
                    mono_chip(short, &theme)
                        .flex_shrink(1.)
                        .min_w_0()
                        .max_w(px(280.))
                        .truncate(),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(agent_color(&self.agent, &theme)),
                    )
                    .child(pill(self.status, self.status_tone, &theme)),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match self.model {
                        Some(m) => format!("{agent} · {m}"),
                        None => agent,
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(bar(self.ctx_pct, px(70.), ctx_fill, &theme))
                    .child(format!("{}%", self.ctx_pct)),
            )
            .child(
                Button::new("ask-coordinator")
                    .sm()
                    .label(format!("Ask {}", crate::words::words().mate))
                    .cursor_pointer()
                    .when_some(self.on_ask, |b, f| b.on_click(move |_, w, cx| f(w, cx))),
            )
    }
}
