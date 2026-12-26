//! A plan drawn on the map (Talking on the map, §4). When the Captain offers work, each
//! Mate in it gets a numbered tag and a dashed route from the tower; a part for a
//! project that isn't on this map is pinned to the map's right edge. Go turns the routes
//! solid and the tags to progress; Undo within 5 s takes it back. The map and the plan
//! card in the drawer are the same plan: Go, Edit and Undo in either change both.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use bellona_components::DesignButton as _;
use bellona_components::motion;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::derive::Token;
use orchestrator_core::model::{ProposedTask, Snapshot, TalkFrom, TalkLine};
use orchestrator_core::runtime::QuestCommand;
use orchestrator_core::{talk, text};

use super::CommandCenter;
use super::map::Anchor;
use crate::components::{color, tip};

/// How long the started tags stay before they fade (or until a click on the map).
const TAGS_SECS: f32 = 20.0;
/// About how wide and tall a tag over a Mate is, to keep two from overlapping.
const TAG_W: f32 = 300.0;
const TAG_H: f32 = 30.0;

/// How long Undo is offered after Go.
pub(super) const UNDO_SECS: f32 = 5.0;
/// Tags rise in this far apart.
const TAG_STAGGER_MS: u64 = 70;

struct Active {
    line: String,
    /// When the tags started fading, once they're done.
    fading: Option<f32>,
}

/// A plan the user started: when, and the quests there before (the new ones are its).
pub(super) struct Started {
    pub at: f32,
    before: HashSet<String>,
}

/// The plans the Captain offered: the one on the map, the started ones, the discarded.
#[derive(Default)]
pub(super) struct Plans {
    /// Lines with a plan at the first look: history, not offers.
    old: Option<HashSet<String>>,
    active: Option<Active>,
    started: HashMap<String, Started>,
    discarded: HashSet<String>,
    /// The plan whose Discard waits for a yes (some of it already started).
    pub confirm_discard: Option<String>,
}

impl Plans {
    /// The line whose plan is on the map.
    pub fn drawn(&self) -> Option<&str> {
        self.active.as_ref().map(|a| a.line.as_str())
    }

    pub fn started(&self, line: &str) -> Option<&Started> {
        self.started.get(line)
    }

    pub fn is_discarded(&self, line: &str) -> bool {
        self.discarded.contains(line)
    }

    /// Undo is still offered for `line`.
    pub fn can_undo(&self, line: &str) -> bool {
        self.started
            .get(line)
            .is_some_and(|st| motion::clock() - st.at < UNDO_SECS)
    }

    /// Notices a new plan from the Captain and draws it; started tags fade after 20 s.
    fn update(&mut self, s: &Snapshot) {
        let offered = || {
            s.talk.iter().filter(|l| {
                talk::in_chat(l, None) && l.from == TalkFrom::Orchestrator && !l.tasks.is_empty()
            })
        };
        let Some(old) = &self.old else {
            self.old = Some(offered().map(|l| l.id.clone()).collect());
            return;
        };
        if let Some(newest) = offered().next_back()
            && !old.contains(&newest.id)
            && !self.discarded.contains(&newest.id)
            && !self.started.contains_key(&newest.id)
            && self.drawn() != Some(newest.id.as_str())
        {
            self.active = Some(Active {
                line: newest.id.clone(),
                fading: None,
            });
        }
        let now = motion::clock();
        if let Some(a) = &mut self.active {
            if a.fading.is_none()
                && self
                    .started
                    .get(&a.line)
                    .is_some_and(|st| now - st.at > TAGS_SECS)
            {
                a.fading = Some(now);
            }
            if a.fading
                .is_some_and(|f| now - f > motion::T_BASE.as_secs_f32())
            {
                self.active = None;
            }
        }
    }

    /// A click on the map ends a started plan's tags (true: they're on their way out).
    pub fn clicked_map(&mut self) -> bool {
        if let Some(a) = &mut self.active
            && self.started.contains_key(&a.line)
            && a.fading.is_none()
        {
            a.fading = Some(motion::clock());
            return true;
        }
        false
    }

    /// The tags are fading out (a redraw each frame until they've gone).
    pub fn fading(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.fading.is_some())
    }

    /// Show `line`'s plan on the map again (from the drawer).
    pub fn draw(&mut self, line: &str) {
        self.active = Some(Active {
            line: line.to_string(),
            fading: None,
        });
    }
}

/// A line of a plan drawn on the map, in pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct Route {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub dashed: bool,
}

impl CommandCenter {
    pub(super) fn update_plans(&mut self, s: &Snapshot) {
        self.plans.update(s);
    }

    fn plan_tasks(s: &Snapshot, line: &str) -> Vec<ProposedTask> {
        s.talk
            .iter()
            .find(|l| l.id == line)
            .map(|l| l.tasks.clone())
            .unwrap_or_default()
    }

    /// Go: hands out each part, then shows it started (Undo for 5 s).
    pub(super) fn plan_go(&mut self, line: &str, cx: &mut Context<Self>) {
        let Some(store) = Self::store(cx) else { return };
        let tasks = Self::plan_tasks(&store.read(), line);
        if tasks.is_empty() || self.plans.started.contains_key(line) {
            return;
        }
        let before: HashSet<String> = store.read().quests.iter().map(|q| q.id.clone()).collect();
        let (started, _) = self.hand_out(&tasks, cx);
        if started == 0 {
            return;
        }
        if let Some(mut plan) = store
            .read()
            .plans
            .iter()
            .find(|p| p.line_id.as_deref() == Some(line))
            .cloned()
        {
            plan.status = orchestrator_core::plan::PlanStatus::Started;
            let _ = self.run(cx, |rt| rt.update_plan(plan.clone()));
        }
        self.plans.started.insert(
            line.to_string(),
            Started {
                at: motion::clock(),
                before,
            },
        );
        self.plans.draw(line);
        // Redraw when Undo goes and when the tags should fade.
        for secs in [UNDO_SECS, TAGS_SECS + 0.1] {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f32(secs))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        cx.notify();
    }

    /// Stops the quests `line`'s Go started (the ones that weren't there before it).
    fn stop_started(&mut self, line: &str, cx: &mut Context<Self>) -> usize {
        let Some(st) = self.plans.started.remove(line) else {
            return 0;
        };
        let Some(store) = Self::store(cx) else {
            return 0;
        };
        let new: Vec<String> = store
            .read()
            .quests
            .iter()
            .filter(|q| !st.before.contains(&q.id) && !q.stage.is_done())
            .map(|q| q.id.clone())
            .collect();
        let mut stopped = 0;
        for q in &new {
            if self.run(cx, |rt| rt.quest_command(q, QuestCommand::Cancel)) {
                stopped += 1;
            }
        }
        stopped
    }

    /// Undo within 5 s: stops what Go started and offers the plan again.
    pub(super) fn plan_undo(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self
            .plans
            .started
            .iter()
            .filter(|(_, st)| motion::clock() - st.at < UNDO_SECS)
            .max_by(|a, b| a.1.at.total_cmp(&b.1.at))
            .map(|(l, _)| l.clone())
        else {
            return;
        };
        let stopped = self.stop_started(&line, cx);
        self.plans.draw(&line);
        self.show_toast(
            match stopped {
                0 => "Taken back".to_string(),
                n => format!("Taken back: stopped {n}"),
            },
            cx,
        );
    }

    /// Edit plan: the parts go in the Captain's input to change and send back.
    pub(super) fn plan_edit(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = Self::store(cx) else { return };
        let tasks = Self::plan_tasks(&store.read(), line);
        let mut text = String::from("Change this plan before starting it:\n");
        for (i, t) in tasks.iter().enumerate() {
            match &t.coordinator {
                Some(c) => text.push_str(&format!("{}. {} → {c}\n", i + 1, t.text)),
                None => text.push_str(&format!("{}. {}\n", i + 1, t.text)),
            }
        }
        self.dock.update(cx, |d, cx| {
            d.set_value(text, window, cx);
            d.focus(window, cx);
        });
        let theme = crate::components::theme(cx);
        self.highlight_dock(&theme, cx);
        cx.notify();
    }

    /// Discard: drops the plan from the map. Once any of it started, it asks first.
    pub(super) fn plan_discard(&mut self, line: &str, cx: &mut Context<Self>) {
        if self.plans.started.contains_key(line) {
            self.plans.confirm_discard = Some(line.to_string());
        } else {
            if let Some(store) = Self::store(cx)
                && let Some(mut plan) = store
                    .read()
                    .plans
                    .iter()
                    .find(|p| p.line_id.as_deref() == Some(line))
                    .cloned()
            {
                plan.status = orchestrator_core::plan::PlanStatus::Discarded;
                let _ = self.run(cx, |rt| rt.update_plan(plan.clone()));
            }
            self.plans.discarded.insert(line.to_string());
            if self.plans.drawn() == Some(line) {
                self.plans.active = None;
            }
        }
        cx.notify();
    }

    /// The yes to Discard: stops what started, then drops the plan.
    fn plan_discard_confirmed(&mut self, line: &str, cx: &mut Context<Self>) {
        let stopped = self.stop_started(line, cx);
        self.plans.confirm_discard = None;
        self.plans.discarded.insert(line.to_string());
        if self.plans.drawn() == Some(line) {
            self.plans.active = None;
        }
        self.show_toast(format!("Plan discarded; stopped {stopped}"), cx);
    }

    /// The new quest (since Go) that a part for `mate` became, and its stage.
    fn part_stage(&self, s: &Snapshot, line: &str, mate: Option<&str>) -> Option<&'static str> {
        let st = self.plans.started.get(line)?;
        let mate = mate?;
        s.quests
            .iter()
            .filter(|q| !st.before.contains(&q.id) && q.coordinators.iter().any(|c| c == mate))
            .map(|q| q.stage.label())
            .next_back()
    }

    /// Moves step `ix` by `delta` (-1 up, +1 down) before Go.
    pub(super) fn plan_move_step(
        &mut self,
        plan_id: &str,
        ix: usize,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = Self::store(cx) else { return };
        let Some(mut plan) = store.read().plans.iter().find(|p| p.id == plan_id).cloned() else {
            return;
        };
        if plan.status != orchestrator_core::plan::PlanStatus::Proposed {
            return;
        }
        let target = ix as isize + delta;
        if target < 0 || target as usize >= plan.steps.len() {
            return;
        }
        plan.steps.swap(ix, target as usize);
        let _ = self.run(cx, |rt| rt.update_plan(plan.clone()));
        cx.notify();
    }

    /// Removes step `ix` before Go.
    pub(super) fn plan_remove_step(
        &mut self,
        plan_id: &str,
        ix: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = Self::store(cx) else { return };
        let Some(mut plan) = store.read().plans.iter().find(|p| p.id == plan_id).cloned() else {
            return;
        };
        if plan.status != orchestrator_core::plan::PlanStatus::Proposed || ix >= plan.steps.len() {
            return;
        }
        plan.steps.remove(ix);
        let _ = self.run(cx, |rt| rt.update_plan(plan.clone()));
        cx.notify();
    }

    /// Escalates an unanswered open question on a plan to the user's Inbox.
    pub(super) fn plan_escalate_question(
        &mut self,
        plan_id: &str,
        q_ix: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = Self::store(cx) else { return };
        let Some(mut plan) = store.read().plans.iter().find(|p| p.id == plan_id).cloned() else {
            return;
        };
        let Some(q) = plan.open_questions.get(q_ix) else {
            return;
        };
        let project = plan.project.clone();
        let draft = orchestrator_core::agent::QuestionDraft {
            question: q.question.clone(),
            options: vec!["Proceed with recommended approach".into(), "Revise plan".into()],
            recommended: 0,
            context: format!("Open question on plan \"{}\".", plan.title),
            ask: None,
        };
        let caller = orchestrator_core::agent::Caller {
            role: orchestrator_core::agent::Role::Orchestrator,
            project: project.clone(),
            coordinator: None,
            task: None,
        };
        if self.run(cx, |rt| {
            rt.ask_user(&caller, project.as_deref(), draft)
                .map(|_| ())
        }) {
            if let Some(qm) = plan.open_questions.get_mut(q_ix) {
                qm.need_id = Some(format!("plan:{}:{q_ix}", plan.id));
            }
            let _ = self.run(cx, |rt| rt.update_plan(plan.clone()));
            self.show_toast("Sent question to Inbox".to_string(), cx);
        }
    }

    /// "Drafting a plan…" card shown in the Captain chat while the `plan` Mate's Bot is
    /// exploring the codebase.
    pub(super) fn drafting_plan_card(
        &self,
        s: &Snapshot,
        plan: &orchestrator_core::plan::Plan,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let words = crate::words::words();
        let bot_activity = s
            .coordinators
            .iter()
            .find(|c| {
                orchestrator_core::coordinators::is_plan_id(&c.id)
                    && plan.project.as_deref().is_none_or(|pr| pr == c.project)
            })
            .and_then(|c| {
                c.workers
                    .iter()
                    .find(|w| w.status == orchestrator_core::model::WorkerStatus::Running)
            })
            .and_then(|w| w.progress.as_deref())
            .filter(|a| !a.trim().is_empty())
            .unwrap_or("Reading the codebase without making edits…");
        v_flex()
            .mt_1()
            .p_3()
            .gap_1p5()
            .rounded(px(12.))
            .bg(theme.popover)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(motion::thinking_dots(
                        SharedString::from(format!("plan-draft-dots-{}", plan.id)),
                        theme.primary,
                        cx,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Drafting a plan…"),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(plan.title.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} (read-only): {bot_activity}", words.bot)),
            )
    }

    /// A draft that never came back (its task closed, or its Bot failed or was stopped):
    /// say so, and offer to ask again or put it away.
    pub(super) fn lost_plan_card(
        &self,
        plan: &orchestrator_core::plan::Plan,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let words = crate::words::words();
        let key = format!("plan-lost-{}", plan.id);
        let again = plan.clone();
        let dismiss = plan.clone();
        v_flex()
            .mt_1()
            .p_3()
            .gap_1p5()
            .rounded(px(12.))
            .bg(theme.popover)
            .child(
                div()
                    .text_xs()
                    .text_color(color(Token::Warn, theme))
                    .child("The plan didn't come back"),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(plan.title.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Its {} stopped before handing a plan in.",
                        words.bot
                    )),
            )
            .child(
                h_flex()
                    .pt_1()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("{key}-again")))
                            .xsmall()
                            .label("Try again")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut put_away = again.clone();
                                put_away.status = orchestrator_core::plan::PlanStatus::Discarded;
                                let goal = if again.goal.trim().is_empty() {
                                    again.title.clone()
                                } else {
                                    again.goal.clone()
                                };
                                let request = orchestrator_core::runtime::DispatchRequest {
                                    text: format!(
                                        "Make a plan for this (the last draft didn't come back): {goal}"
                                    ),
                                    attachments: Vec::new(),
                                    source_kind: orchestrator_core::model::SourceKind::Text,
                                    picks: Default::default(),
                                };
                                Self::put_away_draft(this, put_away, cx);
                                let _ = this.run(cx, |rt| rt.ask(request));
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{key}-dismiss")))
                            .xsmall()
                            .quiet()
                            .ghost()
                            .label("Dismiss")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut put_away = dismiss.clone();
                                put_away.status = orchestrator_core::plan::PlanStatus::Discarded;
                                Self::put_away_draft(this, put_away, cx);
                            })),
                    ),
            )
    }

    /// Puts a draft that didn't come back away, and closes its planning task so its
    /// read-only Mate leaves the map.
    fn put_away_draft(
        this: &mut Self,
        plan: orchestrator_core::plan::Plan,
        cx: &mut Context<Self>,
    ) {
        let quest = plan.drafting_quest.clone();
        let _ = this.run(cx, |rt| rt.update_plan(plan));
        // Quietly: the task may already be closed or gone, which is fine here.
        if let Some(q) = quest
            && let Some(rt) = Self::store(cx).and_then(|s| s.runtime())
        {
            let _ = rt.quest_command(&q, orchestrator_core::runtime::QuestCommand::Close);
        }
    }

    /// The plan card in the drawer's chat: the parts, what holds until Go, then Go, Edit
    /// plan and Discard; once started, each part's progress, Open quest and Undo.
    pub(super) fn plan_card(
        &self,
        s: &Snapshot,
        l: &TalkLine,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let rich = s
            .plans
            .iter()
            .find(|p| p.line_id.as_deref() == Some(l.id.as_str()));
        let started = self.plans.started(&l.id).is_some()
            || rich.is_some_and(|p| p.status == orchestrator_core::plan::PlanStatus::Started);
        let discarded = self.plans.is_discarded(&l.id)
            || rich.is_some_and(|p| p.status == orchestrator_core::plan::PlanStatus::Discarded);
        let key = format!("plan-{}", l.id);
        let words = crate::words::words();
        let plan_id = rich.map(|p| p.id.clone());
        let rows: Vec<AnyElement> = if let Some(plan) = rich {
            let order = plan.dependency_order();
            order
                .into_iter()
                .enumerate()
                .map(|(display_i, ix)| {
                    let st = &plan.steps[ix];
                    let who = if st.needs_new_mate {
                        format!("needs a new {}", words.mate.to_lowercase())
                    } else {
                        st.mate
                            .clone()
                            .unwrap_or_else(|| format!("the {} picks", words.captain))
                    };
                    let progress = started.then(|| {
                        st.quest
                            .as_deref()
                            .and_then(|qid| s.quest(qid))
                            .map(|q| q.stage.label())
                            .or_else(|| self.part_stage(s, &l.id, st.mate.as_deref()))
                            .unwrap_or("starting")
                            .to_lowercase()
                    });
                    let pid_up = plan.id.clone();
                    let pid_dn = plan.id.clone();
                    let pid_rm = plan.id.clone();
                    let deps = if st.depends_on.is_empty() {
                        None
                    } else {
                        Some(format!("after {}", st.depends_on.join(", ")))
                    };
                    h_flex()
                        .id(SharedString::from(format!("{key}-row-{ix}")))
                        .gap_2()
                        .items_start()
                        .min_w_0()
                        .px_2()
                        .py_1p5()
                        .rounded(px(8.))
                        .bg(theme.background.opacity(0.45))
                        .text_sm()
                        .child(div().pt(px(1.)).child(number(display_i + 1, started, theme)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .items_center()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .line_height(px(18.))
                                                .child(st.title.clone()),
                                        )
                                        .when_some(
                                            st.effort.as_deref().filter(|e| !e.is_empty()),
                                            |el, e| {
                                                el.child(
                                                    div()
                                                        .px_1p5()
                                                        .rounded(px(5.))
                                                        .bg(theme.muted)
                                                        .text_size(px(10.))
                                                        .text_color(theme.muted_foreground)
                                                        .child(e.to_string()),
                                                )
                                            },
                                        ),
                                )
                                .when(!st.scope.trim().is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(st.scope.clone()),
                                    )
                                })
                                .when_some(
                                    st.reason.as_deref().filter(|r| !r.is_empty()),
                                    |el, r| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(r.to_string()),
                                        )
                                    },
                                )
                                .when_some(deps, |el, d| {
                                    el.child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .child(d),
                                    )
                                }),
                        )
                        .child(
                            v_flex()
                                .flex_none()
                                .items_end()
                                .gap_1()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.))
                                        .rounded(px(6.))
                                        .bg(theme.muted.opacity(0.7))
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(match progress {
                                            Some(p) => format!("{who} · {p}"),
                                            None => format!("→ {who}"),
                                        }),
                                )
                                .when(!started && !discarded, |el| {
                                    el.child(
                                        h_flex()
                                            .gap_0p5()
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "{key}-up-{ix}"
                                                )))
                                                .xsmall()
                                                .quiet()
                                                .ghost()
                                                .label("↑")
                                                .tooltip("Move step up")
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.plan_move_step(&pid_up, ix, -1, cx)
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "{key}-dn-{ix}"
                                                )))
                                                .xsmall()
                                                .quiet()
                                                .ghost()
                                                .label("↓")
                                                .tooltip("Move step down")
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.plan_move_step(&pid_dn, ix, 1, cx)
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "{key}-rm-{ix}"
                                                )))
                                                .xsmall()
                                                .quiet()
                                                .ghost()
                                                .label("×")
                                                .tooltip("Remove step")
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.plan_remove_step(&pid_rm, ix, cx)
                                                })),
                                            ),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .collect()
        } else {
            l.tasks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let who = t
                        .coordinator
                        .clone()
                        .unwrap_or_else(|| format!("the {} picks", words.captain));
                    let progress = started.then(|| {
                        self.part_stage(s, &l.id, t.coordinator.as_deref())
                            .unwrap_or("starting")
                            .to_lowercase()
                    });
                    let rule = match (&t.coordinator, &t.reason) {
                        (Some(c), Some(r)) => format!("Routing rule: {c}, because {r}"),
                        (Some(c), None) => {
                            format!("Routing rule: {c} was picked when the task arrived")
                        }
                        (None, _) => format!(
                            "The {} picks {}, or makes one, when it starts",
                            words.captain,
                            words.a_mate()
                        ),
                    };
                    let reason_line = t.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
                    h_flex()
                        .id(SharedString::from(format!("{key}-row-{i}")))
                        .gap_2()
                        .items_start()
                        .min_w_0()
                        .px_2()
                        .py_1p5()
                        .rounded(px(8.))
                        .bg(theme.background.opacity(0.45))
                        .text_sm()
                        .tooltip(tip(rule))
                        .child(div().pt(px(1.)).child(number(i + 1, started, theme)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .line_height(px(18.))
                                        .child(t.text.clone()),
                                )
                                .when_some(reason_line, |el, r| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(r.to_string()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .pt(px(2.))
                                .px_1p5()
                                .py(px(1.))
                                .rounded(px(6.))
                                .bg(theme.muted.opacity(0.7))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(match progress {
                                    Some(p) => format!("{who} · {p}"),
                                    None => format!("→ {who}"),
                                }),
                        )
                        .into_any_element()
                })
                .collect()
        };
        let extra_risks = rich.filter(|p| !p.risks.is_empty()).map(|p| {
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child("Risks"),
                )
                .children(p.risks.iter().map(|r| {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("• {r}"))
                }))
        });
        let extra_questions = rich.filter(|p| !p.open_questions.is_empty()).map(|p| {
            let pid = p.id.clone();
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child("Open questions"),
                )
                .children(p.open_questions.iter().enumerate().map(|(qi, q)| {
                    let pid_q = pid.clone();
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .child(match &q.answer {
                                    Some(a) => format!("{} → {a}", q.question),
                                    None => q.question.clone(),
                                }),
                        )
                        .when(q.answer.is_none() && q.need_id.is_none(), |el| {
                            el.child(
                                Button::new(SharedString::from(format!("{key}-ask-{qi}")))
                                    .xsmall()
                                    .quiet()
                                    .ghost()
                                    .label("Ask in Inbox")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.plan_escalate_question(&pid_q, qi, cx)
                                    })),
                            )
                        })
                }))
        });
        let _ = plan_id;
        let line = l.id.clone();
        let (go_line, edit_line, discard_line) = (line.clone(), line.clone(), line.clone());
        let confirm = self.plans.confirm_discard.as_deref() == Some(l.id.as_str());
        let actions = if discarded {
            h_flex().child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Discarded."),
            )
        } else if confirm {
            let (yes, no) = (line.clone(), line.clone());
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .child("Stop what already started and discard?"),
                )
                .child(
                    Button::new(SharedString::from(format!("{key}-discard-yes")))
                        .xsmall()
                        .danger()
                        .label("Stop and discard")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.plan_discard_confirmed(&yes, cx)
                            }),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("{key}-discard-no")))
                        .xsmall()
                        .quiet()
                        .ghost()
                        .label("Keep")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.plans.confirm_discard.as_deref() == Some(no.as_str()) {
                                this.plans.confirm_discard = None;
                                cx.notify();
                            }
                        })),
                )
        } else if started {
            let quest = l.quest.clone();
            h_flex()
                .gap_1()
                .items_center()
                .when_some(quest, |el, q| {
                    el.child(
                        Button::new(SharedString::from(format!("{key}-quest")))
                            .xsmall()
                            .label("Open quest")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_quest(q.clone(), cx)),
                            ),
                    )
                })
                .when(self.plans.can_undo(&l.id), |el| {
                    el.child(
                        Button::new(SharedString::from(format!("{key}-undo")))
                            .xsmall()
                            .quiet()
                            .ghost()
                            .label("Undo")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.plan_undo(cx))),
                    )
                })
                .child(div().flex_1())
                .child(discard_button(&key, discard_line, cx))
        } else {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    Button::new(SharedString::from(format!("{key}-go")))
                        .xsmall()
                        .strong()
                        .primary()
                        .label("Go")
                        .tooltip(format!(
                            "The {} hands each part to its {}",
                            words.captain, words.mate
                        ))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.plan_go(&go_line, cx))),
                )
                .child(
                    Button::new(SharedString::from(format!("{key}-edit")))
                        .xsmall()
                        .quiet()
                        .ghost()
                        .label("Edit plan")
                        .tooltip("Put the plan in the message box to change it")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.plan_edit(&edit_line, window, cx)
                        })),
                )
                .child(div().flex_1())
                .child(discard_button(&key, discard_line, cx))
        };
        v_flex()
            .mt_1()
            .p_3()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(if started {
                color(Token::Ok, theme).opacity(0.35)
            } else {
                theme.border
            })
            .bg(theme.popover)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .bg(if started {
                                color(Token::Ok, theme)
                            } else {
                                theme.primary
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(if started {
                                format!("Started · {} parts", l.tasks.len())
                            } else {
                                format!("Plan · {} parts", l.tasks.len())
                            }),
                    ),
            )
            .children(rows)
            .when_some(extra_risks, |el, r| el.child(r))
            .when_some(extra_questions, |el, q| el.child(q))
            .when(!started && !discarded, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Nothing starts until you press Go."),
                )
            })
            .child(actions)
    }

    /// The plan's tags over the map and its routes from the tower. `view` is the map's
    /// size; `tower` the Captain's piece.
    pub(super) fn plan_overlay(
        &self,
        s: &Snapshot,
        anchors: &HashMap<String, Anchor>,
        view: (f32, f32),
        theme: &Theme,
        cx: &App,
    ) -> (Vec<AnyElement>, Vec<Route>) {
        let Some(active) = &self.plans.active else {
            return (Vec::new(), Vec::new());
        };
        let Some(l) = s.talk.iter().find(|l| l.id == active.line) else {
            return (Vec::new(), Vec::new());
        };
        let Some(tower) = anchors.get("orchestrator") else {
            return (Vec::new(), Vec::new());
        };
        let started = self.plans.started(&l.id).is_some();
        let words = crate::words::words();
        let fade = active
            .fading
            .map(|f| 1.0 - ((motion::clock() - f) / motion::T_BASE.as_secs_f32()).clamp(0.0, 1.0));
        let mut tags = Vec::new();
        let mut routes = Vec::new();
        let mut edge = 0;
        // Tags already over the map (centre x, top): a tag that would cover one steps up.
        let mut placed: Vec<(f32, f32)> = Vec::new();
        for (i, t) in l.tasks.iter().enumerate() {
            let on_map = t
                .coordinator
                .as_ref()
                .filter(|c| {
                    s.coordinator(c)
                        .is_some_and(|c| !s.project(&c.project).is_some_and(|p| p.linked))
                })
                .and_then(|c| anchors.get(c.as_str()).map(|a| (c, a)));
            let key = format!("plan-tag-{}-{i}-{started}", l.id);
            // Where it goes, and what rises in there: the rise plays inside the pinned
            // box, so a tag never takes room in the map's flow.
            let (pos, content, at) = match on_map {
                Some((c, a)) => {
                    let agent = s
                        .coordinator(c)
                        .map(|c| text::agent_name(&c.agent).to_string())
                        .unwrap_or_default();
                    // "agent · effort" until Go (effort when the plan says), then the stage.
                    let effort = s
                        .plans
                        .iter()
                        .find(|p| p.line_id.as_deref() == Some(l.id.as_str()))
                        .and_then(|p| p.steps.get(i))
                        .and_then(|st| st.effort.clone())
                        .filter(|e| !e.trim().is_empty());
                    let detail = if started {
                        self.part_stage(s, &l.id, Some(c))
                            .unwrap_or("planning")
                            .to_lowercase()
                    } else {
                        match effort {
                            Some(e) => format!("{agent} · {e}"),
                            None => agent,
                        }
                    };
                    let cx_ = a.piece.center().0;
                    let mut top = a.piece.y - 30.0 - 26.0;
                    while placed
                        .iter()
                        .any(|&(x, y)| (x - cx_).abs() < TAG_W && (y - top).abs() < TAG_H)
                    {
                        top -= TAG_H;
                    }
                    placed.push((cx_, top));
                    routes.push(Route {
                        from: tower.ground,
                        to: a.ground,
                        dashed: !started,
                    });
                    let pos = h_flex()
                        .absolute()
                        .left(px(cx_ - 160.0))
                        .top(px(top))
                        .w(px(320.))
                        .justify_center();
                    (pos, tag(i + 1, &t.text, &detail, started, false, theme), i)
                }
                None => {
                    // Pinned in a column down the map's top right corner, clear of the
                    // tags over the Mates (which stand lower, over the table).
                    let y = 12.0 + edge as f32 * 34.0;
                    edge += 1;
                    let reason = match &t.coordinator {
                        Some(_) if started => "waiting for the link".to_string(),
                        Some(c) => format!("{c} · needs a link"),
                        None if started => "being placed".to_string(),
                        None => format!("the {} picks {}", words.captain, words.a_mate()),
                    };
                    routes.push(Route {
                        from: tower.ground,
                        to: (view.0 - 300.0, y + 13.0),
                        dashed: true,
                    });
                    let pos = h_flex().absolute().right(px(12.)).top(px(y)).max_w(px(300.));
                    (pos, tag(i + 1, &t.text, &reason, started, true, theme), i)
                }
            };
            let el = match fade {
                Some(o) => pos.opacity(o).child(content).into_any_element(),
                // Tags rise 8 px and fade in, 70 ms apart; Go cross-fades them.
                None if started => pos
                    .child(motion::fade(content, SharedString::from(key), cx))
                    .into_any_element(),
                None => pos
                    .child(motion::arrive(
                    content,
                    SharedString::from(key),
                    8.0,
                    motion::T_ARRIVE,
                    Duration::from_millis(TAG_STAGGER_MS * at as u64),
                    motion::e_spring,
                    cx,
                ))
                    .into_any_element(),
            };
            tags.push(el);
        }
        if fade.is_some() {
            routes.clear();
        }
        (tags, routes)
    }
}

/// The part's number in an accent circle; once started, a mint dot.
fn number(n: usize, started: bool, theme: &Theme) -> Div {
    if started {
        return div()
            .flex_none()
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(7.))
                    .rounded_full()
                    .bg(color(Token::Ok, theme)),
            );
    }
    div()
        .flex_none()
        .size(px(18.))
        .rounded_full()
        .bg(theme.primary)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.primary_foreground)
        .child(n.to_string())
}

/// A tag over a Mate (or at the map's edge): number, the part in bold, then muted text.
fn tag(n: usize, part: &str, detail: &str, started: bool, edge: bool, theme: &Theme) -> Div {
    let mark = if edge && started {
        div()
            .flex_none()
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.muted_foreground),
            )
    } else {
        number(n, started, theme)
    };
    h_flex()
        .h(px(26.))
        .pl_1()
        .pr_2()
        .gap_1p5()
        .items_center()
        .rounded(px(13.))
        .bg(theme.popover)
        .shadow_md()
        .text_xs()
        .whitespace_nowrap()
        .child(mark)
        .child(
            div()
                .max_w(px(170.))
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(part.to_string()),
        )
        .child(
            div()
                .text_color(theme.muted_foreground)
                .child(format!("· {detail}")),
        )
        .when(edge, |el| {
            el.child(div().text_color(theme.muted_foreground).child("→"))
        })
}

fn discard_button(key: &str, line: String, cx: &mut Context<CommandCenter>) -> Button {
    Button::new(SharedString::from(format!("{key}-discard")))
        .xsmall()
        .quiet()
        .ghost()
        .label("Discard plan")
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| this.plan_discard(&line, cx)))
}
