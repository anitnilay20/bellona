use std::rc::Rc;

use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{IconSquircle, radius};

/// Reusable squircle action card (e.g. START HERE conflict / verify items).
#[derive(IntoElement)]
pub struct ActionCard {
    id: ElementId,
    title: SharedString,
    subtitle: SharedString,
    button_label: SharedString,
    icon: AnyElement,
    icon_bg: Option<Hsla>,
    icon_fg: Option<Hsla>,
    button_primary: bool,
    on_click: Option<crate::ClickHandler>,
}

impl ActionCard {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        button_label: impl Into<SharedString>,
        icon: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            button_label: button_label.into(),
            icon: icon.into_any_element(),
            icon_bg: None,
            icon_fg: None,
            button_primary: false,
            on_click: None,
        }
    }

    pub fn icon_tone(mut self, bg: impl Into<Hsla>, fg: impl Into<Hsla>) -> Self {
        self.icon_bg = Some(bg.into());
        self.icon_fg = Some(fg.into());
        self
    }

    pub fn button_primary(mut self, primary: bool) -> Self {
        self.button_primary = primary;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ActionCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        let t = cx.theme();
        let card_bg = t.muted;
        let border = t.border;
        let fg = t.foreground;
        let muted = t.muted_foreground;
        let btn_bg = if self.button_primary {
            t.red
        } else {
            t.secondary
        };

        let hover_bg = t.accent;
        let (fill, on_hover) =
            crate::press::eased_hover(&self.id, Some(card_bg), hover_bg, window, cx);
        let press = crate::press::press_bg();

        let mut badge = IconSquircle::new(self.icon);
        if let Some(bg) = self.icon_bg {
            badge = badge.bg(bg);
        }
        if let Some(fg) = self.icon_fg {
            badge = badge.fg(fg);
        }

        h_flex()
            .id(self.id)
            .w_full()
            .justify_between()
            .items_center()
            .gap(px(12.0))
            .p(px(14.0))
            .rounded(radius::CARD)
            .bg(fill)
            .on_hover(on_hover)
            .active(move |s| s.bg(press))
            .cursor_pointer()
            .child(
                h_flex()
                    .gap(px(12.0))
                    .items_center()
                    .overflow_hidden()
                    .child(badge)
                    .child(
                        v_flex()
                            .gap(px(3.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .truncate()
                                    .child(self.title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(self.subtitle),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(radius::PILL)
                    .bg(btn_bg)
                    .when(!self.button_primary, |this| {
                        this.border_1().border_color(border)
                    })
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .flex_shrink_0()
                    .child(self.button_label),
            )
            .when_some(on_click, |this, cb| {
                this.on_click(move |ev, win, cx| cb(ev, win, cx))
            })
    }
}
