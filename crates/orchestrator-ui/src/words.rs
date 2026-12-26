//! The role names the user sees (the project's name set from Project Onboarding, else
//! Captain · Mate · Bot). The Command Center keeps them current each frame on the UI
//! thread, so any label reads them with [`words`].

use orchestrator_core::agent::RoleWords;

/// The names to show now.
pub fn words() -> RoleWords {
    orchestrator_core::agent::shown()
}

/// Shows `w` from now on (the Command Center calls this each frame).
pub fn set(w: RoleWords) {
    orchestrator_core::agent::show(w);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_what_was_set() {
        assert_eq!(words().captain, "Captain");
        set(RoleWords::from_names(["Elder", "Overseer", "Thrall"]));
        assert_eq!(words().bots(), "Thralls");
        set(RoleWords::default());
    }
}
