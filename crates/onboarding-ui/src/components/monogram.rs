//! Monogram: two letters on an identity colour, a squircle. Colour never travels alone.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::{AgentSpec, identity};

use crate::style::{ON_IDENTITY, hex};

#[derive(IntoElement, Clone)]
pub struct Monogram {
    text: SharedString,
    color: u32,
    size: f32,
    /// Not installed: a dashed outline, no fill.
    dashed: bool,
}

impl Monogram {
    pub fn new(text: impl Into<SharedString>, color: u32) -> Self {
        Self {
            text: text.into(),
            color,
            size: 28.,
            dashed: false,
        }
    }

    /// The agent's monogram and colour.
    pub fn agent(spec: &AgentSpec) -> Self {
        let (text, color) = agent_identity(spec);
        Self::new(text, color)
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn dashed(mut self, dashed: bool) -> Self {
        self.dashed = dashed;
        self
    }
}

/// An agent's two letters and identity colour (`0xRRGGBB`).
pub fn agent_identity(spec: &AgentSpec) -> (String, u32) {
    let text = identity::monogram(&spec.display_name, spec.provider.as_deref());
    let slot = spec
        .color_slot
        .unwrap_or_else(|| identity::color_slot(spec.provider.as_deref(), &spec.id, &[]));
    (text, identity::color(slot))
}

impl RenderOnce for Monogram {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let s = self.size;
        let c = hex(self.color);
        div()
            .flex_none()
            .size(px(s))
            .rounded(px((s * 0.32).round()))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px((s * 0.4).max(8.)))
            .font_weight(FontWeight::BOLD)
            .map(|el| {
                if self.dashed {
                    el.border_1().border_dashed().border_color(c).text_color(c)
                } else {
                    el.bg(c).text_color(hex(ON_IDENTITY))
                }
            })
            .child(self.text)
    }
}
