use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::radius;

/// Reusable squircle pill/chip for context selectors.
#[derive(IntoElement)]
pub struct PillChip {
    id: ElementId,
    label: SharedString,
    icon: Option<AnyElement>,
    trailing: Option<AnyElement>,
    elevated: bool,
}

impl PillChip {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            trailing: None,
            elevated: false,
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
        self.elevated = true;
        self
    }
}

impl RenderOnce for PillChip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let bg = if self.elevated { t.secondary } else { t.muted };
        let hover_bg = t.accent;
        let border = t.border;
        let fg = t.foreground;
        let muted = t.muted_foreground;

        h_flex()
            .id(self.id)
            .gap(px(6.0))
            .items_center()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .bg(bg)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .when_some(self.icon, |this, icon| {
                this.child(div().text_color(fg).text_size(px(12.5)).child(icon))
            })
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(self.label),
            )
            .when_some(self.trailing, |this, icon| {
                this.child(div().text_color(muted).text_size(px(11.0)).child(icon))
            })
    }
}
