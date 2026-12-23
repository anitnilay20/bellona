//! The Command Center's settings page. Every field reads and writes
//! [`OrchestratorSettings`], which saves them and redraws open views, so changes apply at
//! once.

use gpui_kit::component::{
    IconName,
    setting::{
        NumberFieldOptions, SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage,
        Settings as SettingsView, SettingsState,
    },
};
use gpui_kit::*;

use crate::settings::{
    Choice, Density, Gamification, InputPlacement, MapStyle, NeedsPlacement, OrchestratorSettings,
    View, update_settings,
};

pub struct SettingsPage {
    focus_handle: FocusHandle,
    state: Entity<SettingsState>,
    embedded: bool,
}

/// The pages, in the order [`SettingsPage`] shows them, for an app that lists them in its
/// own sidebar (see [`SettingsPage::set_embedded`]).
pub const SETTINGS_PAGES: [&str; 3] = ["Command Center", "Game & Sound", "Notifications"];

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
            "orchestrator-settings-embedded"
        } else {
            "orchestrator-settings"
        };
        let view = SettingsView::new(id).state(&self.state).pages([
            layout_page(),
            game_page(),
            notifications_page(),
        ]);
        if self.embedded {
            without_sidebar(view)
        } else {
            view.into_any_element()
        }
    }
}

// --------------------------------------------------------------------- helpers

fn settings(cx: &App) -> &OrchestratorSettings {
    OrchestratorSettings::get(cx)
}

/// A dropdown over every value of `T`.
fn choice<T: Choice>(
    get: impl Fn(&OrchestratorSettings) -> T + 'static,
    set: impl Fn(&mut OrchestratorSettings, T) + 'static,
) -> SettingField<SharedString> {
    let options = T::ALL
        .iter()
        .map(|c| (SharedString::from(c.key()), SharedString::from(c.label())))
        .collect();
    SettingField::dropdown(
        options,
        move |cx| get(settings(cx)).key().into(),
        move |v, cx| {
            if let Some(v) = T::from_key(&v) {
                update_settings(cx, |s| set(s, v))
            }
        },
    )
}

fn minutes(
    max: f64,
    get: impl Fn(&OrchestratorSettings) -> u32 + 'static,
    set: impl Fn(&mut OrchestratorSettings, u32) + 'static,
) -> SettingField<f64> {
    SettingField::number_input(
        NumberFieldOptions {
            min: 1.0,
            max,
            step: 1.0,
        },
        move |cx| get(settings(cx)) as f64,
        move |v, cx| update_settings(cx, |s| set(s, v.clamp(1.0, max) as u32)),
    )
}

// ----------------------------------------------------------------------- pages

fn layout_page() -> SettingPage {
    SettingPage::new(SETTINGS_PAGES[0])
        .icon(IconName::LayoutDashboard)
        .default_open(true)
        .group(
            SettingGroup::new()
                .title("Layout")
                .item(
                    SettingItem::new("View", choice(|s| s.view, |s, v: View| s.view = v))
                        .description("What the main area shows when the Command Center opens."),
                )
                .item(
                    SettingItem::new(
                        "Map style",
                        choice(|s| s.map_style, |s, v: MapStyle| s.map_style = v),
                    )
                    .description("A 2.5D tabletop with standing pieces, or the flat map."),
                )
                .item(
                    SettingItem::new(
                        "Waiting items",
                        choice(
                            |s| s.needs_placement,
                            |s, v: NeedsPlacement| s.needs_placement = v,
                        ),
                    )
                    .description("Where the things only you can decide appear."),
                )
                .item(
                    SettingItem::new(
                        "Orchestrator input",
                        choice(|s| s.input, |s, v: InputPlacement| s.input = v),
                    )
                    .description("Where you hand work to the orchestrator and ask it questions."),
                )
                .item(
                    SettingItem::new(
                        "Density",
                        choice(|s| s.density, |s, v: Density| s.density = v),
                    )
                    .description("How much each card and unit shows."),
                ),
        )
}

fn game_page() -> SettingPage {
    SettingPage::new(SETTINGS_PAGES[1])
        .icon(IconName::Star)
        .group(
            SettingGroup::new()
                .item(
                    SettingItem::new(
                        "Game elements",
                        choice(|s| s.gamification, |s, v: Gamification| s.gamification = v),
                    )
                    .description(
                        "Off: plain dots, nothing moves. Light: emotes, streaks and the recap. \
                     Full: levels and XP for quests merged without rework, one level-up offer a \
                     day, and gentle motion (none while the system's Reduce motion is on).",
                    ),
                )
                .item(
                    SettingItem::new(
                        "Sound",
                        SettingField::switch(
                            |cx| settings(cx).sound,
                            |v, cx| update_settings(cx, |s| s.sound = v),
                        ),
                    )
                    .description(
                        "A soft chime when something starts waiting on you, and a rising tone \
                         when a PR merges. Never at Off.",
                    ),
                ),
        )
}

fn notifications_page() -> SettingPage {
    SettingPage::new(SETTINGS_PAGES[2])
        .icon(IconName::Bell)
        .group(
            SettingGroup::new()
                .item(
                    SettingItem::new(
                        "System notifications",
                        SettingField::switch(
                            |cx| settings(cx).system_notifications,
                            |v, cx| update_settings(cx, |s| s.system_notifications = v),
                        ),
                    )
                    .description(
                        "One grouped notification for new waiting items, failures and merges \
                     while the app is in the background, and yesterday's recap each morning.",
                    ),
                )
                .item(
                    SettingItem::new(
                        "Digest after (minutes)",
                        minutes(
                            120.0,
                            |s| s.digest_threshold_min,
                            |s, v| s.digest_threshold_min = v,
                        ),
                    )
                    .description(
                        "While you're away this long, new waiting items are gathered into one \
                     digest instead of a notification each.",
                    ),
                )
                .item(
                    SettingItem::new(
                        "Remind after (minutes)",
                        minutes(
                            240.0,
                            |s| s.reminder_threshold_min,
                            |s, v| s.reminder_threshold_min = v,
                        ),
                    )
                    .description("A reminder for an item that's still waiting after this long."),
                )
                .item(
                    SettingItem::new(
                        "Pick a coordinator for me after (minutes)",
                        SettingField::number_input(
                            NumberFieldOptions {
                                min: 0.0,
                                max: 1440.0,
                                step: 1.0,
                            },
                            |cx| settings(cx).auto_route_after_min as f64,
                            |v, cx| {
                                update_settings(cx, |s| {
                                    s.auto_route_after_min = v.clamp(0.0, 1440.0) as u32
                                })
                            },
                        ),
                    )
                    .description(
                        "When nobody owns a task and you haven't said which coordinator takes \
                         it, the orchestrator sends it to its best guess after this long and \
                         asks you in the Inbox to check. 0 waits for you.",
                    ),
                ),
        )
}
