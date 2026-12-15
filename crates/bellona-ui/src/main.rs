use std::path::PathBuf;

use bellona_ui::assets::BellonaAssets;
use bellona_ui::router::{Route, Router, SettingRoutes};
use bellona_ui::settings::SettingsStore;
use bellona_ui::{app::App, theme};
use gpui_kit::component::{Root, TitleBar};
use gpui_kit::{AppContext, WindowOptions, application, init, open_window};

fn main() {
    let _log_guard = bellona_core::logging::init("info,bellona_core=debug,bellona_ui=debug");
    application().with_assets(BellonaAssets).run(|cx| {
        init(cx);
        theme::init(cx);

        let browser_dir = bellona_core::config_dir::config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("browser");
        browser_ui::init(
            browser_ui::Options::new("Bellona")
                .data_dir(browser_dir)
                .menus(false),
            cx,
        );
        terminal_ui::init(
            terminal_ui::Options::new("Bellona").menus(false),
            cx,
        );

        let store = SettingsStore::load_or_default();
        let initial_route = if store.settings.agents.is_empty() {
            Route::Settings(SettingRoutes::AgentOnboarding)
        } else if store.settings.projects.is_empty() {
            Route::Settings(SettingRoutes::ProjectOnboarding)
        } else {
            Route::Chats
        };
        cx.set_global(store);
        cx.set_global(Router::new(initial_route));

        let opts = WindowOptions {
            titlebar: Some(TitleBar::title_bar_options()),
            ..WindowOptions::default()
        };
        let _ = open_window(opts, cx, |window, cx| {
            let app = cx.new(|cx| App::new(window, cx));
            cx.new(|cx| Root::new(app, window, cx))
        });
    });
}
