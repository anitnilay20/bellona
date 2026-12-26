//! Quest detail (§6D): the header with objectives, the stage track, what's waiting on the
//! user (answerable here), what each agent on it is doing (the orchestrator's dispatch log,
//! then each coordinator's workers with their live output), the pull requests beside
//! that, and the quest's actions in the top bar: Pause (and Close) stay visible;
//! Reprioritize, Reassign coordinator and Cancel quest are in one ⋯ menu.

mod coordinator;
mod menu;
mod parts;

use bellona_components::DesignButton as _;
use parts::{dispatch_log, event_list, pr_list, quest_header, stage_track, status_label};

use std::cell::RefCell;
use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    coordinators,
    derive::{self, Token},
    model::{
        Actor, CiState, NeedAnswer, PullRequest, Quest, ReviewState, Snapshot, Stage, UnixSecs,
        WorkerStatus,
    },
    runtime::{PauseScope, QuestCommand},
    screens::{self, PrRow},
    text,
};

use super::{CommandCenter, Screen};

/// Coordinators the Reassign menu lists at once.
const REASSIGN_ROWS: usize = 40;
/// Events a coordinator's timeline shows before "Earlier · n events".
const RECENT_EVENTS: usize = 3;
use crate::components::{CoordinatorAvatar, color, identity, mono_chip, pill, tip};

thread_local! {
    /// The timelines opened past their last three events: (quest, coordinator).
    static EARLIER_OPEN: RefCell<HashSet<(String, String)>> = RefCell::new(HashSet::new());
}

/// What the quest's ⋯ menu shows: its list, the coordinators to hand a part to, or the
/// cancel question.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MoreMenu {
    List,
    Reassign,
    Cancel,
}

impl CommandCenter {
    fn quest_command(&mut self, quest: &str, command: QuestCommand, cx: &mut Context<Self>) {
        let done = match &command {
            QuestCommand::Reprioritize { first: true } => "Moved ahead of queued work".into(),
            QuestCommand::Reprioritize { first: false } => "Moved behind queued work".into(),
            QuestCommand::Reassign { from, to } => format!("{from}'s part handed to {to}"),
            QuestCommand::Cancel => "Quest cancelled".to_string(),
            QuestCommand::Close => "Quest closed".to_string(),
        };
        if self.run(cx, |rt| rt.quest_command(quest, command)) {
            self.show_toast(done, cx);
        }
    }

    pub(super) fn quest_view(
        &self,
        s: &Snapshot,
        id: &str,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(q) = s.quest(id) else {
            return missing("This quest is gone.", theme);
        };
        v_flex()
            .id("quest")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(quest_header(s, q, theme))
            .child(stage_track(q, theme))
            .children(self.quest_waiting(s, q, now, theme, cx))
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(section_title("Activity", theme))
                            .child(dispatch_log(s, q, theme))
                            .children(self.quest_agents(s, q, now, theme, cx)),
                    )
                    .child(
                        v_flex()
                            .w(px(360.))
                            .flex_none()
                            .gap_3()
                            .child(pr_list(q, theme)),
                    ),
            )
            .child(self.quest_actions(s, q, now, cx))
            .into_any_element()
    }

    fn quest_actions(&self, s: &Snapshot, q: &Quest, now: UnixSecs, cx: &mut Context<Self>) -> Div {
        // The worker to open: a waiting or running one on this quest, else any.
        let worker = s
            .workers()
            .filter(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()))
            .min_by_key(|(c, w)| match derive::effective_status(s, c, w) {
                st if st.is_waiting() => 0,
                WorkerStatus::Running => 1,
                st if st.is_finished() => 3,
                _ => 2,
            })
            .map(|(c, w)| (c.id.clone(), w.slug.clone()));
        let need = screens::quest_need(s, q, now).map(|n| n.id.clone());
        h_flex()
            .gap_2()
            .when_some(worker, |el, (c, w)| {
                el.child(
                    Button::new("quest-open-worker")
                        .sm()
                        .label(format!("Open {w} chat"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_worker(c.clone(), w.clone(), cx)
                        })),
                )
            })
            .when_some(need, |el, need| {
                el.child(
                    Button::new("quest-answer")
                        .sm()
                        .strong()
                        .primary()
                        .label("Answer the blocking question")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_inbox_at(Some(&need), cx);
                            window.focus(&this.needs_focus, cx);
                        })),
                )
            })
    }
}

/// A screen whose subject has gone (a cancelled quest, a removed coordinator).
pub(super) fn missing(text: impl Into<SharedString>, theme: &Theme) -> AnyElement {
    let text: SharedString = text.into();
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(text)
        .into_any_element()
}

fn section_title(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(text)
}

/// A worker's status as a list dot: yellow waits on you, rose failed, mint done, grey
/// working, hollow-looking muted for the rest.
fn status_dot(status: WorkerStatus, theme: &Theme) -> Hsla {
    match status {
        WorkerStatus::Completed => color(Token::Ok, theme),
        WorkerStatus::Failed | WorkerStatus::Conflict => color(Token::Bad, theme),
        s if s.is_waiting() => color(Token::Warn, theme),
        WorkerStatus::Running => theme.sidebar_foreground,
        _ => theme.muted_foreground.opacity(0.6),
    }
}

fn ci_cell(ci: CiState) -> (&'static str, Token) {
    match ci {
        CiState::Green => ("passing", Token::Ok),
        CiState::Failing => ("failing", Token::Bad),
        CiState::Pending => ("running", Token::MutedForeground),
    }
}

fn review_cell(pr: &PullRequest) -> (String, Token) {
    match pr.review {
        ReviewState::Approved => ("approved".into(), Token::Ok),
        ReviewState::Pending => ("pending".into(), Token::MutedForeground),
        ReviewState::ChangesRequested => (
            match pr.findings {
                Some(n) => format!("changes requested · {n}"),
                None => "changes requested".into(),
            },
            Token::MutedForeground,
        ),
    }
}
