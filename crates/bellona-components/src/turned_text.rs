//! A short piece of text turned by a few degrees about its centre. GPUI can turn
//! glyphs but not boxes, so the text is shaped and painted with a transform.

use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

/// `text` centred in the element's bounds, `size` px, turned `degrees` clockwise.
pub fn turned_text(
    text: impl Into<SharedString>,
    size: Pixels,
    color: Hsla,
    weight: FontWeight,
    degrees: f32,
    cx: &App,
) -> impl IntoElement {
    let text: SharedString = text.into();
    let family = cx.theme().font_family.clone();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let run = TextRun {
                len: text.len(),
                font: Font {
                    weight,
                    ..font(family.clone())
                },
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text.clone(), size, &[run], None);
            let c = bounds.center();
            let scale = window.scale_factor();
            let at = |v: Pixels| ScaledPixels(f32::from(v) * scale);
            let matrix = TransformationMatrix::unit()
                .translate(point(at(c.x), at(c.y)))
                .rotate(Radians(degrees.to_radians()))
                .translate(point(at(-c.x), at(-c.y)));
            let origin = point(c.x - line.width / 2.0, c.y - size * 0.6);
            let _ = line.paint_transformed(
                origin,
                size * 1.2,
                TextAlign::Left,
                None,
                matrix,
                window,
                cx,
            );
        },
    )
    .size_full()
}
