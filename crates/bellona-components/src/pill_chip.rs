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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let bg = if self.elevated { t.secondary } else { t.muted };
        let hover_bg = t.accent;
        let fg = t.foreground;
        let muted = t.muted_foreground;
        let (fill, on_hover) = crate::press::eased_hover(&self.id, Some(bg), hover_bg, window, cx);
        let press = crate::press::press_bg();
        // About how wide the chip draws, for how far a press moves its edges.
        let icons = self.icon.is_some() as u8 + self.trailing.is_some() as u8;
        let guess_w = 20.0 + self.label.chars().count() as f32 * 6.5 + icons as f32 * 18.0;
        let shape = crate::scale::Shape::padded((guess_w, 26.0), [10.0, 10.0, 5.0, 5.0]);

        h_flex()
            .id(self.id)
            .gap(px(6.0))
            .items_center()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .bg(fill)
            .cursor_pointer()
            .on_hover(on_hover)
            // Press: scale to 0.96 (faked, see `scale`).
            .active(move |s| crate::scale::apply(s.bg(press), &shape, crate::scale::PRESS))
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
