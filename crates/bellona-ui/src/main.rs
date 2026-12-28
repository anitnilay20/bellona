use std::path::PathBuf;

use bellona_ui::assets::BellonaAssets;
use bellona_ui::router::Router;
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

actions!(bellona, [About, Quit, CloseWindow, ToggleFullscreen]);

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

/// Opened from Finder or the Dock, the app gets macOS's bare `PATH` (`/usr/bin:/bin:…`),
/// so it can't find the agents' CLIs (`claude`, `codex`, …) or the tools they and the
/// MCP servers run. This takes the login shell's `PATH`, plus the usual install folders.
/// Started from a terminal, the `PATH` is already the shell's. Call it before any thread
/// starts: changing the environment isn't thread-safe.
fn adopt_login_path() {
    let from_terminal = std::env::var_os("TERM_PROGRAM").is_some()
        || std::env::var_os("TERM").is_some_and(|t| t != "dumb");
    if cfg!(windows) || from_terminal {
        return;
    }
    let path = chat_ui::chat_core::env::path_var();
    if !path.is_empty() {
        // SAFETY: called first thing in `main`, before logging or the app start any
        // thread, so nothing else reads the environment meanwhile.
        unsafe { std::env::set_var("PATH", path) };
    }
}

fn main() {
    // `bellona-ui --mcp-bridge <socket>`: what the chat's Claude Code runs to reach the
    // unified MCP server (stdio to the app's socket). Nothing else may write to stdout.
    // A worker's adds `--worker <task id> --domain <area>`, to name itself to the
    // workers' socket.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--mcp-bridge") {
        let Some(socket) = args.next() else {
            eprintln!(
                "usage: bellona-ui --mcp-bridge <socket> [--worker <task> --domain <area>] [--as <name>] [--scope read-only|orchestrator|coordinator] [--project <id>] [--coordinator <id>]"
            );
            std::process::exit(2);
        };
        let mut worker: Option<bellona_core::WorkerScope> = None;
        // `--as <name>`: who is calling ("Chat · Claude Code"), shown on browser tabs.
        let mut caller: Option<String> = None;
        // `--scope read-only`: the orchestrator's answers, which may only read.
        // `--scope orchestrator|coordinator` (with `--project`, `--coordinator`): one of
        // Bellona's own agents, which gets its role's tools.
        let mut read_only = false;
        let mut role: Option<orchestrator_ui::orchestrator_core::agent::Caller> = None;
        let mut project = None;
        let mut coordinator = None;
        while let Some(flag) = args.next() {
            let value = args.next().unwrap_or_default();
            match flag.as_str() {
                "--worker" => worker.get_or_insert_with(Default::default).task_id = value,
                "--domain" => worker.get_or_insert_with(Default::default).domain = value,
                "--as" => caller = Some(value),
                "--scope" => {
                    read_only = value == "read-only";
                    role = orchestrator_ui::orchestrator_core::agent::Role::parse(&value).map(
                        |role| orchestrator_ui::orchestrator_core::agent::Caller {
                            role,
                            ..Default::default()
                        },
                    );
                }
                "--project" => project = Some(value),
                "--coordinator" => coordinator = Some(value),
                _ => {}
            }
        }
        if let Some(role) = role.as_mut() {
            role.project = project;
            role.coordinator = coordinator;
        }
        let socket = std::path::Path::new(&socket);
        let result = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => match &role {
                Some(role) => runtime.block_on(bellona_core::bridge_stdio_to_unix_role(
                    socket,
                    role,
                    caller.as_deref(),
                )),
                None => runtime.block_on(bellona_core::bridge_stdio_to_unix_scoped(
                    socket,
                    worker.as_ref(),
                    caller.as_deref(),
                    read_only,
                )),
            }
            .map_err(|err| err.to_string()),
            Err(err) => Err(err.to_string()),
        };
        if let Err(err) = result {
            eprintln!("bellona MCP bridge: {err}");
            std::process::exit(1);
        }
        return;
    }

    adopt_login_path();
    let _log_guard = bellona_core::logging::init("info,bellona_core=debug,bellona_ui=debug");
    application().with_assets(BellonaAssets).run(|cx| {
        init(cx);
        bellona_ui::fonts::register(cx);
        theme::init(cx);
        notifications(cx);
        // Setup (agents, projects, first task) and its Settings pages.
        onboarding_ui::init(cx);
        onboarding_ui::host::install(
            std::rc::Rc::new(bellona_ui::onboarding_host::BellonaHost::new()),
            cx,
        );

        cx.bind_keys([
            KeyBinding::new("cmd-b", ToggleSidebar, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        ]);
        cx.set_menus(vec![
            Menu {
                name: "Bellona".into(),
                items: vec![
                    MenuItem::action("About Bellona", About),
                    MenuItem::separator(),
                    MenuItem::action("Quit Bellona", Quit),
                ],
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
        cx.on_action(|_: &About, cx| {
            use bellona_ui::router::{Route, SettingRoutes};
            use gpui_kit::BorrowAppContext as _;
            cx.update_global::<Router, _>(|r, _| r.push(Route::Settings(SettingRoutes::About)));
            cx.refresh_windows();
        });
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
        terminal_ui::init(
            terminal_ui::Options::new("Bellona")
                .settings(terminal_ui::TerminalSettings {
                    font_family: bellona_ui::fonts::CODE_FONT.into(),
                    ..Default::default()
                })
                .menus(false),
            cx,
        );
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
        let initial_route = bellona_ui::setup_route::initial_route(
            &store.settings,
            bellona_core::config_dir::config_root().as_deref(),
        );
        cx.set_global(store);
        bellona_ui::fonts::apply(cx);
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
