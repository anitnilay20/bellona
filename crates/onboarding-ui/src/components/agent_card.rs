//! Agent card: one CLI found on this Mac (or not). Not installed: 60 % opacity, dashed
//! monogram, only the docs link is clickable.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::capabilities::CapabilitySet;
use onboarding_core::{SignIn, Verification};

use super::{CapabilityBadges, Handler, Monogram};
use crate::style::{R_CARD, mono, ok, ok_bg, pill, warn, warn_bg};

#[derive(IntoElement)]
pub struct AgentCard {
    id: SharedString,
    monogram: Monogram,
    name: SharedString,
    version: Option<String>,
    path: String,
    found: bool,
    sign_in: SignIn,
    /// Already added: its test result.
    added: Option<Verification>,
    caps: CapabilitySet,
    selected: bool,
    is_new: bool,
    on_add: Option<Handler>,
    on_select: Option<Handler>,
    on_docs: Option<Handler>,
}

impl AgentCard {
    pub fn new(
        id: impl Into<SharedString>,
        monogram: Monogram,
        name: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            monogram,
            name: name.into(),
            version: None,
            path: String::new(),
            found: true,
            sign_in: SignIn::Unknown,
            added: None,
            caps: CapabilitySet::default(),
            selected: false,
            is_new: false,
            on_add: None,
            on_select: None,
            on_docs: None,
        }
    }

    pub fn found(mut self, found: bool, version: Option<String>, path: impl Into<String>) -> Self {
        self.found = found;
        self.version = version;
        self.path = path.into();
        self
    }

    pub fn sign_in(mut self, sign_in: SignIn) -> Self {
        self.sign_in = sign_in;
        self
    }

    pub fn added(mut self, v: Option<Verification>) -> Self {
        self.added = v;
        self
    }

    pub fn caps(mut self, caps: CapabilitySet) -> Self {
        self.caps = caps;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn is_new(mut self, is_new: bool) -> Self {
        self.is_new = is_new;
        self
    }

    pub fn on_add(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_add = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_select(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_docs(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_docs = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for AgentCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        let found = self.found;
        let sign_pill = match (&self.added, self.sign_in) {
            (Some(Verification::Ok { .. }), _) | (None, SignIn::SignedIn) => {
                Some(pill("signed in", ok(&theme), ok_bg(&theme)))
            }
            (Some(Verification::Warn { .. }), _) | (None, SignIn::NeedsSignIn) => {
                Some(pill("needs sign-in", warn(&theme), warn_bg(&theme)))
            }
            _ => None,
        };
        let sub = if found {
            self.version
                .clone()
                .map(|v| format!("v{}", v.trim_start_matches('v')))
                .unwrap_or_default()
        } else {
            format!("{} · not on PATH", self.path)
        };
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .gap_2()
            .px(px(14.))
            .py(px(12.))
            .rounded(px(R_CARD))
            .border_1()
            .map(|el| {
                if found {
                    el.bg(theme.muted).border_color(if self.selected {
                        theme.foreground
                    } else {
                        theme.border
                    })
                } else {
                    el.opacity(0.6).border_dashed().border_color(theme.border)
                }
            })
            .when_some(self.on_select.filter(|_| found), |el, f| {
                el.pressable().on_click(move |_, w, cx| f(w, cx))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(self.monogram.dashed(!found))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.foreground)
                                            .child(self.name),
                                    )
                                    .min_w_0()
                                    .when(!sub.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(sub),
                                        )
                                    })
                                    .when(self.is_new && found, |el| {
                                        el.child(pill("new", theme.muted_foreground, theme.popover))
                                    })
                                    .when_some(sign_pill.filter(|_| found), |el, p| el.child(p)),
                            )
                            .when(found && !self.path.is_empty(), |el| {
                                el.child(
                                    mono(self.path.clone(), &theme)
                                        .text_color(theme.muted_foreground)
                                        .truncate(),
                                )
                            }),
                    )
                    .map(|el| {
                        if !found {
                            el.when_some(self.on_docs, |el, f| {
                                el.child(
                                    Button::new(SharedString::from(format!("{id}-docs")))
                                        .sm()
                                        .quiet()
                                        .ghost()
                                        .label("Install docs ↗")
                                        .cursor_pointer()
                                        .on_click(move |_, w, cx| f(w, cx)),
                                )
                            })
                        } else if self.added.as_ref().is_some_and(|v| v.is_added()) {
                            el.child(pill("added", theme.muted_foreground, theme.popover))
                        } else {
                            el.when_some(self.on_add, |el, f| {
                                el.child(
                                    Button::new(SharedString::from(format!("{id}-add")))
                                        .sm()
                                        .strong()
                                        .primary()
                                        .label("Add")
                                        .cursor_pointer()
                                        .on_click(move |_, w, cx| {
                                            cx.stop_propagation();
                                            f(w, cx)
                                        }),
                                )
                            })
                        }
                    }),
            )
            .when(found, |el| {
                el.child(CapabilityBadges::new(format!("{id}-caps"), self.caps))
            })
    }
}
