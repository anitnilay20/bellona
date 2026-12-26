//! The map's flat layers: project pills, coordinators and workers.

use super::*;
use crate::command_center::Who;
use crate::command_center::bubbles::Rect;
use bellona_components::DesignButton as _;

impl CommandCenter {
    /// The flat map's layers, back to front.
    pub(super) fn flat_layers(
        &mut self,
        s: &Snapshot,
        l: &MapLayout,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let full_iso = gates.levels && theme.is_dark();
        let sprites = if full_iso {
            Some(
                self.map
                    .sprites
                    .get_or_insert_with(|| Rc::new(PlateSprites::bake()))
                    .clone(),
            )
        } else {
            None
        };
        let cam = self.map.camera(l);
        let zoom = cam.zoom;
        let size = self.map.size.clone();

        // Lines in pixels, drawn under the nodes.
        let lines: Vec<Segment> = derive::map_lines(s, now)
            .iter()
            .filter_map(|line| {
                let a = cam.at(l.point(&line.from)?);
                let b = cam.at(l.point(&line.to)?);
                let c = line_color(&line.color(), theme).opacity(line.opacity());
                Some((a, b, c, line.dash()))
            })
            .collect();
        // Full (Dark): each coordinator stands on the baked iso sprite, a pedestal under its
        // node. Project plates stay flat: they hold several nodes, the sprite one.
        let pedestals: Vec<(Bounds<Pixels>, bool)> = if sprites.is_some() {
            l.coordinators
                .iter()
                .filter_map(|(id, p)| {
                    let c = s.coordinator(id)?;
                    let paused = s.project(&c.project).is_some_and(|p| p.paused);
                    let (x, y) = cam.at(*p);
                    let (w, h) = (PEDESTAL.0, PEDESTAL.1);
                    Some((
                        Bounds::new(
                            point(px(x - w / 2.0), px(y + 10.0 - h * 0.42)),
                            gpui_kit::size(px(w), px(h)),
                        ),
                        paused,
                    ))
                })
                .collect()
        } else {
            Vec::new()
        };
        // Dashed lines flow toward the orchestrator, one dash period every 2.8 s; solid
        // dispatch lines never move. Not while paused or in the background.
        let flow = bellona_components::motion::allowed(cx)
            && self.left_at.is_none()
            && s.workspace.paused.is_none()
            && lines.iter().any(|l| l.3.is_some());
        let paint = if flow {
            div()
                .absolute()
                .inset_0()
                .size_full()
                .with_animation(
                    "map-dash-flow",
                    Animation::new(Duration::from_millis(2800)).repeat(),
                    move |el, d| {
                        el.child(lines_canvas(
                            lines.clone(),
                            pedestals.clone(),
                            sprites.clone(),
                            size.clone(),
                            d,
                        ))
                    },
                )
                .into_any_element()
        } else {
            lines_canvas(lines, pedestals, sprites, size, 0.0).into_any_element()
        };

        // The open drawer's Mate is the selected node.
        let selected = self
            .drawer
            .as_ref()
            .and_then(|d| d.who.mate().map(str::to_string));
        let focus = self.map.focus.clone();
        // Where each piece stands, for bubbles, plan tags and the spotlight.
        self.map.anchors.clear();
        let node = layout::NODE_SIZE;
        for (id, p) in &l.coordinators {
            let (x, y) = cam.at(*p);
            self.map.anchors.insert(
                id.clone(),
                Anchor {
                    piece: Rect::new(x - node / 2.0, y - node / 2.0, node, node),
                    ground: (x, y),
                    ring: (node * 0.75, node * 0.75),
                },
            );
        }
        {
            let (ox, oy) = cam.at(layout::Point::default());
            let o = layout::ORCHESTRATOR_SIZE;
            self.map.anchors.insert(
                "orchestrator".into(),
                Anchor {
                    piece: Rect::new(ox - o / 2.0, oy - o / 2.0, o, o),
                    ground: (ox, oy),
                    ring: (o * 0.7, o * 0.7),
                },
            );
        }
        let this = cx.entity().downgrade();
        let show_units = zoom > 0.6;
        let show_slugs = zoom >= 1.4;

        let several = l.plates.len() > 1;
        let plates = l.plates.iter().filter_map(|p| {
            let project = s.project(&p.project)?;
            let (x, y) = cam.at(p.center);
            let (w, h) = (p.w * zoom, p.h * zoom);
            Some(
                div()
                    .absolute()
                    .left(px(x - w / 2.0))
                    .top(px(y - h / 2.0))
                    .w(px(w))
                    .h(px(h + 40.0))
                    .when(project.paused, |el| el.opacity(0.5))
                    .child(
                        div()
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(16.0 * zoom.max(0.6)))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted.opacity(if full_iso { 0.2 } else { 0.35 }))
                            .when(project.linked, |el| el.border_dashed()),
                    )
                    // One project: its name is the pill at the bottom instead.
                    .when(several, |el| {
                        el.child(
                            h_flex()
                                .w(px(w))
                                .pt_1()
                                .gap_1()
                                .justify_center()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(project.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(project.stack.clone()),
                                )
                                .when(project.linked, |el| {
                                    el.child(pill("linked", Token::MutedForeground, theme))
                                })
                                .when(project.paused, |el| {
                                    el.child(pill("paused", Token::MutedForeground, theme))
                                }),
                        )
                    }),
            )
        });

        let drop_in = bellona_components::motion::allowed(cx);
        let nodes = l
            .coordinators
            .iter()
            .enumerate()
            .filter_map(|(ix, (id, p))| {
                let c = s.coordinator(id)?;
                let (x, y) = cam.at(*p);
                let rest_top = y - layout::NODE_SIZE / 2.0;
                let on_click = {
                    let this = this.clone();
                    let id = id.clone();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            this.toggle_drawer(Who::Mate(id.clone()), window, cx)
                        });
                    })
                };
                let offsets = layout::unit_offsets(c.workers.len());
                Some(
                    div()
                        .absolute()
                        .left(px(x - 110.0))
                        .top(px(y - layout::NODE_SIZE / 2.0))
                        .w(px(220.0))
                        .child(
                            v_flex().items_center().child(
                                CoordinatorNode::new(s, c, now, gates)
                                    .when(zoom < 0.9, |node| {
                                        node.label(format!(
                                            "{} · {}",
                                            orchestrator_core::coordinators::display_name(c),
                                            c.workers.len()
                                        ))
                                    })
                                    .selected(selected.as_deref() == Some(id.as_str()))
                                    .label_gap(px(if show_units {
                                        if c.workers.len() > 6 { 30.0 } else { 23.0 }
                                    } else {
                                        4.0
                                    }))
                                    .on_click(on_click),
                            ),
                        )
                        .when(show_units, |el| {
                            el.children(c.workers.iter().zip(offsets).map(|(w, off)| {
                                let ux = 110.0 + off.x - layout::UNIT_SIZE / 2.0;
                                let uy = layout::NODE_SIZE / 2.0 + off.y - layout::UNIT_SIZE / 2.0;
                                div()
                                    .absolute()
                                    .left(px(ux))
                                    .top(px(uy))
                                    .child(WorkerUnit::new(s, c, w))
                                    .when(show_slugs, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top(px(11.))
                                                .left(px(-30.))
                                                .w(px(70.))
                                                .text_center()
                                                .text_size(px(9.))
                                                .font_family(theme.mono_font_family.clone())
                                                .text_color(theme.muted_foreground)
                                                .child(w.slug.clone()),
                                        )
                                    })
                            }))
                        })
                        // The map shown: pieces drop 14 px into place with a 1.5 px settle,
                        // 560 ms, coordinators 60 ms apart in list order.
                        .map(|el| {
                            if !drop_in {
                                return dim(el, id, &focus, cx);
                            }
                            let delay = 60.0 * ix.min(12) as f32;
                            let total = 560.0 + delay;
                            let lead = delay / total;
                            el.with_animation(
                                SharedString::from(format!("map-drop-{id}")),
                                Animation::new(Duration::from_millis(total as u64)),
                                move |el, d| {
                                    let p = ((d - lead) / (1.0 - lead)).clamp(0.0, 1.0);
                                    let e = bellona_components::motion::e_out(p);
                                    let settle = if p > 0.7 {
                                        1.5 * ((p - 0.7) / 0.3 * std::f32::consts::PI).sin()
                                    } else {
                                        0.0
                                    };
                                    el.top(px(rest_top - 14.0 * (1.0 - e) + settle))
                                        .opacity((p * 2.0).min(1.0))
                                },
                            )
                            .into_any_element()
                        }),
                )
            });

        let (ox, oy) = cam.at(layout::Point::default());
        let (dx, dy) = cam.at(l.dispatcher);
        let routing = derive::dispatcher_routing(s) > 0;
        let workspace = s.workspace.name.clone();
        let orchestrator = div()
            .absolute()
            .left(px(ox - 110.0))
            .top(px(oy - layout::ORCHESTRATOR_SIZE / 2.0))
            .w(px(220.0))
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("flat-orchestrator")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_drawer(Who::Captain, window, cx)
                            }))
                            .size(px(layout::ORCHESTRATOR_SIZE))
                            .rounded_full()
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .text_size(px(22.))
                            .text_color(theme.foreground)
                            .child(match crate::logo(cx) {
                                Some(logo) => img(logo)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                None => "✦".into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.))
                            .rounded(px(8.))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .whitespace_nowrap()
                            .child(format!("{} {workspace}", crate::words::words().captain)),
                    ),
            );
        let dispatcher = div()
            .id("dispatcher")
            .absolute()
            .left(px(dx - layout::DISPATCHER_SIZE / 2.0))
            .top(px(dy - layout::DISPATCHER_SIZE / 2.0))
            .size(px(layout::DISPATCHER_SIZE))
            .rounded_full()
            .bg(theme.popover)
            .border_1()
            .border_color(if routing {
                theme.foreground
            } else {
                theme.border
            })
            .cursor_pointer()
            .tooltip(tip(if routing {
                "Dispatcher · routing: click to see what it's routing"
            } else {
                "Dispatcher · idle"
            }))
            .pressable()
            .on_click(cx.listener(|this, _, _, cx| this.open_dispatcher(cx)));

        let mut layers = vec![
            IsoGridCanvas {
                cam_x: cam.origin.0,
                cam_y: cam.origin.1,
                cam_scale: zoom,
            }
            .into_any_element(),
        ];
        layers.extend(plates.map(IntoElement::into_any_element));
        layers.push(paint);
        layers.push(orchestrator.into_any_element());
        layers.push(dispatcher.into_any_element());
        layers.extend(nodes);
        layers
    }

    /// With one project on the map: `📁 name · k coordinators  +` at the bottom centre,
    /// just above the dock (several projects keep their names on their tiles).
    pub(super) fn project_pill(
        &self,
        s: &Snapshot,
        l: &MapLayout,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let [plate] = l.plates.as_slice() else {
            return None;
        };
        let project = s.project(&plate.project)?;
        let coordinators = s
            .coordinators
            .iter()
            .filter(|c| c.project == project.id)
            .count();
        let pid = project.id.clone();
        Some(
            h_flex()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(self.map.bottom + 6.0))
                .justify_center()
                .child(
                    h_flex()
                        .h(px(26.))
                        .pl_2()
                        .pr_0p5()
                        .gap_1p5()
                        .items_center()
                        .rounded(px(8.))
                        .bg(theme.popover.opacity(0.94))
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .whitespace_nowrap()
                        .when(project.paused, |el| el.opacity(0.6))
                        .child(
                            Icon::new(IconName::Folder)
                                .xsmall()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(project.name.clone()),
                        )
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!("· {}", project.names.n_mates(coordinators))),
                        )
                        .when(project.linked, |el| {
                            el.child(pill("linked", Token::MutedForeground, theme))
                        })
                        .when(project.paused, |el| {
                            el.child(pill("paused", Token::MutedForeground, theme))
                        })
                        .when(!project.linked, |el| {
                            el.child(
                                Button::new("project-pill-new")
                                    .icon_sm()
                                    .dim()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip(format!(
                                        "New {} in {}",
                                        project.names.mate, project.name
                                    ))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.new_coordinator(&pid, window, cx)
                                    })),
                            )
                        }),
                ),
        )
    }
}
