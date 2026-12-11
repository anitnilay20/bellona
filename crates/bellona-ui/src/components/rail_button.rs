use std::rc::Rc;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{colors, radius};

/// Reusable 36x36 squircle icon button for the far-left navigation rail.
#[derive(IntoElement)]
pub struct RailButton {
    id: ElementId,
    icon: AnyElement,
    active: bool,
    tooltip: Option<SharedString>,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl RailButton {
    pub fn new(id: impl Into<ElementId>, icon: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            icon: icon.into_any_element(),
            active: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn tooltip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for RailButton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        let tip = self.tooltip;
        div()
            .id(self.id)
            .w(px(36.0))
            .h(px(36.0))
            .rounded(radius::CONTROL)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(self.active, |this| {
                this.bg(colors::bg_elevated())
                    .border_1()
                    .border_color(colors::border_card())
            })
            .hover(|s| s.bg(colors::bg_hover()))
            .when_some(tip, |this, t| {
                this.tooltip(move |_, cx| cx.new(|_| Tooltip::new(t.clone())).into())
            })
            .child(
                div()
                    .text_color(if self.active {
                        colors::text_primary()
                    } else {
                        colors::text_muted()
                    })
                    .text_size(px(16.0))
                    .child(self.icon),
            )
            .when_some(on_click, |this, cb| {
                this.on_click(move |ev, win, cx| cb(ev, win, cx))
            })
    }
}
