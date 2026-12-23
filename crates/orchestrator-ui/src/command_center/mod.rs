//! The Command Center (§5): the health line, the digest, the content area (world map,
//! Quest board, Mission feed or coordinator roster), the waiting items ("Needs you") and the
//! input to the orchestrator, built from [`crate::components`] over [`Store`]'s snapshot.
//!
//! Each view lives in its own file as more `impl CommandCenter`: [`board`], [`map`],
//! [`feed`], [`roster`] and [`dock`].

mod board;
mod chrome;
mod composer;
mod coordinator;
mod dock;
mod empty;
mod feed;
mod inbox;
mod live;
mod map;
mod markdown_input;
mod new_coordinator;
mod quest;
mod recap;
mod roster;
mod talk;
mod worker;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    list::ListItem,
    popover::Popover,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive,
    model::{Actor, Need, NeedAnswer, PauseMode, Snapshot, UnixSecs, WorkerLine},
    notify::{Seen, ToastAction},
    runtime::PauseScope,
    screens::{CoordinatorTab, InboxFilter},
    text::{self, FeedFilter},
};

use crate::{
    actions::*,
    components::{DigestBar, Gates, NeedCard, NeedCardMode, ReduceMotion, theme},
    settings::{
        Gamification, InputPlacement, NeedsPlacement, OrchestratorSettings, View, update_settings,
    },
    store::Store,
};

pub use board::BoardFilter;
pub use chrome::{SidebarCoordinator, SidebarSummary, coordinator_mark};
pub use composer::{AgentChoice, ModelChoice, set_agent_choices};
pub use map::MapState;

/// The inset of what floats over the canvas (the decision card, the dock).
const FLOAT_INSET: f32 = 16.;

/// Room left under lists for the dock floating over them: its reply line, the input
/// with its pickers, the where-it-runs row, and the inset (≈ 160 px).
const DOCK_ROOM: f32 = 176.;

/// How long a toast stays.
const TOAST_SECS: u64 = 4;

/// How long the Undo toast after an answer stays.
const UNDO_SECS: u64 = 5;

/// How long Snooze holds an item.
const SNOOZE_SECS: i64 = 3600;

pub enum CommandCenterEvent {
    /// The user asked for settings; the host shows its settings page for the Command
    /// Center (or [`crate::settings_page::SettingsPage`]).
    OpenSettings,
    /// The open waiting-item count changed (for the Dock badge and the rail icon).
    NeedsCountChanged(usize),
    /// The screen changed (the host may follow it in its title or route).
    Navigated(Screen),
    /// A worker's screen opened. The host may give its chat for the worker
    /// ([`CommandCenter::set_worker_chat`]); without one, the screen shows the worker's
    /// history and a composer.
    OpenWorkerChat { coordinator: String, worker: String },
    /// Open the project rules editor ([`crate::RulesView`]).
    OpenRules,
    /// Start onboarding a project (the empty state, or a cross-project choice).
    OpenProjectOnboarding,
    /// Split a coordinator's folders into a new one: the host opens its project's Domains
    /// with the Split panel on it. `title` is its Domain's name.
    SplitCoordinator {
        project: String,
        coordinator: String,
        title: String,
    },
    /// Scan a project for its coordinators: the host opens the project's Domains step
    /// (the No-coordinators state).
    ScanProject { project: String },
    /// Link another orchestrator's projects (the No-projects state).
    LinkOrchestrator,
    /// Ask the orchestrator that owns `project` for a read + dispatch link.
    RequestLink { project: String },
    /// A grouped system notification: `2 need you · 1 failed · 4 merged` and one line of
    /// detail. The host shows it when the app is in the background.
    Notify { title: String, body: String },
}

/// What a pausing row in the controls menu does.
#[derive(Clone, Copy)]
enum Pausing {
    StopDispatches,
    PauseAll,
    Resume,
}

/// A home view a host's sidebar links to ([`CommandCenter::home_links`]).
#[derive(Clone, Debug, PartialEq)]
pub struct HomeLink {
    pub label: &'static str,
    pub icon: IconName,
    /// Opens the map (else the board, or the one view the setting names).
    pub map: bool,
    /// It shows now, with no other screen over it.
    pub active: bool,
}

/// Which screen the Command Center shows. Inbox, Quest detail, the Coordinator view and
/// the worker preview open over the Command Center itself ([`Screen::Home`]); Back returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Inbox,
    Quest(String),
    Coordinator(String),
    /// The standalone window's stand-in for a host's worker chat.
    Worker {
        coordinator: String,
        worker: String,
    },
    /// The daily recap.
    Recap,
    /// Every worker's updates in one stream, filtered by coordinator and task.
    Live,
    /// The New coordinator form, also for changing one's folders and guards.
    NewCoordinator {
        project: String,
    },
}

impl Screen {
    pub fn title(&self) -> String {
        match self {
            Self::Home => "Command Center".into(),
            Self::Inbox => "Inbox".into(),
            Self::Quest(_) => "Quest".into(),
            Self::Coordinator(id) => id.clone(),
            Self::Worker { worker, .. } => worker.clone(),
            Self::Recap => "Daily recap".into(),
            Self::Live => "Live feed".into(),
            Self::NewCoordinator { .. } => "Coordinator".into(),
        }
    }
}

/// How much of each worker's output the quest screen shows.
const QUEST_LINES: usize = 40;

/// How much of a worker's history its screen shows.
const HISTORY_LINES: usize = 200;

/// Builds the side chat with a coordinator (Coordinator view's right island). The host
/// provides it; `orchestrator-ui` doesn't depend on the chat.
pub type ChatFactory = Rc<dyn Fn(&str, &mut Window, &mut App) -> AnyView>;

/// What the content area shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Map,
    Board,
    Feed(FeedFilter),
    Roster,
}

pub struct CommandCenter {
    focus_handle: FocusHandle,
    needs_focus: FocusHandle,
    /// The Inbox was just opened: give its list the keys on the next frame.
    focus_inbox: bool,
    /// Index into the open waiting items.
    selected: usize,
    /// The option picked for the selected item (else its recommendation).
    picked: Option<usize>,
    /// "Always do this": save the answer as a project rule.
    always: bool,
    /// The last item answered, snoozed or delegated, for Undo.
    last_handled: Option<String>,
    /// The last error from the runtime.
    error: Option<SharedString>,
    /// Shown as "Since you left (…)" until dismissed or the first action.
    digest_since: Option<UnixSecs>,
    /// When the window lost focus, to decide on the digest when it comes back.
    left_at: Option<(Instant, UnixSecs)>,
    /// The count last reported with [`CommandCenterEvent::NeedsCountChanged`].
    reported_needs: Option<usize>,
    /// Draws its own title bar (a window of its own) rather than sitting in a host's pane.
    standalone: bool,
    /// With the view setting "Map and board": the map (else the board).
    showing_map: bool,
    /// The feed over the map or board, opened from the since-you-looked chip or the digest.
    feed_overlay: Option<FeedFilter>,
    /// The filter when the view setting is the feed.
    feed_filter: FeedFilter,
    board_filter: BoardFilter,
    /// The Live feed: each worker's lines, its filter, the posts shown, the open chat.
    live: live::LiveState,
    map: MapState,
    /// The orchestrator input, in the dock, the ⌘K bar or the side panel: markdown, and
    /// as many lines as it takes.
    dock: Entity<TextareaState>,
    /// Files attached with the input's `+`, sent with the next task.
    dock_files: Vec<std::path::PathBuf>,
    /// Images pasted or dropped into the input, sent with the next task as file paths.
    dock_images: Vec<dock::DockImage>,
    /// The height the dock was dragged to, in rows (`None`: it grows with the text).
    dock_rows: Option<usize>,
    /// Where pasted images are saved ([`Self::set_attachments_dir`]).
    attachments_dir: Option<std::path::PathBuf>,
    cmdk_open: bool,
    toast: Option<SharedString>,
    /// Bumped by each toast, so an older one's timer doesn't hide a newer toast.
    toast_epoch: u64,
    roster_hover: Option<String>,
    /// Screens opened over Home, last on top.
    screens: Vec<Screen>,
    inbox_filter: InboxFilter,
    /// Items handled in the Inbox this visit, shown as one-line receipts with Undo.
    receipts: Vec<String>,
    /// The Inbox's free-text answer.
    reply: Entity<TextareaState>,
    /// The reply field had focus at the last render: the list drops its single-key
    /// shortcuts.
    replying: bool,
    /// The waiting item whose explanation is open in the Inbox.
    explaining: Option<String>,
    /// The conversation with the orchestrator is expanded.
    talk_open: bool,
    /// The dock's reply line shows up to three lines (else one).
    reply_expanded: bool,
    /// The floating card whose "Why me?" is open.
    why_open: Option<String>,
    /// The floating card shows its keyboard legend.
    keys_open: bool,
    /// The dock's pickers, sent with the next task.
    picks: orchestrator_core::runtime::TaskPicks,
    /// The agent whose models the dock's agent picker shows (`""`: the coordinator's).
    agent_preview: Option<String>,
    talk_scroll: ScrollHandle,
    /// Lines in the conversation at the last draw, to follow new ones.
    talk_seen: std::cell::Cell<usize>,
    /// The box in a coordinator's chat, its scroll, and its lines at the last draw.
    coord_input: Entity<InputState>,
    coord_scroll: ScrollHandle,
    coord_seen: std::cell::Cell<usize>,
    inbox_scroll: ScrollHandle,
    /// The Inbox item last scrolled into view.
    inbox_scrolled: std::cell::Cell<Option<usize>>,
    /// The toast offers Undo.
    toast_undo: bool,
    /// The toast's one action (a notification's Open or View).
    toast_action: Option<ToastAction>,
    /// What the user has been told about (notifications), from the first render.
    seen: Option<Seen>,
    /// The option picked on each cross-project card (else its recommendation).
    access_choices: HashMap<String, usize>,
    coordinator_tab: CoordinatorTab,
    chat_factory: Option<ChatFactory>,
    chats: HashMap<String, AnyView>,
    /// The open worker's history, newest last, refreshed while its screen shows.
    worker_history: Vec<WorkerLine>,
    /// Bumped each time a worker opens, so an older refresh loop stops.
    history_epoch: u64,
    /// The open quest's workers' recent output, by (coordinator, worker), refreshed while
    /// its screen shows.
    quest_history: HashMap<(String, String), Vec<WorkerLine>>,
    /// Bumped each time a quest opens, so an older refresh loop stops.
    quest_epoch: u64,
    /// The host's chat for a worker (coordinator, worker), shown on its screen in place
    /// of the history and composer.
    worker_chat: Option<(String, String, AnyView)>,
    /// What the user writes to the open worker.
    worker_input: Entity<InputState>,
    /// Narrows the quest's Reassign coordinator menu (a project can have hundreds).
    reassign_filter: Entity<InputState>,
    /// The New coordinator form, while it's open.
    form: Option<new_coordinator::CoordinatorForm>,
    _subscriptions: Vec<Subscription>,
    #[cfg(feature = "fixtures")]
    simulate: Option<Simulation>,
}

#[cfg(feature = "fixtures")]
struct Simulation {
    scenario: orchestrator_core::fixtures::Scenario,
    step: u8,
}

impl EventEmitter<CommandCenterEvent> for CommandCenter {}

impl Focusable for CommandCenter {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.needs_focus.clone()
    }
}

impl CommandCenter {
    pub fn new(standalone: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        orchestrator_core::text::set_utc_offset(recap::utc_offset());
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.on_activation(window.is_window_active(), cx)
        });
        let dock = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, markdown_input::ROWS)
                .submit_on_enter(true)
                .placeholder(
                    "Ask the orchestrator, or paste a ticket or link…  (⇧Enter for a new line)",
                )
        });
        let enter = cx.subscribe_in(&dock, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                // Enter sends, except inside an open ``` block; ⇧Enter is a new line.
                InputEvent::PressEnter {
                    shift: false,
                    secondary: false,
                } => {
                    let (open, theme) = {
                        let d = this.dock.read(cx);
                        (
                            markdown_input::in_open_fence(d.value().as_ref(), d.cursor()),
                            cx.theme().clone(),
                        )
                    };
                    if open {
                        this.dock.update(cx, |d, cx| d.insert("\n", window, cx));
                        this.highlight_dock(&theme, cx);
                    } else {
                        this.send_dispatch(window, cx);
                    }
                }
                // ⇧Enter in a list or quote carries it on to the new line.
                InputEvent::PressEnter {
                    shift: true,
                    secondary: false,
                } => this.dock_new_line(window, cx),
                InputEvent::Change => {
                    let theme = cx.theme().clone();
                    this.highlight_dock(&theme, cx);
                    // A new message: the last one's refusal no longer applies.
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        // Enter sends; ⇧Enter is a new line. Send shows beside it once there's text.
        let reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("Reply in your own words… (r · ⇧Enter for a new line)")
        });
        let reply_events = cx.subscribe_in(
            &reply,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter {
                    shift: false,
                    secondary: false,
                } => this.send_reply(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        let worker_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Message this worker… (enter sends)")
        });
        let worker_events = cx.subscribe_in(
            &worker_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.send_worker_message(window, cx);
                }
            },
        );
        let coord_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Ask it, or give it a task… (enter sends)")
        });
        let coord_events = cx.subscribe_in(
            &coord_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.send_coordinator_message(window, cx);
                }
            },
        );
        let (live, live_subs) = live::LiveState::new(window, cx);
        let reassign_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search coordinators…"));
        let reassign_events = cx.subscribe(&reassign_filter, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        Self {
            focus_handle: cx.focus_handle(),
            needs_focus: cx.focus_handle(),
            focus_inbox: false,
            selected: 0,
            picked: None,
            always: false,
            last_handled: None,
            error: None,
            digest_since: None,
            left_at: None,
            reported_needs: None,
            standalone,
            showing_map: true,
            feed_overlay: None,
            feed_filter: FeedFilter::All,
            board_filter: BoardFilter::default(),
            map: MapState::default(),
            dock,
            dock_files: Vec::new(),
            dock_images: Vec::new(),
            dock_rows: None,
            attachments_dir: None,
            cmdk_open: false,
            toast: None,
            toast_epoch: 0,
            roster_hover: None,
            screens: Vec::new(),
            live,
            inbox_filter: InboxFilter::All,
            receipts: Vec::new(),
            reply,
            replying: false,
            explaining: None,
            talk_open: false,
            reply_expanded: false,
            why_open: None,
            keys_open: false,
            picks: Default::default(),
            agent_preview: None,
            talk_scroll: ScrollHandle::new(),
            talk_seen: std::cell::Cell::new(0),
            coord_input,
            coord_scroll: ScrollHandle::new(),
            coord_seen: std::cell::Cell::new(0),
            inbox_scroll: ScrollHandle::new(),
            inbox_scrolled: std::cell::Cell::new(None),
            toast_undo: false,
            toast_action: None,
            seen: None,
            access_choices: HashMap::new(),
            coordinator_tab: CoordinatorTab::default(),
            chat_factory: None,
            chats: HashMap::new(),
            worker_history: Vec::new(),
            history_epoch: 0,
            quest_history: HashMap::new(),
            quest_epoch: 0,
            worker_chat: None,
            worker_input,
            form: None,
            reassign_filter,
            _subscriptions: [
                activation,
                coord_events,
                enter,
                reply_events,
                worker_events,
                reassign_events,
            ]
            .into_iter()
            .chain(live_subs)
            .collect(),
            #[cfg(feature = "fixtures")]
            simulate: None,
        }
    }

    /// Shows the scenario picker and the Simulate button (the standalone window).
    #[cfg(feature = "fixtures")]
    pub fn with_simulation(mut self, scenario: orchestrator_core::fixtures::Scenario) -> Self {
        self.simulate = Some(Simulation { scenario, step: 0 });
        self
    }

    /// Shows the digest for what happened after `since`.
    pub fn show_digest(&mut self, since: UnixSecs, cx: &mut Context<Self>) {
        self.digest_since = Some(since);
        cx.notify();
    }

    /// Shows `text` at the bottom left of the content area for a few seconds.
    pub fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast_for(text, false, TOAST_SECS, cx);
    }

    /// The toast after an answer, snooze or delegation: 5 s with Undo.
    fn show_undo_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast_for(text, true, UNDO_SECS, cx);
    }

    fn toast_for(
        &mut self,
        text: impl Into<SharedString>,
        undo: bool,
        secs: u64,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some(text.into());
        self.toast_undo = undo;
        self.toast_action = None;
        self.toast_epoch += 1;
        let epoch = self.toast_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(secs))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_epoch == epoch {
                    this.toast = None;
                    this.toast_undo = false;
                    this.toast_action = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A notification toast with one action.
    fn show_notice_toast(
        &mut self,
        text: impl Into<SharedString>,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        self.toast_for(text, false, TOAST_SECS + 2, cx);
        self.toast_action = Some(action);
    }

    /// Tells the user what's new since the last check: one toast, one grouped system
    /// notification, and a single reminder for items waiting past the threshold. The first
    /// check only records what's there.
    fn check_notices(&mut self, s: &Snapshot, now: UnixSecs, cx: &mut Context<Self>) {
        let settings = OrchestratorSettings::get(cx).clone();
        let Some(seen) = self.seen.as_mut() else {
            self.seen = Some(Seen::new(s, now));
            self.morning_recap(s, now, &settings, cx);
            return;
        };
        let remind = Some(settings.reminder_threshold_min.max(1) as i64 * 60);
        let notices = seen.update(s, now, remind);
        let (xp, level_up) = self.check_levels(s, now, &settings, cx);
        if notices.is_empty() {
            return;
        }
        // Sound: off at Off; otherwise the user's choice. One cue per batch.
        if settings.sound && settings.gamification != Gamification::Off {
            if !notices.needs.is_empty() {
                crate::sound::play(crate::sound::Cue::Chime);
            } else if !notices.merged.is_empty() {
                crate::sound::play(crate::sound::Cue::Merged);
            }
        }
        if !notices.reminders.is_empty() {
            let events: Vec<_> = notices
                .reminders
                .iter()
                .map(|id| orchestrator_core::runtime::Event::NeedReminded {
                    need: id.clone(),
                    at: now,
                })
                .collect();
            // The snapshot is borrowed while drawing.
            cx.defer(move |cx| crate::store::apply(events, cx));
        }
        if settings.system_notifications
            && let Some((title, body)) = notices.banner(s)
        {
            cx.emit(CommandCenterEvent::Notify { title, body });
        }
        if let Some(toast) = notices.toast(s) {
            let only_merged = notices.needs.is_empty()
                && notices.reminders.is_empty()
                && notices.failed.is_empty();
            let mut text = toast.text;
            if let Some(xp) = xp.filter(|_| only_merged) {
                text = format!("{text} · {xp}");
            }
            if let Some(up) = level_up.filter(|_| only_merged) {
                text = format!("{text} · {up}");
            }
            if only_merged && settings.sound && settings.gamification != Gamification::Off {
                text = format!("{text} · ♪ merged chime");
            }
            self.show_notice_toast(text, toast.action, cx);
        }
    }

    /// Credits merged quests, shows coordinators' levels, and raises at most one level-up
    /// item a day (spec §8, R16). Returns, when levels are shown, the XP just earned
    /// (`billing +40 XP`) and who just levelled up (`docs reached Lv 2`).
    fn check_levels(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        settings: &OrchestratorSettings,
        cx: &mut Context<Self>,
    ) -> (Option<String>, Option<String>) {
        use orchestrator_core::levels;
        use orchestrator_core::runtime::Event;
        const DAY: i64 = 86_400;
        let show = Gates::get(cx).levels;
        let mut progress = settings.levels.clone();
        // The first run starts the count: history earns nothing.
        if progress.credited.is_empty() && progress.xp.is_empty() {
            progress.skip_merged(s);
        }
        let credits = progress.credit(s);
        let earned = match credits.as_slice() {
            [] => None,
            [c] => Some(format!("{} +{} XP", c.coordinator, c.xp)),
            [first, ..] if credits.iter().all(|c| c.xp == first.xp) => Some(format!(
                "+{} XP to {}",
                first.xp,
                credits
                    .iter()
                    .map(|c| c.coordinator.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            _ => Some(format!("+{} XP", credits.iter().map(|c| c.xp).sum::<u32>())),
        };
        let ups = progress.level_ups(s, now);
        progress.prune_held(now - DAY);
        let reached = ups
            .iter()
            .map(|u| format!("{} reached Lv {}", u.coordinator, u.level))
            .collect::<Vec<_>>();
        let mut events = Vec::new();
        // Off and Light hide levels: their level-ups pass without an item or a recap line.
        if show {
            if !ups.is_empty() {
                let today = (now + recap::utc_offset()).div_euclid(DAY);
                progress.route(s, ups, today);
            }
            // Today's offer, raised now or again after a restart, until it's answered.
            if let Some(need) = progress.pending_need(s) {
                events.push(Event::NeedRaised(Box::new(need)));
            }
        }
        for c in &s.coordinators {
            let Some(xp) = progress.xp.get(&c.id) else {
                continue;
            };
            let (level, pct) = levels::level_for(*xp);
            if (level, pct) != (c.level, c.xp_pct) {
                let mut c = c.clone();
                (c.level, c.xp_pct) = (level, pct);
                events.push(Event::CoordinatorUpdated(Box::new(c)));
            }
        }
        if !events.is_empty() {
            // The snapshot is borrowed while drawing.
            cx.defer(move |cx| crate::store::apply(events, cx));
        }
        if progress != settings.levels {
            cx.defer(move |cx| update_settings(cx, |s| s.levels = progress));
        }
        if show {
            (earned, (!reached.is_empty()).then(|| reached.join(", ")))
        } else {
            (None, None)
        }
    }

    /// Once a day, from 6 am, a notification with yesterday's recap.
    fn morning_recap(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        settings: &OrchestratorSettings,
        cx: &mut Context<Self>,
    ) {
        const DAY: i64 = 86_400;
        let local = now + recap::utc_offset();
        let today = local.div_euclid(DAY);
        if settings.last_recap_day >= today || local.rem_euclid(DAY) < 6 * 3600 {
            return;
        }
        // The first day only starts the count.
        if settings.last_recap_day > 0 && settings.system_notifications {
            let r = orchestrator_core::recap::recap(s, now - DAY, recap::utc_offset());
            let open = r.still_open.len();
            cx.emit(CommandCenterEvent::Notify {
                title: format!("Yesterday: {}", r.headline(false).to_lowercase()),
                body: format!(
                    "{} · {open} still open · open the Daily recap for more",
                    r.stats
                        .last()
                        .map_or(String::new(), |(label, value)| format!("{label} {value}"))
                ),
            });
        }
        cx.defer(move |cx| update_settings(cx, |s| s.last_recap_day = today));
    }

    /// Sets the factory for the coordinator side chat (Coordinator view).
    pub fn set_chat_factory(&mut self, factory: ChatFactory, cx: &mut Context<Self>) {
        self.chat_factory = Some(factory);
        self.chats.clear();
        cx.notify();
    }

    /// The screen on top.
    pub fn screen(&self) -> Screen {
        self.screens.last().cloned().unwrap_or(Screen::Home)
    }

    /// Opens `screen` over the current one (Home clears the stack).
    pub fn navigate(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.digest_since = None;
        self.cmdk_open = false;
        self.error = None;
        if screen == Screen::Home {
            self.screens.clear();
        } else if self.screens.last() != Some(&screen) {
            if matches!(screen, Screen::Coordinator(_)) {
                self.coordinator_tab = CoordinatorTab::default();
            }
            self.screens.push(screen.clone());
        }
        if screen == Screen::Inbox {
            // Its 1–3 / Enter shortcuts work as soon as it opens.
            self.focus_inbox = true;
        } else {
            self.receipts.clear();
        }
        cx.emit(CommandCenterEvent::Navigated(self.screen()));
        self.follow_quest(cx);
        self.follow_live(cx);
        cx.notify();
    }

    /// Opens `screen` straight over Home, as a host's sidebar link does: Back goes home.
    pub fn open_page(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.screens.clear();
        self.navigate(screen, cx);
    }

    /// Back to the previous screen.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        self.screens.pop();
        self.receipts.clear();
        self.error = None;
        cx.emit(CommandCenterEvent::Navigated(self.screen()));
        self.follow_quest(cx);
        self.follow_live(cx);
        cx.notify();
    }

    /// While a quest's screen shows, keeps what each of its workers is writing current
    /// (every second and a half, from the runtime).
    fn follow_quest(&mut self, cx: &mut Context<Self>) {
        let Some(Screen::Quest(quest)) = self.screens.last().cloned() else {
            return;
        };
        self.quest_epoch += 1;
        self.quest_history.clear();
        let epoch = self.quest_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                let open = this.update(cx, |this, cx| {
                    if this.quest_epoch != epoch
                        || this.screens.last() != Some(&Screen::Quest(quest.clone()))
                    {
                        return false;
                    }
                    let Some(store) = Self::store(cx) else {
                        return true;
                    };
                    let workers: Vec<(String, String)> = store
                        .read()
                        .workers()
                        .filter(|(_, w)| w.quest.as_deref() == Some(quest.as_str()))
                        .map(|(c, w)| (c.id.clone(), w.slug.clone()))
                        .collect();
                    let Some(rt) = store.runtime() else {
                        return true;
                    };
                    let history: HashMap<(String, String), Vec<WorkerLine>> = workers
                        .into_iter()
                        .map(|(c, w)| {
                            let lines = rt.worker_history(&c, &w, QUEST_LINES);
                            ((c, w), lines)
                        })
                        .collect();
                    if history != this.quest_history {
                        this.quest_history = history;
                        cx.notify();
                    }
                    true
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
            }
        })
        .detach();
    }

    /// Opens the Inbox on every open item, focused on `need` when given.
    pub fn open_inbox_at(&mut self, need: Option<&str>, cx: &mut Context<Self>) {
        self.inbox_filter = InboxFilter::All;
        if let Some(store) = Self::store(cx) {
            let s = store.read();
            if let Some(ix) = need.and_then(|id| {
                derive::open_needs(&s, store.now())
                    .iter()
                    .position(|n| n.id == id)
            }) {
                self.selected = ix;
                self.picked = None;
                self.always = false;
            }
        }
        // Scrolled to again even when it was the selection already.
        self.inbox_scrolled.set(None);
        self.navigate(Screen::Inbox, cx);
    }

    /// Opens the Inbox straight over Home, as a host's sidebar link does: Back goes home.
    pub fn open_inbox_page(&mut self, cx: &mut Context<Self>) {
        self.screens.clear();
        self.open_inbox_at(None, cx);
    }

    /// What the dispatcher is routing: the task waiting on the user first, else the oldest
    /// one still in intake or planning.
    pub fn open_dispatcher(&mut self, cx: &mut Context<Self>) {
        let Some(store) = Self::store(cx) else {
            return;
        };
        let quest = {
            let now = store.now();
            let s = store.read();
            let routing: Vec<&orchestrator_core::model::Quest> = s
                .quests
                .iter()
                .filter(|q| q.stage <= orchestrator_core::model::Stage::Planning)
                .collect();
            routing
                .iter()
                .find(|q| orchestrator_core::screens::quest_need(&s, q, now).is_some())
                .or_else(|| {
                    routing
                        .iter()
                        .min_by_key(|q| q.events.iter().map(|e| e.at).min())
                })
                .map(|q| q.id.clone())
        };
        match quest {
            Some(id) => self.open_quest(id, cx),
            None => self.show_toast("Nothing to route right now.", cx),
        }
    }

    pub fn open_quest(&mut self, id: impl Into<String>, cx: &mut Context<Self>) {
        self.navigate(Screen::Quest(id.into()), cx);
    }

    pub fn open_coordinator(&mut self, id: impl Into<String>, cx: &mut Context<Self>) {
        // Over the Live feed, a coordinator (from the sidebar) filters it instead.
        if self.screen() == Screen::Live {
            return self.live_toggle_coordinator(id.into(), cx);
        }
        self.navigate(Screen::Coordinator(id.into()), cx);
    }

    /// Opens a worker's screen (its history from the runtime, kept current while it shows)
    /// and tells the host, which may show its own chat for it too.
    pub fn open_worker(
        &mut self,
        coordinator: impl Into<String>,
        worker: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let (coordinator, worker) = (coordinator.into(), worker.into());
        self.worker_chat = None;
        cx.emit(CommandCenterEvent::OpenWorkerChat {
            coordinator: coordinator.clone(),
            worker: worker.clone(),
        });
        let screen = Screen::Worker {
            coordinator: coordinator.clone(),
            worker: worker.clone(),
        };
        self.navigate(screen.clone(), cx);
        self.worker_history.clear();
        self.history_epoch += 1;
        let epoch = self.history_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                let open = this.update(cx, |this, cx| {
                    if this.history_epoch != epoch || this.screens.last() != Some(&screen) {
                        return false;
                    }
                    let history = Self::store(cx)
                        .and_then(|s| s.runtime())
                        .map(|r| r.worker_history(&coordinator, &worker, HISTORY_LINES))
                        .unwrap_or_default();
                    if history != this.worker_history {
                        this.worker_history = history;
                        cx.notify();
                    }
                    true
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    /// Shows the host's chat for a worker on its screen.
    pub fn set_worker_chat(
        &mut self,
        coordinator: impl Into<String>,
        worker: impl Into<String>,
        chat: AnyView,
        cx: &mut Context<Self>,
    ) {
        self.worker_chat = Some((coordinator.into(), worker.into(), chat));
        cx.notify();
    }

    /// The host's chat for this worker, if it gave one.
    pub(super) fn chat_for(&self, coordinator: &str, worker: &str) -> Option<AnyView> {
        self.worker_chat
            .as_ref()
            .filter(|(c, w, _)| c == coordinator && w == worker)
            .map(|(_, _, chat)| chat.clone())
    }

    /// Sends what's in the worker screen's composer to that worker.
    fn send_worker_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Screen::Worker {
            coordinator,
            worker,
        }) = self.screens.last().cloned()
        else {
            return;
        };
        let text = self.worker_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.run(cx, |rt| rt.message_worker(&coordinator, &worker, &text)) {
            self.worker_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            if let Some(runtime) = Self::store(cx).and_then(|s| s.runtime()) {
                self.worker_history = runtime.worker_history(&coordinator, &worker, HISTORY_LINES);
            }
            self.show_toast(format!("Sent to {worker}"), cx);
        }
    }

    /// Opens the feed over the current view.
    pub fn open_feed(&mut self, filter: FeedFilter, cx: &mut Context<Self>) {
        self.digest_since = None;
        self.feed_overlay = Some(filter);
        cx.notify();
    }

    /// The home views a host's sidebar links to: Map and Board when the view setting is
    /// "Map and board", else the one view it names. `active` is the one showing now.
    pub fn home_links(&self, cx: &App) -> Vec<HomeLink> {
        let home = self.screen() == Screen::Home;
        let shown = self.shown(cx);
        let link = |label, icon, map, is: bool| HomeLink {
            label,
            icon,
            map,
            active: home && is,
        };
        match OrchestratorSettings::get(cx).view {
            View::MapBoard | View::Map | View::Board => {
                let view = OrchestratorSettings::get(cx).view;
                let mut links = Vec::new();
                if view != View::Board {
                    links.push(link("Map", IconName::Map, true, shown == Shown::Map));
                }
                if view != View::Map {
                    links.push(link(
                        "Board",
                        IconName::LayoutDashboard,
                        false,
                        shown == Shown::Board,
                    ));
                }
                links
            }
            View::Feed => vec![link(
                "Feed",
                IconName::MessageSquare,
                false,
                matches!(shown, Shown::Feed(_)),
            )],
            View::Roster => vec![link("Roster", IconName::Bot, false, shown == Shown::Roster)],
        }
    }

    /// Goes home to one of [`Self::home_links`]: `map` picks the map over the board.
    /// Shows or hides coordinators with nothing to do, on the map and in the sidebar.
    pub fn toggle_inactive(&mut self, cx: &mut Context<Self>) {
        update_settings(cx, |s| s.show_inactive = !s.show_inactive);
        cx.notify();
    }

    pub fn open_home(&mut self, map: bool, cx: &mut Context<Self>) {
        self.feed_overlay = None;
        self.showing_map = map;
        self.navigate(Screen::Home, cx);
    }

    fn shown(&self, cx: &App) -> Shown {
        if let Some(filter) = self.feed_overlay {
            return Shown::Feed(filter);
        }
        match OrchestratorSettings::get(cx).view {
            View::Map => Shown::Map,
            View::Board => Shown::Board,
            View::MapBoard if self.showing_map => Shown::Map,
            View::MapBoard => Shown::Board,
            View::Feed => Shown::Feed(self.feed_filter),
            View::Roster => Shown::Roster,
        }
    }

    fn on_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        let now = Self::store(cx).map_or(0, |s| s.now());
        if !active {
            self.left_at = Some((Instant::now(), now));
            return;
        }
        // Reduce motion is changed in System Settings, so look again on the way back.
        let reduce = ReduceMotion::system();
        if cx.try_global::<ReduceMotion>().map(|r| r.0) != Some(reduce.0) {
            cx.set_global(reduce);
            cx.notify();
        }
        let threshold = OrchestratorSettings::get(cx).digest_threshold_min as u64;
        if let Some((left, since)) = self.left_at.take()
            && left.elapsed() >= Duration::from_secs(threshold * 60)
        {
            self.show_digest(since, cx);
        }
    }

    fn store(cx: &App) -> Option<Store> {
        Store::global(cx).cloned()
    }

    /// Runs `f` against the runtime, then redraws or shows its error. Any action hides
    /// the digest.
    fn run(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&dyn orchestrator_core::runtime::Runtime) -> anyhow::Result<()>,
    ) -> bool {
        self.digest_since = None;
        let Some(runtime) = Self::store(cx).and_then(|s| s.runtime()) else {
            self.error = Some("No runtime is connected.".into());
            cx.notify();
            return false;
        };
        let ok = match f(runtime.as_ref()) {
            Ok(()) => {
                self.error = None;
                true
            }
            Err(err) => {
                self.error = Some(err.to_string().into());
                false
            }
        };
        crate::store::changed(cx);
        cx.notify();
        ok
    }

    /// The open items the keys move through: the Inbox's group when it lists open items,
    /// else every open item.
    fn nav_needs<'a>(&self, s: &'a Snapshot, now: UnixSecs) -> Vec<&'a Need> {
        match self.screen() {
            Screen::Inbox if self.inbox_filter.is_open() => {
                orchestrator_core::screens::inbox_needs(s, now, self.inbox_filter)
            }
            _ => derive::open_needs(s, now),
        }
    }

    /// The id, option count and recommendation of the selected open item.
    fn selected_need(&self, cx: &App) -> Option<(String, usize, usize)> {
        let store = Self::store(cx)?;
        let s = store.read();
        let needs = self.nav_needs(&s, store.now());
        let need = needs.get(self.selected.min(needs.len().saturating_sub(1)))?;
        Some((need.id.clone(), need.options.len(), need.recommended))
    }

    /// Remembers `id` for Undo, shows its receipt in the Inbox and the Undo toast.
    fn after_handling(&mut self, id: String, cx: &mut Context<Self>) {
        let receipt = Self::store(cx).and_then(|store| {
            let s = store.read();
            s.needs
                .iter()
                .find(|n| n.id == id)
                .map(orchestrator_core::screens::receipt)
        });
        if self.screen() == Screen::Inbox && !self.receipts.contains(&id) {
            self.receipts.push(id.clone());
        }
        self.last_handled = Some(id);
        self.picked = None;
        self.always = false;
        if let Some(receipt) = receipt {
            self.show_undo_toast(receipt, cx);
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.selected != ix {
            self.selected = ix;
            self.picked = None;
            self.always = false;
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ actions

    fn pause_all(&mut self, _: &PauseAll, _: &mut Window, cx: &mut Context<Self>) {
        self.run(cx, |rt| rt.pause(PauseScope::Workspace(PauseMode::All)));
    }

    fn stop_new_dispatches(
        &mut self,
        _: &StopNewDispatches,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run(cx, |rt| {
            rt.pause(PauseScope::Workspace(PauseMode::Dispatch))
        });
    }

    fn resume(&mut self, _: &Resume, _: &mut Window, cx: &mut Context<Self>) {
        let mode = Self::store(cx)
            .and_then(|s| s.read().workspace.paused)
            .unwrap_or(PauseMode::All);
        self.run(cx, |rt| rt.resume(PauseScope::Workspace(mode)));
    }

    fn next_need(&mut self, _: &NextNeed, _: &mut Window, cx: &mut Context<Self>) {
        let count = Self::store(cx).map_or(0, |s| self.nav_needs(&s.read(), s.now()).len());
        if self.selected + 1 < count {
            self.select(self.selected + 1, cx);
        }
    }

    fn prev_need(&mut self, _: &PrevNeed, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected > 0 {
            self.select(self.selected - 1, cx);
        }
    }

    fn pick(&mut self, option: usize, cx: &mut Context<Self>) {
        if let Some((_, count, _)) = self.selected_need(cx)
            && option < count
        {
            self.picked = Some(option);
            cx.notify();
        }
    }

    /// When the item `id`'s choice `option` copies text (a sign-in code), copies it and
    /// says so instead of answering; the item stays open.
    fn copy_instead(&mut self, id: &str, option: usize, cx: &mut Context<Self>) -> bool {
        let text = Self::store(cx).and_then(|store| {
            let s = store.read();
            let need = s.needs.iter().find(|n| n.id == id)?;
            let option = need.options.get(option)?;
            orchestrator_core::talk::copied(option).map(str::to_string)
        });
        let Some(text) = text else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.show_toast(format!("Copied {text}"), cx);
        true
    }

    fn answer(&mut self, option: Option<usize>, cx: &mut Context<Self>) {
        let Some((id, _, recommended)) = self.selected_need(cx) else {
            return;
        };
        let pick = option.or(self.picked).unwrap_or(recommended);
        if self.copy_instead(&id, pick, cx) {
            return;
        }
        let now = Self::store(cx).map_or(0, |s| s.now());
        let answer = NeedAnswer {
            option: Some(option.or(self.picked).unwrap_or(recommended)),
            text: None,
            by: Actor::user(),
            at: now,
        };
        let always = self.always;
        if self.run(cx, |rt| rt.answer(&id, answer, always)) {
            self.after_handling(id, cx);
        }
    }

    /// Sends the option just picked as the answer to the selected item.
    pub(super) fn answer_picked(&mut self, cx: &mut Context<Self>) {
        self.answer(None, cx);
    }

    /// Sends the reply field's text as the answer to the selected item.
    pub(super) fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some((id, ..)) = self.selected_need(cx) else {
            return;
        };
        let now = Self::store(cx).map_or(0, |s| s.now());
        let answer = NeedAnswer {
            option: None,
            text: Some(text),
            by: Actor::user(),
            at: now,
        };
        let always = self.always;
        if self.run(cx, |rt| rt.answer(&id, answer, always)) {
            self.reply
                .update(cx, |input, cx| input.set_value("", window, cx));
            window.focus(&self.needs_focus, cx);
            self.after_handling(id, cx);
        }
    }

    /// `r`: write an answer. Opens the Inbox on the item first when it isn't showing.
    /// Whether the selected item is an offer (a level-up), which takes no reply, no
    /// "Always do this" and no delegation.
    fn selected_is_offer(&self, cx: &App) -> bool {
        let Some((id, ..)) = self.selected_need(cx) else {
            return false;
        };
        Self::store(cx).is_some_and(|store| {
            store
                .read()
                .needs
                .iter()
                .any(|n| n.id == id && n.kind.is_offer())
        })
    }

    fn reply_action(&mut self, _: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_is_offer(cx) {
            return;
        }
        if self.screen() != Screen::Inbox {
            let need = self.selected_need(cx).map(|(id, ..)| id);
            self.open_inbox_at(need.as_deref(), cx);
        }
        // Drop the list's single-key shortcuts now: the field's Focus event only arrives
        // after the next frame, and the first keystrokes mustn't act on the card.
        self.replying = true;
        self.reply.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        if self.replying {
            window.focus(&self.needs_focus, cx);
            return;
        }
        if self.screen() == Screen::Live && self.live_escape(window, cx) {
            return;
        }
        if !self.screens.is_empty() {
            self.back(cx);
        }
    }

    fn send_answer(&mut self, _: &SendAnswer, _: &mut Window, cx: &mut Context<Self>) {
        self.answer(None, cx);
    }

    fn snooze(&mut self, _: &Snooze, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, ..)) = self.selected_need(cx) else {
            return;
        };
        let until = Self::store(cx).map_or(0, |s| s.now()) + SNOOZE_SECS;
        if self.run(cx, |rt| rt.snooze(&id, until)) {
            self.after_handling(id, cx);
        }
    }

    fn delegate(&mut self, _: &DelegateToOrchestrator, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, ..)) = self.selected_need(cx) else {
            return;
        };
        if self.selected_is_offer(cx) {
            return;
        }
        if self.run(cx, |rt| rt.delegate(&id)) {
            self.after_handling(id, cx);
        }
    }

    fn toggle_always(&mut self, _: &ToggleAlways, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_is_offer(cx) {
            return;
        }
        self.always = !self.always;
        cx.notify();
    }

    /// Opens or closes the explanation under a waiting item.
    pub(super) fn toggle_explain(&mut self, id: &str, cx: &mut Context<Self>) {
        self.explaining = if self.explaining.as_deref() == Some(id) {
            None
        } else {
            Some(id.to_string())
        };
        // Brings the item, now with its explanation, back into view.
        self.inbox_scrolled.set(None);
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.last_handled.take() {
            self.reopen(id, cx);
        }
    }

    /// Puts a handled item back in the list (Undo, or a receipt's Reopen).
    fn reopen(&mut self, id: String, cx: &mut Context<Self>) {
        if self.run(cx, |rt| rt.reopen(&id)) {
            self.receipts.retain(|r| *r != id);
            if self.last_handled.as_ref() == Some(&id) {
                self.last_handled = None;
            }
            self.toast = None;
            self.toast_undo = false;
        }
    }

    fn toggle_map_board(&mut self, _: &ToggleMapBoard, _: &mut Window, cx: &mut Context<Self>) {
        self.feed_overlay = None;
        self.showing_map = !self.showing_map;
        cx.notify();
    }

    fn focus_input(
        &mut self,
        _: &FocusOrchestratorInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if OrchestratorSettings::get(cx).input == InputPlacement::Cmdk {
            self.cmdk_open = !self.cmdk_open;
            if !self.cmdk_open {
                window.focus(&self.needs_focus, cx);
                cx.notify();
                return;
            }
        }
        self.dock.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Shows the home screen with the composer focused (setup's "first task").
    /// Where images pasted into the orchestrator's input are saved (the host's data
    /// folder). Without one they go to a temporary folder.
    pub fn set_attachments_dir(&mut self, dir: std::path::PathBuf) {
        self.attachments_dir = Some(dir);
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Screen::Home, cx);
        if OrchestratorSettings::get(cx).input == InputPlacement::Cmdk {
            self.cmdk_open = true;
        }
        self.dock.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(CommandCenterEvent::OpenSettings);
    }

    fn open_inbox(&mut self, _: &OpenInbox, window: &mut Window, cx: &mut Context<Self>) {
        let need = self.selected_need(cx).map(|(id, ..)| id);
        self.open_inbox_at(need.as_deref(), cx);
        window.focus(&self.needs_focus, cx);
    }

    #[cfg(feature = "fixtures")]
    fn simulate(&mut self, _: &Simulate, _: &mut Window, cx: &mut Context<Self>) {
        use orchestrator_core::fixtures;
        let Some(sim) = self.simulate.as_mut() else {
            return;
        };
        sim.step += 1;
        if sim.step > 5 {
            let scenario = sim.scenario;
            self.reset(scenario, cx);
            return;
        }
        let step = sim.step;
        if let Some(store) = Self::store(cx) {
            let events = fixtures::simulate(&store.read(), step);
            crate::store::apply(events, cx);
        }
        let levels = Gates::get(cx).levels;
        match step {
            1 => self.show_toast("CI green · #1843", cx),
            3 => self.show_toast("infra asks for approval", cx),
            4 => self.show_toast(
                if levels {
                    "Merged Usage-based billing CSV export · billing +40 XP"
                } else {
                    "Merged Usage-based billing CSV export"
                },
                cx,
            ),
            _ => cx.notify(),
        }
    }

    #[cfg(feature = "fixtures")]
    fn reset(&mut self, scenario: orchestrator_core::fixtures::Scenario, cx: &mut Context<Self>) {
        let snapshot = orchestrator_core::fixtures::snapshot(scenario);
        let looked = snapshot.workspace.last_looked_at;
        crate::store::set_snapshot(snapshot, cx);
        if let Some(sim) = self.simulate.as_mut() {
            *sim = Simulation { scenario, step: 0 };
        }
        self.selected = 0;
        self.picked = None;
        self.always = false;
        self.last_handled = None;
        self.error = None;
        self.digest_since = Some(looked);
        self.feed_overlay = None;
        self.map.selected = None;
        self.toast = None;
        self.screens.clear();
        self.receipts.clear();
        cx.notify();
    }

    // ------------------------------------------------------------------- render

    /// The top bar's controls, right to left: the controls menu (map switches and zoom,
    /// sound, pausing), Resume while paused (so the state shows), then Simulate with the
    /// scenario picker (fixtures). The links (Map, Board, Needs you, recap, rules) are the
    /// host's sidebar's ([`Self::home_links`]).
    pub fn title_controls(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        h_flex()
            .flex_none()
            .gap_2()
            .items_center()
            .children(self.simulation_controls(&theme, cx))
            // The health group, in place of the status strip (or the paused pill and
            // Resume while paused).
            .child(self.health_summary(&theme, cx))
            .child(div().w(px(1.)).h(px(16.)).bg(theme.border))
            .child(self.controls_menu(cx))
    }

    /// The controls menu, behind one icon button: a list for the knobs that used to crowd
    /// the top bar. Toggles are switches (the whole row clicks); the map's rows show only
    /// while the map is up; pausing (or resuming) is last. Pages are links in the host's
    /// sidebar, not here.
    fn controls_menu(&self, cx: &mut Context<Self>) -> Popover {
        let this = cx.entity().downgrade();
        Popover::new("controls-menu")
            .p(px(4.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("controls-menu-trigger")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .tooltip("Map, sound and pausing"),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = theme(cx);
                let Some(center) = this.upgrade() else {
                    return v_flex();
                };
                let settings = OrchestratorSettings::get(cx).clone();
                let show_inactive = settings.show_inactive;
                let map = {
                    let center = center.read(cx);
                    center.screen() == Screen::Home && center.shown(cx) == Shown::Map
                };
                let zoom = Self::store(cx).map_or(100, |s| center.read(cx).map.zoom_pct(&s.read()));
                let tabletop = settings.map_style == crate::settings::MapStyle::Tabletop;
                let paused = Self::store(cx).and_then(|s| s.read().workspace.paused);
                let text = |title: &'static str, detail: &'static str| {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().child(title))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        )
                };
                let icon = |name: IconName| {
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(gpui_kit::component::Icon::new(name).small())
                };
                // A switch row: the row and the switch both flip it.
                let switch_row = |id: &'static str,
                                  name: IconName,
                                  title: &'static str,
                                  detail: &'static str,
                                  on: bool,
                                  flip: Rc<dyn Fn(&mut App)>| {
                    let popover = popover.clone();
                    let refresh = move |cx: &mut App| popover.update(cx, |_, cx| cx.notify());
                    let (row_flip, row_refresh) = (flip.clone(), refresh.clone());
                    ListItem::new(id)
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .on_click(move |_, _, cx| {
                            row_flip(cx);
                            row_refresh(cx);
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(icon(name))
                                .child(text(title, detail))
                                .child(Switch::new((id, 1usize)).small().checked(on).on_click(
                                    move |_, _, cx| {
                                        // Clicks bubble out of a switch; the row must not
                                        // flip it back.
                                        cx.stop_propagation();
                                        flip(cx);
                                        refresh(cx);
                                    },
                                )),
                        )
                };
                let heading = |label: &'static str| {
                    div()
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label)
                };
                let divider = || div().my_1().h(px(1.)).bg(theme.border);
                // A row that acts and closes the menu (pausing and resuming).
                let action_row = |id: &'static str,
                                  name: IconName,
                                  title: &'static str,
                                  detail: &'static str,
                                  act: Pausing| {
                    let popover = popover.clone();
                    let center = center.downgrade();
                    ListItem::new(id)
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = center.update(cx, |this, cx| match act {
                                Pausing::StopDispatches => {
                                    this.stop_new_dispatches(&StopNewDispatches, window, cx)
                                }
                                Pausing::PauseAll => this.pause_all(&PauseAll, window, cx),
                                Pausing::Resume => this.resume(&Resume, window, cx),
                            });
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(icon(name))
                                .child(text(title, detail)),
                        )
                };
                let zoom_by = |delta: f32| {
                    let center = center.downgrade();
                    let popover = popover.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = center.update(cx, |this, cx| {
                            match Self::store(cx) {
                                Some(store) if delta != 0. => {
                                    this.map.step_zoom(&store.read(), delta)
                                }
                                _ => this.map.reset_camera(),
                            }
                            cx.notify();
                        });
                        popover.update(cx, |_, cx| cx.notify());
                    }
                };
                let weak = center.downgrade();
                v_flex()
                    .w(px(330.))
                    .when(map, |el| {
                        let inactive = weak.clone();
                        let style = weak.clone();
                        el.child(heading("Map"))
                            .child(switch_row(
                                "view-inactive",
                                IconName::Eye,
                                "Show inactive coordinators",
                                "Coordinators with nothing to do",
                                show_inactive,
                                Rc::new(move |cx| {
                                    let _ =
                                        inactive.update(cx, |this, cx| this.toggle_inactive(cx));
                                }),
                            ))
                            .child(switch_row(
                                "view-tabletop",
                                IconName::Sparkles,
                                "Tabletop",
                                "Show the map as a 2.5D tabletop",
                                tabletop,
                                Rc::new(move |cx| {
                                    // The camera fits the new style.
                                    let _ = style.update(cx, |this, _| this.map.reset_camera());
                                    crate::settings::update_settings(cx, |s| {
                                        s.map_style =
                                            if s.map_style == crate::settings::MapStyle::Tabletop {
                                                crate::settings::MapStyle::Flat
                                            } else {
                                                crate::settings::MapStyle::Tabletop
                                            };
                                    });
                                }),
                            ))
                            .child(
                                ListItem::new("view-zoom").px_2().py_1().child(
                                    h_flex()
                                        .w_full()
                                        .gap_2()
                                        .items_center()
                                        .child(icon(IconName::Search))
                                        .child(text("Zoom", "Click the percentage to fit"))
                                        .child(
                                            h_flex()
                                                .flex_none()
                                                .gap_1()
                                                .child(
                                                    Button::new("zoom-out")
                                                        .xsmall()
                                                        .ghost()
                                                        .icon(IconName::Minus)
                                                        .tooltip("Zoom out")
                                                        .on_click(zoom_by(-0.1)),
                                                )
                                                .child(
                                                    Button::new("zoom-reset")
                                                        .xsmall()
                                                        .ghost()
                                                        .label(format!("{zoom}%"))
                                                        .tooltip("Fit the map")
                                                        .on_click(zoom_by(0.)),
                                                )
                                                .child(
                                                    Button::new("zoom-in")
                                                        .xsmall()
                                                        .ghost()
                                                        .icon(IconName::Plus)
                                                        .tooltip("Zoom in")
                                                        .on_click(zoom_by(0.1)),
                                                ),
                                        ),
                                ),
                            )
                            .child(divider())
                    })
                    .child(switch_row(
                        "view-sound",
                        IconName::Bell,
                        "Sound",
                        "A chime when something needs you",
                        settings.sound,
                        Rc::new(|cx| update_settings(cx, |s| s.sound = !s.sound)),
                    ))
                    .child(divider())
                    .child(heading("Workers"))
                    .when(paused.is_none(), |el| {
                        el.child(action_row(
                            "controls-stop-dispatches",
                            IconName::Clock,
                            "Stop new dispatches",
                            "Running workers finish; nothing new starts",
                            Pausing::StopDispatches,
                        ))
                        .child(action_row(
                            "controls-pause-all",
                            IconName::Pause,
                            "Pause all workers now",
                            "Every running worker holds where it is",
                            Pausing::PauseAll,
                        ))
                    })
                    .when_some(paused, |el, mode| {
                        el.child(action_row(
                            "controls-resume",
                            IconName::Play,
                            "Resume",
                            match mode {
                                PauseMode::Dispatch => "New dispatches are stopped",
                                PauseMode::All => "Every worker is paused",
                            },
                            Pausing::Resume,
                        ))
                    })
            })
    }

    #[cfg(feature = "fixtures")]
    fn simulation_controls(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        use gpui_kit::component::Selectable as _;
        use orchestrator_core::fixtures::Scenario;
        let sim = self.simulate.as_ref()?;
        let current = sim.scenario;
        let step = sim.step;
        Some(
            h_flex()
                .gap_1()
                .items_center()
                .children(Scenario::ALL.into_iter().map(|scenario| {
                    Button::new(SharedString::from(format!("scenario-{scenario:?}")))
                        .xsmall()
                        .ghost()
                        .selected(scenario == current)
                        .label(format!("{scenario:?}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.reset(scenario, cx)))
                }))
                .child(
                    Button::new("simulate")
                        .xsmall()
                        .outline()
                        .label(if step == 5 {
                            "Simulate · reset".to_string()
                        } else {
                            format!("Simulate · step {}", step + 1)
                        })
                        .on_click(cx.listener(|this, _, w, cx| this.simulate(&Simulate, w, cx))),
                )
                .child(div().mx_1().w(px(1.)).h(px(16.)).bg(theme.border)),
        )
    }

    #[cfg(not(feature = "fixtures"))]
    fn simulation_controls(&self, _: &Theme, _: &mut Context<Self>) -> Option<Div> {
        None
    }

    fn needs_rail(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let needs = derive::open_needs(s, now);
        v_flex()
            .id("needs")
            .key_context(NEEDS_CONTEXT)
            .track_focus(&self.needs_focus)
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .overflow_y_scroll()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Needs you")
                    .child(
                        div()
                            .px_1p5()
                            .rounded(px(6.))
                            .text_xs()
                            .bg(theme.muted)
                            .child(needs.len().to_string()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("open-inbox")
                            .xsmall()
                            .ghost()
                            .label("Open inbox")
                            .on_click(
                                cx.listener(|this, _, w, cx| this.open_inbox(&OpenInbox, w, cx)),
                            ),
                    ),
            )
            .when(needs.is_empty(), |el| el.child(all_clear(theme)))
            .children(self.need_cards(s, now, gates, cx))
            .when_some(self.error.clone(), |el, err| {
                el.child(div().text_xs().text_color(theme.danger).child(err))
            })
            .when(!needs.is_empty(), |el| {
                el.child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if needs.iter().all(|n| n.kind.is_offer()) {
                            // Offers take a pick or a snooze, nothing else.
                            "j/k move · 1–2 pick · enter send · s snooze"
                        } else {
                            "click to open in the inbox · j/k move · 1–3 pick · enter send · s snooze · d delegate · a always"
                        }),
                )
            })
    }
}

impl CommandCenter {
    /// One compact card per open item, wired to select, focus and answer.
    fn need_cards(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        cx: &mut Context<Self>,
    ) -> Vec<NeedCard> {
        let needs = derive::open_needs(s, now);
        let selected = self.selected.min(needs.len().saturating_sub(1));
        needs
            .iter()
            .enumerate()
            .map(|(ix, need)| {
                let this = cx.entity().downgrade();
                // A card opens the Inbox on its item, where it can be explained.
                let on_click = {
                    let this = this.clone();
                    let id = need.id.clone();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            this.open_inbox_at(Some(&id), cx);
                            window.focus(&this.needs_focus, cx);
                        });
                    })
                };
                let on_answer = Rc::new(move |option: usize, _: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.select(ix, cx);
                        this.answer(Some(option), cx);
                    });
                });
                let on_reply = {
                    let this = cx.entity().downgrade();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            this.select(ix, cx);
                            this.reply_action(&Reply, window, cx);
                        });
                    })
                };
                NeedCard::new(s, need, now, NeedCardMode::Compact, gates)
                    .focused(ix == selected)
                    .picked((ix == selected).then_some(self.picked).flatten())
                    .on_click(on_click)
                    .on_answer(on_answer)
                    .on_reply(on_reply)
            })
            .collect()
    }

    /// Placement "strip": a scrolling row of 280 px cards above the content.
    fn needs_strip(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let cards = self.need_cards(s, now, gates, cx);
        h_flex()
            .id("needs")
            .key_context(NEEDS_CONTEXT)
            .track_focus(&self.needs_focus)
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .items_start()
            .border_b_1()
            .border_color(theme.border)
            .overflow_x_scroll()
            .when(cards.is_empty(), |el| {
                el.child(crate::components::pill(
                    "✓ All clear",
                    derive::Token::Ok,
                    theme,
                ))
            })
            .children(
                cards
                    .into_iter()
                    .map(|card| div().flex_none().w(px(280.)).child(card)),
            )
    }

    /// Placement "floating" (the calm Command Center): the selected item's card over the
    /// canvas, bottom right, a second card peeking behind it while more wait. Nothing at
    /// all while nothing waits.
    #[allow(clippy::too_many_arguments)]
    fn needs_floating(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        width: Pixels,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let needs = self.nav_needs(s, now);
        let selected = self.selected.min(needs.len().checked_sub(1)?);
        let need = needs[selected];
        let id = need.id.clone();
        let id_for_fade = id.clone();
        let this = cx.entity().downgrade();
        let act =
            |f: fn(&mut Self, &mut Window, &mut Context<Self>)| -> crate::components::Handler {
                let this = this.clone();
                Rc::new(move |w: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.select(selected, cx);
                        f(this, w, cx);
                    });
                })
            };
        let on_inbox = {
            let this = this.clone();
            let id = id.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.open_inbox_at(Some(&id), cx);
                    window.focus(&this.needs_focus, cx);
                });
            })
        };
        let on_answer = {
            let this = this.clone();
            Rc::new(move |option: usize, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.select(selected, cx);
                    this.answer(Some(option), cx);
                });
            })
        };
        let on_why = {
            let this = this.clone();
            let id = id.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.why_open = if this.why_open.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id.clone())
                    };
                    cx.notify();
                });
            })
        };
        let card = NeedCard::new(s, need, now, NeedCardMode::Floating, gates)
            .focused(self.needs_focus.is_focused(window))
            .picked(self.picked)
            .why_open(self.why_open.as_deref() == Some(id.as_str()))
            .keys_open(self.keys_open)
            .more(needs.len() - 1)
            .on_inbox(on_inbox)
            .on_answer(on_answer)
            .on_why(on_why)
            .on_reply(act(|this, w, cx| this.reply_action(&Reply, w, cx)))
            .on_snooze(act(|this, w, cx| this.snooze(&Snooze, w, cx)))
            .on_delegate(act(|this, w, cx| {
                this.delegate(&DelegateToOrchestrator, w, cx)
            }))
            .on_keys(act(|this, _, cx| {
                this.keys_open = !this.keys_open;
                cx.notify();
            }))
            .on_more(act(|this, _, cx| this.open_inbox_page(cx)));
        Some(
            div()
                .id("needs")
                .key_context(NEEDS_CONTEXT)
                .track_focus(&self.needs_focus)
                .absolute()
                .right(px(FLOAT_INSET))
                .bottom(px(FLOAT_INSET))
                .w(width)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| window.focus(&this.needs_focus, cx)),
                )
                // The next card, peeking out behind this one.
                .when(needs.len() > 1, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-10.))
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(48.))
                            .rounded(px(13.))
                            .bg(theme.sidebar)
                            .border_1()
                            .border_color(theme.border),
                    )
                })
                .child(chrome::fade_in(
                    div().child(card),
                    SharedString::from(format!("need-fade-{id_for_fade}")),
                    gates.motion,
                )),
        )
    }
}

/// The rail's empty state: a green check, "All clear" and one sentence.
fn all_clear(theme: &Theme) -> Div {
    v_flex()
        .pt_6()
        .gap_2()
        .items_center()
        .text_center()
        .child(
            div()
                .size(px(44.))
                .rounded_full()
                .bg(theme.success.opacity(0.15))
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.success)
                .text_lg()
                .child("✓"),
        )
        .child(div().font_weight(FontWeight::SEMIBOLD).child("All clear"))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Nothing needs you. The coordinators will ask when something does."),
        )
}

impl CommandCenter {
    /// The root: key context, focus and every action.
    fn root(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let root = v_flex()
            .key_context(COMMAND_CENTER_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(Self::pause_all))
            .on_action(cx.listener(Self::stop_new_dispatches))
            .on_action(cx.listener(Self::resume))
            .on_action(cx.listener(Self::next_need))
            .on_action(cx.listener(Self::prev_need))
            .on_action(cx.listener(|this, _: &PickOption1, _, cx| this.pick(0, cx)))
            .on_action(cx.listener(|this, _: &PickOption2, _, cx| this.pick(1, cx)))
            .on_action(cx.listener(|this, _: &PickOption3, _, cx| this.pick(2, cx)))
            .on_action(cx.listener(Self::send_answer))
            .on_action(cx.listener(Self::reply_action))
            .on_action(cx.listener(Self::snooze))
            .on_action(cx.listener(Self::delegate))
            .on_action(cx.listener(Self::toggle_always))
            .on_action(cx.listener(|this, _: &ExplainNeed, _, cx| {
                if let Some((id, ..)) = this.selected_need(cx) {
                    this.toggle_explain(&id, cx);
                }
            }))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_inbox))
            .on_action(cx.listener(Self::toggle_map_board))
            .on_action(cx.listener(Self::focus_input));
        #[cfg(feature = "fixtures")]
        let root = root.on_action(cx.listener(Self::simulate));
        root
    }

    /// The title row: the window's title bar when standalone, else a slim bar.
    fn title_row(&self, title: AnyElement, controls: Div, theme: &Theme) -> AnyElement {
        if self.standalone {
            TitleBar::new()
                .child(
                    h_flex()
                        .pr_3()
                        .flex_grow(1.)
                        .flex_basis(px(0.))
                        .min_w_0()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(title))
                        .child(controls),
                )
                .into_any_element()
        } else {
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().child(title))
                .child(controls)
                .into_any_element()
        }
    }

    /// Back, then `Command Center › Quest › …`.
    fn breadcrumb(&self, s: &Snapshot, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut crumbs = vec!["Command Center".to_string()];
        crumbs.extend(self.screens.iter().map(|screen| match screen {
            Screen::Quest(id) => s.quest(id).map_or(id.clone(), |q| q.title.clone()),
            other => other.title(),
        }));
        let last = crumbs.len() - 1;
        h_flex()
            .gap_2()
            .items_center()
            .min_w_0()
            .child(
                Button::new("back")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .label("Back")
                    .tooltip("Back (esc)")
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .items_center()
                    .text_sm()
                    .children(crumbs.into_iter().enumerate().flat_map(|(ix, crumb)| {
                        let separator = (ix > 0).then(|| {
                            div()
                                .flex_none()
                                .text_color(theme.muted_foreground)
                                .child("›")
                        });
                        let crumb = div()
                            .when(ix == last, |el| {
                                el.min_w_0().truncate().font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(ix != last, |el| {
                                el.flex_none().text_color(theme.muted_foreground)
                            })
                            .child(crumb);
                        separator.into_iter().chain([crumb])
                    })),
            )
            .into_any_element()
    }

    fn toast_element(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let text = self.toast.clone()?;
        let undo = self.toast_undo && self.last_handled.is_some();
        Some(
            h_flex()
                .absolute()
                .left(px(144.))
                .bottom(px(12.))
                .gap_2()
                .items_center()
                .px_3()
                .py_1p5()
                .rounded(px(10.))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_sm()
                .child(text)
                .when_some(self.toast_action.clone(), |el, action| {
                    el.child(
                        Button::new("toast-action")
                            .xsmall()
                            .ghost()
                            .label(action.label())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toast = None;
                                this.toast_action = None;
                                match &action {
                                    ToastAction::Need(id) => this.open_inbox_at(Some(id), cx),
                                    ToastAction::Quest(id) => this.open_quest(id.clone(), cx),
                                }
                            })),
                    )
                })
                .when(undo, |el| {
                    el.child(
                        Button::new("toast-undo")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Undo2)
                            .label("Undo")
                            .tooltip("Undo (⌘Z)")
                            .on_click(cx.listener(|this, _, w, cx| this.undo(&Undo, w, cx))),
                    )
                }),
        )
    }
}

impl Render for CommandCenter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let gates = Gates::get(cx);
        let settings = OrchestratorSettings::get(cx).clone();
        self.map.show_inactive = settings.show_inactive;
        let store = Self::store(cx)
            .unwrap_or_else(|| Store::new(Snapshot::default(), crate::store::Clock::System));
        let s = store.read();
        let now = store.now();
        // Keep the selection on a card that still exists, and tell the host the count.
        let count = derive::open_needs(&s, now).len();
        let nav = self.nav_needs(&s, now).len();
        if self.selected >= nav {
            self.selected = nav.saturating_sub(1);
            self.picked = None;
        }
        if self.reported_needs != Some(count) {
            self.reported_needs = Some(count);
            // After this frame: a host redrawn from inside our render would miss it.
            let this = cx.entity();
            cx.defer(move |cx| {
                this.update(cx, |_, cx| {
                    cx.emit(CommandCenterEvent::NeedsCountChanged(count))
                })
            });
        }
        if (self.standalone && window.focused(cx).is_none())
            || std::mem::take(&mut self.focus_inbox)
        {
            window.focus(&self.needs_focus, cx);
        }
        // While the reply field has focus, the list drops its single-key shortcuts.
        self.replying = self.reply.focus_handle(cx).is_focused(window);
        self.check_notices(&s, now, cx);

        let this = cx.entity().downgrade();
        let handler =
            |f: fn(&mut Self, &mut Window, &mut Context<Self>)| -> crate::components::Handler {
                let this = this.clone();
                Rc::new(move |w: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| f(this, w, cx));
                })
            };

        let screen = self.screen();
        if screen != Screen::Home {
            let title = self.breadcrumb(&s, &theme, cx);
            let controls = self.screen_controls(&s, &screen, &theme, cx);
            let body = match &screen {
                Screen::Inbox => self
                    .inbox_view(&s, now, gates, &theme, cx)
                    .into_any_element(),
                Screen::Quest(id) => self.quest_view(&s, id, now, &theme, cx),
                Screen::Coordinator(id) => {
                    self.coordinator_view(&s, id, now, gates, &theme, window, cx)
                }
                Screen::Worker {
                    coordinator,
                    worker,
                } => self.worker_view(&s, coordinator, worker, now, &theme, cx),
                Screen::Recap => {
                    let held = OrchestratorSettings::get(cx).levels.held.clone();
                    self.recap_view(&s, now, gates, &held, &theme, cx)
                }
                Screen::Live => self.live_view(&s, &theme, window, cx),
                Screen::NewCoordinator { .. } => self.coordinator_form_view(&s, &theme, cx),
                Screen::Home => unreachable!(),
            };
            let toast = self.toast_element(&theme, cx);
            drop(s);
            return self
                .root(&theme, cx)
                .child(self.title_row(title, controls, &theme))
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(body)
                        .children(toast),
                )
                .into_any_element();
        }

        let digest = self.digest_since.map(|since| {
            DigestBar::new(&text::digest(&s, since))
                .on_open_feed(handler(|this, _, cx| {
                    this.open_feed(FeedFilter::SinceLooked, cx)
                }))
                .on_dismiss(handler(|this, _, cx| {
                    this.digest_since = None;
                    cx.notify();
                }))
        });
        let controls = self.title_controls(cx);
        let shown = self.shown(cx);
        let back = match (self.feed_overlay.is_some(), settings.view) {
            (false, _) => None,
            (true, View::Board) => Some("Back to board"),
            (true, View::MapBoard) if !self.showing_map => Some("Back to board"),
            (true, View::Roster) => Some("Back to roster"),
            (true, _) => Some("Back to map"),
        };
        // The map fits above the floating dock.
        self.map.bottom = if settings.input == InputPlacement::Dock {
            DOCK_ROOM
        } else {
            0.0
        };
        // Narrow windows (under 1240 px) get a narrower decision card and a four-lane board.
        let narrow = window.viewport_size().width < px(1240.);
        let content = match shown {
            _ if s.projects.is_empty() => self.no_projects(&theme, cx).into_any_element(),
            _ if s.coordinators.is_empty() && s.quests.is_empty() => {
                self.no_coordinators(&s, &theme, cx).into_any_element()
            }
            _ if s.quests.is_empty() && self.feed_overlay.is_none() => {
                self.first_task(&s, &theme, window, cx).into_any_element()
            }
            Shown::Map => self.map_view(&s, now, gates, &theme, cx).into_any_element(),
            Shown::Board => self.board(&s, gates, narrow, &theme, cx).into_any_element(),
            Shown::Feed(filter) => self
                .feed_view(&s, filter, back, &theme, cx)
                .into_any_element(),
            Shown::Roster => self
                .roster_view(&s, now, gates, &theme, cx)
                .into_any_element(),
        };
        let placement = settings.needs_placement;
        let input = settings.input;
        let strip = (placement == NeedsPlacement::Strip)
            .then(|| self.needs_strip(&s, now, gates, &theme, cx));
        let card_w = px(if narrow { 280. } else { 320. });
        let floating = (placement == NeedsPlacement::Floating)
            .then(|| self.needs_floating(&s, now, gates, card_w, window, &theme, cx))
            .flatten();
        let rail = (placement == NeedsPlacement::Rail)
            .then(|| self.needs_rail(&s, now, gates, &theme, cx));
        let side_input = (input == InputPlacement::Side).then(|| {
            div()
                .p_2()
                .border_t_1()
                .border_color(theme.border)
                .child(self.talk_and_input("side", &s, &theme, cx))
        });
        // The dock floats over the canvas's bottom; its right edge clears the card.
        let dock_right = if floating.is_some() {
            card_w + px(2. * FLOAT_INSET)
        } else {
            px(FLOAT_INSET)
        };
        let dock = (input == InputPlacement::Dock)
            .then(|| self.dock_bar(&s, dock_right, gates.motion, &theme, cx));
        // Lists under the dock stop above it (the map runs under it, the board leaves
        // its own room).
        let dock_room = dock.is_some() && matches!(shown, Shown::Feed(_) | Shown::Roster);
        let cmdk = (input == InputPlacement::Cmdk && self.cmdk_open)
            .then(|| self.cmdk_bar(&s, &theme, cx));
        let toast = self.toast_element(&theme, cx);
        let access = self.access_cards(&s, now, &theme, cx);
        drop(s);

        let title = div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .child("Command Center")
            .into_any_element();
        let right_island = rail.is_some() || side_input.is_some();
        // Embedded, the host's top bar shows the title and `title_controls`.
        let title_row = self
            .standalone
            .then(|| self.title_row(title, controls, &theme));
        self.root(&theme, cx)
            .children(title_row)
            .when_some(digest, |el, d| el.child(div().px_3().pb_2().child(d)))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .children(strip)
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .when(dock_room, |el| el.pb(px(DOCK_ROOM)))
                                    .child(content)
                                    .children(dock)
                                    .children(floating)
                                    .children(cmdk)
                                    .children(toast),
                            )
                            .children(access),
                    )
                    .when(right_island, |el| {
                        let spacer = rail.is_none();
                        el.child(
                            v_flex()
                                .w(px(300.))
                                .h_full()
                                .flex_none()
                                .border_l_1()
                                .border_color(theme.border)
                                .bg(theme.sidebar)
                                .children(rail)
                                .when(spacer, |el| el.child(div().flex_1()))
                                .children(side_input),
                        )
                    }),
            )
            .into_any_element()
    }
}
