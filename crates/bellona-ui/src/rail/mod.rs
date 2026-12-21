mod ui;

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::{App as GpuiApp, IntoElement, SharedString, Window};

use crate::assets::BellonaIcon;
use crate::router::{Route, SettingRoutes};

#[derive(Debug, Clone, Copy)]
pub enum RailIcon {
    Kit(IconName),
    Custom(BellonaIcon),
}

#[derive(Debug, Clone)]
pub struct RailItem {
    pub id: SharedString,
    pub icon: RailIcon,
    pub tooltip: SharedString,
    pub route: Route,
}

pub type RouteSelectCallback = Rc<dyn Fn(Route, &mut Window, &mut GpuiApp)>;

#[derive(IntoElement)]
pub struct NavRail {
    pub items: Vec<RailItem>,
    pub active: Route,
    pub app_icon: Option<SharedString>,
    pub on_select: Option<RouteSelectCallback>,
}

impl Default for NavRail {
    fn default() -> Self {
        Self::new()
    }
}

impl NavRail {
    pub fn new() -> Self {
        Self {
            // Home first.
            items: vec![
                RailItem {
                    id: "rail-orchestrator".into(),
                    icon: RailIcon::Kit(IconName::Bot),
                    tooltip: "Home · Command Center".into(),
                    route: Route::Orchestrator,
                },
                RailItem {
                    id: "rail-chat".into(),
                    icon: RailIcon::Custom(BellonaIcon::Chat),
                    tooltip: "Chat & Threads".into(),
                    route: Route::Chats,
                },
                RailItem {
                    id: "rail-editor".into(),
                    icon: RailIcon::Kit(IconName::Code),
                    tooltip: "Workspace IDE".into(),
                    route: Route::Ide,
                },
                RailItem {
                    id: "rail-settings".into(),
                    icon: RailIcon::Kit(IconName::Settings),
                    tooltip: "Settings & Onboarding".into(),
                    route: Route::Settings(SettingRoutes::AgentOnboarding),
                },
            ],
            active: Route::Chats,
            app_icon: None,
            on_select: None,
        }
    }

    pub fn active(mut self, active: Route) -> Self {
        self.active = active;
        self
    }

    pub fn app_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.app_icon = Some(icon.into());
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(Route, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}
