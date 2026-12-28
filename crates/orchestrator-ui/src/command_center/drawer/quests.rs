//! The drawer's Quests tab (Task for a Bot, §5.3): quests in flight and done today, each
//! with its status dot, Mates and stage pips. A Bot shows its one task as a checklist.

use bellona_components::Pressable as _;
use gpui_kit::component::{Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::Token,
    model::{Quest, SideState, Snapshot, Stage, UnixSecs},
    text,
};

use super::{CommandCenter, Who};
use crate::components::{color, tip};

/// The board's five lanes: which one a stage falls in.
fn lane(stage: Stage) -> usize {
    match stage {
        Stage::Intake | Stage::Planning => 0,
        Stage::Building => 1,
        Stage::Review => 2,
        Stage::PrOpen | Stage::Ci => 3,
        Stage::Merged | Stage::Closed => 4,
    }
}

/// The dot's tone: yellow waits on you, rose is failing, mint merged, hollow paused,
/// grey working.
fn tone(q: &Quest) -> Option<Token> {
    match q.side {
        Some(SideState::Needs) => Some(Token::Warn),
        Some(SideState::Conflict | SideState::Failed | SideState::Blocked) => Some(Token::Bad),
        Some(SideState::Paused) => None,
        _ if q.stage == Stage::Merged => Some(Token::Ok),
        _ => Some(Token::MutedForeground),
    }
}

impl CommandCenter {
    /// The quests a drawer lists: in flight, then done today.
    pub(super) fn drawer_quest_rows<'a>(
        &self,
        s: &'a Snapshot,
        now: UnixSecs,
        who: &Who,
    ) -> Vec<&'a Quest> {
        let today = text::local_day(now);
        let ours = |q: &&Quest| match who {
            Who::Captain => true,
            Who::Mate(id) => q.coordinators.iter().any(|c| c == id),
            Who::Bot { mate, bot } => {
                s.coordinator(mate)
                    .and_then(|c| c.workers.iter().find(|w| &w.slug == bot))
                    .and_then(|w| w.quest.as_deref())
                    == Some(q.id.as_str())
            }
        };
        let done_today = |q: &&Quest| {
            q.stage.is_done()
                && q.events
                    .iter()
                    .map(|e| e.at)
                    .max()
                    .is_some_and(|at| text::local_day(at) == today)
        };
        let mut rows: Vec<&Quest> = s
            .quests
            .iter()
            .filter(ours)
            .filter(|q| !q.stage.is_done() || done_today(q) || matches!(who, Who::Bot { .. }))
            .collect();
        rows.sort_by_key(|q| {
            (
                q.stage.is_done(),
                std::cmp::Reverse(q.events.iter().map(|e| e.at).max()),
            )
        });
        rows
    }

    pub(super) fn drawer_quests(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        who: &Who,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.drawer_quest_rows(s, now, who);
        let body = if rows.is_empty() {
            v_flex()
                .p_3()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(match who {
                    Who::Bot { .. } => "No task.",
                    _ => "No quests in flight or done today.",
                })
        } else if let (Who::Bot { .. }, Some(q)) = (who, rows.first()) {
            v_flex()
                .px_3()
                .pt_1()
                .gap_2()
                .child(quest_row(s, q, theme, cx))
                .child(checklist(q, theme))
        } else {
            v_flex()
                .px_3()
                .pt_1()
                .gap_0p5()
                .children(rows.iter().map(|q| quest_row(s, q, theme, cx)))
        };
        div()
            .id("drawer-quests")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(body.pb_3())
            .into_any_element()
    }
}

/// Status dot, title, its Mates, five stage pips. Opens the quest.
fn quest_row(
    s: &Snapshot,
    q: &Quest,
    theme: &Theme,
    cx: &mut Context<CommandCenter>,
) -> Stateful<Div> {
    let id = q.id.clone();
    let dot = div()
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .map(|d| match tone(q) {
            Some(t) => d.bg(color(t, theme)),
            None => d.border_1().border_color(theme.muted_foreground),
        });
    let mates = q
        .coordinators
        .iter()
        .map(|c| {
            s.coordinator(c)
                .map_or(c.as_str(), orchestrator_core::coordinators::display_name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let filled = lane(q.stage);
    h_flex()
        .id(SharedString::from(format!("drawer-quest-{}", q.id)))
        .gap_2()
        .items_center()
        .px_1p5()
        .py_1p5()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|st| st.bg(theme.muted.opacity(0.5)))
        .tooltip(tip(format!("{} · {}", q.stage.label(), q.title)))
        .press()
        .on_click(cx.listener(move |this, _, _, cx| this.open_quest(id.clone(), cx)))
        .child(dot)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().truncate().child(q.title.clone()))
                .when(!mates.is_empty(), |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(mates),
                    )
                }),
        )
        .child(h_flex().flex_none().gap(px(3.)).children((0..5).map(|i| {
            div()
                .w(px(10.))
                .h(px(4.))
                .rounded(px(2.))
                .bg(if i <= filled {
                    theme.sidebar_foreground
                } else {
                    theme.muted
                })
        })))
}

/// A Bot's task, step by step: done steps checked, the current one marked.
fn checklist(q: &Quest, theme: &Theme) -> Div {
    let at = Stage::ALL
        .iter()
        .position(|s| *s == q.stage)
        .unwrap_or(Stage::ALL.len());
    v_flex()
        .gap_1()
        .pl_1()
        .children(Stage::ALL.iter().enumerate().map(|(i, stage)| {
            let (mark, fg) = if i < at || q.stage == Stage::Merged {
                ("✓", color(Token::Ok, theme))
            } else if i == at {
                ("●", theme.foreground)
            } else {
                ("○", theme.muted_foreground)
            };
            h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .child(div().w(px(14.)).text_color(fg).child(mark))
                .child(
                    div()
                        .when(i > at, |el| el.text_color(theme.muted_foreground))
                        .child(stage.label()),
                )
        }))
}
