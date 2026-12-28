//! Map overlays: the legend and the minimap.

use super::*;

/// What the lines and units mean (top left).
pub(super) fn legend(theme: &Theme) -> Div {
    let line = |c: Hsla, dashed: bool, label: &'static str| {
        h_flex()
            .gap_1p5()
            .items_center()
            // Drawn as filled bars: a dashed 1 px border vanishes in some themes.
            .child(if dashed {
                h_flex()
                    .w(px(16.))
                    .gap(px(2.))
                    .children((0..3).map(|_| div().w(px(4.)).h(px(2.)).rounded_full().bg(c)))
            } else {
                h_flex().child(div().w(px(16.)).h(px(2.)).rounded_full().bg(c))
            })
            .child(label)
    };
    v_flex()
        .absolute()
        .top(px(12.))
        .left(px(12.))
        .gap_1()
        .p_2()
        .rounded(px(10.))
        .bg(theme.popover.opacity(0.9))
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(line(theme.sidebar_foreground, false, "dispatch"))
        .child(line(color(Token::Warn, theme), true, "waiting on you"))
        .child(line(theme.sidebar_foreground, true, "shared quest"))
        .child(line(color(Token::Bad, theme), true, "conflict"))
}

/// The minimap (bottom left, 120 × 78): plates, coordinators and the visible area.
pub(super) fn minimap(l: &MapLayout, cam: Camera, view: (f32, f32), theme: &Theme) -> Div {
    const W: f32 = 120.0;
    const H: f32 = 78.0;
    let (min, max) = l.bounds();
    let scale = ((W - 8.0) / (max.x - min.x)).min((H - 8.0) / (max.y - min.y));
    let ox = (W - (max.x - min.x) * scale) / 2.0;
    let oy = (H - (max.y - min.y) * scale) / 2.0;
    let at = |x: f32, y: f32| (ox + (x - min.x) * scale, oy + (y - min.y) * scale);
    // The visible area, back from pixels to world units.
    let (vx0, vy0) = at(-cam.origin.0 / cam.zoom, -cam.origin.1 / cam.zoom);
    let (vw, vh) = (view.0 / cam.zoom * scale, view.1 / cam.zoom * scale);
    let (cx0, cy0) = at(0.0, 0.0);
    div()
        .absolute()
        .left(px(12.))
        .bottom(px(12.))
        .w(px(W))
        .h(px(H))
        .rounded(px(10.))
        .bg(theme.popover.opacity(0.9))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .children(l.plates.iter().map(|p| {
            let (x, y) = at(p.center.x - p.w / 2.0, p.center.y - p.h / 2.0);
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(p.w * scale))
                .h(px(p.h * scale))
                .rounded(px(3.))
                .bg(theme.muted)
        }))
        .children(l.coordinators.iter().map(|(id, p)| {
            let (x, y) = at(p.x, p.y);
            div()
                .absolute()
                .left(px(x - 2.))
                .top(px(y - 2.))
                .size(px(4.))
                .rounded_full()
                .bg(identity(id, theme))
        }))
        .child(
            div()
                .absolute()
                .left(px(cx0 - 3.))
                .top(px(cy0 - 3.))
                .size(px(6.))
                .rounded_full()
                .bg(theme.foreground),
        )
        .child(
            div()
                .absolute()
                .left(px(vx0.clamp(0.0, W - 6.0)))
                .top(px(vy0.clamp(0.0, H - 6.0)))
                .w(px(vw.clamp(6.0, W)))
                .h(px(vh.clamp(6.0, H)))
                .rounded(px(3.))
                .border_1()
                .border_color(theme.muted_foreground),
        )
}
