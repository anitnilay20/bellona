use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;

use super::radius;

/// Reusable squircle card container with Apple concentric corner radius and hairline border.
#[derive(IntoElement)]
pub struct SquircleCard {
    corner: Pixels,
    padding: Pixels,
    bg: Option<Hsla>,
    border: Option<Hsla>,
    children: Vec<AnyElement>,
}

impl Default for SquircleCard {
    fn default() -> Self {
        Self::new()
    }
}

impl SquircleCard {
    pub fn new() -> Self {
        Self {
            corner: radius::CARD,
            padding: px(14.0),
            bg: None,
            border: None,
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        v_flex()
            .w_full()
            .rounded(self.corner)
            .bg(self.bg.unwrap_or(t.muted))
            .border_1()
            .border_color(self.border.unwrap_or(t.border))
            .p(self.padding)
            .children(self.children)
    }
}

/// Reusable 36x36 squircle icon badge (10px concentric corner radius).
#[derive(IntoElement)]
pub struct IconSquircle {
    icon: AnyElement,
    bg: Option<Hsla>,
    fg: Option<Hsla>,
    size_px: Pixels,
    icon_size: Pixels,
}

impl IconSquircle {
    pub fn new(icon: impl IntoElement) -> Self {
        Self {
            icon: icon.into_any_element(),
            bg: None,
            fg: None,
            size_px: px(36.0),
            icon_size: px(16.0),
        }
    }

    pub fn bg(mut self, bg: impl Into<Hsla>) -> Self {
        self.bg = Some(bg.into());
        self
    }

    pub fn fg(mut self, fg: impl Into<Hsla>) -> Self {
        self.fg = Some(fg.into());
        self
    }
}

impl RenderOnce for IconSquircle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        h_flex()
            .w(self.size_px)
            .h(self.size_px)
            .rounded(radius::CONTROL)
            .bg(self.bg.unwrap_or(t.secondary))
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_color(self.fg.unwrap_or(t.foreground))
            .text_size(self.icon_size)
            .child(self.icon)
    }
}

/// Subtle dot-matrix background texture matching the main island surface.
#[derive(IntoElement)]
pub struct DotGridCanvas;

impl RenderOnce for DotGridCanvas {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dot_color = cx.theme().foreground.opacity(0.08);
        canvas(
            |_bounds, _window, _cx| {},
            move |bounds, _, window, _cx| {
                let step = 18.0_f32;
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
