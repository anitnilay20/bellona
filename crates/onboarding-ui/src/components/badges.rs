//! Capability badges: what an agent can do here. Unsupported ones stay visible, struck
//! through with a dashed border, and say why on hover.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::Capability;
use onboarding_core::capabilities::CapabilitySet;

use super::tip;
use crate::style::R_BADGE;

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
                    .h(px(18.))
                    .px_1p5()
                    .flex()
                    .items_center()
                    .rounded(px(R_BADGE))
                    .text_size(px(10.5))
                    .whitespace_nowrap()
                    .border_1()
                    .map(|el| {
                        if on {
                            el.bg(theme.popover)
                                .border_color(theme.popover)
                                .text_color(theme.foreground)
                        } else {
                            el.border_dashed()
                                .border_color(theme.border)
                                .text_color(theme.muted_foreground)
                                .line_through()
                        }
                    })
                    .child(set.badge(cap))
                    .when(!why.is_empty(), |el| el.tooltip(tip(why)))
            }))
    }
}
