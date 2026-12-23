use gpui_kit::component::setting::{
    NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage,
    Settings as SettingsView, SettingsState,
};
use gpui_kit::*;
use terminal_ui::TerminalSettings;

pub struct TerminalSettingsPage {
    focus_handle: FocusHandle,
    state: Entity<SettingsState>,
}

impl TerminalSettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            focus_handle: cx.focus_handle(),
            state: cx.new(|cx| SettingsState::new(window, cx)),
        })
    }
}

impl TerminalSettingsPage {
    /// Which page is on display; Bellona's settings sidebar lists and picks the pages.
    pub fn state(&self) -> &Entity<SettingsState> {
        &self.state
    }
}

impl Focusable for TerminalSettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalSettingsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        super::without_sidebar(
            SettingsView::new("terminal-settings")
                .state(&self.state)
                .pages([appearance_page(), shell_page(), agent_page()]),
        )
    }
}

fn appearance_page() -> SettingPage {
    SettingPage::new("Appearance").groups(vec![SettingGroup::new().items(vec![
        SettingItem::new(
            "Font family",
            SettingField::input(
                |cx| TerminalSettings::get(cx).font_family.clone(),
                |val, cx| {
                    let font = val.trim().to_string();
                    // A font the Mac doesn't have would stop the terminal drawing.
                    if !font.is_empty() && crate::fonts::installed(cx, &font) {
                        terminal_ui::update_settings(cx, |s| s.font_family = font.into());
                    }
                },
            ),
        )
        .description(
            "Monospace font used to render the terminal cell grid. Bellona ships with Fira Code; a font this Mac doesn't have is ignored.",
        ),
        SettingItem::new(
            "Font size",
            SettingField::number_input(
                NumberFieldOptions { min: 9., max: 28., step: 1. },
                |cx| TerminalSettings::get(cx).font_size as f64,
                |val, cx| {
                    terminal_ui::update_settings(cx, |s| s.font_size = val as f32);
                },
            ),
        )
        .description("Base terminal font size in points."),
        SettingItem::new(
            "Line height",
            SettingField::number_input(
                NumberFieldOptions { min: 1.0, max: 2.0, step: 0.05 },
                |cx| (TerminalSettings::get(cx).line_height as f64 * 100.).round() / 100.,
                |val, cx| {
                    terminal_ui::update_settings(cx, |s| s.line_height = val as f32);
                },
            ),
        )
        .description("Multiplier applied to font size for row spacing."),
        SettingItem::new(
            "Scrollback lines",
            SettingField::number_input(
                NumberFieldOptions { min: 500., max: 100_000., step: 500. },
                |cx| TerminalSettings::get(cx).scrollback as f64,
                |val, cx| {
                    terminal_ui::update_settings(cx, |s| s.scrollback = val.round() as usize);
                },
            ),
        )
        .description("Number of history lines retained above the visible screen."),
    ])])
}

fn shell_page() -> SettingPage {
    SettingPage::new("Shell & Input").groups(vec![SettingGroup::new().items(vec![
            SettingItem::new(
                "Shell program",
                SettingField::input(
                    |cx| {
                        SharedString::from(
                            TerminalSettings::get(cx).shell.clone().unwrap_or_default(),
                        )
                    },
                    |val, cx| {
                        let trimmed = val.trim().to_string();
                        terminal_ui::update_settings(cx, |s| {
                            s.shell = (!trimmed.is_empty()).then_some(trimmed);
                        });
                    },
                ),
            )
            .description("Leave empty to use $SHELL (or /bin/zsh)."),
            SettingItem::new(
                "Option as Meta",
                SettingField::switch(
                    |cx| TerminalSettings::get(cx).option_as_meta,
                    |on, cx| terminal_ui::update_settings(cx, |s| s.option_as_meta = on),
                ),
            )
            .description("Send ESC-prefixed keys for shell word motions (Alt/Option)."),
            SettingItem::new(
                "Shell integration",
                SettingField::switch(
                    |cx| TerminalSettings::get(cx).shell_integration,
                    |on, cx| terminal_ui::update_settings(cx, |s| s.shell_integration = on),
                ),
            )
            .description("Mark prompts and commands in zsh for exit-code tracking."),
        ])])
}

fn agent_page() -> SettingPage {
    SettingPage::new("Agent Control").groups(vec![SettingGroup::new().items(vec![
        SettingItem::new(
            "Enable terminal MCP listener",
            SettingField::switch(
                |cx| TerminalSettings::get(cx).agent.enabled,
                |on, cx| terminal_ui::update_settings(cx, |s| s.agent.enabled = on),
            ),
        )
        .description("Allow AI agents to run commands in open terminal tabs."),
    ])])
}
