use std::rc::Rc;

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::radius;

/// Reusable 36x36 squircle icon button for the far-left navigation rail.
#[derive(IntoElement)]
pub struct RailButton {
    id: ElementId,
    icon: AnyElement,
    active: bool,
    tooltip: Option<SharedString>,
    on_click: Option<crate::ClickHandler>,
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

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for RailButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        let tip = self.tooltip;
        let t = cx.theme();
        let active_bg = t.secondary;
        let border = t.border;
        let hover_bg = t.accent;
        let fg = if self.active {
            t.foreground
        } else {
            t.muted_foreground
        };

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
                this.bg(active_bg).border_1().border_color(border)
            })
            .hover(move |s| s.bg(hover_bg))
            .when_some(tip, |this, t| {
                this.tooltip(move |_, cx| cx.new(|_| Tooltip::new(t.clone())).into())
            })
            .child(div().text_color(fg).text_size(px(16.0)).child(self.icon))
            .when_some(on_click, |this, cb| {
                this.on_click(move |ev, win, cx| cb(ev, win, cx))
            })
    }
}
