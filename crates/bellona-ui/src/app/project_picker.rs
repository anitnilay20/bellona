//! The project picker in the top bar. The project it sets is the one every screen works
//! on: the chat and its agent, the IDE, the terminal and the MCP server all follow
//! `settings.active_project`.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Side, Sizable as _};
use gpui_kit::{Anchor, AnyElement, BorrowAppContext, Context, IntoElement, Styled, px};

use crate::app::App;
use crate::router::{Route, Router, SettingRoutes};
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

        Button::new("project-picker")
            .ghost()
            .xsmall()
            .icon(IconName::Folder)
            .label(label)
            .dropdown_caret(true)
            .text_color(cx.theme().muted_foreground)
            .tooltip(tooltip)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                let mut menu = menu
                    .min_w(px(220.))
                    .max_h(px(420.))
                    .scrollable(true)
                    .check_side(Side::Right)
                    .label("Projects");
                for (id, name) in &projects {
                    let id = *id;
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .icon(IconName::Folder)
                            .checked(active_id == Some(id))
                            .on_click(move |_, _, cx| {
                                cx.update_global::<SettingsStore, _>(|store, _| {
                                    store.update(|s| s.active_project = Some(id));
                                });
                            }),
                    );
                }
                if projects.is_empty() {
                    menu = menu.item(PopupMenuItem::new("No projects yet").disabled(true));
                }
                menu.separator().item(
                    PopupMenuItem::new("Onboard a project…")
                        .icon(IconName::Plus)
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                            });
                        }),
                )
            })
            .into_any_element()
    }
}
