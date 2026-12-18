//! Settings → Chat: app-wide chat defaults ([`chat_ui::ChatSettings`], saved in the
//! chat's own `settings.json`). Each agent's slash commands and skill folders are set in
//! Agent Onboarding.

use chat_ui::ChatSettings;
use chat_ui::settings::EFFORTS;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings as SettingsView, SettingsState,
};
use gpui_kit::*;

use crate::router::{Route, Router, SettingRoutes};

/// The dropdown value for "not set".
const AGENT_DEFAULT: &str = "";

pub struct ChatSettingsPage {
    focus_handle: FocusHandle,
    state: Entity<SettingsState>,
}

impl ChatSettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            focus_handle: cx.focus_handle(),
            state: cx.new(|cx| SettingsState::new(window, cx)),
        })
    }
}

impl ChatSettingsPage {
    /// Which page is on display; Bellona's settings sidebar lists and picks the pages.
    pub fn state(&self) -> &Entity<SettingsState> {
        &self.state
    }
}

impl Focusable for ChatSettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ChatSettingsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        super::without_sidebar(
            SettingsView::new("chat-settings")
                .state(&self.state)
                .pages([new_chats_page(), notifications_page()]),
        )
    }
}

fn optional(value: SharedString) -> Option<String> {
    (value.as_ref() != AGENT_DEFAULT).then(|| value.to_string())
}

fn new_chats_page() -> SettingPage {
    let modes = vec![
        (AGENT_DEFAULT.into(), "Agent default".into()),
        ("default".into(), "Ask before edits".into()),
        ("acceptEdits".into(), "Accept edits".into()),
        ("plan".into(), "Plan".into()),
    ];
    let efforts = std::iter::once((AGENT_DEFAULT.into(), "Model default".into()))
        .chain(EFFORTS.iter().map(|e| ((*e).into(), (*e).into())))
        .collect();
    SettingPage::new("New Chats").groups(vec![
        SettingGroup::new().items(vec![
            SettingItem::new(
                "Permission mode",
                SettingField::dropdown(
                    modes,
                    |cx| {
                        ChatSettings::get(cx)
                            .permission_mode
                            .clone()
                            .unwrap_or_default()
                            .into()
                    },
                    |value, cx| {
                        chat_ui::update_settings(cx, |s| s.permission_mode = optional(value))
                    },
                ),
            )
            .description(
                "The mode a new chat starts in, for agents with permission modes (Claude Code, \
                 ACP agents). An empty chat switches at once.",
            ),
            SettingItem::new(
                "Effort",
                SettingField::dropdown(
                    efforts,
                    |cx| {
                        ChatSettings::get(cx)
                            .effort
                            .clone()
                            .unwrap_or_default()
                            .into()
                    },
                    |value, cx| chat_ui::update_settings(cx, |s| s.effort = optional(value)),
                ),
            )
            .description(
                "How hard the model thinks in a new chat, for agents and models that support it.",
            ),
        ]),
        SettingGroup::new().title("Per agent").items(vec![
            SettingItem::new(
                "Slash commands and skills",
                SettingField::render(|_, _, _| {
                    Button::new("chat-settings-agents")
                        .small()
                        .outline()
                        .label("Agent Onboarding")
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::AgentOnboarding));
                            });
                        })
                }),
            )
            .description(
                "Each agent's own chat commands and skill folders are set when you edit it.",
            ),
        ]),
    ])
}

fn notifications_page() -> SettingPage {
    SettingPage::new("Notifications").groups(vec![SettingGroup::new().items(vec![
        SettingItem::new(
            "Notify when the agent finishes or needs you",
            SettingField::switch(
                |cx| ChatSettings::get(cx).notifications,
                |on, cx| chat_ui::update_settings(cx, |s| s.notifications = on),
            ),
        )
        .description(
            "A system notification and a Dock badge, while Bellona is in the background.",
        ),
    ])])
}
