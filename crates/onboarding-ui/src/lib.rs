//! Bellona's setup, drawn with GPUI Kit: the agents step, the project wizard, the
//! Agents and Projects settings pages and the empty states, over `onboarding_core`.
//!
//! The app installs a [`host::SetupHost`] (storage, secrets, SSH hosts, how agents are
//! started) and listens for [`host::SetupEvent`]s (open the Terminal, the Command
//! Center…). Nothing in a repository is written until Launch.

pub mod components;
pub mod empty;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
pub mod host;
mod jobs;
pub mod settings_agents;
pub mod settings_projects;
pub mod setup;
mod style;

use gpui_kit::*;

actions!(
    setup,
    [
        /// The screen's primary action (Enter).
        ContinueStep,
        /// Back a step, or out of setup from the first screen (Esc).
        BackStep,
        QuitSetup,
        /// Choose a project folder (⌘O).
        ChooseFolder,
        Rescan,
        AddAllFound,
        TestConnection,
        MergeDomains,
        AddDomain,
        OpenInTerminal,
        CancelAgentWork,
    ]
);

/// The key context every setup screen sets.
pub const KEY_CONTEXT: &str = "setup";

/// Binds setup's keys. Call once at startup.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", ContinueStep, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", BackStep, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-o", ChooseFolder, Some(KEY_CONTEXT)),
    ]);
}
