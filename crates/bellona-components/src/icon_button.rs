use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, Size};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::radius;

/// Reusable icon-only button built on `gpui-kit`'s `Button`, enforcing a tooltip on every instance.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: AnyElement,
    tooltip: SharedString,
    size: Pixels,
    padding: Pixels,
    corner: Pixels,
    color: Option<Hsla>,
    selected: bool,
    on_click: Option<crate::ClickHandler>,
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
            size: px(16.0),
            padding: px(5.0),
            corner: radius::CONTROL,
            color: None,
            selected: false,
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

    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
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

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        let _ = self.padding;
        let fg = self.color.unwrap_or(cx.theme().muted_foreground);
        Button::new(self.id)
            .ghost()
            .compact()
            .with_size(Size::Medium)
            .rounded(ButtonRounded::Size(self.corner))
            .selected(self.selected)
            .cursor_pointer()
            .tooltip(self.tooltip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(fg)
                    .text_size(self.size)
                    .child(self.icon),
            )
            .when_some(on_click, |this, handler| {
                this.on_click(move |ev, window, cx| handler(ev, window, cx))
            })
    }
}

impl Selectable for IconButton {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}
