//! The "islands" look: floating panels with Apple-style continuous corners
//! (squircles) and soft layered shadows.
//!
//! GPUI's own `rounded()` draws circular arcs. Apple's continuous corners start
//! curving earlier and blend into the straight edges, so the shape here is drawn
//! as a vector path using the corner-smoothing construction Figma uses for iOS
//! shapes (60% smoothing matches Apple's). Shadows stay GPUI box shadows: they are
//! blurred, so a circular-cornered shadow under a squircle reads the same.

use std::f32::consts::SQRT_2;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// Apple's continuous corners correspond to ~60% corner smoothing.
pub const SMOOTHING: f32 = 0.6;

/// Corner radii used across the chrome.
pub const RADIUS_CONTENT: f32 = 12.;
pub const RADIUS_CONTROL: f32 = 10.;
pub const RADIUS_SMALL: f32 = 8.;

/// Colors for the island look, derived from light/dark mode.
#[derive(Clone, Copy)]
pub struct IslandColors {
    /// Behind everything (the "sea").
    pub window: Hsla,
    /// Island fill.
    pub surface: Hsla,
    /// Hairline around islands.
    pub border: Hsla,
    /// Hover fill for borderless controls.
    pub hover: Hsla,
    pub shadow_near: Hsla,
    pub shadow_far: Hsla,
}

impl IslandColors {
    pub fn get(cx: &App) -> Self {
        if cx.theme().mode.is_dark() {
            Self {
                window: hsla(240. / 360., 0.04, 0.085, 1.),
                surface: hsla(240. / 360., 0.03, 0.155, 1.),
                border: hsla(0., 0., 1., 0.08),
                hover: hsla(0., 0., 1., 0.07),
                shadow_near: hsla(0., 0., 0., 0.35),
                shadow_far: hsla(0., 0., 0., 0.45),
            }
        } else {
            Self {
                window: hsla(240. / 360., 0.06, 0.93, 1.),
                surface: hsla(0., 0., 1., 1.),
                border: hsla(0., 0., 0., 0.07),
                hover: hsla(0., 0., 0., 0.05),
                shadow_near: hsla(0., 0., 0., 0.06),
                shadow_far: hsla(0., 0., 0., 0.10),
            }
        }
    }

    /// Two layers: a tight contact shadow and a wide soft one.
    pub fn shadow(&self, elevation: f32) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: self.shadow_near,
                offset: point(px(0.), px(0.5 * elevation)),
                blur_radius: px(1.5 * elevation),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: self.shadow_far,
                offset: point(px(0.), px(3. * elevation)),
                blur_radius: px(12. * elevation),
                spread_radius: px(-elevation),
                inset: false,
            },
        ]
    }
}

/// A squircle filling its parent (make the parent `relative()`); put it first so the
/// parent's other children draw on top.
pub fn squircle(radius: f32, fill: Hsla, border: Option<Hsla>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if let Some(path) = squircle_path(bounds, radius, PathBuilder::fill()) {
                window.paint_path(path, fill);
            }
            if let Some(border) = border {
                // Inset by half the stroke so the hairline sits inside the shape.
                let inset = Bounds::new(
                    bounds.origin + point(px(0.5), px(0.5)),
                    size(bounds.size.width - px(1.), bounds.size.height - px(1.)),
                );
                if let Some(path) =
                    squircle_path(inset, (radius - 0.5).max(0.), PathBuilder::stroke(px(1.)))
                {
                    window.paint_path(path, border);
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Per-corner measurements of a smoothed corner (Figma's construction).
struct Corner {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    /// How far along each edge the corner starts.
    p: f32,
    radius: f32,
}

fn corner(radius: f32, smoothing: f32, budget: f32) -> Corner {
    let radius = radius.min(budget);
    let mut smoothing = smoothing;
    let mut p = (1. + smoothing) * radius;
    if p > budget && radius > 0. {
        smoothing = (budget / radius - 1.).clamp(0., smoothing);
        p = p.min(budget);
    }
    let arc_measure = 90. * (1. - smoothing);
    let arc = (arc_measure / 2.).to_radians().sin() * radius * SQRT_2;
    let angle_alpha = (90. - arc_measure) / 2.;
    let p3_to_p4 = radius * (angle_alpha / 2.).to_radians().tan();
    let angle_beta = 45. * smoothing;
    let c = p3_to_p4 * angle_beta.to_radians().cos();
    let d = c * angle_beta.to_radians().tan();
    let b = (p - arc - c - d) / 3.;
    let a = 2. * b;
    Corner {
        a,
        b,
        c,
        d,
        p,
        radius,
    }
}

/// Builds the squircle outline for `bounds`.
pub fn squircle_path(
    bounds: Bounds<Pixels>,
    radius: f32,
    mut builder: PathBuilder,
) -> Option<Path> {
    let (x0, y0) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if w <= 0. || h <= 0. {
        return None;
    }
    let k = corner(radius, SMOOTHING, w.min(h) / 2.);
    let Corner {
        a,
        b,
        c,
        d,
        p,
        radius: r,
        ..
    } = k;
    let pt = |x: f32, y: f32| point(px(x0 + x), px(y0 + y));
    let radii = point(px(r), px(r));

    builder.move_to(pt(w - p, 0.));
    // Top right.
    builder.cubic_bezier_to(
        pt(w - p + a + b + c, d),
        pt(w - p + a, 0.),
        pt(w - p + a + b, 0.),
    );
    builder.arc_to(radii, px(0.), false, true, pt(w - d, p - a - b - c));
    builder.cubic_bezier_to(pt(w, p), pt(w, p - a - b), pt(w, p - a));
    builder.line_to(pt(w, h - p));
    // Bottom right.
    builder.cubic_bezier_to(
        pt(w - d, h - p + a + b + c),
        pt(w, h - p + a),
        pt(w, h - p + a + b),
    );
    builder.arc_to(radii, px(0.), false, true, pt(w - p + a + b + c, h - d));
    builder.cubic_bezier_to(pt(w - p, h), pt(w - p + a + b, h), pt(w - p + a, h));
    builder.line_to(pt(p, h));
    // Bottom left.
    builder.cubic_bezier_to(pt(p - a - b - c, h - d), pt(p - a, h), pt(p - a - b, h));
    builder.arc_to(radii, px(0.), false, true, pt(d, h - p + a + b + c));
    builder.cubic_bezier_to(pt(0., h - p), pt(0., h - p + a + b), pt(0., h - p + a));
    builder.line_to(pt(0., p));
    // Top left.
    builder.cubic_bezier_to(pt(d, p - a - b - c), pt(0., p - a), pt(0., p - a - b));
    builder.arc_to(radii, px(0.), false, true, pt(p - a - b - c, d));
    builder.cubic_bezier_to(pt(p, 0.), pt(p - a - b, 0.), pt(p - a, 0.));
    builder.close();
    builder.build().ok()
}
