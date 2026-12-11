use std::rc::Rc;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{colors, radius};

/// Reusable icon-only button that enforces a tooltip on every instance.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: AnyElement,
    tooltip: SharedString,
    size: Pixels,
    padding: Pixels,
    corner: Pixels,
    color: Option<Rgba>,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl IconButton {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl IntoElement,
        tooltip: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into_any_element(),
            tooltip: tooltip.into(),
            size: px(14.0),
            padding: px(5.0),
            corner: radius::PILL,
            color: None,
            on_click: None,
        }
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn padding(mut self, padding: Pixels) -> Self {
        self.padding = padding;
        self
    }

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        let tip = self.tooltip;
        div()
            .id(self.id)
            .p(self.padding)
            .rounded(self.corner)
            .cursor_pointer()
            .text_color(self.color.unwrap_or_else(colors::text_muted))
            .text_size(self.size)
            .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
            .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip.clone())).into())
            .child(self.icon)
            .when_some(on_click, |this, handler| {
                this.on_click(move |ev, window, cx| handler(ev, window, cx))
            })
    }
}
