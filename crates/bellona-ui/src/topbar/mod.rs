mod ui;

use std::rc::Rc;

use gpui_kit::{AnyElement, App as GpuiApp, ClickEvent, IntoElement, SharedString, Window};

pub type TopBarClickCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut GpuiApp)>;

#[derive(IntoElement)]
pub struct TopBar {
    pub title: SharedString,
    /// Shown before the title: the project picker.
    pub project: Option<AnyElement>,
    /// Route-specific right-side controls (Chat or Command Center controls).
    pub extra_controls: Option<AnyElement>,
    pub fps: Option<u32>,
    pub sidebar_collapsed: bool,
    pub browser_open: bool,
    pub terminal_open: bool,
    pub browser_full_width: bool,
    pub on_toggle_sidebar: Option<TopBarClickCallback>,
    pub on_toggle_browser: Option<TopBarClickCallback>,
    pub on_toggle_terminal: Option<TopBarClickCallback>,
    pub on_browser_full_width: Option<TopBarClickCallback>,
    pub on_setup: Option<TopBarClickCallback>,
    pub on_quit: Option<TopBarClickCallback>,
    /// A back arrow to the Command Center before the title (every screen but the
    /// Command Center itself and onboarding).
    pub on_back: Option<TopBarClickCallback>,
}

impl TopBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            project: None,
            extra_controls: None,
            fps: None,
            sidebar_collapsed: false,
            browser_open: false,
            terminal_open: false,
            browser_full_width: false,
            on_toggle_sidebar: None,
            on_toggle_browser: None,
            on_toggle_terminal: None,
            on_setup: None,
            on_quit: None,
            on_back: None,
            on_browser_full_width: None,
        }
    }

    /// Shows the back arrow to the Command Center.
    pub fn on_back(
        mut self,
        f: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
    ) -> Self {
        self.on_back = Some(std::rc::Rc::new(f));
        self
    }

    pub fn project(mut self, picker: impl IntoElement) -> Self {
        self.project = Some(picker.into_any_element());
        self
    }

    pub fn extra_controls(mut self, controls: impl IntoElement) -> Self {
        self.extra_controls = Some(controls.into_any_element());
        self
    }

    pub fn fps(mut self, fps: u32) -> Self {
        self.fps = Some(fps);
        self
    }

    pub fn sidebar_collapsed(mut self, collapsed: bool) -> Self {
        self.sidebar_collapsed = collapsed;
        self
    }

    pub fn browser_open(mut self, open: bool) -> Self {
        self.browser_open = open;
        self
    }

    pub fn terminal_open(mut self, open: bool) -> Self {
        self.terminal_open = open;
        self
    }

    pub fn browser_full_wdith(mut self, full_width: bool) -> Self {
        self.browser_full_width = full_width;
        self
    }

    pub fn on_toggle_sidebar(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_toggle_sidebar = Some(Rc::new(handler));
        self
    }

    pub fn on_toggle_browser(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_toggle_browser = Some(Rc::new(handler));
        self
    }

    pub fn on_toggle_terminal(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_toggle_terminal = Some(Rc::new(handler));
        self
    }

    pub fn on_setup(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_setup = Some(Rc::new(handler));
        self
    }

    pub fn on_quit(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_quit = Some(Rc::new(handler));
        self
    }

    pub fn on_browser_full_width(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static,
    ) -> Self {
        self.on_browser_full_width = Some(Rc::new(handler));
        self
    }
}
