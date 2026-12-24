//! The picture that follows the pointer while a card is dragged (handoff 5.3): the
//! card at full opacity, turned 2°, with the floating shadow.
//!
//! GPUI can turn glyphs but not boxes, so the card is painted by hand: the card and
//! its shadow as turned paths, the title as turned glyphs. Under reduce motion it
//! lies flat.

use gpui_kit::component::Theme;
use gpui_kit::*;

/// The card's size and turn.
pub const W: f32 = 220.0;
pub const H: f32 = 40.0;
pub const TILT: f32 = 2.0;

/// A picked-up card showing `title` (one line, cut at 30 characters).
pub fn tilted_card(title: &str, cx: &App) -> impl IntoElement {
    let theme = Theme::global(cx);
    let fill = theme.popover;
    let fg = theme.foreground;
    let family = theme.font_family.clone();
    // One line of the title, as on the card's first line.
    let cut: String = title.chars().take(30).collect();
    let title = SharedString::from(if title.chars().count() > 30 {
        format!("{cut}…")
    } else {
        cut
    });
    let tilt = if crate::motion::allowed(cx) {
        TILT
    } else {
        0.0
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let o = bounds.origin;
            let (w, h) = (W, H);
            let (x0, y0) = (f32::from(o.x) + 8.0, f32::from(o.y) + 6.0);
            let c = (x0 + w / 2.0, y0 + h / 2.0);
            let (sin, cos) = tilt.to_radians().sin_cos();
            let turn = |x: f32, y: f32| {
                let (dx, dy) = (x - c.0, y - c.1);
                point(px(c.0 + dx * cos - dy * sin), px(c.1 + dx * sin + dy * cos))
            };
            let rounded = |grow: f32, down: f32| {
                let (l, t) = (x0 - grow, y0 - grow + down);
                let (r, b) = (x0 + w + grow, y0 + h + grow + down);
                let rad = 12.0 + grow;
                let mut pts = Vec::new();
                for (cx_, cy_, start) in [
                    (r - rad, t + rad, -90.0f32),
                    (r - rad, b - rad, 0.0),
                    (l + rad, b - rad, 90.0),
                    (l + rad, t + rad, 180.0),
                ] {
                    for i in 0..=6 {
                        let a = (start + 15.0 * i as f32).to_radians();
                        pts.push(turn(cx_ + rad * a.cos(), cy_ + rad * a.sin()));
                    }
                }
                let mut path = PathBuilder::fill();
                path.move_to(pts[0]);
                for p in &pts[1..] {
                    path.line_to(*p);
                }
                path.close();
                path.build().ok()
            };
            // The floating shadow (0 14px 36px), as a few soft layers.
            for (grow, down, alpha) in [(10.0, 14.0, 0.06), (6.0, 11.0, 0.08), (3.0, 8.0, 0.1)] {
                if let Some(p) = rounded(grow, down) {
                    window.paint_path(p, gpui_kit::black().opacity(alpha));
                }
            }
            if let Some(p) = rounded(0.0, 0.0) {
                window.paint_path(p, fill);
            }
            let font = Font {
                weight: FontWeight::SEMIBOLD,
                ..gpui_kit::font(family.clone())
            };
            let run = TextRun {
                len: title.len(),
                font,
                color: fg,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(title.clone(), px(13.), &[run], None);
            let scale = window.scale_factor();
            let at = |v: f32| ScaledPixels(v * scale);
            let matrix = TransformationMatrix::unit()
                .translate(point(at(c.0), at(c.1)))
                .rotate(Radians(tilt.to_radians()))
                .translate(point(at(-c.0), at(-c.1)));
            let _ = line.paint_transformed(
                point(px(x0 + 12.0), px(y0 + (h - 18.0) / 2.0)),
                px(18.),
                TextAlign::Left,
                None,
                matrix,
                window,
                cx,
            );
        },
    )
    .w(px(W + 24.0))
    .h(px(H + 30.0))
}
