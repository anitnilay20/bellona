use bellona_components::{IconButton, SquircleCard, radius};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    approve_temp_lease, cleanup_domain_worktree, create_domain_worktree, merge_domain_worktree,
    rebase_domain_worktree, set_contract_approval,
};

use crate::artifacts::render_artifacts_drawer;
use crate::state::{DragMode, HoveredUnit, IsoGridCanvas, render_iso_plate, render_minimap};
use crate::{OrchestratorEvent, OrchestratorView};

impl OrchestratorView {
    pub fn title_controls(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let total_count = self.orch.clusters.len();
        let active_count = (0..total_count)
            .filter(|&ix| self.is_cluster_active(ix))
            .count();
        h_flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{active_count}/{total_count} active")),
            )
            .child(
                Switch::new("orch-show-inactive")
                    .checked(self.show_inactive)
                    .label("Show inactive")
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.show_inactive = *checked;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .gap(px(2.0))
                    .items_center()
                    .child(
                        IconButton::new("orch-zoom-out", IconName::Minus, "Zoom out").on_click(
                            cx.listener(|this, _, _, cx| {
                                let anim_id = this.orch.step_zoom(-0.14);
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div()
                            .px(px(4.0))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.orch.zoom_label.clone()),
                    )
                    .child(
                        IconButton::new("orch-zoom-in", IconName::Plus, "Zoom in").on_click(
                            cx.listener(|this, _, _, cx| {
                                let anim_id = this.orch.step_zoom(0.14);
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                IconButton::new(
                    "orch-align",
                    IconName::LayoutDashboard,
                    "Auto-align & reset camera",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let anim_id = this.orch.auto_align();
                    this.run_camera_anim(anim_id, cx);
                    cx.notify();
                })),
            )
            .child(
                IconButton::new(
                    "orch-artifacts-toggle",
                    IconName::FileText,
                    "Toggle Artifacts & Generative UI",
                )
                .selected(self.show_artifacts)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_artifacts = !this.show_artifacts;
                    if this.show_artifacts {
                        this.refresh_artifacts(cx);
                    } else {
                        cx.notify();
                    }
                })),
            )
            .into_any_element()
    }
}

impl Render for OrchestratorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();

        if self.snapshot.project_cwd.is_none() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .p(px(24.0))
                .bg(theme.background)
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(28.0))
                        .text_color(theme.muted_foreground),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Onboard a project to view Command Map"),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_sm()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child("The 2.5D Command Map visualizes your project's AI domains and Coordinator clusters."),
                )
                .child(
                    Button::new("orch-onboard-proj")
                        .small()
                        .primary()
                        .label("Onboard a project")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(OrchestratorEvent::OpenProjectOnboarding);
                        })),
                )
                .into_any_element();
        }

        let scale = self.orch.cam_scale;
        let s = scale.clamp(0.65, 1.35);
        let overlay_w = 136.0 * s.clamp(0.82, 1.28);
        let overlay_h = 104.0 * s.clamp(0.82, 1.28);
        let pulse_t = self.orch.pulse_phase;
        let hov_t = self.orch.hover_progress;

        let (dx, dy) = self
            .orch
            .world_to_screen(self.orch.root_x, self.orch.root_y);
        let root_visible = self.orch.is_visible(dx, dy, 120.0);
        let root_dimmed = self.orch.expanded_cluster.is_some();
        let root_hov = self.orch.hovered == Some(HoveredUnit::Orchestrator);

        let has_orch_svg = self.snapshot.custom_svg_paths.orchestrator.is_some();
        let has_coord_svg = self.snapshot.custom_svg_paths.coordinator.is_some();

        let sprite_normal = self.orch.sprites.normal.clone();
        let sprite_selected = self.orch.sprites.selected.clone();
        let sprite_dimmed = self.orch.sprites.dimmed.clone();

        let mut cmd_edges = Vec::with_capacity(self.orch.clusters.len());
        let mut cmd_diamonds = Vec::with_capacity(self.orch.clusters.len());
        let mut visible_cmds = Vec::with_capacity(self.orch.clusters.len());

        for (c_idx, c) in self.orch.clusters.iter().enumerate() {
            let is_exp = self.orch.expanded_cluster == Some(c_idx);
            let is_active = self.is_cluster_active(c_idx) || is_exp;
            if !is_active && !self.show_inactive {
                continue;
            }
            let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
            let dimmed = !is_active || (self.orch.expanded_cluster.is_some() && !is_exp);
            let is_hov = self.orch.hovered == Some(HoveredUnit::Coordinator(c_idx));
            cmd_edges.push((dx, dy, cx_s, cy_s, c.accent, dimmed, is_active));
            if self.orch.is_visible(cx_s, cy_s, 140.0) {
                cmd_diamonds.push((cx_s, cy_s, is_exp, dimmed, is_hov));
                visible_cmds.push((c_idx, dimmed));
            }
        }

        let expanded_cluster = self
            .orch
            .expanded_cluster
            .and_then(|idx| self.orch.clusters.get(idx).cloned().map(|c| (idx, c)));

        let contract_edges: Vec<(f32, f32, f32, f32)> = self
            .snapshot
            .contracts
            .iter()
            .filter(|c| matches!(c.status.as_str(), "pending" | "proposed"))
            .filter_map(|c| {
                let src = self.orch.clusters.iter().find(|cl| {
                    cl.name
                        .to_string()
                        .eq_ignore_ascii_case(&c.source_coordinator)
                })?;
                let dst = self.orch.clusters.iter().find(|cl| {
                    cl.name
                        .to_string()
                        .eq_ignore_ascii_case(&c.target_coordinator)
                })?;
                let (x1, y1) = self.orch.world_to_screen(src.x, src.y);
                let (x2, y2) = self.orch.world_to_screen(dst.x, dst.y);
                Some((x1, y1, x2, y2))
            })
            .collect();

        let project_cwd = self.snapshot.project_cwd.clone();
        let top_denial = self.snapshot.sandbox_denials.first().cloned();
        let status_banner = self.status_banner.clone();

        let this_entity = cx.entity().clone();
        let canvas_pane = div()
            .id("orchestrator-canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme.background)
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.orch.cancel_anim();
                    this.orch.drag = Some(DragMode::Pan {
                        start_x: ev.position.x.into(),
                        start_y: ev.position.y.into(),
                        orig_cam_x: this.orch.cam_x,
                        orig_cam_y: this.orch.cam_y,
                        moved: false,
                    });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some(drag) = this.orch.drag else {
                    return;
                };
                let mx: f32 = ev.position.x.into();
                let my: f32 = ev.position.y.into();
                let mut updated = drag;
                match &mut updated {
                    DragMode::Pan {
                        start_x,
                        start_y,
                        orig_cam_x,
                        orig_cam_y,
                        moved,
                    } => {
                        let ddx = mx - *start_x;
                        let ddy = my - *start_y;
                        if ddx.abs() > 3.0 || ddy.abs() > 3.0 {
                            *moved = true;
                        }
                        this.orch.cam_x = *orig_cam_x + ddx;
                        this.orch.cam_y = *orig_cam_y + ddy;
                    }
                    DragMode::Orchestrator {
                        start_x,
                        start_y,
                        orig_x,
                        orig_y,
                        moved,
                    } => {
                        let ddx = (mx - *start_x) / this.orch.cam_scale;
                        let ddy = (my - *start_y) / this.orch.cam_scale;
                        if ddx.abs() > 3.0 || ddy.abs() > 3.0 {
                            *moved = true;
                        }
                        this.orch.root_x = *orig_x + ddx;
                        this.orch.root_y = *orig_y + ddy;
                    }
                    DragMode::Coordinator {
                        idx,
                        start_x,
                        start_y,
                        orig_x,
                        orig_y,
                        moved,
                    } => {
                        let ddx = (mx - *start_x) / this.orch.cam_scale;
                        let ddy = (my - *start_y) / this.orch.cam_scale;
                        if ddx.abs() > 3.0 || ddy.abs() > 3.0 {
                            *moved = true;
                        }
                        if let Some(c) = this.orch.clusters.get_mut(*idx) {
                            c.x = *orig_x + ddx;
                            c.y = *orig_y + ddy;
                        }
                    }
                }
                this.orch.drag = Some(updated);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(DragMode::Pan { moved: false, .. }) = this.orch.drag
                        && this.orch.expanded_cluster.is_some()
                    {
                        this.orch.expanded_cluster = None;
                        let anim_id = this.orch.reset_camera();
                        this.run_camera_anim(anim_id, cx);
                    }
                    this.orch.drag = None;
                }),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let (dx, dy): (f32, f32) = match ev.delta {
                    ScrollDelta::Lines(pt) => (pt.x * 24.0, pt.y * 24.0),
                    ScrollDelta::Pixels(pt) => (pt.x.into(), pt.y.into()),
                    ScrollDelta::Pages(pt) => (pt.x * 120.0, pt.y * 120.0),
                };
                if ev.modifiers.platform || ev.modifiers.control {
                    if dy.abs() > 0.1 {
                        let anim_id = this.orch.step_zoom(if dy > 0.0 { 0.08 } else { -0.08 });
                        this.run_camera_anim(anim_id, cx);
                        cx.notify();
                    }
                } else if dx.abs() > 0.1 || dy.abs() > 0.1 {
                    this.orch.cancel_anim();
                    this.orch.cam_x += dx;
                    this.orch.cam_y += dy;
                    cx.notify();
                }
            }))
            .child(IsoGridCanvas {
                cam_x: self.orch.cam_x,
                cam_y: self.orch.cam_y,
                cam_scale: self.orch.cam_scale,
            })
            .child(
                canvas(
                    move |bounds, _win, cx| {
                        let w: f32 = bounds.size.width.into();
                        let h: f32 = bounds.size.height.into();
                        if w > 1.0 && h > 1.0 {
                            this_entity.update(cx, |view, _| {
                                view.orch.canvas_w = w;
                                view.orch.canvas_h = h;
                            });
                        }
                        bounds
                    },
                    move |bounds, _, window, _cx| {
                        let ox: f32 = bounds.origin.x.into();
                        let oy: f32 = bounds.origin.y.into();

                        for (idx_e, (x1, y1, x2, y2, accent, dimmed, is_active)) in
                            cmd_edges.iter().enumerate()
                        {
                            let mut pb = PathBuilder::stroke(if *dimmed { px(1.0) } else { px(1.6) });
                            let sx = ox + *x1;
                            let sy = oy + *y1;
                            let ex = ox + *x2;
                            let ey = oy + *y2;
                            pb.move_to(point(px(sx), px(sy)));
                            pb.line_to(point(px(ex), px(ey)));
                            if let Ok(path) = pb.build() {
                                let col: Hsla = if *dimmed {
                                    hsla(0.0, 0.0, 1.0, 0.06)
                                } else {
                                    let mut h: Hsla = (*accent).into();
                                    h.a = 0.45;
                                    h
                                };
                                window.paint_path(path, col);
                            }

                            // Ping-pong particle animation only on active, non-dimmed coordinators
                            if *is_active && !*dimmed {
                                let t_dn = (pulse_t + (idx_e as f32) * 0.19) % 1.0;
                                let px_dn = sx + (ex - sx) * t_dn;
                                let py_dn = sy + (ey - sy) * t_dn;
                                let mut glow: Hsla = (*accent).into();
                                glow.a = 0.92;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(px_dn - 3.0), px(py_dn - 3.0)),
                                        size(px(6.0), px(6.0)),
                                    ),
                                    glow,
                                ));

                                let t_up = 1.0 - ((pulse_t + 0.5 + (idx_e as f32) * 0.19) % 1.0);
                                let px_up = sx + (ex - sx) * t_up;
                                let py_up = sy + (ey - sy) * t_up;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(px_up - 2.5), px(py_up - 2.5)),
                                        size(px(5.0), px(5.0)),
                                    ),
                                    hsla(0.13, 0.95, 0.78, 0.88),
                                ));
                            }
                        }

                        // Cross-coordinator DependencyContract dashed pulses (#8)
                        for (idx_c, (x1, y1, x2, y2)) in contract_edges.iter().enumerate() {
                            let sx = ox + *x1;
                            let sy = oy + *y1;
                            let ex = ox + *x2;
                            let ey = oy + *y2;
                            let mut pb = PathBuilder::stroke(px(1.8)).dash_array(&[px(6.0), px(4.0)]);
                            pb.move_to(point(px(sx), px(sy)));
                            pb.line_to(point(px(ex), px(ey)));
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, hsla(0.11, 0.95, 0.62, 0.75));
                            }
                            let t = (pulse_t * 1.4 + (idx_c as f32) * 0.27) % 1.0;
                            let px_c = sx + (ex - sx) * t;
                            let py_c = sy + (ey - sy) * t;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(px_c - 3.5), px(py_c - 3.5)),
                                    size(px(7.0), px(7.0)),
                                ),
                                hsla(0.11, 0.95, 0.68, 0.95),
                            ));
                        }

                        let stamp_plate = |window: &mut Window,
                                           cx_p: f32,
                                           cy_p: f32,
                                           w_p: f32,
                                           h_p: f32,
                                           sprite: &std::sync::Arc<RenderImage>| {
                            let b = Bounds::new(
                                point(px(cx_p - w_p * 0.5), px(cy_p - h_p * 0.42)),
                                size(px(w_p), px(h_p)),
                            );
                            let _ = window.paint_image(
                                b,
                                b,
                                Corners::default(),
                                sprite.clone(),
                                0,
                                false,
                            );
                        };

                        if root_visible && !has_orch_svg {
                            let d_mul = if root_hov { 1.0 + 0.09 * hov_t } else { 1.0 };
                            let sp = if root_dimmed {
                                &sprite_dimmed
                            } else if root_hov {
                                &sprite_selected
                            } else {
                                &sprite_normal
                            };
                            stamp_plate(
                                window,
                                ox + dx,
                                oy + dy,
                                162.0 * s * d_mul,
                                106.0 * s * d_mul,
                                sp,
                            );
                        }

                        if !has_coord_svg {
                            for (cx_s, cy_s, is_exp, dimmed, is_hov) in &cmd_diamonds {
                                let mul = if *is_hov { 1.0 + 0.09 * hov_t } else { 1.0 };
                                let sp = if *dimmed {
                                    &sprite_dimmed
                                } else if *is_exp || *is_hov {
                                    &sprite_selected
                                } else {
                                    &sprite_normal
                                };
                                stamp_plate(
                                    window,
                                    ox + *cx_s,
                                    oy + *cy_s,
                                    148.0 * s * mul,
                                    97.0 * s * mul,
                                    sp,
                                );
                            }
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .when(root_visible, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(dx - overlay_w * 0.5))
                        .top(px(dy - overlay_h * 0.58))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.orch.drag = Some(DragMode::Orchestrator {
                                    start_x: ev.position.x.into(),
                                    start_y: ev.position.y.into(),
                                    orig_x: this.orch.root_x,
                                    orig_y: this.orch.root_y,
                                    moved: false,
                                });
                            }),
                        )
                        .child(
                            render_iso_plate(
                                "iso-orchestrator",
                                self.snapshot.role_names.orchestrator.clone(),
                                self.snapshot.project_name.clone(),
                                self.orch.root_avatar,
                                rgb(0xfbbf24),
                                root_dimmed,
                                scale * if root_hov { 1.0 + 0.08 * hov_t } else { 1.0 },
                                self.snapshot.custom_svg_paths.orchestrator.as_deref(),
                            )
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                this.orch.hovered = if *hovered {
                                    Some(HoveredUnit::Orchestrator)
                                } else if this.orch.hovered == Some(HoveredUnit::Orchestrator) {
                                    None
                                } else {
                                    this.orch.hovered
                                };
                                cx.notify();
                            })),
                        ),
                )
            })
            .children(visible_cmds.into_iter().map(|(c_idx, dimmed)| {
                let c = &self.orch.clusters[c_idx];
                let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
                let is_hov = self.orch.hovered == Some(HoveredUnit::Coordinator(c_idx));
                let orig_x = c.x;
                let orig_y = c.y;

                div()
                    .absolute()
                    .left(px(cx_s - overlay_w * 0.5))
                    .top(px(cy_s - overlay_h * 0.58))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.orch.drag = Some(DragMode::Coordinator {
                                idx: c_idx,
                                start_x: ev.position.x.into(),
                                start_y: ev.position.y.into(),
                                orig_x,
                                orig_y,
                                moved: false,
                            });
                        }),
                    )
                    .child(
                        render_iso_plate(
                            ("iso-cmd", c_idx),
                            c.name.clone(),
                            c.count_badge.clone(),
                            c.avatar,
                            c.accent,
                            dimmed,
                            scale * if is_hov { 1.0 + 0.08 * hov_t } else { 1.0 },
                            self.snapshot.custom_svg_paths.coordinator.as_deref(),
                        )
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            this.orch.hovered = if *hovered {
                                Some(HoveredUnit::Coordinator(c_idx))
                            } else if this.orch.hovered == Some(HoveredUnit::Coordinator(c_idx)) {
                                None
                            } else {
                                this.orch.hovered
                            };
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let was_dragged = matches!(
                                this.orch.drag,
                                Some(DragMode::Coordinator { moved: true, .. })
                            );
                            if !was_dragged {
                                this.focus_cluster(c_idx, cx);
                            }
                        })),
                    )
            }))
            .when_some(top_denial, |root, denial| {
                let cwd_for_lease = project_cwd.clone();
                let denial_id = denial.denial_id.clone();
                let worker_id = denial.worker_id.clone();
                let blocked_path = denial.blocked_path.clone();
                root.child(
                    div()
                        .absolute()
                        .top(px(14.0))
                        .left(px(14.0))
                        .max_w(px(420.0))
                        .child(
                            SquircleCard::new()
                                .padding(px(12.0))
                                .child(
                                    v_flex()
                                        .gap(px(6.0))
                                        .child(
                                            h_flex()
                                                .gap(px(6.0))
                                                .items_center()
                                                .child(
                                                    Icon::new(IconName::ShieldAlert)
                                                        .size(px(14.0))
                                                        .text_color(theme.danger_foreground),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.danger_foreground)
                                                        .child(format!(
                                                            "Sandbox Blocked ({}) · {}",
                                                            denial.domain, denial.worker_id
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(format!(
                                                    "{} — {}",
                                                    denial.blocked_path, denial.reason
                                                )),
                                        )
                                        .child(
                                            Button::new("orch-grant-lease")
                                                .small()
                                                .primary()
                                                .label("Grant Temporary Lease")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(cwd) = &cwd_for_lease {
                                                        match approve_temp_lease(
                                                            cwd,
                                                            &denial_id,
                                                            &worker_id,
                                                            &blocked_path,
                                                        ) {
                                                            Ok(id) => {
                                                                this.status_banner = Some((
                                                                    true,
                                                                    format!(
                                                                        "Granted lease {id} for {blocked_path}"
                                                                    ),
                                                                ));
                                                            }
                                                            Err(e) => {
                                                                this.status_banner =
                                                                    Some((false, e));
                                                            }
                                                        }
                                                        this.refresh_snapshot(cx);
                                                    }
                                                })),
                                        ),
                                ),
                        ),
                )
            })
            .when_some(status_banner, |root, (ok, msg)| {
                root.child(
                    div()
                        .absolute()
                        .bottom(px(14.0))
                        .left(px(204.0))
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(radius::CONTROL)
                        .bg(if ok {
                            theme.success
                        } else {
                            theme.danger
                        })
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(if ok {
                            theme.success_foreground
                        } else {
                            theme.danger_foreground
                        })
                        .child(msg),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(14.0))
                    .bottom(px(14.0))
                    .child(render_minimap(&self.orch)),
            )
            .when_some(expanded_cluster, |root, (c_idx, cluster)| {
                let domain_name = cluster.name.to_string();
                let safe_dom: String = domain_name
                    .to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect();
                let wt = self
                    .snapshot
                    .worktrees
                    .iter()
                    .find(|w| w.domain.eq_ignore_ascii_case(&safe_dom) || w.domain.eq_ignore_ascii_case(&domain_name))
                    .cloned();
                let domain_contracts: Vec<_> = self
                    .snapshot
                    .contracts
                    .iter()
                    .filter(|c| {
                        (c.source_coordinator.eq_ignore_ascii_case(&domain_name)
                            || c.target_coordinator.eq_ignore_ascii_case(&domain_name))
                            && matches!(c.status.as_str(), "pending" | "proposed")
                    })
                    .cloned()
                    .collect();
                let cwd_card = project_cwd.clone();
                root.child(
                    div()
                        .absolute()
                        .right(px(14.0))
                        .bottom(px(14.0))
                        .w(px(330.0))
                        .child(
                            SquircleCard::new()
                                .padding(px(14.0))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .justify_between()
                                        .pb(px(8.0))
                                        .child(
                                            v_flex()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(cluster.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child(cluster.count_badge.clone()),
                                                ),
                                        )
                                        .child(
                                            IconButton::new(
                                                "orch-close-card",
                                                IconName::Close,
                                                "Reset selection",
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if this.orch.expanded_cluster == Some(c_idx) {
                                                    this.orch.expanded_cluster = None;
                                                    let anim_id = this.orch.reset_camera();
                                                    this.run_camera_anim(anim_id, cx);
                                                    cx.notify();
                                                }
                                            })),
                                        ),
                                )
                                .when(!cluster.paths.is_empty(), |card| {
                                    card.child(
                                        v_flex()
                                            .gap(px(4.0))
                                            .pb(px(10.0))
                                            .children(cluster.paths.iter().take(4).map(|p| {
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(p.clone())
                                            })),
                                    )
                                })
                                .child({
                                    let cwd_wt = cwd_card.clone();
                                    let dom_wt = domain_name.clone();
                                    match wt {
                                        Some(wt_info) => v_flex()
                                            .gap(px(6.0))
                                            .pb(px(10.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!(
                                                        "Worktree: {} (↑{} ↓{} · {} dirty)",
                                                        wt_info.branch,
                                                        wt_info.ahead,
                                                        wt_info.behind,
                                                        wt_info.dirty_files
                                                    )),
                                            )
                                            .child({
                                                let cwd_r = cwd_wt.clone();
                                                let cwd_m = cwd_wt.clone();
                                                let cwd_c = cwd_wt.clone();
                                                let p_r = wt_info.path.clone();
                                                let b_m = wt_info.branch.clone();
                                                let p_c = wt_info.path.clone();
                                                let b_c = wt_info.branch.clone();
                                                h_flex()
                                                    .gap(px(6.0))
                                                    .child(
                                                        Button::new("wt-rebase")
                                                            .xsmall()
                                                            .outline()
                                                            .label("Rebase")
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                if let Some(cwd) = &cwd_r {
                                                                    this.status_banner = Some(
                                                                        match rebase_domain_worktree(cwd, &p_r) {
                                                                            Ok(()) => (true, "Worktree rebased onto HEAD".into()),
                                                                            Err(e) => (false, e),
                                                                        },
                                                                    );
                                                                    this.refresh_snapshot(cx);
                                                                }
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("wt-merge")
                                                            .xsmall()
                                                            .outline()
                                                            .label("Merge")
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                if let Some(cwd) = &cwd_m {
                                                                    this.status_banner = Some(
                                                                        match merge_domain_worktree(cwd, &b_m) {
                                                                            Ok(r) if r.clean => (true, "Merged cleanly into target branch".into()),
                                                                            Ok(r) => (false, format!("Conflict in {}", r.conflicting_files.join(", "))),
                                                                            Err(e) => (false, e),
                                                                        },
                                                                    );
                                                                    this.refresh_snapshot(cx);
                                                                }
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("wt-cleanup")
                                                            .xsmall()
                                                            .ghost()
                                                            .label("Clean Up")
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                if let Some(cwd) = &cwd_c {
                                                                    this.status_banner = Some(
                                                                        match cleanup_domain_worktree(cwd, &p_c, &b_c) {
                                                                            Ok(()) => (true, "Worktree removed".into()),
                                                                            Err(e) => (false, e),
                                                                        },
                                                                    );
                                                                    this.refresh_snapshot(cx);
                                                                }
                                                            })),
                                                    )
                                            })
                                            .into_any_element(),
                                        None => div()
                                            .pb(px(10.0))
                                            .child(
                                                Button::new("wt-create")
                                                    .xsmall()
                                                    .outline()
                                                    .icon(IconName::GitBranch)
                                                    .label("Bind Isolated Worktree")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(cwd) = &cwd_wt {
                                                            this.status_banner = Some(
                                                                match create_domain_worktree(cwd, &dom_wt) {
                                                                    Ok(p) => (true, format!("Bound worktree {}", p.display())),
                                                                    Err(e) => (false, e),
                                                                },
                                                            );
                                                            this.refresh_snapshot(cx);
                                                        }
                                                    })),
                                            )
                                            .into_any_element(),
                                    }
                                })
                                .when(!domain_contracts.is_empty(), |card| {
                                    card.child(
                                        v_flex()
                                            .gap(px(6.0))
                                            .pb(px(10.0))
                                            .children(domain_contracts.into_iter().enumerate().map(|(ix, c)| {
                                                let cwd_a = cwd_card.clone();
                                                let cwd_r = cwd_card.clone();
                                                let id_a = c.contract_id.clone();
                                                let id_r = c.contract_id.clone();
                                                v_flex()
                                                    .gap(px(4.0))
                                                    .p(px(8.0))
                                                    .rounded(radius::CONTROL)
                                                    .bg(theme.secondary)
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .child(format!(
                                                                "Contract: {} → {} ({})",
                                                                c.source_coordinator,
                                                                c.target_coordinator,
                                                                c.status
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .child(c.requested_interface),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .gap(px(6.0))
                                                            .child(
                                                                Button::new(("contract-approve", ix))
                                                                    .xsmall()
                                                                    .primary()
                                                                    .label("Approve")
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        if let Some(cwd) = &cwd_a {
                                                                            let _ = set_contract_approval(cwd, &id_a, true);
                                                                            this.refresh_snapshot(cx);
                                                                        }
                                                                    })),
                                                            )
                                                            .child(
                                                                Button::new(("contract-reject", ix))
                                                                    .xsmall()
                                                                    .outline()
                                                                    .label("Reject")
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        if let Some(cwd) = &cwd_r {
                                                                            let _ = set_contract_approval(cwd, &id_r, false);
                                                                            this.refresh_snapshot(cx);
                                                                        }
                                                                    })),
                                                            ),
                                                    )
                                            })),
                                    )
                                })
                                .child(
                                    h_flex()
                                        .gap(px(8.0))
                                        .child(
                                            Button::new("orch-open-chat")
                                                .small()
                                                .primary()
                                                .icon(IconName::MessageSquare)
                                                .label("Open Chat")
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(OrchestratorEvent::OpenDomainChat {
                                                        domain_name: domain_name.clone(),
                                                    });
                                                })),
                                        )
                                        .child(
                                            Button::new("orch-open-ide")
                                                .small()
                                                .outline()
                                                .icon(IconName::Code)
                                                .label("Open IDE")
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    cx.emit(OrchestratorEvent::OpenIde);
                                                })),
                                        )
                                        .child(
                                            IconButton::new(
                                                "orch-card-artifacts",
                                                IconName::FileText,
                                                "Open Artifacts Viewer",
                                            )
                                            .selected(self.show_artifacts)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_artifacts = true;
                                                this.refresh_artifacts(cx);
                                            })),
                                        ),
                                ),
                        ),
                )
            });

        h_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(canvas_pane)
            .when(self.show_artifacts, |row| {
                row.child(render_artifacts_drawer(self, window, cx))
            })
            .into_any_element()
    }
}
