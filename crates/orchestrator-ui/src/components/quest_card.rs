//! The quest card (spec §5.2): project chip and side pill, the title, coordinator avatars
//! with the source (and `boss` in Full), 7 stage pips, and PR pills.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Quest, Stage},
    text,
};

use super::{CoordinatorAvatar, Gates, Handler, color, mono_chip, pill, theme};

#[derive(IntoElement)]
pub struct QuestCard {
    id: SharedString,
    projects: String,
    side: Option<(&'static str, Token)>,
    paused: bool,
    title: String,
    coordinators: Vec<String>,
    source: String,
    boss: bool,
    stage: usize,
    pip: Token,
    border: Token,
    merged: bool,
    prs: Vec<(String, Token)>,
    gates: Gates,
    on_click: Option<Handler>,
}

impl QuestCard {
    pub fn new(q: &Quest, gates: Gates) -> Self {
        Self {
            id: format!("quest-{}", q.id).into(),
            projects: text::quest_projects(q),
            side: derive::quest_side_pill(q),
            paused: q.paused,
            title: q.title.clone(),
            coordinators: q.coordinators.clone(),
            source: q.source.clone(),
            boss: text::is_boss(q),
            stage: text::stage_index(q.stage),
            pip: derive::pip_tone(q),
            border: derive::quest_border(q),
            merged: q.stage == Stage::Merged,
            prs: q
                .prs
                .iter()
                .map(|pr| (text::pr_text(pr), derive::pr_tone(pr)))
                .collect(),
            gates,
            on_click: None,
        }
    }

    pub fn on_click(mut self, f: Handler) -> Self {
        self.on_click = Some(f);
        self
    }
}

impl RenderOnce for QuestCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let border = if self.border == Token::Border {
            theme.border
        } else {
            color(self.border, &theme)
        };
        v_flex()
            .id(self.id)
            .gap_1p5()
            .p(px(10.))
            .rounded(px(13.))
            .border_1()
            .border_color(border)
            .bg(theme.sidebar)
            .when(self.merged, |el| el.opacity(0.7))
            .when_some(self.on_click, |el, f| {
                el.cursor_pointer()
                    .hover(|s| s.bg(theme.muted))
                    .on_click(move |_, w, cx| f(w, cx))
            })
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .when(!self.projects.is_empty(), |el| {
                        el.child(
                            mono_chip(self.projects.clone(), &theme)
                                .flex_shrink(1.)
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis(),
                        )
                    })
                    .child(div().flex_1().min_w(px(4.)))
                    .when(self.paused, |el| {
                        el.child(pill("Paused (you)", Token::MutedForeground, &theme))
                    })
                    .when_some(self.side, |el, (label, tone)| {
                        el.child(pill(label, tone, &theme))
                    }),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .min_w_0()
                    .children(
                        self.coordinators
                            .iter()
                            .map(|c| CoordinatorAvatar::new(c.clone(), px(18.))),
                    )
                    .child(
                        div()
                            .ml_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(self.source),
                    )
                    .when(self.boss && self.gates.levels, |el| {
                        el.child(pill("boss", Token::MutedForeground, &theme))
                    }),
            )
            .child(h_flex().gap(px(3.)).children((0..7).map(|ix| {
                div()
                    .flex_1()
                    .h(px(4.))
                    .rounded_full()
                    .bg(if ix <= self.stage {
                        color(self.pip, &theme)
                    } else {
                        theme.muted
                    })
            })))
            .when(!self.prs.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(self.prs.into_iter().map(|(t, tone)| pill(t, tone, &theme))),
                )
            })
    }
}
