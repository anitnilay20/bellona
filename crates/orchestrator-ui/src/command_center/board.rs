//! The Quest board (§5.2): a filter row, then five lanes of quest cards.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Lane},
    model::{Quest, Snapshot},
    text,
};

use super::CommandCenter;
use crate::components::{Gates, QuestCard};

/// Room the lanes leave at the bottom for the dock floating over them.
const BOARD_DOCK_ROOM: f32 = 176.;

/// The board's filters; `None` shows everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardFilter {
    pub project: Option<String>,
    pub coordinator: Option<String>,
    pub agent: Option<String>,
    /// Only quests that failed or hit a conflict (the title bar's red pill).
    pub failing: bool,
}

impl BoardFilter {
    pub fn keeps(&self, s: &Snapshot, q: &Quest) -> bool {
        self.project.as_ref().is_none_or(|p| q.projects.contains(p))
            && self
                .coordinator
                .as_ref()
                .is_none_or(|c| q.coordinators.contains(c))
            && self.agent.as_ref().is_none_or(|agent| {
                s.workers()
                    .any(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()) && &w.agent == agent)
            })
            && (!self.failing || derive::quest_border(q) == orchestrator_core::derive::Token::Bad)
    }
}

#[derive(Clone, Copy)]
enum Field {
    Project,
    Coordinator,
    Agent,
}

impl CommandCenter {
    pub(super) fn board(
        &self,
        s: &Snapshot,
        gates: Gates,
        narrow: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // Narrow windows fold Done into PR / CI: four lanes.
        let lanes: Vec<Lane> = Lane::ALL
            .into_iter()
            .filter(|l| !narrow || *l != Lane::Merged)
            .collect();
        let lane_of = move |q: &Quest| match derive::lane(q.stage) {
            Lane::Merged if narrow => Lane::PrCi,
            lane => lane,
        };
        let quests: Vec<&Quest> = s
            .quests
            .iter()
            .filter(|q| self.board_filter.keeps(s, q))
            .collect();
        let projects: Vec<(String, String)> = s
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let coordinators: Vec<(String, String)> = s
            .coordinators
            .iter()
            .map(|c| (c.id.clone(), c.id.clone()))
            .collect();
        let agents: Vec<(String, String)> = s
            .workers()
            .map(|(_, w)| w.agent.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|a| (a.clone(), text::agent_name(&a).to_string()))
            .collect();
        let f = &self.board_filter;
        // One project in view: no project chip on every card.
        let several_projects = f.project.is_none() && s.projects.len() > 1;
        let open = quests
            .iter()
            .filter(|q| derive::lane(q.stage) != Lane::Merged)
            .count();

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .px_3()
                    .pt_2()
                    .gap_1()
                    .items_center()
                    .child(self.filter_menu(
                        Field::Project,
                        "All projects",
                        f.project.clone(),
                        projects,
                        cx,
                    ))
                    .child(self.filter_menu(
                        Field::Coordinator,
                        "Coordinator",
                        f.coordinator.clone(),
                        coordinators,
                        cx,
                    ))
                    .child(self.filter_menu(Field::Agent, "Agent", f.agent.clone(), agents, cx))
                    .when(f.failing, |el| {
                        el.child(
                            Button::new("filter-failing")
                                .xsmall()
                                .ghost()
                                .selected(true)
                                .icon(IconName::Close)
                                .label("Failing")
                                .tooltip("Show everything again")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.board_filter.failing = false;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{open} {} · done when every linked PR is merged",
                                if open == 1 { "quest" } else { "quests" }
                            )),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(10.))
                    .p_3()
                    // The dock floats over the bottom: cards stop above it.
                    .pb(px(BOARD_DOCK_ROOM))
                    .items_start()
                    .children(lanes.into_iter().map(|lane| {
                        let cards: Vec<&Quest> = quests
                            .iter()
                            .copied()
                            .filter(|q| lane_of(q) == lane)
                            .collect();
                        v_flex()
                            .id(SharedString::from(format!("lane-{}", lane.label())))
                            .flex_1()
                            .min_w(px(150.))
                            .h_full()
                            .gap_2()
                            .overflow_y_scroll()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_foreground)
                                    .child(if narrow && lane == Lane::PrCi {
                                        "PR / CI · Done"
                                    } else {
                                        lane.label()
                                    })
                                    // A count only when there's something to count.
                                    .when(!cards.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .px_1p5()
                                                .rounded(px(6.))
                                                .bg(theme.muted)
                                                .text_size(px(10.5))
                                                .child(cards.len().to_string()),
                                        )
                                    }),
                            )
                            .children({
                                let repeated = |q: &Quest| {
                                    cards.iter().filter(|o| o.title == q.title).count() > 1
                                };
                                let slugs = |q: &Quest| {
                                    let slugs: Vec<&str> = s
                                        .workers()
                                        .filter(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()))
                                        .map(|(_, w)| w.slug.as_str())
                                        .collect();
                                    (!slugs.is_empty()).then(|| slugs.join(", "))
                                };
                                cards
                                    .iter()
                                    .map(|q| {
                                        let id = q.id.clone();
                                        let this = cx.entity().downgrade();
                                        QuestCard::new(q, gates)
                                            .show_project(several_projects)
                                            .slug(repeated(q).then(|| slugs(q)).flatten())
                                            .on_click(Rc::new(move |_, cx| {
                                                let id = id.clone();
                                                let _ = this
                                                    .update(cx, |this, cx| this.open_quest(id, cx));
                                            }))
                                    })
                                    .collect::<Vec<_>>()
                            })
                    })),
            )
    }

    /// A dropdown: "<all label> ▾", or the chosen value, with a list to pick from.
    fn filter_menu(
        &self,
        field: Field,
        all: &'static str,
        current: Option<String>,
        options: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Popover {
        let label = current
            .as_ref()
            .and_then(|id| options.iter().find(|(o, _)| o == id))
            .map_or(all.to_string(), |(_, name)| name.clone());
        let this = cx.entity().downgrade();
        let key = match field {
            Field::Project => "project",
            Field::Coordinator => "coordinator",
            Field::Agent => "agent",
        };
        Popover::new(SharedString::from(format!("filter-{key}")))
            .p(px(4.))
            .anchor(Anchor::TopLeft)
            .trigger(
                Button::new(SharedString::from(format!("filter-{key}-button")))
                    .xsmall()
                    .ghost()
                    .selected(current.is_some())
                    .label(label)
                    .dropdown_caret(true),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let choices: Vec<(Option<String>, String)> =
                    std::iter::once((None, all.to_string()))
                        .chain(
                            options
                                .iter()
                                .map(|(id, name)| (Some(id.clone()), name.clone())),
                        )
                        .collect();
                v_flex()
                    .min_w(px(180.))
                    .children(choices.into_iter().enumerate().map(|(ix, (value, name))| {
                        let this = this.clone();
                        let popover = popover.clone();
                        ListItem::new(SharedString::from(format!("filter-{key}-{ix}")))
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .selected(value == current)
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                                let value = value.clone();
                                let _ = this.update(cx, |this, cx| {
                                    let f = &mut this.board_filter;
                                    match field {
                                        Field::Project => f.project = value,
                                        Field::Coordinator => f.coordinator = value,
                                        Field::Agent => f.agent = value,
                                    }
                                    cx.notify();
                                });
                            })
                            .child(div().text_sm().child(name))
                    }))
            })
    }
}
