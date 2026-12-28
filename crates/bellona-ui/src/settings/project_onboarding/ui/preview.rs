//! The live preview beside the steps: the map the project will get.

use super::*;

impl OnboardingView {
    pub(super) fn render_live_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let step_idx = self.step.index();
        let show_domains = !self.domains.is_empty();
        let show_workers = step_idx >= 1;

        // Preview up to 6 representative Coordinators (2 rows of 3) even on 100+ domain monorepos
        let preview_coords: Vec<(String, Rgba, usize)> = if step_idx == 4 || self.domains.len() < 4
        {
            let mut list: Vec<(String, Rgba, usize)> = self
                .domains
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, d)| {
                    let prov = self
                        .connected
                        .get(i % self.connected.len().max(1))
                        .map(String::as_str)
                        .unwrap_or(self.initial_provider);
                    (d.name.clone(), provider_accent(prov, cx.theme()), 2)
                })
                .collect();
            if step_idx == 5 {
                let extra = [
                    "API Layer",
                    "Auth Gate",
                    "Storage",
                    "Verify",
                    "CLI",
                    "Telemetry",
                ];
                for (i, name) in extra.iter().enumerate() {
                    if list.len() >= 6 {
                        break;
                    }
                    let prov = self
                        .connected
                        .get((list.len() + i) % self.connected.len())
                        .map(String::as_str)
                        .unwrap_or(self.initial_provider);
                    list.push(((*name).to_string(), provider_accent(prov, cx.theme()), 2));
                }
            }
            list
        } else {
            self.domains
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, d)| {
                    let prov = self
                        .connected
                        .get(i % self.connected.len().max(1))
                        .map(String::as_str)
                        .unwrap_or(self.initial_provider);
                    (d.name.clone(), provider_accent(prov, cx.theme()), 2)
                })
                .collect()
        };

        let total_workers: usize = preview_coords.iter().map(|c| c.2).sum();
        let root_accent = provider_accent(self.initial_provider, cx.theme());
        let pulse = self.pulse_phase;
        let coord_count = self.domains.len().max(preview_coords.len());
        let coords_for_canvas = preview_coords.clone();
        let orch_label = self.role_orch_name.clone();
        let worker_label = self.role_worker_name.clone();
        let plate_fill = cx.theme().secondary;
        let orch_svg = self.svg_paths.orchestrator.clone();
        let coord_svg = self.svg_paths.coordinator.clone();
        let worker_svg = self.svg_paths.worker.clone();
        let has_orch_svg = orch_svg.is_some();
        let has_coord_svg = coord_svg.is_some();
        let has_worker_svg = worker_svg.is_some();
        let worker_count = if show_workers { total_workers } else { 0 };

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(radius::ISLAND)
            .bg(cx.theme().muted)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(cx.theme().success_foreground),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(format!(
                                        "Live Preview · {} ({} · {})",
                                        self.role_orch_name,
                                        super::super::counted_label(
                                            coord_count,
                                            &self.role_coord_name
                                        ),
                                        super::super::counted_label(
                                            worker_count,
                                            &self.role_worker_name
                                        )
                                    )),
                            ),
                    )
                    .when(self.compression_enabled && step_idx >= 3, |this| {
                        this.child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(radius::BADGE)
                                .bg(cx.theme().success)
                                .text_size(px(11.0))
                                .text_color(cx.theme().success_foreground)
                                .child("~68% token save"),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(DotGridCanvas)
                    .child(
                        canvas(
                            move |bounds, _, _| (bounds, coords_for_canvas.clone()),
                            move |bounds, (_, coords), window, _| {
                                let w = f32::from(bounds.size.width);
                                let _h = f32::from(bounds.size.height);
                                let ox = f32::from(bounds.origin.x);
                                let oy = f32::from(bounds.origin.y);
                                let root_x = ox + w * 0.5;
                                let root_y = oy + 68.0;

                                if show_domains && !coords.is_empty() {
                                    let cols = coords.len().clamp(1, 3);
                                    for (i, (_, accent, w_count)) in coords.iter().enumerate() {
                                        let row = i / cols;
                                        let col = i % cols;
                                        let spread = 155.0_f32;
                                        let stagger = if row % 2 == 1 { 22.0 } else { -22.0 };
                                        let cx = root_x
                                            + (col as f32 - (cols as f32 - 1.0) * 0.5) * spread
                                            + stagger;
                                        let cy = oy + 185.0 + (row as f32) * 125.0;

                                        // Edge Root -> Coordinator
                                        let mut pb = PathBuilder::stroke(px(1.6));
                                        pb.move_to(point(px(root_x), px(root_y + 18.0)));
                                        pb.curve_to(
                                            point(px(cx), px(cy - 20.0)),
                                            point(px(root_x), px((root_y + cy) * 0.5)),
                                        );
                                        if let Ok(path) = pb.build() {
                                            let mut c = *accent;
                                            c.a = 0.45;
                                            window.paint_path(path, c);
                                        }

                                        // Pulse packet
                                        let t = (pulse + i as f32 * 0.17) % 1.0;
                                        let omt = 1.0 - t;
                                        let px_x = omt * omt * root_x
                                            + 2.0 * omt * t * root_x
                                            + t * t * cx;
                                        let px_y = omt * omt * (root_y + 18.0)
                                            + 2.0 * omt * t * ((root_y + cy) * 0.5)
                                            + t * t * (cy - 20.0);
                                        window.paint_quad(
                                            fill(
                                                Bounds::centered_at(
                                                    point(px(px_x), px(px_y)),
                                                    size(px(6.0), px(6.0)),
                                                ),
                                                *accent,
                                            )
                                            .corner_radii(px(3.0)),
                                        );

                                        // Workers under Coordinator
                                        if show_workers {
                                            for wi in 0..*w_count {
                                                let wx = cx
                                                    + (wi as f32 - (*w_count as f32 - 1.0) * 0.5)
                                                        * 44.0;
                                                let wy = cy + 52.0;
                                                let mut wpb = PathBuilder::stroke(px(1.2));
                                                wpb.move_to(point(px(cx), px(cy + 14.0)));
                                                wpb.line_to(point(px(wx), px(wy - 10.0)));
                                                if let Ok(wp) = wpb.build() {
                                                    let mut wc = *accent;
                                                    wc.a = 0.35;
                                                    window.paint_path(wp, wc);
                                                }
                                                if !has_worker_svg {
                                                    paint_preview_diamond(
                                                        window,
                                                        wx,
                                                        wy,
                                                        15.0,
                                                        9.0,
                                                        plate_fill.into(),
                                                        *accent,
                                                    );
                                                }
                                            }
                                        }

                                        if !has_coord_svg {
                                            paint_preview_diamond(
                                                window,
                                                cx,
                                                cy,
                                                30.0,
                                                17.0,
                                                plate_fill.into(),
                                                *accent,
                                            );
                                        }
                                    }
                                }

                                if !has_orch_svg {
                                    paint_preview_diamond(
                                        window,
                                        root_x,
                                        root_y,
                                        42.0,
                                        23.0,
                                        plate_fill.into(),
                                        root_accent,
                                    );
                                }
                            },
                        )
                        .size_full(),
                    )
                    // Unit SVG / Icon overlays for Root, Coordinators, and Workers
                    .child(
                        div()
                            .absolute()
                            .top(px(50.0))
                            .left(relative(0.5))
                            .ml(px(-12.0))
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match orch_svg.as_ref() {
                                Some(p) => img(p.to_path_buf())
                                    .size(px(24.0))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element(),
                                None => div()
                                    .text_size(px(16.0))
                                    .text_color(root_accent)
                                    .child(IconName::Sparkles)
                                    .into_any_element(),
                            }),
                    )
                    .when(show_domains && !preview_coords.is_empty(), |this| {
                        let cols = preview_coords.len().clamp(1, 3);
                        let mut el = this;
                        for (i, (_, accent, w_count)) in preview_coords.iter().enumerate() {
                            let row = i / cols;
                            let col = i % cols;
                            let stagger = if row % 2 == 1 { 22.0 } else { -22.0 };
                            let offset_x =
                                (col as f32 - (cols as f32 - 1.0) * 0.5) * 155.0 + stagger;
                            let cy = 185.0 + (row as f32) * 125.0;
                            let col_accent = *accent;

                            el = el.child(
                                div()
                                    .absolute()
                                    .top(px(cy - 11.0))
                                    .left(relative(0.5))
                                    .ml(px(offset_x - 10.0))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(match coord_svg.as_ref() {
                                        Some(p) => img(p.to_path_buf())
                                            .size(px(20.0))
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element(),
                                        None => div()
                                            .text_size(px(13.0))
                                            .text_color(col_accent)
                                            .child(IconName::ShieldCheck)
                                            .into_any_element(),
                                    }),
                            );

                            if show_workers {
                                for wi in 0..*w_count {
                                    let w_off_x = offset_x
                                        + (wi as f32 - (*w_count as f32 - 1.0) * 0.5) * 44.0;
                                    let wy = cy + 52.0;
                                    el = el.child(
                                        div()
                                            .absolute()
                                            .top(px(wy - 7.0))
                                            .left(relative(0.5))
                                            .ml(px(w_off_x - 7.0))
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(match worker_svg.as_ref() {
                                                Some(p) => img(p.to_path_buf())
                                                    .size(px(14.0))
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element(),
                                                None => div()
                                                    .text_size(px(10.0))
                                                    .text_color(col_accent)
                                                    .child(IconName::Bot)
                                                    .into_any_element(),
                                            }),
                                    );
                                }
                            }
                        }
                        el
                    })
                    // Text label overlay for Root
                    .child(
                        div()
                            .absolute()
                            .top(px(84.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(radius::BADGE)
                                    .bg(cx.theme().sidebar)
                                    .border_1()
                                    .border_color(root_accent)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(orch_label),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px(px(14.0))
                    .py(px(9.0))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "Unit labels: {} / {} / {}",
                        self.role_orch_name, self.role_coord_name, worker_label
                    ))
                    .child(if step_idx == 5 {
                        "Full 6-Coordinator topology ready"
                    } else {
                        "Updates live as you configure"
                    }),
            )
    }
}

pub(super) fn paint_preview_diamond(
    window: &mut Window,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    fill_color: Rgba,
    stroke_color: Rgba,
) {
    // 2.5D thickness base
    let mut base = PathBuilder::fill();
    base.move_to(point(px(cx - rx), px(cy)));
    base.line_to(point(px(cx), px(cy + ry)));
    base.line_to(point(px(cx + rx), px(cy)));
    base.line_to(point(px(cx + rx), px(cy + 6.0)));
    base.line_to(point(px(cx), px(cy + ry + 6.0)));
    base.line_to(point(px(cx - rx), px(cy + 6.0)));
    base.close();
    if let Ok(p) = base.build() {
        let mut side = stroke_color;
        side.a = 0.28;
        window.paint_path(p, side);
    }

    // Top diamond fill
    let mut top = PathBuilder::fill();
    top.move_to(point(px(cx), px(cy - ry)));
    top.line_to(point(px(cx + rx), px(cy)));
    top.line_to(point(px(cx), px(cy + ry)));
    top.line_to(point(px(cx - rx), px(cy)));
    top.close();
    if let Ok(p) = top.build() {
        window.paint_path(p, fill_color);
    }

    // Top diamond stroke
    let mut border = PathBuilder::stroke(px(1.5));
    border.move_to(point(px(cx), px(cy - ry)));
    border.line_to(point(px(cx + rx), px(cy)));
    border.line_to(point(px(cx), px(cy + ry)));
    border.line_to(point(px(cx - rx), px(cy)));
    border.close();
    if let Ok(p) = border.build() {
        window.paint_path(p, stroke_color);
    }
}
