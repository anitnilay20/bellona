//! The title bar's workspace controls: pause, stop new dispatches, resume, the ⋯
//! menu, and the fixture simulation.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    // ------------------------------------------------------------------ actions

    pub(super) fn pause_all(&mut self, _: &PauseAll, _: &mut Window, cx: &mut Context<Self>) {
        self.run(cx, |rt| rt.pause(PauseScope::Workspace(PauseMode::All)));
    }

    pub(super) fn stop_new_dispatches(
        &mut self,
        _: &StopNewDispatches,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run(cx, |rt| {
            rt.pause(PauseScope::Workspace(PauseMode::Dispatch))
        });
    }

    pub(super) fn resume(&mut self, _: &Resume, _: &mut Window, cx: &mut Context<Self>) {
        let mode = Self::store(cx)
            .and_then(|s| s.read().workspace.paused)
            .unwrap_or(PauseMode::All);
        self.run(cx, |rt| rt.resume(PauseScope::Workspace(mode)));
    }

    // ------------------------------------------------------------------- render

    /// The top bar's controls, right to left: the controls menu (map switches and zoom,
    /// sound, pausing), Resume while paused (so the state shows), then Simulate with the
    /// scenario picker (fixtures). The links (Map, Board, Needs you, recap, rules) are the
    /// host's sidebar's ([`Self::home_links`]).
    pub fn title_controls(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        h_flex()
            .flex_none()
            .gap_2()
            .items_center()
            .children(self.simulation_controls(&theme, cx))
            // The Live feed's Live/Paused, Search and Filter come first on its page.
            .when(self.screen() == Screen::Live, |el| {
                el.children(self.live_top_controls(&theme, cx))
            })
            // The health group, in place of the status strip (or the paused pill and
            // Resume while paused).
            .child(self.health_summary(&theme, cx))
            .child(div().w(px(1.)).h(px(16.)).bg(theme.border))
            .child(self.controls_menu(cx))
    }

    /// The controls menu, behind one icon button: a list for the knobs that used to crowd
    /// the top bar. Toggles are switches (the whole row clicks); the map's rows show only
    /// while the map is up; pausing (or resuming) is last. Pages are links in the host's
    /// sidebar, not here.
    pub(super) fn controls_menu(&self, cx: &mut Context<Self>) -> Popover {
        let this = cx.entity().downgrade();
        Popover::new("controls-menu")
            .p(px(4.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("controls-menu-trigger")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .tooltip("Map, sound and pausing"),
            )
            .content(bellona_components::motion::menu_content(
                "controls-menu-in",
                false,
                move |_, _, cx| {
                    let popover = cx.entity();
                    let theme = theme(cx);
                    let Some(center) = this.upgrade() else {
                        return v_flex();
                    };
                    let settings = OrchestratorSettings::get(cx).clone();
                    let show_inactive = settings.show_inactive;
                    let map = {
                        let center = center.read(cx);
                        center.screen() == Screen::Home && center.shown(cx) == Shown::Map
                    };
                    let zoom =
                        Self::store(cx).map_or(100, |s| center.read(cx).map.zoom_pct(&s.read()));
                    let tabletop = settings.map_style == crate::settings::MapStyle::Tabletop;
                    let paused = Self::store(cx).and_then(|s| s.read().workspace.paused);
                    let text = |title: SharedString, detail: SharedString| {
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(detail),
                            )
                    };
                    let icon = |name: IconName| {
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(gpui_kit::component::Icon::new(name).small())
                    };
                    // A switch row: the row and the switch both flip it.
                    let switch_row =
                        |id: &'static str,
                         name: IconName,
                         title: SharedString,
                         detail: SharedString,
                         on: bool,
                         flip: Rc<dyn Fn(&mut App)>| {
                            let popover = popover.clone();
                            let refresh =
                                move |cx: &mut App| popover.update(cx, |_, cx| cx.notify());
                            let (row_flip, row_refresh) = (flip.clone(), refresh.clone());
                            ListItem::new(id)
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .on_click(move |_, _, cx| {
                                    row_flip(cx);
                                    row_refresh(cx);
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap_2()
                                        .items_center()
                                        .child(icon(name))
                                        .child(text(title, detail))
                                        .child(
                                            Switch::new((id, 1usize)).small().checked(on).on_click(
                                                move |_, _, cx| {
                                                    // Clicks bubble out of a switch; the row must not
                                                    // flip it back.
                                                    cx.stop_propagation();
                                                    flip(cx);
                                                    refresh(cx);
                                                },
                                            ),
                                        ),
                                )
                        };
                    let w = crate::words::words();
                    let heading = |label: SharedString| {
                        div()
                            .px_2()
                            .pt_2()
                            .pb_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(label)
                    };
                    let divider = || div().my_1().h(px(1.)).bg(theme.border);
                    // A row that acts and closes the menu (pausing and resuming).
                    let action_row = |id: &'static str,
                                      name: IconName,
                                      title: SharedString,
                                      detail: SharedString,
                                      act: Pausing| {
                        let popover = popover.clone();
                        let center = center.downgrade();
                        ListItem::new(id)
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                                let _ = center.update(cx, |this, cx| match act {
                                    Pausing::StopDispatches => {
                                        this.stop_new_dispatches(&StopNewDispatches, window, cx)
                                    }
                                    Pausing::PauseAll => this.pause_all(&PauseAll, window, cx),
                                    Pausing::Resume => this.resume(&Resume, window, cx),
                                });
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .child(icon(name))
                                    .child(text(title, detail)),
                            )
                    };
                    let zoom_by = |delta: f32| {
                        let center = center.downgrade();
                        let popover = popover.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            let _ = center.update(cx, |this, cx| {
                                match Self::store(cx) {
                                    Some(store) if delta != 0. => {
                                        this.map.step_zoom(&store.read(), delta)
                                    }
                                    _ => this.map.reset_camera(),
                                }
                                cx.notify();
                            });
                            popover.update(cx, |_, cx| cx.notify());
                        }
                    };
                    let weak = center.downgrade();
                    v_flex()
                        .w(px(330.))
                        .when(map, |el| {
                            let inactive = weak.clone();
                            let style = weak.clone();
                            el.child(heading("Map".into()))
                                .child(switch_row(
                                    "view-inactive",
                                    IconName::Eye,
                                    format!("Show inactive {}", w.mates()).into(),
                                    format!("{} with nothing to do", w.mates()).into(),
                                    show_inactive,
                                    Rc::new(move |cx| {
                                        let _ = inactive
                                            .update(cx, |this, cx| this.toggle_inactive(cx));
                                    }),
                                ))
                                .child(switch_row(
                                    "view-tabletop",
                                    IconName::Sparkles,
                                    "Tabletop".into(),
                                    "Show the map as a 2.5D tabletop".into(),
                                    tabletop,
                                    Rc::new(move |cx| {
                                        // The camera fits the new style.
                                        let _ = style.update(cx, |this, _| this.map.reset_camera());
                                        crate::settings::update_settings(cx, |s| {
                                            s.map_style = if s.map_style
                                                == crate::settings::MapStyle::Tabletop
                                            {
                                                crate::settings::MapStyle::Flat
                                            } else {
                                                crate::settings::MapStyle::Tabletop
                                            };
                                        });
                                    }),
                                ))
                                .child(
                                    ListItem::new("view-zoom").px_2().py_1().child(
                                        h_flex()
                                            .w_full()
                                            .gap_2()
                                            .items_center()
                                            .child(icon(IconName::Search))
                                            .child(text(
                                                "Zoom".into(),
                                                "Click the percentage to fit".into(),
                                            ))
                                            .child(
                                                h_flex()
                                                    .flex_none()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("zoom-out")
                                                            .icon_sm()
                                                            .dim()
                                                            .ghost()
                                                            .icon(IconName::Minus)
                                                            .tooltip("Zoom out")
                                                            .cursor_pointer()
                                                            .on_click(zoom_by(-0.1)),
                                                    )
                                                    .child(
                                                        Button::new("zoom-reset")
                                                            .sm()
                                                            .quiet()
                                                            .ghost()
                                                            .label(format!("{zoom}%"))
                                                            .tooltip("Fit the map")
                                                            .cursor_pointer()
                                                            .on_click(zoom_by(0.)),
                                                    )
                                                    .child(
                                                        Button::new("zoom-in")
                                                            .icon_sm()
                                                            .dim()
                                                            .ghost()
                                                            .icon(IconName::Plus)
                                                            .tooltip("Zoom in")
                                                            .cursor_pointer()
                                                            .on_click(zoom_by(0.1)),
                                                    ),
                                            ),
                                    ),
                                )
                                .child(divider())
                        })
                        .child(switch_row(
                            "view-sound",
                            IconName::Bell,
                            "Sound".into(),
                            "A chime when something needs you".into(),
                            settings.sound,
                            Rc::new(|cx| update_settings(cx, |s| s.sound = !s.sound)),
                        ))
                        .child(divider())
                        .child(heading(w.bots().into()))
                        .when(paused.is_none(), |el| {
                            el.child(action_row(
                                "controls-stop-dispatches",
                                IconName::Clock,
                                "Stop new dispatches".into(),
                                format!("Running {} finish; nothing new starts", w.bots()).into(),
                                Pausing::StopDispatches,
                            ))
                            .child(action_row(
                                "controls-pause-all",
                                IconName::Pause,
                                format!("Pause all {} now", w.bots()).into(),
                                format!("Every running {} holds where it is", w.bot).into(),
                                Pausing::PauseAll,
                            ))
                        })
                        .when_some(paused, |el, mode| {
                            el.child(action_row(
                                "controls-resume",
                                IconName::Play,
                                "Resume".into(),
                                match mode {
                                    PauseMode::Dispatch => "New dispatches are stopped".into(),
                                    PauseMode::All => format!("Every {} is paused", w.bot).into(),
                                },
                                Pausing::Resume,
                            ))
                        })
                },
            ))
    }

    #[cfg(feature = "fixtures")]
    pub(super) fn simulate(&mut self, _: &Simulate, _: &mut Window, cx: &mut Context<Self>) {
        use orchestrator_core::fixtures;
        let Some(sim) = self.simulate.as_mut() else {
            return;
        };
        sim.step += 1;
        if sim.step > 5 {
            let scenario = sim.scenario;
            self.reset(scenario, cx);
            return;
        }
        let step = sim.step;
        if let Some(store) = Self::store(cx) {
            let events = fixtures::simulate(&store.read(), step);
            crate::store::apply(events, cx);
        }
        let levels = Gates::get(cx).levels;
        match step {
            1 => self.show_toast("CI green · #1843", cx),
            3 => self.show_toast("infra asks for approval", cx),
            4 => self.show_toast(
                if levels {
                    "Merged Usage-based billing CSV export · billing +40 XP"
                } else {
                    "Merged Usage-based billing CSV export"
                },
                cx,
            ),
            _ => cx.notify(),
        }
    }

    #[cfg(feature = "fixtures")]
    pub(super) fn reset(
        &mut self,
        scenario: orchestrator_core::fixtures::Scenario,
        cx: &mut Context<Self>,
    ) {
        let snapshot = orchestrator_core::fixtures::snapshot(scenario);
        let looked = snapshot.workspace.last_looked_at;
        crate::store::set_snapshot(snapshot, cx);
        if let Some(sim) = self.simulate.as_mut() {
            *sim = Simulation { scenario, step: 0 };
        }
        self.selected = 0;
        self.picked = None;
        self.always = false;
        self.last_handled = None;
        self.error = None;
        self.digest_since = Some(looked);
        self.feed_overlay = None;
        self.map.selected = None;
        self.toast = None;
        self.screens.clear();
        self.receipts.clear();
        cx.notify();
    }
}
