//! Opening the setup flow (`Route::Setup`) on a given screen from anywhere in the app.
//!
//! The screen is left in a [`PendingSetup`] global and applied by the app when it shows
//! the route, since only the app holds the setup view and a window.

use std::path::PathBuf;

use gpui_kit::{App, BorrowAppContext, Global};
use onboarding_core::ProjectStep;

use crate::router::{Route, Router};

/// Where setup opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupStart {
    /// Where the user left off (an unfinished draft's step, else Welcome).
    Resume,
    /// The Agents step; `manual` opens the Add-manually form.
    Agents { manual: bool },
    /// A new project on the Folder step.
    NewProject,
    /// An onboarded project, edited in place on `step`.
    EditProject {
        id: String,
        path: PathBuf,
        step: ProjectStep,
    },
    /// An onboarded project's Domains, with the Split panel open on `domain`.
    SplitDomain {
        id: String,
        path: PathBuf,
        domain: String,
    },
}

/// The screen to show next time the app renders `Route::Setup`.
#[derive(Default)]
pub struct PendingSetup(pub Option<SetupStart>);

impl Global for PendingSetup {}

/// Shows setup on `start`.
pub fn open_setup(start: SetupStart, cx: &mut App) {
    cx.set_global(PendingSetup(Some(start)));
    cx.update_global::<Router, _>(|r, _| r.push(Route::Setup));
}

/// Takes the pending start, if any.
pub fn take_pending(cx: &mut App) -> Option<SetupStart> {
    if !cx.has_global::<PendingSetup>() {
        return None;
    }
    cx.update_global::<PendingSetup, _>(|p, _| p.0.take())
}

/// The route the app opens on (spec "start-page rule"): setup when nothing is set up
/// yet (no project) or a project's setup was left unfinished, else the last route.
pub fn initial_route(
    settings: &bellona_core::settings::BellonaSettings,
    config_root: Option<&std::path::Path>,
) -> Route {
    // A draft of an onboarded project is an edit left open: it doesn't hold the app.
    let onboarded = |path: &std::path::Path| {
        settings
            .projects
            .iter()
            .any(|p| p.project_locations.iter().any(|l| l == path))
    };
    let unfinished = config_root.is_some_and(|root| {
        onboarding_core::draft::DraftStore::in_config(root)
            .all()
            .iter()
            .any(|d| !onboarded(&d.key.path))
    });
    if settings.projects.is_empty() || unfinished {
        return Route::Setup;
    }
    match Route::from_path(&settings.last_active_tab) {
        Route::Setup => Route::Chats,
        route => route,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bellona_core::settings::BellonaSettings;
    use onboarding_core::fixtures;

    #[test]
    fn opens_setup_until_a_project_exists_then_the_last_route() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = BellonaSettings::default();
        assert_eq!(initial_route(&s, Some(dir.path())), Route::Setup);
        let mut d = fixtures::draft();
        d.key.path = dir.path().join("repo");
        let agents = fixtures::agents();
        let config = crate::onboarding_host::project::config(&d, &agents);
        s.projects
            .push(crate::onboarding_host::project::settings(&d, &config));
        s.last_active_tab = "orchestrator".into();
        assert_eq!(initial_route(&s, Some(dir.path())), Route::Orchestrator);
        s.last_active_tab = "setup".into();
        assert_eq!(initial_route(&s, Some(dir.path())), Route::Chats);

        // An edit of an onboarded project left open doesn't reopen setup…
        let store = onboarding_core::draft::DraftStore::in_config(dir.path());
        store.save(&d, 1).unwrap();
        assert_eq!(initial_route(&s, Some(dir.path())), Route::Chats);
        // …an unfinished new project does.
        let other = onboarding_core::ProjectDraft::new(dir.path().join("other"));
        store.save(&other, 2).unwrap();
        assert_eq!(initial_route(&s, Some(dir.path())), Route::Setup);
    }
}
