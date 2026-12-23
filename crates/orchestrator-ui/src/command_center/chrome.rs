//! The calm Command Center's chrome: the health group in the title bar (in place of the
//! status strip), and what the host's sidebar shows for each coordinator.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{PauseMode, Snapshot, WorkerStatus},
    text,
};

use super::{CommandCenter, Resume};
use crate::components::{color, pill, tip};
use crate::settings::OrchestratorSettings;

/// How long an overlay takes to fade in (spec §10).
const FADE: std::time::Duration = std::time::Duration::from_millis(160);

/// Fades `el` in over 160 ms each time an element with this `id` first shows: the
/// decision card, the legend, the dock's reply and conversation. With motion off (the
/// setting, or the system's reduced motion) it simply appears.
pub(crate) fn fade_in<E>(el: E, id: impl Into<ElementId>, motion: bool) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if motion {
        el.with_animation(
            id,
            Animation::new(FADE).with_easing(ease_out_quint()),
            |el, d| el.opacity(d),
        )
        .into_any_element()
    } else {
        el.into_any_element()
    }
}

/// A coordinator as the host's sidebar draws it, nested under its project.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarCoordinator {
    pub id: String,
    pub title: String,
    pub project: String,
    /// Its identity color, for the dot.
    pub color: Hsla,
    pub workers: usize,
    /// Something of its waits on you (`!`).
    pub needs_you: bool,
    /// One of its workers failed or hit a conflict (`⚠`).
    pub failing: bool,
    /// Nothing to do: hidden until "n idle hidden" is clicked.
    pub idle: bool,
}

/// What the host's sidebar shows for the Command Center: counts for the links, the
/// coordinators, and the orchestrator's state for its footer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidebarSummary {
    pub running: usize,
    pub needs: usize,
    pub coordinators: Vec<SidebarCoordinator>,
    pub show_idle: bool,
    /// `free`, `thinking…` or `holding`.
    pub orchestrator: &'static str,
}

/// The orchestrator's state, said once: in the sidebar footer and the dock's dot.
pub(super) fn orchestrator_state(s: &Snapshot) -> (&'static str, Token) {
    if s.workspace.paused.is_some() {
        ("holding", Token::SidebarForeground)
    } else if s.talk.last().is_some_and(|l| l.pending) || derive::dispatcher_routing(s) > 0 {
        ("thinking…", Token::Warn)
    } else {
        ("free", Token::Ok)
    }
}

impl CommandCenter {
    /// The sidebar's view of the Command Center.
    pub fn sidebar_summary(&self, cx: &App) -> SidebarSummary {
        let Some(store) = Self::store(cx) else {
            return SidebarSummary::default();
        };
        let now = store.now();
        let s = store.read();
        let needs = derive::open_needs(&s, now);
        let theme = crate::components::theme(cx);
        let coordinators = s
            .coordinators
            .iter()
            .map(|c| {
                let failing = c.workers.iter().any(|w| {
                    matches!(
                        derive::effective_status(&s, c, w),
                        WorkerStatus::Failed | WorkerStatus::Conflict
                    )
                });
                SidebarCoordinator {
                    id: c.id.clone(),
                    title: c.title.clone(),
                    project: c.project.clone(),
                    color: crate::components::identity(&c.id, &theme),
                    workers: c.workers.len(),
                    needs_you: needs.iter().any(|n| n.coordinator == c.id),
                    failing,
                    idle: !derive::is_active(&s, c),
                }
            })
            .collect();
        SidebarSummary {
            running: running_workers(&s),
            needs: needs.len(),
            coordinators,
            show_idle: OrchestratorSettings::get(cx).show_inactive,
            orchestrator: orchestrator_state(&s).0,
        }
    }

    /// The title bar's health group: `4 agents · 0 working`, then amber and red pills only
    /// while something waits or fails, then the spend. While paused, a neutral pill and
    /// Resume take its place.
    pub(super) fn health_summary(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let row = h_flex()
            .flex_none()
            .gap_1p5()
            .items_center()
            .text_xs()
            .whitespace_nowrap()
            .text_color(theme.muted_foreground);
        let Some(store) = Self::store(cx) else {
            return row;
        };
        let (h, limit) = {
            let s = store.read();
            let h = derive::health(&s, store.now());
            let limit = h
                .limit
                .as_ref()
                .map(|l| l.text(text::agent_name(&l.account.agent)));
            (
                (
                    h.agents,
                    h.working,
                    h.needs,
                    h.failing,
                    h.spend_usd,
                    h.paused,
                ),
                limit,
            )
        };
        let (agents, working, needs, failing, spend, paused) = h;
        if let Some(mode) = paused {
            let label = match mode {
                PauseMode::All => format!("Paused · {agents} workers holding"),
                PauseMode::Dispatch => "Dispatch paused · running workers finish".to_string(),
            };
            return row
                .child(
                    h_flex()
                        .h(px(22.))
                        .px_2()
                        .gap_1()
                        .items_center()
                        .rounded(px(8.))
                        .bg(theme.muted)
                        .text_color(theme.foreground)
                        .child(Icon::new(IconName::Pause).xsmall())
                        .child(label),
                )
                .child(
                    Button::new("resume")
                        .xsmall()
                        .primary()
                        .label("Resume")
                        .on_click(cx.listener(|this, _, w, cx| this.resume(&Resume, w, cx))),
                );
        }
        let count = |n: usize, word: &'static str| {
            h_flex()
                .gap_1()
                .child(
                    div()
                        .text_color(theme.sidebar_foreground)
                        .child(n.to_string()),
                )
                .child(word)
        };
        row.child(count(agents, "agents"))
            .child("·")
            .child(count(working, "working"))
            .when(needs > 0, |el| {
                el.child(
                    pill(format!("{needs} waiting on you"), Token::Warn, theme)
                        .id("health-needs")
                        .cursor_pointer()
                        .tooltip(tip("Open Needs you"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_inbox_page(cx))),
                )
            })
            .when(failing > 0, |el| {
                el.child(
                    pill(format!("{failing} failing"), Token::Bad, theme)
                        .id("health-failing")
                        .cursor_pointer()
                        .tooltip(tip("Show only what's failing on the board"))
                        .on_click(cx.listener(|this, _, _, cx| this.show_failing(cx))),
                )
            })
            .child("·")
            .child(format!("${spend:.0} today"))
            .when_some(limit, |el, limit| {
                el.child(pill(limit, Token::MutedForeground, theme))
            })
    }

    /// The board, showing only quests that failed or hit a conflict.
    pub(super) fn show_failing(&mut self, cx: &mut Context<Self>) {
        self.board_filter.failing = true;
        self.open_home(false, cx);
    }
}

/// Workers running now (paused and finished ones don't count).
pub(super) fn running_workers(s: &Snapshot) -> usize {
    s.coordinators
        .iter()
        .flat_map(|c| {
            c.workers
                .iter()
                .map(move |w| derive::effective_status(s, c, w))
        })
        .filter(|st| *st == WorkerStatus::Running)
        .count()
}

/// A small mark after a coordinator's name: `!` (amber) waits on you, `⚠` (red) failed.
pub fn coordinator_mark(needs_you: bool, failing: bool, theme: &Theme) -> Option<Div> {
    let (glyph, tone) = if needs_you {
        ("!", Token::Warn)
    } else if failing {
        ("⚠", Token::Bad)
    } else {
        return None;
    };
    Some(
        div()
            .flex_none()
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(tone, theme))
            .child(glyph),
    )
}
