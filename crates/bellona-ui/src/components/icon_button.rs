use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::{Sizable, Size};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{colors, radius};

/// Reusable icon-only button built on `gpui-kit`'s `Button`, enforcing a tooltip on every instance.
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
        let _ = self.padding;
        Button::new(self.id)
            .ghost()
            .compact()
            .with_size(Size::Small)
            .rounded(ButtonRounded::Size(self.corner))
            .tooltip(self.tooltip)
            .child(
                div()
                    .text_color(self.color.unwrap_or_else(colors::text_muted))
                    .text_size(self.size)
                    .child(self.icon),
            )
            .when_some(on_click, |this, handler| {
                this.on_click(move |ev, window, cx| handler(ev, window, cx))
            })
    }
}
