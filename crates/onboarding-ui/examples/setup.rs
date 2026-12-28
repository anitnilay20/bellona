//! Setup over the design's fixtures. Nothing real runs and nothing is written outside a
//! temp folder.
//!
//! ```text
//! cargo run -p onboarding-ui --features fixtures --example setup -- \
//!     [--agents] [--folder <path>] [--screen welcome|agents|manual]
//! ```

use gpui_kit::*;
use onboarding_ui::fixtures::FixtureHost;
use onboarding_ui::setup::{Screen, SetupView};

fn flag(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// Bellona Dark (or Catppuccin Latte), as the app sets it.
fn apply_theme(latte: bool, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeSet};
    let json = if latte {
        include_str!("../../bellona-ui/themes/catppuccin-latte.json")
    } else {
        include_str!("../../bellona-ui/themes/bellona-dark.json")
    };
    let Some(cfg) = serde_json::from_str::<ThemeSet>(json)
        .ok()
        .and_then(|s| s.themes.into_iter().next())
    else {
        return;
    };
    let cfg = std::rc::Rc::new(cfg);
    Theme::change(cfg.mode, None, cx);
    Theme::update(cx, |t| t.apply_config(&cfg));
}

fn sample_project(id: &str, name: &str, extra: &[&str]) -> onboarding_ui::host::ProjectSummary {
    let names = ["api", "web", "billing", "db", "infra"];
    let mut rules = vec![(
        "UI and styling work in web".to_string(),
        "claude".to_string(),
    )];
    rules.extend(
        extra
            .iter()
            .map(|a| ("Docs and changelogs".to_string(), a.to_string())),
    );
    onboarding_ui::host::ProjectSummary {
        id: id.into(),
        name: name.into(),
        path: format!("/Users/demo/code/{name}").into(),
        domains: names.len(),
        default_agent: Some("codex".into()),
        allowed: vec!["codex".into(), "gemini".into(), "claude".into(), "coderabbit".into()],
        rules,
        sandbox: true,
        domain_names: names.iter().map(|s| s.to_string()).collect(),
        safety_line: "Scoped auto-approve · $25/day · 4 Workers per Coordinator · sandbox on · 4 protected paths · review by CodeRabbit CLI".into(),
        worktrees: 3,
    }
}

fn main() {
    let with_agents = std::env::args().any(|a| a == "--agents");
    let dir = std::env::temp_dir().join(format!("bellona-setup-preview-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            onboarding_ui::init(cx);
            apply_theme(std::env::args().any(|a| a == "--latte"), cx);
            let settings = flag("--settings");
            let mut host = FixtureHost::new(dir.clone(), with_agents || settings.is_some());
            if settings.is_some() {
                host = host
                    .with_project(sample_project("p1", "acme-shop", &[]))
                    .with_project(sample_project("p2", "acme-platform", &["ghost-agent"]));
            }
            onboarding_ui::host::install(std::rc::Rc::new(host), cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            cx.activate(true);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
                ..Default::default()
            };
            match settings.as_deref() {
                Some("projects") => {
                    gpui_kit::open_window(options, cx, |window, cx| {
                        cx.new(|cx| {
                            onboarding_ui::settings_projects::ProjectsSettings::new(window, cx)
                        })
                    })
                    .detach_and_log_err(cx);
                    return;
                }
                Some(_) => {
                    gpui_kit::open_window(options, cx, |window, cx| {
                        cx.new(|cx| onboarding_ui::settings_agents::AgentsSettings::new(window, cx))
                    })
                    .detach_and_log_err(cx);
                    return;
                }
                None => {}
            }
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = SetupView::new(window, cx);
                    match flag("--screen").as_deref() {
                        Some("agents") => view.show(Screen::Agents, window, cx),
                        Some("manual") => view.show(Screen::AgentManual, window, cx),
                        _ => {}
                    }
                    if let Some(path) = flag("--folder") {
                        view.open_folder(path.into(), window, cx);
                    }
                    view
                })
            })
            .detach_and_log_err(cx);
        });
}
