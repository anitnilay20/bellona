//! The project picker in the top bar. The project it sets is the one every screen works
//! on: the chat and its agent, the IDE, the terminal and the MCP server all follow
//! `settings.active_project`.

use bellona_components::DesignButton as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, BorrowAppContext, Context, FontWeight, IntoElement, ParentElement, Styled,
    div, px,
};

use crate::app::App;
use crate::components::radius;
use crate::settings::SettingsStore;

impl App {
    pub(crate) fn render_project_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = &cx.global::<SettingsStore>().settings;
        let active_id = settings.active_project;
        let active = active_id.and_then(|id| settings.projects.iter().find(|p| p.id == id));
        let label = active.map_or_else(|| "No project".to_string(), |p| p.name.clone());
        let tooltip = active
            .and_then(|p| p.project_locations.first())
            .map_or_else(
                || "Pick the project every screen works on".to_string(),
                |path| chat_ui::chat_core::env::tildify(path),
            );
        let projects: Vec<_> = settings
            .projects
            .iter()
            .map(|p| (p.id, p.name.clone()))
            .collect();

        Popover::new("project-picker-popover")
            .p(px(6.0))
            .anchor(Anchor::TopLeft)
            .trigger(
                Button::new("project-picker")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(IconName::Folder)
                    .label(label)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .text_color(cx.theme().muted_foreground)
                    .tooltip(tooltip),
            )
            .content(bellona_components::motion::menu_content(
                "project-picker-popover-in",
                false,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    v_flex()
                        .min_w(px(220.0))
                        .max_h(px(360.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child("Projects"),
                        )
                        .when(projects.is_empty(), |col| {
                            col.child(
                                div()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .text_xs()
                                    .text_color(t.muted_foreground)
                                    .child("No projects yet"),
                            )
                        })
                        .children(projects.iter().enumerate().map(|(ix, (id, name))| {
                            let id = *id;
                            let checked = active_id == Some(id);
                            let st = pop_state.clone();
                            ListItem::new(("proj-opt", ix))
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(radius::CONTROL)
                                .selected(checked)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    cx.update_global::<SettingsStore, _>(|store, _| {
                                        store.update(|s| s.active_project = Some(id));
                                    });
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    Icon::new(IconName::Folder)
                                                        .size(px(13.0))
                                                        .text_color(if checked {
                                                            t.foreground
                                                        } else {
                                                            t.muted_foreground
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .text_color(t.foreground)
                                                        .child(name.clone()),
                                                ),
                                        )
                                        .when(checked, |row| {
                                            row.child(
                                                Icon::new(IconName::Check)
                                                    .size_3()
                                                    .text_color(t.foreground),
                                            )
                                        }),
                                )
                        }))
                        .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                        .child({
                            let st = pop_state.clone();
                            ListItem::new("proj-onboard")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    crate::setup_route::open_setup(
                                        crate::setup_route::SetupStart::NewProject,
                                        cx,
                                    );
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(IconName::Plus)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .child("Onboard a project…"),
                                        ),
                                )
                        })
                        .into_any_element()
                },
            ))
            .into_any_element()
    }
}
