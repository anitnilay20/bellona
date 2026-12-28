//! The progress stepper: the sidebar form on every setup screen (four outer steps, the
//! Project step opening into its six), and the inline form for the Project header.

use bellona_components::Pressable;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::ProjectStep;

use super::IndexHandler;
use crate::style::{ok, ok_bg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepMark {
    Done,
    Current,
    Todo,
}

/// One outer step: its label, the one-line status under it, and where it stands.
#[derive(Clone, Debug)]
pub struct OuterStep {
    pub label: String,
    pub status: String,
    pub mark: StepMark,
}

#[derive(IntoElement)]
pub struct StepperSidebar {
    steps: Vec<OuterStep>,
    /// Inside Project: the current sub-step and each sub-step's short status.
    project: Option<(ProjectStep, Vec<String>)>,
    on_outer: Option<IndexHandler>,
    on_inner: Option<IndexHandler>,
}

impl StepperSidebar {
    pub fn new(steps: Vec<OuterStep>) -> Self {
        Self {
            steps,
            project: None,
            on_outer: None,
            on_inner: None,
        }
    }

    pub fn project(mut self, current: ProjectStep, statuses: Vec<String>) -> Self {
        self.project = Some((current, statuses));
        self
    }

    /// Clicking a done outer step goes back to it.
    pub fn on_outer(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_outer = Some(std::rc::Rc::new(f));
        self
    }

    /// Clicking a reached Project sub-step goes to it.
    pub fn on_inner(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_inner = Some(std::rc::Rc::new(f));
        self
    }
}

fn ring(mark: StepMark, n: usize, theme: &gpui_kit::component::Theme) -> Div {
    let base = div()
        .flex_none()
        .size(px(22.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD);
    match mark {
        StepMark::Done => base.bg(ok_bg(theme)).text_color(ok(theme)).child("✓"),
        StepMark::Current => base
            .border_1()
            .border_color(theme.foreground)
            .text_color(theme.foreground)
            .child(n.to_string()),
        StepMark::Todo => base
            .border_1()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .child(n.to_string()),
    }
}

impl RenderOnce for StepperSidebar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let total = self.steps.len();
        let done = self
            .steps
            .iter()
            .filter(|s| s.mark == StepMark::Done)
            .count();
        let project = self.project.clone();
        let on_inner = self.on_inner.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Set up Bellona"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{done} of {total}")),
                    ),
            )
            .children(self.steps.into_iter().enumerate().map(|(i, step)| {
                let on_outer = self.on_outer.clone();
                let clickable = step.mark == StepMark::Done && on_outer.is_some();
                let inner = (i == 1).then(|| project.clone()).flatten();
                let on_inner = on_inner.clone();
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("setup-step-{i}")))
                            .min_h(px(38.))
                            .px_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(8.))
                            .when(clickable, |el| {
                                el.cursor_pointer().hover(|s| s.bg(theme.muted))
                            })
                            .when_some(on_outer.filter(|_| clickable), |el, f| {
                                el.press().on_click(move |_, w, cx| f(i, w, cx))
                            })
                            .child(ring(step.mark, i + 1, &theme))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(if step.mark == StepMark::Todo {
                                                theme.muted_foreground
                                            } else {
                                                theme.foreground
                                            })
                                            .child(step.label),
                                    )
                                    .when(!step.status.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(step.status),
                                        )
                                    }),
                            ),
                    )
                    .when_some(inner, |el, (current, statuses)| {
                        el.child(div().pl(px(34.)).flex().flex_col().children(
                            ProjectStep::ALL.iter().enumerate().map(|(j, s)| {
                                let reached = j <= current.index();
                                let is_current = *s == current;
                                let status = statuses.get(j).cloned().unwrap_or_default();
                                let on_inner = on_inner.clone();
                                div()
                                    .id(SharedString::from(format!("setup-sub-{j}")))
                                    .h(px(26.))
                                    .px_1()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .rounded(px(6.))
                                    .text_xs()
                                    .text_color(if is_current {
                                        theme.foreground
                                    } else if reached {
                                        theme.sidebar_foreground
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .when(is_current, |el| el.bg(theme.muted))
                                    .when(reached && !is_current, |el| {
                                        el.cursor_pointer().hover(|s| s.bg(theme.muted))
                                    })
                                    .when_some(
                                        on_inner.filter(|_| reached && !is_current),
                                        |el, f| el.press().on_click(move |_, w, cx| f(j, w, cx)),
                                    )
                                    .child(s.label().split(" & ").next().unwrap_or("").to_string())
                                    .when(!status.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_color(theme.muted_foreground)
                                                .child(format!("· {status}")),
                                        )
                                    })
                            }),
                        ))
                    })
            }))
    }
}

/// The inline Project stepper: labels joined by short bars, filled up to `current`.
pub fn inline_stepper(current: ProjectStep, cx: &App) -> Div {
    let theme = cx.theme();
    let steps: Vec<ProjectStep> = ProjectStep::ALL
        .into_iter()
        .filter(|s| *s != ProjectStep::Units)
        .collect();
    let at = current.index();
    let mut row = div().flex().items_center().gap_2().text_xs();
    for (i, s) in steps.iter().enumerate() {
        let reached = s.index() <= at;
        if i > 0 {
            row = row.child(div().w(px(28.)).h(px(3.)).rounded_full().bg(if reached {
                theme.foreground
            } else {
                theme.border
            }));
        }
        let label = if *s == ProjectStep::Review {
            "Review"
        } else {
            s.label()
        };
        row = row.child(
            div()
                .text_color(
                    if *s == current || (current == ProjectStep::Units && *s == ProjectStep::Safety)
                    {
                        theme.foreground
                    } else if reached {
                        theme.sidebar_foreground
                    } else {
                        theme.muted_foreground
                    },
                )
                .when(*s == current, |el| el.font_weight(FontWeight::SEMIBOLD))
                .child(label),
        );
    }
    row
}
