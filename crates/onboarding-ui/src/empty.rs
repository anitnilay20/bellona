//! Empty, error and edge states (spec "Empty states"). Every one has the same shape: a
//! line naming what's missing in the user's words, one sentence on why it matters, a
//! primary action that opens the exact setup step, and a ghost link. No illustration.

use bellona_components::DesignButton as _;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{Handler, Monogram};
use crate::style::{R_CARD, warn, warn_bg};

#[derive(IntoElement)]
pub struct EmptyState {
    title: SharedString,
    why: SharedString,
    monograms: Vec<Monogram>,
    primary: Option<(SharedString, Handler)>,
    ghost: Vec<(SharedString, Handler)>,
}

impl EmptyState {
    pub fn new(title: impl Into<SharedString>, why: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            why: why.into(),
            monograms: Vec::new(),
            primary: None,
            ghost: Vec::new(),
        }
    }

    /// The agents the state is about (e.g. the ones that can't chat).
    pub fn monograms(mut self, m: Vec<Monogram>) -> Self {
        self.monograms = m;
        self
    }

    pub fn primary(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.primary = Some((label.into(), Rc::new(f)));
        self
    }

    pub fn ghost(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.ghost.push((label.into(), Rc::new(f)));
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .max_w(px(520.))
            .flex()
            .flex_col()
            .gap_3()
            .when(!self.monograms.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .gap_1()
                        .children(self.monograms.into_iter().map(|m| m.size(28.))),
                )
            })
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.why),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_some(self.primary, |el, (label, f)| {
                        el.child(
                            Button::new("empty-primary")
                                .sm()
                                .strong()
                                .primary()
                                .label(label)
                                .cursor_pointer()
                                .on_click(move |_, w, cx| f(w, cx)),
                        )
                    })
                    .children(self.ghost.into_iter().enumerate().map(|(i, (label, f))| {
                        Button::new(("empty-ghost", i))
                            .sm()
                            .quiet()
                            .ghost()
                            .label(label)
                            .cursor_pointer()
                            .on_click(move |_, w, cx| f(w, cx))
                    })),
            )
    }
}

/// The banner when a project routes to an agent that was removed (Command Center and
/// Settings › Projects).
#[derive(IntoElement)]
pub struct MissingAgentBanner {
    project: SharedString,
    agent: SharedString,
    rules: usize,
    fallback: SharedString,
    actions: Vec<(SharedString, Handler)>,
}

impl MissingAgentBanner {
    pub fn new(
        project: impl Into<SharedString>,
        agent: impl Into<SharedString>,
        rules: usize,
        fallback: impl Into<SharedString>,
    ) -> Self {
        Self {
            project: project.into(),
            agent: agent.into(),
            rules,
            fallback: fallback.into(),
            actions: Vec::new(),
        }
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push((label.into(), Rc::new(f)));
        self
    }
}

impl RenderOnce for MissingAgentBanner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let rules = if self.rules == 1 {
            "1 rule points".to_string()
        } else {
            format!("{} rules point", self.rules)
        };
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_1p5()
            .rounded(px(R_CARD))
            .bg(warn_bg(theme))
            .border_1()
            .border_color(warn(theme).opacity(0.4))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(warn(theme))
                    .child(format!("{} was removed; {} still routes to it", self.agent, self.project)),
            )
            .child(div().text_xs().text_color(theme.foreground).child(format!(
                "{rules} at an agent that no longer exists. Those tasks fall back to the default ({}) until you decide.",
                self.fallback
            )))
            .child(
                div().flex().gap_1().children(self.actions.into_iter().enumerate().map(|(i, (label, f))| {
                    let b = Button::new(("missing-agent", i)).sm().cursor_pointer().label(label).on_click(move |_, w, cx| f(w, cx));
                    if i == 0 { b.outline() } else { b.ghost() }
                })),
            )
    }
}

/// The one-line offline note shown in setup and later.
pub fn offline_note(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .px_3()
        .py_2()
        .rounded(px(10.))
        .bg(warn_bg(theme))
        .text_xs()
        .text_color(warn(theme))
        .child(
            "You're offline. Local CLIs are still detected and verified; sign-in checks, HTTP agents and the AI scan wait for the network and retry by themselves.",
        )
}
