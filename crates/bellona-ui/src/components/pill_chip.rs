use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{colors, radius};

/// Reusable squircle pill/chip for "Start with" and composer context selectors.
#[derive(IntoElement)]
pub struct PillChip {
    id: ElementId,
    label: SharedString,
    icon: Option<AnyElement>,
    trailing: Option<AnyElement>,
    bg: Rgba,
    border: Rgba,
}

impl PillChip {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            trailing: None,
            bg: colors::bg_card(),
            border: colors::border_card(),
        }
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    pub fn trailing(mut self, icon: impl IntoElement) -> Self {
        self.trailing = Some(icon.into_any_element());
        self
    }

    pub fn elevated(mut self) -> Self {
        self.bg = colors::bg_elevated();
        self
    }
}

impl RenderOnce for PillChip {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        h_flex()
            .id(self.id)
            .gap(px(6.0))
            .items_center()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x25252d)))
            .when_some(self.icon, |this, icon| {
                this.child(div().text_color(colors::text_secondary()).text_size(px(12.5)).child(icon))
            })
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors::text_primary())
                    .child(self.label),
            )
            .when_some(self.trailing, |this, icon| {
                this.child(div().text_color(colors::text_muted()).text_size(px(11.0)).child(icon))
            })
    }
}
