mod ui;

use std::path::PathBuf;
use std::rc::Rc;

use browser_ui::{BrowserWindow, PanelOptions as BrowserPanelOptions};
use gpui_kit::{App as GpuiApp, AppContext, Context, Entity, Global, Window};
use terminal_ui::{PanelOptions as TerminalPanelOptions, TerminalPanel, TerminalView};

use crate::router::Router;
use crate::settings::{Settings, SettingsStore};

/// Global sink allowing any view or background task to open/stream lines into
/// the bottom read-only Agent Output terminal tab.
pub struct TerminalLogSink(pub Rc<dyn Fn(Option<String>, &mut GpuiApp)>);

impl Global for TerminalLogSink {}

pub struct App {
    pub sidebar_open: bool,
    pub browser_open: bool,
    pub browser_panel: Option<Entity<BrowserWindow>>,
    pub terminal_open: bool,
    pub terminal_panel: Option<Entity<TerminalPanel>>,
    pub log_tab: Option<Entity<TerminalView>>,
    pub settings_view: Entity<Settings>,
}

impl App {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Router>(|_, cx| cx.notify()).detach();
        cx.observe_global::<SettingsStore>(|_, cx| cx.notify())
            .detach();

        let win_handle = window.window_handle();
        let app_entity = cx.entity().clone();
        cx.set_global(TerminalLogSink(Rc::new(move |line, cx| {
            let app_entity = app_entity.clone();
            let _ = win_handle.update(cx, move |_, window, cx| {
                app_entity.update(cx, |this, cx| {
                    this.push_readonly_log(line, window, cx);
                });
            });
        })));

        Self {
            sidebar_open: true,
            browser_open: false,
            browser_panel: None,
            terminal_open: false,
            terminal_panel: None,
            log_tab: None,
            settings_view: cx.new(|cx| Settings::new(window, cx)),
        }
    }

    fn active_cwd(&self, cx: &GpuiApp) -> PathBuf {
        let s = &cx.global::<SettingsStore>().settings;
        s.active_project
            .and_then(|id| s.projects.iter().find(|p| p.id == id))
            .and_then(|p| p.project_locations.first().cloned())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    fn ensure_terminal_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalPanel> {
        if let Some(panel) = &self.terminal_panel {
            return panel.clone();
        }
        let cwd = self.active_cwd(cx);
        let panel = terminal_ui::panel(TerminalPanelOptions::new(cwd), window, cx);
        self.terminal_panel = Some(panel.clone());
        panel
    }

    pub fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser_open = !self.browser_open;
        if self.browser_open && self.browser_panel.is_none() {
            let panel = browser_ui::panel(BrowserPanelOptions::default(), window, cx);
            self.browser_panel = Some(panel);
        }
        if let Some(panel) = &self.browser_panel {
            let visible = self.browser_open;
            panel.update(cx, |b, cx| b.set_visible(visible, cx));
        }
        cx.notify();
    }

    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = !self.terminal_open;
        if self.terminal_open {
            self.ensure_terminal_panel(window, cx);
        }
        cx.notify();
    }

    pub fn push_readonly_log(
        &mut self,
        line: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_open = true;
        let cwd = self.active_cwd(cx);
        let panel = self.ensure_terminal_panel(window, cx);
        let log_view = panel.update(cx, |p, cx| {
            p.open_log_tab("Agent Output", Some(cwd), window, cx)
        });
        if let Some(text) = line {
            log_view.update(cx, |v, cx| v.append_log(&text, cx));
        }
        self.log_tab = Some(log_view);
        cx.notify();
    }
}
