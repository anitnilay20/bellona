//! The settings page, shown in its own tab (`gpui://settings`).
//!
//! Every field reads and writes [`AppState`]'s settings, which saves them and notifies
//! open windows, so changes apply immediately.

use bellona_components::DesignButton as _;
use browser_core::{
    Settings,
    passkeys::PasskeySummary,
    settings::{PasskeyProvider, SearchEngine, StartupBehavior, ThemeChoice},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    setting::{
        NumberFieldOptions, SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage,
        Settings as SettingsView, SettingsState,
    },
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::{
    agent::{Agent, AgentStatus},
    blocker::BlockerStatus,
    state::{AppState, PasskeyMode},
};

pub struct SettingsPage {
    focus_handle: FocusHandle,
    state: Entity<SettingsState>,
    embedded: bool,
}

/// The pages, in the order [`SettingsPage`] shows them, for an app that lists them in its
/// own sidebar (see [`SettingsPage::set_embedded`]).
pub const SETTINGS_PAGES: [&str; 8] = [
    "General",
    "Appearance",
    "Privacy & Security",
    "Passkeys",
    "Downloads",
    "AI Agents",
    "Import",
    "About",
];

impl SettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            focus_handle: cx.focus_handle(),
            state: cx.new(|cx| SettingsState::new(window, cx)),
            embedded: false,
        })
    }

    /// Show one page at a time, without the page list and search, for an app that lists
    /// [`SETTINGS_PAGES`] in its own sidebar and picks one with [`Self::select_page`].
    pub fn set_embedded(&mut self, embedded: bool, cx: &mut Context<Self>) {
        self.embedded = embedded;
        cx.notify();
    }

    /// The index in [`SETTINGS_PAGES`] of the page on display.
    pub fn selected_page(&self, cx: &App) -> usize {
        self.state.read(cx).selected_index().page_ix
    }

    pub fn select_page(&mut self, page_ix: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.set_selected_index(
                SelectIndex {
                    page_ix,
                    group_ix: None,
                },
                cx,
            )
        });
    }
}

/// `view` without its sidebar: no width, nothing drawn, no search.
fn without_sidebar(view: SettingsView) -> AnyElement {
    let hidden = StyleRefinement {
        display: Some(Display::None),
        ..Default::default()
    };
    let view = view
        .searchable(false)
        .sidebar_width(px(0.))
        .sidebar_size_range(px(0.)..px(0.))
        .sidebar_style(&hidden);
    // The sidebar's resize handle still draws a hairline at the page's left edge.
    div()
        .size_full()
        .overflow_hidden()
        .child(div().size_full().ml(px(-2.)).child(view))
        .into_any_element()
}

impl Focusable for SettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let id = if self.embedded {
            "browser-settings-embedded"
        } else {
            "browser-settings"
        };
        let view = SettingsView::new(id).state(&self.state).pages([
            general_page(),
            appearance_page(),
            privacy_page(),
            passkeys_page(),
            downloads_page(),
            agents_page(),
            super::import_page::import_page(),
            about_page(),
        ]);
        if self.embedded {
            without_sidebar(view)
        } else {
            view.into_any_element()
        }
    }
}

// --------------------------------------------------------------------- helpers

fn settings(cx: &App) -> &Settings {
    AppState::settings(cx)
}

fn options<T: Copy>(
    all: &[T],
    key: impl Fn(T) -> String,
    label: impl Fn(T) -> &'static str,
) -> Vec<(SharedString, SharedString)> {
    all.iter()
        .map(|v| (key(*v).into(), label(*v).into()))
        .collect()
}

fn switch(
    get: impl Fn(&Settings) -> bool + 'static,
    set: impl Fn(&mut Settings, bool) + 'static,
) -> SettingField<bool> {
    SettingField::switch(
        move |cx| get(settings(cx)),
        move |v, cx| AppState::update_settings(cx, |s| set(s, v)),
    )
}

fn text(
    get: impl Fn(&Settings) -> String + 'static,
    set: impl Fn(&mut Settings, String) + 'static,
) -> SettingField<SharedString> {
    SettingField::input(
        move |cx| get(settings(cx)).into(),
        move |v: SharedString, cx| AppState::update_settings(cx, |s| set(s, v.to_string())),
    )
}

pub(super) fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

// ----------------------------------------------------------------------- pages

fn general_page() -> SettingPage {
    SettingPage::new("General")
        .icon(IconName::Globe)
        .default_open(true)
        .group(
            SettingGroup::new()
                .title("Start up")
                .item(
                    SettingItem::new(
                        "On startup",
                        SettingField::dropdown(
                            options(&StartupBehavior::ALL, StartupBehavior::key, StartupBehavior::label),
                            |cx| settings(cx).startup.key().into(),
                            |v, cx| {
                                if let Some(v) = StartupBehavior::from_key(&v) {
                                    AppState::update_settings(cx, |s| s.startup = v)
                                }
                            },
                        ),
                    )
                    .description("What new windows show when the browser launches."),
                )
                .item(
                    SettingItem::new(
                        "Home page",
                        text(|s| s.homepage.clone(), |s, v| s.homepage = v),
                    )
                    .description("Opened by new tabs and the Home command."),
                ),
        )
        .group(
            SettingGroup::new()
                .title("Search")
                .item(
                    SettingItem::new(
                        "Search engine",
                        SettingField::dropdown(
                            options(&SearchEngine::ALL, SearchEngine::key, SearchEngine::label),
                            |cx| settings(cx).search_engine.key().into(),
                            |v, cx| {
                                if let Some(v) = SearchEngine::from_key(&v) {
                                    AppState::update_settings(cx, |s| s.search_engine = v)
                                }
                            },
                        ),
                    )
                    .description("Used for anything you type in the address bar that isn't a URL."),
                )
                .item(
                    SettingItem::new(
                        "Search engine suggestions",
                        switch(|s| s.search_suggestions, |s, v| s.search_suggestions = v),
                    )
                    .description(
                        "Sends what you type to the search engine while you type. Web addresses and \
                         anything that looks like an email or a key are never sent.",
                    ),
                ),
        )
        .group(
            SettingGroup::new()
                .title("Tabs")
                .item(
                    SettingItem::new(
                        "Open links from pages in the background",
                        switch(|s| s.open_new_tabs_in_background, |s, v| s.open_new_tabs_in_background = v),
                    )
                    .description("Links that open a new window become a tab without switching to it."),
                )
                .item(SettingItem::new(
                    "Swipe between pages",
                    switch(|s| s.swipe_navigation, |s, v| s.swipe_navigation = v),
                ).description("Two-finger swipe goes back and forward. Applies to new tabs.")),
        )
}

fn appearance_page() -> SettingPage {
    SettingPage::new("Appearance")
        .icon(IconName::Palette)
        .group(
            SettingGroup::new()
                .item(
                    SettingItem::new(
                        "Theme",
                        SettingField::dropdown(
                            options(&ThemeChoice::ALL, ThemeChoice::key, ThemeChoice::label),
                            |cx| settings(cx).theme.key().into(),
                            |v, cx| {
                                if let Some(v) = ThemeChoice::from_key(&v) {
                                    AppState::update_settings(cx, |s| s.theme = v)
                                }
                            },
                        ),
                    )
                    .description("Also sets the color scheme pages see."),
                )
                .item(SettingItem::new(
                    "Show bookmarks bar",
                    switch(|s| s.show_bookmarks_bar, |s, v| s.show_bookmarks_bar = v),
                ))
                .item(
                    SettingItem::new(
                        "Default zoom (%)",
                        SettingField::number_input(
                            NumberFieldOptions {
                                min: 25.0,
                                max: 300.0,
                                step: 10.0,
                            },
                            |cx| (settings(cx).default_zoom * 100.0).round(),
                            |v, cx| {
                                AppState::update_settings(cx, |s| {
                                    s.default_zoom = (v / 100.0).clamp(0.25, 3.0)
                                })
                            },
                        ),
                    )
                    .description("Zoom level for new tabs."),
                ),
        )
}

fn privacy_page() -> SettingPage {
    SettingPage::new("Privacy & Security")
        .icon(IconName::EyeOff)
        .group(
            SettingGroup::new()
                .title("History")
                .item(SettingItem::new(
                    "Save browsing history",
                    switch(|s| s.save_history, |s, v| s.save_history = v),
                ))
                .item(SettingItem::render(|_, _, cx| {
                    let count = AppState::get(cx).library.history.len();
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(
                            v_flex()
                                .child("Browsing history")
                                .child(muted(format!("{count} pages remembered"), cx)),
                        )
                        .child(
                            Button::new("clear-history")
                                .sm()
                                .label("Clear history")
                                .disabled(count == 0)
                                .cursor_pointer()
                                .on_click(|_, window, cx| {
                                    cx.global_mut::<AppState>().library.clear_history();
                                    window.push_notification(
                                        Notification::success("History cleared"),
                                        cx,
                                    );
                                }),
                        )
                })),
        )
        .group(content_blocking_group())
        .group(
            SettingGroup::new()
                .title("Bookmarks")
                .item(SettingItem::render(|_, _, cx| {
                    const SHOWN: usize = 300;
                    let all = &AppState::get(cx).library.bookmarks;
                    if all.is_empty() {
                        return v_flex().child(muted(
                            "No bookmarks yet. Press ⌘D on a page to add one.",
                            cx,
                        ));
                    }
                    let hidden = all.len().saturating_sub(SHOWN);
                    let bookmarks: Vec<_> = all.iter().take(SHOWN).cloned().collect();
                    v_flex()
                        .w_full()
                        .gap_1()
                        .children(bookmarks.into_iter().enumerate().map(|(ix, b)| {
                            let detail = if b.folder.is_empty() {
                                b.url.clone()
                            } else {
                                format!("{} · {}", b.folder, b.url)
                            };
                            let url = b.url.clone();
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().truncate().child(b.label()))
                                        .child(muted(detail, cx).truncate()),
                                )
                                .child(
                                    Button::new(("remove-bookmark", ix))
                                        .icon_sm()
                                        .dim()
                                        .ghost()
                                        .icon(IconName::Delete)
                                        .tooltip("Remove bookmark")
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            cx.global_mut::<AppState>()
                                                .library
                                                .remove_bookmark(&url);
                                        }),
                                )
                        }))
                        .when(hidden > 0, |el| {
                            el.child(muted(format!("and {hidden} more"), cx))
                        })
                })),
        )
        .group(
            SettingGroup::new().title("Developer").item(
                SettingItem::new(
                    "Enable developer tools",
                    switch(|s| s.developer_tools, |s, v| s.developer_tools = v),
                )
                .description("Web Inspector (⌥⌘I). Applies to new tabs."),
            ),
        )
}

fn passkeys_page() -> SettingPage {
    SettingPage::new("Passkeys")
        .icon(IconName::User)
        .group(
            SettingGroup::new()
                .title("Provider")
                .item(
                    SettingItem::new(
                        "Passkey provider",
                        SettingField::dropdown(
                            options(&PasskeyProvider::ALL, PasskeyProvider::key, PasskeyProvider::label),
                            |cx| settings(cx).passkey_provider.key().into(),
                            |v, cx| {
                                if let Some(v) = PasskeyProvider::from_key(&v) {
                                    AppState::update_settings(cx, |s| s.passkey_provider = v)
                                }
                            },
                        ),
                    )
                    .description("Who answers when a site asks to create or use a passkey. Applies to pages loaded after the change."),
                )
                .item(
                    SettingItem::new(
                        "Always verify with Touch ID or password",
                        switch(|s| s.passkey_always_verify, |s, v| s.passkey_always_verify = v),
                    )
                    .description("When off, verification is asked for only when a site requires it."),
                )
                .item(SettingItem::render(|_, _, cx| {
                    let state = AppState::get(cx);
                    let active = match state.passkey_mode() {
                        PasskeyMode::Hybrid => {
                            "Active: Mobile device (FIDO2 Hybrid / caBLE v2 QR code + Bluetooth proximity).".to_string()
                        }
                        PasskeyMode::BuiltIn => format!(
                            "Active: GPUI Browser's built-in authenticator. Keys are stored in your {}.",
                            state.passkeys.storage_location()
                        ),
                        PasskeyMode::System => "Active: system passkeys through WebKit.".to_string(),
                        PasskeyMode::Off => "Passkeys are turned off.".to_string(),
                    };
                    let system = if state.system_passkeys_available {
                        "System passkeys are available: this app is signed with the browser passkey entitlement."
                    } else {
                        "System passkeys (iCloud Keychain, security keys, phones) need the app signed with \
                         com.apple.developer.web-browser.public-key-credential, which this build isn't."
                    };
                    v_flex().gap_1().child(div().text_sm().child(active)).child(muted(system, cx))
                })),
        )
        .group(
            SettingGroup::new()
                .title("Saved passkeys")
                .item(SettingItem::render(|_, _, cx| render_saved_passkeys(cx))),
        )
}

fn render_saved_passkeys(cx: &mut App) -> Div {
    let list = AppState::get(cx).passkeys.list();
    let passkeys: Vec<PasskeySummary> = match list {
        Ok(list) => list,
        Err(err) => {
            return v_flex().child(muted(format!("Couldn't read saved passkeys: {err}"), cx));
        }
    };
    if passkeys.is_empty() {
        return v_flex().child(muted(
            "No passkeys yet. When a site offers to create one, GPUI Browser will save it here.",
            cx,
        ));
    }
    v_flex().w_full().gap_2().children(passkeys.into_iter().enumerate().map(|(ix, p)| {
        let id = p.credential_id.clone();
        let detail = match p.last_used_at {
            Some(t) => format!("{} · last used {}", p.rp_id, relative_time(t)),
            None => format!("{} · created {}", p.rp_id, relative_time(p.created_at)),
        };
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(p.account_label()))
                    .child(muted(detail, cx)),
            )
            .child(
                Button::new(("delete-passkey", ix)).icon_sm().dim()
                    .ghost()
                    .icon(IconName::Delete)
                    .tooltip("Delete passkey")
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        let result = cx.global_mut::<AppState>().passkeys.delete(&id);
                        let note = match result {
                            Ok(()) => Notification::success(
                                "Passkey deleted. The site may still list it until you remove it there too.",
                            ),
                            Err(err) => Notification::error(format!("Couldn't delete passkey: {err}")),
                        };
                        window.push_notification(note, cx);
                    }),
            )
    }))
}

fn downloads_page() -> SettingPage {
    SettingPage::new("Downloads")
        .icon(IconName::FolderOpen)
        .group(
            SettingGroup::new().item(
                SettingItem::new(
                    "Download folder",
                    text(|s| s.download_dir.clone(), |s, v| s.download_dir = v),
                )
                .description("Leave empty for your Downloads folder. ~ means your home folder."),
            ),
        )
}

fn agents_page() -> SettingPage {
    use browser_core::agent as core_agent;

    SettingPage::new("AI Agents")
        .icon(gpui_kit::assets::IconName::Bot)
        .group(
            SettingGroup::new()
                .title("Agent control")
                .description(
                    "Runs an MCP server on this Mac (127.0.0.1 only) so AI agents such as Claude Code can open \
                     tabs, read pages, click, type and take screenshots. Agents act as you on every site you are \
                     signed in to, so connect only agents you trust.",
                )
                .item(SettingItem::new(
                    "Let AI agents control this browser",
                    switch(|s| s.agent_enabled, |s, v| s.agent_enabled = v),
                ))
                .item(
                    SettingItem::new(
                        "Port",
                        SettingField::number_input(
                            NumberFieldOptions { min: 1024.0, max: 65535.0, step: 1.0 },
                            |cx| settings(cx).agent_port as f64,
                            |v, cx| AppState::update_settings(cx, |s| s.agent_port = v.clamp(1024.0, 65535.0) as u16),
                        ),
                    )
                    .description("Agents connect to http://127.0.0.1:<port>/mcp."),
                )
                .item(SettingItem::render(|_, _, cx| {
                    let agent = Agent::get(cx);
                    let status = match &agent.status {
                        AgentStatus::Off => "Off.".to_string(),
                        AgentStatus::Running { port } => {
                            let calls = match agent.calls {
                                0 => "no commands yet".to_string(),
                                1 => "1 command so far".to_string(),
                                n => format!("{n} commands so far"),
                            };
                            format!("Running at {}, {calls}.", core_agent::endpoint(*port))
                        }
                        AgentStatus::Failed(err) => format!("Not running: {err}"),
                    };
                    muted(status, cx)
                })),
        )
        .group(
            SettingGroup::new()
                .title("Connect an agent")
                .description("Agents must send the access token. Copying puts it on the clipboard.")
                .item(SettingItem::render(|_, _, cx| {
                    let agent = Agent::get(cx);
                    let port = settings(cx).agent_port;
                    let token = agent.token.clone();
                    let running = matches!(agent.status, AgentStatus::Running { .. });
                    let masked = core_agent::claude_code_command(port, "••••••••");
                    let command = token.as_deref().map(|t| core_agent::claude_code_command(port, t));
                    let config = token.as_deref().map(|t| core_agent::json_config(port, t));
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(div().child("Claude Code"))
                        .child(
                            div()
                                .w_full()
                                .px_2()
                                .py_1p5()
                                .rounded(px(6.))
                                .bg(cx.theme().muted)
                                .font_family("Menlo")
                                .text_xs()
                                .child(masked),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("copy-claude-command").sm()
                                        .icon(IconName::Copy)
                                        .label("Copy command")
                                        .disabled(command.is_none() || !running)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            if let Some(command) = &command {
                                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                                                window.push_notification(
                                                    Notification::info("Copied. Paste it into a terminal to add the browser to Claude Code."),
                                                    cx,
                                                );
                                            }
                                        }),
                                )
                                .child(
                                    Button::new("copy-json-config").sm()
                                        .icon(IconName::Copy)
                                        .label("Copy JSON config")
                                        .disabled(config.is_none() || !running)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            if let Some(config) = &config {
                                                cx.write_to_clipboard(ClipboardItem::new_string(config.clone()));
                                                window.push_notification(
                                                    Notification::info("Copied an mcpServers entry for clients configured with JSON."),
                                                    cx,
                                                );
                                            }
                                        }),
                                )
                                .child(
                                    Button::new("reset-agent-token").sm().quiet()
                                        .ghost()
                                        .label("Reset token")
                                        .disabled(token.is_none())
                                        .cursor_pointer()
                                        .on_click(|_, window, cx| {
                                            crate::agent::reset_token(cx);
                                            window.push_notification(
                                                Notification::info("New token made. Connected agents must be set up again."),
                                                cx,
                                            );
                                        }),
                                ),
                        )
                        .when(!running, |el| el.child(muted("Turn on agent control to connect an agent.", cx)))
                })),
        )
}

fn about_page() -> SettingPage {
    SettingPage::new("About")
        .icon(IconName::Info)
        .group(SettingGroup::new().item(SettingItem::render(|_, _, cx| {
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_lg()
                        .child(format!("GPUI Browser {}", env!("CARGO_PKG_VERSION"))),
                )
                .child(muted(
                    "An experiment built with GPUI Kit, gpui-webview and wry. Pages render in the \
                     system web view (WKWebView on macOS).",
                    cx,
                ))
                .child(muted(
                    format!(
                        "Settings and library: {}",
                        browser_core::paths::data_dir().display()
                    ),
                    cx,
                ))
        })))
}

fn content_blocking_group() -> SettingGroup {
    SettingGroup::new()
        .title("Content blocking")
        .description("Blocked natively by WebKit before pages load. Lists update every few days.")
        .item(
            SettingItem::new("Block ads", switch(|s| s.block_ads, |s, v| s.block_ads = v))
                .description("EasyList plus a built-in list of major ad networks."),
        )
        .item(
            SettingItem::new(
                "Block trackers",
                switch(|s| s.block_trackers, |s, v| s.block_trackers = v),
            )
            .description("EasyPrivacy: analytics, tracking pixels and fingerprinting scripts."),
        )
        .item(SettingItem::render(|_, _, cx| {
            let blocker = crate::blocker::Blocker::get(cx);
            let busy = blocker.is_busy();
            let status = match &blocker.status {
                BlockerStatus::Off => "Off.".to_string(),
                BlockerStatus::Preparing => "Updating filter lists…".to_string(),
                BlockerStatus::Ready {
                    rules,
                    lists,
                    updated,
                    network_only,
                } => {
                    let mut text = format!("Active: {} rules", group_digits(*rules));
                    if !lists.is_empty() {
                        text.push_str(&format!(" from {}", lists.join(" and ")));
                    }
                    if let Some(updated) =
                        updated.and_then(|u| u.duration_since(std::time::UNIX_EPOCH).ok())
                    {
                        text.push_str(&format!(", updated {}", relative_time(updated.as_secs())));
                    }
                    text.push('.');
                    if *network_only {
                        text.push_str(" Element hiding is off because WebKit rejected a rule.");
                    }
                    text
                }
                BlockerStatus::Failed(err) => format!("Not active: {err}"),
            };
            let warnings = blocker.warnings.clone();
            v_flex()
                .w_full()
                .gap_2()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(muted(status, cx)))
                        .child(
                            Button::new("update-filter-lists")
                                .sm()
                                .label("Update now")
                                .loading(busy)
                                .disabled(busy || !settings(cx).blocker_config().enabled())
                                .cursor_pointer()
                                .on_click(|_, _, cx| crate::blocker::refresh(cx, true)),
                        ),
                )
                .children(warnings.into_iter().map(|w| muted(w, cx)))
        }))
        .item(SettingItem::render(|_, _, cx| {
            let sites = settings(cx).adblock_allowlist.clone();
            v_flex()
                .w_full()
                .gap_1()
                .child(div().child("Allowed sites"))
                .when(sites.is_empty(), |el| {
                    el.child(muted(
                        "None. Use the shield in the address bar to allow ads on a site.",
                        cx,
                    ))
                })
                .children(sites.into_iter().enumerate().map(|(ix, site)| {
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(site.clone()))
                        .child(
                            Button::new(("remove-allowed-site", ix))
                                .icon_sm()
                                .dim()
                                .ghost()
                                .icon(IconName::Delete)
                                .tooltip("Block ads on this site again")
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    AppState::update_settings(cx, |s| {
                                        s.adblock_allowlist.retain(|d| *d != site)
                                    })
                                }),
                        )
                }))
        }))
}

fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn relative_time(unix: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(unix);
    let secs = now.saturating_sub(unix);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}
