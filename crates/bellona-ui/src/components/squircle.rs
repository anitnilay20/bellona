use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::{colors, radius};

/// Reusable squircle card container with Apple concentric corner radius and hairline border.
#[derive(IntoElement)]
pub struct SquircleCard {
    corner: Pixels,
    padding: Pixels,
    bg: Rgba,
    border: Rgba,
    children: Vec<AnyElement>,
}

impl SquircleCard {
    pub fn new() -> Self {
        Self {
            corner: radius::CARD,
            padding: px(14.0),
            bg: colors::bg_card(),
            border: colors::border_card(),
            children: Vec::new(),
        }
    }

    pub fn corner(mut self, r: Pixels) -> Self {
        self.corner = r;
        self
    }

    pub fn padding(mut self, p: Pixels) -> Self {
        self.padding = p;
        self
    }
}

impl ParentElement for SquircleCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for SquircleCard {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        v_flex()
            .w_full()
            .rounded(self.corner)
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .p(self.padding)
            .children(self.children)
    }
}

/// Reusable 36x36 squircle icon badge (10px concentric corner radius).
#[derive(IntoElement)]
pub struct IconSquircle {
    icon: AnyElement,
    bg: Rgba,
    fg: Rgba,
    size_px: Pixels,
    icon_size: Pixels,
}

impl IconSquircle {
    pub fn new(icon: impl IntoElement) -> Self {
        Self {
            icon: icon.into_any_element(),
            bg: colors::bg_elevated(),
            fg: colors::text_secondary(),
            size_px: px(36.0),
            icon_size: px(16.0),
        }
    }

    pub fn bg(mut self, bg: Rgba) -> Self {
        self.bg = bg;
        self
    }

    pub fn fg(mut self, fg: Rgba) -> Self {
        self.fg = fg;
        self
    }
}

impl RenderOnce for IconSquircle {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        h_flex()
            .w(self.size_px)
            .h(self.size_px)
            .rounded(radius::CONTROL)
            .bg(self.bg)
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_color(self.fg)
            .text_size(self.icon_size)
            .child(self.icon)
    }
}

/// Subtle dot-matrix background texture matching the CodeRabbit main island surface.
#[derive(IntoElement)]
pub struct DotGridCanvas;

impl RenderOnce for DotGridCanvas {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        canvas(
            |_bounds, _window, _cx| {},
            |bounds, _, window, _cx| {
                let step = 18.0_f32;
                let dot_color = hsla(0.0, 0.0, 1.0, 0.045);
                let x0: f32 = bounds.origin.x.into();
                let y0: f32 = bounds.origin.y.into();
                let w: f32 = bounds.size.width.into();
                let h: f32 = bounds.size.height.into();

                let mut y = y0 + 10.0;
                while y < y0 + h {
                    let mut x = x0 + 10.0;
                    while x < x0 + w {
                        window.paint_quad(fill(
                            Bounds::new(point(px(x), px(y)), size(px(1.5), px(1.5))),
                            dot_color,
                        ));
                        x += step;
                    }
                    y += step;
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}
