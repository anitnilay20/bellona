use std::path::PathBuf;

use bellona_ui::assets::BellonaAssets;
use bellona_ui::router::{Route, Router, SettingRoutes};
use bellona_ui::settings::SettingsStore;
use bellona_ui::{
    app::{App, ToggleSidebar},
    theme,
};
use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::component::{Root, TitleBar};
use gpui_kit::{
    AppContext, KeyBinding, Menu, MenuItem, WindowOptions, actions, application, init, open_window,
};

actions!(bellona, [Quit, CloseWindow, ToggleFullscreen]);

/// Bellona's icon and notifications. From an app bundle, notifications go to macOS's
/// notification center as Bellona's own, so a click brings Bellona forward. Run outside
/// one (`cargo run`), the Dock shows Bellona's icon and bounces instead of notifying.
fn notifications(cx: &mut gpui_kit::App) {
    use chat_ui::chat_core::notify;
    if cx.app_path().is_err() {
        notify::set_app_icon(bellona_ui::assets::APP_ICON_PNG);
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<(String, String)>();
    notify::set_sink(move |title, body| {
        let _ = tx.unbounded_send((title.to_string(), body.to_string()));
    });
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        while let Some((title, body)) = rx.next().await {
            cx.update(|cx| {
                cx.show_system_notification(gpui_kit::SystemNotification {
                    tag: uuid::Uuid::new_v4().to_string().into(),
                    title: title.into(),
                    body: body.into(),
                    actions: Vec::new(),
                })
            });
        }
    })
    .detach();
    cx.on_system_notification_response(|_, cx| cx.activate(true));
}

fn main() {
    // `bellona-ui --mcp-bridge <socket>`: what the chat's Claude Code runs to reach the
    // unified MCP server (stdio to the app's socket). Nothing else may write to stdout.
    // A worker's adds `--worker <task id> --domain <area>`, to name itself to the
    // workers' socket.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--mcp-bridge") {
        let Some(socket) = args.next() else {
            eprintln!("usage: bellona-ui --mcp-bridge <socket> [--worker <task> --domain <area>]");
            std::process::exit(2);
        };
        let mut worker: Option<bellona_core::WorkerScope> = None;
        while let Some(flag) = args.next() {
            let value = args.next().unwrap_or_default();
            match flag.as_str() {
                "--worker" => worker.get_or_insert_with(Default::default).task_id = value,
                "--domain" => worker.get_or_insert_with(Default::default).domain = value,
                _ => {}
            }
        }
        let result = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime
                .block_on(bellona_core::bridge_stdio_to_unix_as(
                    std::path::Path::new(&socket),
                    worker.as_ref(),
                ))
                .map_err(|err| err.to_string()),
            Err(err) => Err(err.to_string()),
        };
        if let Err(err) = result {
            eprintln!("bellona MCP bridge: {err}");
            std::process::exit(1);
        }
        return;
    }

    let _log_guard = bellona_core::logging::init("info,bellona_core=debug,bellona_ui=debug");
    application().with_assets(BellonaAssets).run(|cx| {
        init(cx);
        theme::init(cx);
        notifications(cx);

        cx.bind_keys([
            KeyBinding::new("cmd-b", ToggleSidebar, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        ]);
        cx.set_menus(vec![
            Menu {
                name: "Bellona".into(),
                items: vec![MenuItem::action("Quit Bellona", Quit)],
                disabled: false,
            },
            Menu {
                name: "File".into(),
                items: vec![MenuItem::action("Close Window", CloseWindow)],
                disabled: false,
            },
            Menu {
                name: "Edit".into(),
                items: vec![
                    MenuItem::action("Undo", Undo),
                    MenuItem::action("Redo", Redo),
                    MenuItem::separator(),
                    MenuItem::action("Cut", Cut),
                    MenuItem::action("Copy", Copy),
                    MenuItem::action("Paste", Paste),
                    MenuItem::action("Select All", SelectAll),
                ],
                disabled: false,
            },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Toggle Sidebar", ToggleSidebar),
                    MenuItem::action("Toggle Full Screen", ToggleFullscreen),
                ],
                disabled: false,
            },
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &CloseWindow, cx| {
            if let Some(win) = cx.active_window() {
                let _ = win.update(cx, |_, window, _| window.remove_window());
            }
        });
        cx.on_action(|_: &ToggleFullscreen, cx| {
            if let Some(win) = cx.active_window() {
                let _ = win.update(cx, |_, window, _| window.toggle_fullscreen());
            }
        });

        // Bellona's own skills (like the browser guide), kept in step with this build.
        if let Err(err) = bellona_core::skills::install_builtin_skills() {
            tracing::warn!(%err, "Couldn't install Bellona's built-in skills");
        }
        let browser_dir = bellona_core::config_dir::config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("browser");
        browser_ui::init(
            browser_ui::Options::new("Bellona")
                .data_dir(browser_dir)
                .menus(false),
            cx,
        );
        terminal_ui::init(terminal_ui::Options::new("Bellona").menus(false), cx);
        let chat_dir = bellona_core::config_dir::config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("chat");
        chat_ui::init(
            chat_ui::Options::new("Bellona")
                .data_dir(chat_dir)
                .logo(bellona_ui::assets::APP_ICON)
                .menus(false),
            cx,
        );
        let ide_dir = bellona_core::config_dir::config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("ide");
        ide_ui::init(
            ide_ui::Options::new("Bellona")
                .settings(ide_ui::IdeSettings { data_dir: ide_dir })
                .menus(false),
            cx,
        );
        let orchestrator_dir = bellona_core::config_dir::config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("orchestrator");
        orchestrator_ui::init(
            orchestrator_ui::Options::new("Bellona")
                .data_dir(orchestrator_dir)
                .logo(bellona_ui::assets::APP_ICON)
                .menus(false),
            cx,
        );

        let store = SettingsStore::load_or_default();
        if let Some(saved_theme) = store.settings.theme_name.as_deref() {
            theme::apply_theme_by_name(saved_theme, cx);
        }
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
            ..TitleBar::window_options()
        };
        drop(open_window(opts, cx, |window, cx| {
            let app = cx.new(|cx| App::new(window, cx));
            cx.new(|cx| Root::new(app, window, cx))
        }));
    });
}
