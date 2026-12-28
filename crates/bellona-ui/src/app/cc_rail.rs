//! The Command Center's sidebar on a narrow window (under 1240 px): a 36 px column of
//! icons. The same links as the full sidebar, a dot per busy coordinator, and a button
//! that opens the full sidebar again.

use bellona_components::Pressable;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Selectable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    BorrowAppContext, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled, div, px,
};

use crate::app::App;
use crate::components::{IconButton, radius};
use crate::router::{Route, Router, SettingRoutes};

/// Windows narrower than this get the icon sidebar in the Command Center.
pub(crate) const NARROW: f32 = 1240.0;

impl App {
    pub(super) fn render_cc_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let cc = self.command_center.clone();
        let (links, screen, summary) = cc.as_ref().map_or((Vec::new(), None, None), |cc| {
            let cc = cc.read(cx);
            (
                cc.home_links(cx),
                Some(cc.screen()),
                Some(cc.sidebar_summary(cx)),
            )
        });
        let summary = summary.unwrap_or_default();
        let needs = self.needs_count;
        // Of a tone's two theme colors, the one that stands out on the sidebar.
        let vivid = |a: gpui_kit::Hsla, b: gpui_kit::Hsla| {
            let pop = |c: gpui_kit::Hsla| c.s.min(1.0) * (c.l - theme.sidebar.l).abs();
            if pop(a) >= pop(b) { a } else { b }
        };
        let warn = vivid(theme.warning, theme.warning_foreground);
        let bad = vivid(theme.danger, theme.danger_foreground);
        let app = cx.entity().clone();

        // One icon with a tooltip; `badge` puts a small amber count on its corner.
        let icon = |id: SharedString,
                    name: IconName,
                    tip: SharedString,
                    active: bool,
                    badge: usize,
                    on_click: Box<dyn Fn(&mut gpui_kit::App)>| {
            div()
                .relative()
                .child(
                    IconButton::new(id, name, tip)
                        .selected(active)
                        .on_click(move |_, _, cx| on_click(cx)),
                )
                .when(badge > 0, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-2.0))
                            .right(px(-3.0))
                            .min_w(px(13.0))
                            .h(px(13.0))
                            .px(px(3.0))
                            .rounded(radius::BADGE)
                            .bg(warn)
                            .text_color(theme.background)
                            .text_size(px(9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(badge.to_string()),
                    )
                })
        };

        let mut col = v_flex()
            .w(px(36.0))
            .h_full()
            .flex_shrink_0()
            .py(px(6.0))
            .gap(px(2.0))
            .items_center()
            .rounded(radius::ISLAND)
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden();

        for (ix, link) in links.into_iter().enumerate() {
            let cc = cc.clone();
            col = col.child(icon(
                SharedString::from(format!("cc-rail-home-{ix}")),
                link.icon,
                link.label.into(),
                link.active,
                0,
                Box::new(move |cx| {
                    if let Some(cc) = &cc {
                        cc.update(cx, |cc, cx| cc.open_home(link.map, cx));
                    }
                }),
            ));
        }
        let live = cc.clone();
        let inbox = cc.clone();
        let recap = cc.clone();
        col = col
            .child(icon(
                "cc-rail-live".into(),
                IconName::Zap,
                if summary.running > 0 {
                    format!("Live feed · {} running", summary.running).into()
                } else {
                    "Live feed".into()
                },
                screen == Some(orchestrator_ui::Screen::Live),
                0,
                Box::new(move |cx| {
                    if let Some(cc) = &live {
                        cc.update(cx, |cc, cx| cc.open_live(cx));
                    }
                }),
            ))
            .child(icon(
                "cc-rail-needs".into(),
                IconName::Inbox,
                "Needs you".into(),
                screen == Some(orchestrator_ui::Screen::Inbox),
                needs,
                Box::new(move |cx| {
                    if let Some(cc) = &inbox {
                        cc.update(cx, |cc, cx| cc.open_inbox_page(cx));
                    }
                }),
            ))
            .child(icon(
                "cc-rail-recap".into(),
                IconName::CalendarDays,
                "Daily recap".into(),
                screen == Some(orchestrator_ui::Screen::Recap),
                0,
                Box::new(move |cx| {
                    if let Some(cc) = &recap {
                        cc.update(cx, |cc, cx| {
                            cc.open_page(orchestrator_ui::Screen::Recap, cx)
                        });
                    }
                }),
            ))
            .child(icon(
                "cc-rail-rules".into(),
                IconName::ListChecks,
                "Project rules".into(),
                false,
                0,
                Box::new(|cx| {
                    cx.update_global::<Router, _>(|r, _| {
                        r.push(Route::Settings(SettingRoutes::Rules))
                    });
                }),
            ))
            .child(div().w(px(20.0)).my(px(4.0)).h(px(1.0)).bg(theme.border));

        // A dot per coordinator (idle ones only when they're shown), filled while it has
        // workers; amber or red when it needs you or is failing.
        let shown = summary
            .coordinators
            .iter()
            .filter(|c| !c.idle || summary.show_idle);
        for (ix, c) in shown.enumerate() {
            let cc = cc.clone();
            let id = c.id.clone();
            let ring = if c.failing {
                Some(bad)
            } else if c.needs_you {
                Some(warn)
            } else {
                None
            };
            let tip = match c.workers {
                0 => c.title.clone(),
                n => format!(
                    "{} · {}",
                    c.title,
                    orchestrator_ui::orchestrator_core::agent::shown().n_bots(n)
                ),
            };
            col = col.child(
                div()
                    .id(SharedString::from(format!("cc-rail-coord-{ix}")))
                    .size(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius::PILL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.sidebar_accent))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .press()
                    .on_click(move |_, _, cx| {
                        if let Some(cc) = &cc {
                            let id = id.clone();
                            cc.update(cx, |cc, cx| cc.open_coordinator(id, cx));
                        }
                    })
                    .child(
                        // A ring around the dot when it needs you or is failing.
                        div()
                            .size(px(15.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(ring, |d, ring| d.border_2().border_color(ring))
                            .child(div().size(px(7.0)).rounded_full().map(|d| {
                                if c.workers > 0 {
                                    d.bg(c.color)
                                } else {
                                    d.border_1().border_color(c.color)
                                }
                            })),
                    ),
            );
        }

        col.child(div().flex_1()).child(
            IconButton::new("cc-rail-expand", IconName::PanelLeft, "Expand sidebar").on_click(
                move |_, _, cx| {
                    app.update(cx, |this, cx| {
                        this.cc_wide = true;
                        cx.notify();
                    })
                },
            ),
        )
    }
}
