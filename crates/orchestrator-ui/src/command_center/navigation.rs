//! Moving around the Command Center: pages, the back stack, opening quests,
//! coordinators, workers and the feed, and focusing the composer.

use super::*;

impl CommandCenter {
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
    pub(super) fn follow_quest(&mut self, cx: &mut Context<Self>) {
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
        // On the map, a Mate opens in the drawer beside it (next frame, with a window).
        if self.screen() == Screen::Home && self.shown(cx) == super::Shown::Map {
            self.pending_drawer = Some(super::Who::Mate(id.into()));
            cx.notify();
            return;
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
    pub(super) fn send_worker_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn shown(&self, cx: &App) -> Shown {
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

    pub(super) fn open_settings(
        &mut self,
        _: &OpenSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(CommandCenterEvent::OpenSettings);
    }

    pub(super) fn open_inbox(
        &mut self,
        _: &OpenInbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let need = self.selected_need(cx).map(|(id, ..)| id);
        self.open_inbox_at(need.as_deref(), cx);
        window.focus(&self.needs_focus, cx);
    }

    pub(super) fn focus_input(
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

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Screen::Home, cx);
        if OrchestratorSettings::get(cx).input == InputPlacement::Cmdk {
            self.cmdk_open = true;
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

    pub(super) fn toggle_map_board(
        &mut self,
        _: &ToggleMapBoard,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.feed_overlay = None;
        self.showing_map = !self.showing_map;
        cx.notify();
    }
}
