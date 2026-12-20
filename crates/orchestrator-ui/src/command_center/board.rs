//! The Quest board (§5.2): a filter row, then five lanes of quest cards.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::component::{
    Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Lane},
    model::{Quest, Snapshot},
    text,
};

use super::CommandCenter;
use crate::components::{Gates, QuestCard};

/// The board's filters; `None` shows everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardFilter {
    pub project: Option<String>,
    pub coordinator: Option<String>,
    pub agent: Option<String>,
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
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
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
                    .items_start()
                    .children(Lane::ALL.into_iter().map(|lane| {
                        let cards: Vec<&Quest> = quests
                            .iter()
                            .copied()
                            .filter(|q| derive::lane(q.stage) == lane)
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
                                    .child(lane.label())
                                    .child(
                                        div()
                                            .px_1p5()
                                            .rounded(px(6.))
                                            .bg(theme.muted)
                                            .child(cards.len().to_string()),
                                    ),
                            )
                            .children(cards.into_iter().map(|q| {
                                let id = q.id.clone();
                                let this = cx.entity().downgrade();
                                QuestCard::new(q, gates).on_click(Rc::new(move |_, cx| {
                                    let id = id.clone();
                                    let _ = this.update(cx, |this, cx| this.open_quest(id, cx));
                                }))
                            }))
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
