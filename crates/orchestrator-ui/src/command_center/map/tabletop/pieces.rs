//! Small tabletop pieces: worker spots, figures, plate labels, bubbles and markers.

use super::*;

/// Where `n` workers stand around their coordinator, in world units: rings of 8, 12, 16…
/// pieces, each ring a little farther out and turned half a step.
pub(super) fn worker_spots(n: usize) -> Vec<(f32, f32)> {
    let mut spots = Vec::with_capacity(n);
    let mut ring = 0;
    while spots.len() < n {
        let cap = 8 + 4 * ring;
        let here = cap.min(n - spots.len());
        let r = 50.0 + 28.0 * ring as f32;
        let turn = if ring % 2 == 1 { 0.5 } else { 0.0 };
        for i in 0..here {
            let a = -TAU / 4.0 + TAU * (i as f32 + turn) / here as f32;
            spots.push((r * a.cos(), r * a.sin()));
        }
        ring += 1;
    }
    spots
}

/// A piece's picture, its feet at its anchor.
pub(super) fn figure(id: impl Into<ElementId>, image: Arc<Image>, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .left(px(-size / 2.0))
        .top(px(-size * FEET))
        .size(px(size))
        .cursor_pointer()
        .child(img(image).size_full().object_fit(ObjectFit::Contain))
}

/// The name plate under a piece, `below` pixels under its anchor.
pub(super) fn plate_label(below: f32, border: Hsla, theme: &Theme, content: Div) -> Div {
    h_flex()
        .absolute()
        .left(px(-110.))
        .top(px(below))
        .w(px(220.))
        .justify_center()
        .child(
            content
                .flex()
                .gap_1()
                .items_center()
                .px_2()
                .py(px(1.))
                .rounded(px(8.))
                .bg(theme.popover.opacity(0.94))
                .border_1()
                .border_color(border)
                .text_xs()
                .whitespace_nowrap(),
        )
}

/// A small round marker floating `above` pixels over a piece's anchor.
pub(super) fn bubble(glyph: &'static str, fill: Hsla, above: f32) -> Div {
    div()
        .absolute()
        .left(px(-7.))
        .top(px(-above - 14.))
        .size(px(14.))
        .rounded_full()
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .text_color(hsla(0.0, 0.0, 1.0, 1.0))
        .child(glyph)
}

/// Over a coordinator: its emote (as on the flat map's node) and, in Full, a health bar.
pub(super) fn marker(
    id: SharedString,
    emote: Emote,
    health: Option<u8>,
    above: f32,
    gates: Gates,
    theme: &Theme,
) -> Stateful<Div> {
    let fill = emote.fill().map_or(theme.popover, |t| color(t, theme));
    let fg = if emote.fill().is_some() {
        hsla(0.0, 0.0, 1.0, 1.0)
    } else {
        theme.muted_foreground
    };
    div()
        .id(id)
        .absolute()
        .left(px(-30.))
        .top(px(-above - 18.))
        .w(px(60.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(3.))
        .tooltip(tip(text::emote_label(emote)))
        // Idle needs no badge: the piece is already dimmed, and a row of "zz" is noise.
        .when(emote != Emote::Idle, |el| {
            el.child(
                div()
                    .h(px(16.))
                    .min_w(px(16.))
                    .px(px(4.))
                    .rounded_full()
                    .bg(fill)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(fg)
                    .child(if gates.glyphs { emote.glyph() } else { "" }),
            )
        })
        .when_some(health, |el, pct| {
            el.child(bar(
                pct,
                px(34.),
                if pct < 25 {
                    theme.danger
                } else {
                    theme.sidebar_foreground
                },
                theme,
            ))
        })
}
