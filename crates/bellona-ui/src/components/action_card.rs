use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{IconSquircle, colors, radius};

/// Reusable squircle action card (e.g. START HERE conflict / verify items)
/// matching the CodeRabbit reference card proportions.
#[derive(IntoElement)]
pub struct ActionCard {
    id: ElementId,
    title: SharedString,
    subtitle: SharedString,
    button_label: SharedString,
    icon: AnyElement,
    icon_bg: Rgba,
    icon_fg: Rgba,
    button_primary: bool,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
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
            icon_bg: colors::bg_elevated(),
            icon_fg: colors::text_secondary(),
            button_primary: false,
            on_click: None,
        }
    }

    pub fn icon_tone(mut self, bg: Rgba, fg: Rgba) -> Self {
        self.icon_bg = bg;
        self.icon_fg = fg;
        self
    }

    pub fn button_primary(mut self, primary: bool) -> Self {
        self.button_primary = primary;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ActionCard {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        h_flex()
            .id(self.id)
            .w_full()
            .justify_between()
            .items_center()
            .gap(px(12.0))
            .p(px(14.0))
            .rounded(radius::CARD)
            .bg(colors::bg_card())
            .border_1()
            .border_color(colors::border_card())
            .hover(|s| s.border_color(rgb(0x3a3a45)))
            .cursor_pointer()
            .child(
                h_flex()
                    .gap(px(12.0))
                    .items_center()
                    .overflow_hidden()
                    .child(IconSquircle::new(self.icon).bg(self.icon_bg).fg(self.icon_fg))
                    .child(
                        v_flex()
                            .gap(px(3.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors::text_primary())
                                    .truncate()
                                    .child(self.title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors::text_muted())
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
                    .bg(if self.button_primary {
                        colors::signal_crimson()
                    } else {
                        colors::bg_elevated()
                    })
                    .when(!self.button_primary, |this| {
                        this.border_1().border_color(rgb(0x34343d))
                    })
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors::text_primary())
                    .flex_shrink_0()
                    .child(self.button_label),
            )
            .when_some(on_click, |this, cb| {
                this.on_click(move |ev, win, cx| cb(ev, win, cx))
            })
    }
}
