//! The Command Center's model, shared by every view and by the agent tools (a GPUI global).
//!
//! The host installs it once with [`install`], hands user actions to the [`Runtime`] it
//! carries, and feeds the runtime's [`Event`]s back with [`apply`]. The snapshot lives
//! behind a lock so the MCP server's thread can read it ([`crate::agent::dispatch`]).

use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use gpui_kit::{App, Global};
use orchestrator_core::{
    model::{Snapshot, UnixSecs},
    runtime::{Event, Runtime},
};

/// Where "now" comes from: the system clock, or a fixed time for fixtures and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    System,
    Fixed(UnixSecs),
}

impl Clock {
    pub fn now(self) -> UnixSecs {
        match self {
            Self::System => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as UnixSecs),
            Self::Fixed(at) => at,
        }
    }
}

#[derive(Clone)]
pub struct Store {
    snapshot: Arc<RwLock<Snapshot>>,
    clock: Clock,
    runtime: Option<Arc<dyn Runtime>>,
}

impl Global for Store {}

impl Store {
    pub fn new(snapshot: Snapshot, clock: Clock) -> Self {
        Self {
            snapshot: Arc::new(RwLock::new(snapshot)),
            clock,
            runtime: None,
        }
    }

    /// The fixtures for `scenario`, at the fixtures' fixed time, with a runtime that turns
    /// every action into events at once (no real agents).
    #[cfg(feature = "fixtures")]
    pub fn fixtures(scenario: orchestrator_core::fixtures::Scenario) -> Self {
        use orchestrator_core::fixtures;
        let mut store = Self::new(fixtures::snapshot(scenario), Clock::Fixed(fixtures::NOW));
        store.runtime = Some(Arc::new(fixtures::FixtureRuntime::new(
            store.snapshot.clone(),
        )));
        store
    }

    pub fn with_runtime(mut self, runtime: Arc<dyn Runtime>) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// The installed store, if any.
    pub fn global(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    pub fn read(&self) -> RwLockReadGuard<'_, Snapshot> {
        self.snapshot.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn now(&self) -> UnixSecs {
        self.clock.now()
    }

    /// The snapshot itself, for a runtime that applies its own events (as the fixtures'
    /// and Bellona's do) before the view redraws.
    pub fn shared(&self) -> Arc<RwLock<Snapshot>> {
        self.snapshot.clone()
    }

    pub fn runtime(&self) -> Option<Arc<dyn Runtime>> {
        self.runtime.clone()
    }

    fn write(&self, f: impl FnOnce(&mut Snapshot)) {
        f(&mut self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner));
    }
}

/// Installs `store` (replacing any earlier one) and redraws.
pub fn install(store: Store, cx: &mut App) {
    cx.set_global(store);
    cx.refresh_windows();
}

/// Replaces the snapshot in place, so the agent tools see it too.
pub fn set_snapshot(snapshot: Snapshot, cx: &mut App) {
    if let Some(store) = Store::global(cx) {
        store.write(|s| *s = snapshot);
    } else {
        cx.set_global(Store::new(snapshot, Clock::System));
    }
    cx.refresh_windows();
}

/// Folds runtime events into the snapshot and redraws.
pub fn apply(events: impl IntoIterator<Item = Event>, cx: &mut App) {
    let Some(store) = Store::global(cx) else {
        return;
    };
    store.write(|s| events.into_iter().for_each(|e| s.apply(e)));
    cx.refresh_windows();
}

/// Redraws after the runtime changed the snapshot itself (the fixtures' runtime does).
pub fn changed(cx: &mut App) {
    forget_answered_offer(cx);
    cx.refresh_windows();
}

/// Every view's answers end here: once today's level-up item is answered, stop raising it
/// again after a restart.
fn forget_answered_offer(cx: &mut App) {
    use orchestrator_core::{levels, model::NeedState};
    let Some(up) = crate::settings::OrchestratorSettings::get(cx)
        .levels
        .pending
        .clone()
    else {
        return;
    };
    let id = levels::need_id(&up.coordinator, up.level);
    let answered = Store::global(cx).is_some_and(|store| {
        store
            .read()
            .needs
            .iter()
            .any(|n| n.id == id && n.state == NeedState::Answered)
    });
    if answered {
        crate::settings::update_settings(cx, |s| s.levels.pending = None);
    }
}
