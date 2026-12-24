//! Capability badges: what an agent can do here. Unsupported ones stay visible, struck
//! through, and say why on hover.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::Capability;
use onboarding_core::capabilities::CapabilitySet;

use super::tip;

#[derive(IntoElement)]
pub struct CapabilityBadges {
    id: SharedString,
    set: CapabilitySet,
}

impl CapabilityBadges {
    pub fn new(id: impl Into<SharedString>, set: CapabilitySet) -> Self {
        Self { id: id.into(), set }
    }
}

impl RenderOnce for CapabilityBadges {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let set = self.set;
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(Capability::ALL.iter().map(|&cap| {
                let on = set.has(cap);
                let why = set.why(cap);
                div()
                    .id(SharedString::from(format!("{}-{:?}", self.id, cap)))
                    // Inline chip: 20 px, radius 8, 11 px medium, no stroke.
                    .h(px(20.))
                    .px(px(7.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .map(|el| {
                        if on {
                            el.bg(theme.popover)
                                .text_color(bellona_components::press::secondary_fg())
                        } else {
                            el.text_color(theme.muted_foreground).line_through()
                        }
                    })
                    .child(set.badge(cap))
                    .when(!why.is_empty(), |el| el.tooltip(tip(why)))
            }))
    }
}
