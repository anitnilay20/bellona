//! The Command Center (§5): the health line, the digest, the content area (world map,
//! Quest board, Mission feed or coordinator roster), the waiting items ("Needs you") and the
//! input to the orchestrator, built from [`crate::components`] over [`Store`]'s snapshot.
//!
//! Each view lives in its own file as more `impl CommandCenter`: [`board`], [`map`],
//! [`feed`], [`roster`] and [`dock`].

mod answering;
mod board;
mod bubbles;
mod chrome;
mod composer;
mod controls;
mod coordinator;
mod dock;
mod drawer;
mod empty;
mod feed;
mod frame;
mod inbox;
mod live;
mod map;
mod markdown_input;
mod navigation;
mod needs_view;
mod new_coordinator;
mod notices;
mod plan;
mod quest;
mod recap;
mod roster;
mod spotlight;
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
    model::{Actor, Need, NeedAnswer, PauseMode, Snapshot, TalkFrom, UnixSecs, WorkerLine},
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
pub use drawer::Who;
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

/// What the Bellona logo reads from the Command Center.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogoSignals {
    /// Workers are paused.
    pub paused: bool,
    /// The orchestrator is busy with a request the user just sent.
    pub working: bool,
    /// Quests past planning: a rise means one was dispatched.
    pub dispatched: usize,
    /// Merged quests: a rise means one merged.
    pub merged: usize,
}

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
            Self::NewCoordinator { .. } => crate::words::words().mate,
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
    /// The role names the inputs' placeholders were last written with.
    placeholder_words: Option<orchestrator_core::agent::RoleWords>,
    /// Draws its own title bar (a window of its own) rather than sitting in a host's pane.
    standalone: bool,
    /// With the view setting "Map and board": the map (else the board).
    showing_map: bool,
    /// Map ↔ Board (and Feed, Roster): the outgoing view fades before the new one enters.
    view_switch: bellona_components::outgoing::Outgoing<Shown>,
    /// The feed over the map or board, opened from the since-you-looked chip or the digest.
    feed_overlay: Option<FeedFilter>,
    /// The filter when the view setting is the feed.
    feed_filter: FeedFilter,
    board_filter: BoardFilter,
    /// The board's drag and drop and `[` / `]` moves.
    board_dnd: board::BoardDnd,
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
    /// The toast is on its way out (it leaves the way it came).
    toast_leaving: bool,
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
    /// The side drawer beside the map, and the one closing.
    drawer: Option<drawer::Drawer>,
    drawer_closing: Option<(drawer::Drawer, f32)>,
    /// Each one's last tab, for the session.
    drawer_tabs: HashMap<drawer::Who, drawer::DrawerTab>,
    /// A drawer to open at the next frame (asked for without a window: a sidebar row).
    pending_drawer: Option<drawer::Who>,
    /// What's typed to a Mate or a Bot in the drawer (the Captain's is the dock's).
    drawer_input: Entity<TextareaState>,
    drawer_input_for: Option<drawer::Who>,
    drawer_scroll: ScrollHandle,
    drawer_seen: std::cell::Cell<usize>,
    /// The drawer's tabs: focus moves here when it opens.
    drawer_focus: FocusHandle,
    /// The speech bubbles on the map.
    bubbles: bubbles::BubbleState,
    /// The Captain's plans: the one drawn on the map, the started and the discarded.
    plans: plan::Plans,
    /// The message just sent from the dock, shown over it until the answer comes.
    sent: Option<Sent>,
    sent_seq: u64,
    _subscriptions: Vec<Subscription>,
    #[cfg(feature = "fixtures")]
    simulate: Option<Simulation>,
}

/// The message just sent from the dock.
struct Sent {
    text: String,
    /// Bumped per message, so each pill rises in.
    seq: u64,
    /// The Captain's lines when it was sent: the answer is one after them.
    lines_before: usize,
    at: Instant,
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
        // The drawer's composer for a Mate or a Bot: grows to six lines; Enter sends.
        let drawer_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("Message… (⇧Enter for a new line)")
        });
        let drawer_events = cx.subscribe_in(
            &drawer_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter {
                    shift: false,
                    secondary: false,
                } => this.send_drawer_message(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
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
            placeholder_words: None,
            standalone,
            showing_map: true,
            view_switch: Default::default(),
            feed_overlay: None,
            feed_filter: FeedFilter::All,
            board_filter: BoardFilter::default(),
            board_dnd: Default::default(),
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
            toast_leaving: false,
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
            drawer: None,
            drawer_closing: None,
            drawer_tabs: HashMap::new(),
            pending_drawer: None,
            drawer_input,
            drawer_input_for: None,
            drawer_scroll: ScrollHandle::new(),
            drawer_seen: std::cell::Cell::new(0),
            drawer_focus: cx.focus_handle(),
            bubbles: Default::default(),
            plans: Default::default(),
            sent: None,
            sent_seq: 0,
            _subscriptions: [
                activation,
                drawer_events,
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

    /// Sets the factory for the coordinator side chat (Coordinator view).
    pub fn set_chat_factory(&mut self, factory: ChatFactory, cx: &mut Context<Self>) {
        self.chat_factory = Some(factory);
        self.chats.clear();
        cx.notify();
    }

    fn on_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        let now = Self::store(cx).map_or(0, |s| s.now());
        if !active {
            self.left_at = Some((Instant::now(), now));
            // Ambient loops stop while the window is in the background.
            cx.notify();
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

    /// The inputs' placeholders, in the project's role names.
    fn set_placeholders(
        &mut self,
        w: &orchestrator_core::agent::RoleWords,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dock = format!(
            "Ask the {}, or paste a ticket or link…  (⇧Enter for a new line)",
            w.captain
        );
        self.dock
            .update(cx, |i, cx| i.set_placeholder(dock, window, cx));
        let worker = format!("Message this {}… (enter sends)", w.bot);
        self.worker_input
            .update(cx, |i, cx| i.set_placeholder(worker, window, cx));
        let mates = format!("Search {}…", w.mates());
        self.reassign_filter
            .update(cx, |i, cx| i.set_placeholder(mates, window, cx));
    }

    fn store(cx: &App) -> Option<Store> {
        Store::global(cx).cloned()
    }

    /// What the Bellona logo shows besides the waiting count.
    pub fn logo_signals(cx: &App) -> LogoSignals {
        let Some(store) = Store::global(cx) else {
            return LogoSignals::default();
        };
        let s = store.read();
        let dispatched = s
            .quests
            .iter()
            .filter(|q| {
                q.stage > orchestrator_core::model::Stage::Planning
                    && q.stage != orchestrator_core::model::Stage::Closed
            })
            .count();
        let merged = s
            .quests
            .iter()
            .filter(|q| q.stage == orchestrator_core::model::Stage::Merged)
            .count();
        LogoSignals {
            paused: s.workspace.paused.is_some(),
            working: s.talk.last().is_some_and(|l| l.pending),
            dispatched,
            merged,
        }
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
                        .sm()
                        .quiet()
                        .ghost()
                        .selected(scenario == current)
                        .label(format!("{scenario:?}"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.reset(scenario, cx)))
                }))
                .child(
                    Button::new("simulate")
                        .sm()
                        .label(if step == 5 {
                            "Simulate · reset".to_string()
                        } else {
                            format!("Simulate · step {}", step + 1)
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, w, cx| this.simulate(&Simulate, w, cx))),
                )
                .child(div().mx_1().w(px(1.)).h(px(16.)).bg(theme.border)),
        )
    }

    #[cfg(not(feature = "fixtures"))]
    fn simulation_controls(&self, _: &Theme, _: &mut Context<Self>) -> Option<Div> {
        None
    }
}

impl Render for CommandCenter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let gates = Gates::get(cx);
        let settings = OrchestratorSettings::get(cx).clone();
        self.map.show_inactive = settings.show_inactive;
        // A drawer asked for from outside (a sidebar row) opens here, with a window.
        if let Some(who) = self.pending_drawer.take() {
            self.show_drawer(who, None, window, cx);
        }
        let store = Self::store(cx)
            .unwrap_or_else(|| Store::new(Snapshot::default(), crate::store::Clock::System));
        let s = store.read();
        let now = store.now();
        let words = s.words(None);
        if self.placeholder_words.as_ref() != Some(&words) {
            self.set_placeholders(&words, window, cx);
            self.placeholder_words = Some(words.clone());
        }
        crate::words::set(words);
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
        self.update_plans(&s);
        // The sent pill leaves when the answer comes (or after a minute, whatever).
        if let Some(sent) = &self.sent {
            let in_chat =
                |l: &&orchestrator_core::model::TalkLine| orchestrator_core::talk::in_chat(l, None);
            let captain = s.talk.iter().filter(in_chat).count();
            let answered = captain > sent.lines_before
                && s.talk
                    .iter()
                    .rev()
                    .find(in_chat)
                    .is_some_and(|l| l.from == TalkFrom::Orchestrator && !l.pending);
            if answered || sent.at.elapsed() > Duration::from_secs(60) {
                self.sent = None;
            }
        }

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
        // Map ↔ Board (and Feed, Roster): the outgoing view fades out, then the incoming
        // one plays its entrance. Instant under reduce motion.
        let showing = self
            .view_switch
            .track(shown, bellona_components::motion::allowed(cx));
        if showing.fading.is_some() {
            window.request_animation_frame();
        }
        let shown = showing.view;
        let content = match shown {
            // Empty states fade in and rise 8 px.
            _ if s.projects.is_empty() => {
                let el = self.no_projects(&theme, cx);
                bellona_components::motion::appear(el, "home-empty-projects", cx)
            }
            _ if s.coordinators.is_empty() && s.quests.is_empty() => {
                let el = self.no_coordinators(&s, &theme, cx);
                bellona_components::motion::appear(el, "home-empty-coordinators", cx)
            }
            _ if s.quests.is_empty() && self.feed_overlay.is_none() => {
                let el = self.first_task(&s, &theme, window, cx);
                bellona_components::motion::appear(el, "home-empty-first-task", cx)
            }
            Shown::Map => self
                .map_view(&s, now, gates, &theme, window, cx)
                .into_any_element(),
            Shown::Board => self
                .board(&s, gates, narrow, &theme, window, cx)
                .into_any_element(),
            Shown::Feed(filter) => self
                .feed_view(&s, filter, back, &theme, cx)
                .into_any_element(),
            Shown::Roster => self
                .roster_view(&s, now, gates, &theme, cx)
                .into_any_element(),
        };
        // Switching Map, Board, Feed or Roster cross-fades the content (t-base).
        let view_key = match shown {
            Shown::Map => "map",
            Shown::Board => "board",
            Shown::Feed(_) => "feed",
            Shown::Roster => "roster",
        };
        let content = bellona_components::motion::arrive(
            div().size_full().child(content),
            SharedString::from(format!("home-view-{view_key}")),
            0.0,
            bellona_components::motion::T_BASE,
            std::time::Duration::ZERO,
            bellona_components::motion::ease,
            cx,
        );
        let content = match showing.fading {
            Some(opacity) => div()
                .size_full()
                .opacity(opacity)
                .child(content)
                .into_any_element(),
            None => content.into_any_element(),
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
        // The drawer beside the map; on its Chat tab the dock's input moves into it.
        let drawer = if shown == Shown::Map {
            self.drawer_panel(&s, now, gates, &theme, window, cx)
        } else {
            None
        };
        let on_chat = self.drawer_on_chat(cx);
        // The dock arrives like the card, 80 ms later, `e_out`: up 8 px and in.
        let dock_motion = bellona_components::motion::allowed(cx);
        let dock = (input == InputPlacement::Dock && !on_chat).then(|| {
            let bar = self.dock_bar(&s, dock_right, gates.motion, &theme, cx);
            if !dock_motion {
                return bar.into_any_element();
            }
            let lead = 80.0 / (80.0 + bellona_components::motion::T_ARRIVE.as_millis() as f32);
            bar.with_animation(
                SharedString::from(format!("dock-in-{:?}", self.screen())),
                Animation::new(bellona_components::motion::T_ARRIVE + Duration::from_millis(80)),
                move |el, d| {
                    let p = ((d - lead) / (1.0 - lead)).clamp(0.0, 1.0);
                    let e = bellona_components::motion::e_out(p);
                    el.bottom(px(FLOAT_INSET - 8.0 * (1.0 - e))).opacity(e)
                },
            )
            .into_any_element()
        });
        // Lists under the dock stop above it (the map runs under it, the board leaves
        // its own room).
        let dock_room = dock.is_some() && matches!(shown, Shown::Feed(_) | Shown::Roster);
        // What you just sent, over the dock until the answer comes.
        let sent = dock.as_ref().and_then(|_| {
            let h = bellona_components::scale::last_size("cc-dock").map_or(64.0, |s| s.1);
            self.sent_pill(FLOAT_INSET + h + 8.0, &theme, cx)
        });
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
                                    .children(sent)
                                    .children(dock)
                                    .children(floating)
                                    .children(cmdk)
                                    .children(toast),
                            )
                            .children(access),
                    )
                    .children(drawer)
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
