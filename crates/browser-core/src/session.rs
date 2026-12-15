//! The open tabs of the last window, for "continue where you left off".

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub urls: Vec<String>,
    pub active: usize,
}

impl Session {
    fn path() -> PathBuf {
        paths::data_file("session.json")
    }

    pub fn load() -> Self {
        let mut session: Session = paths::load_json(&Self::path());
        session.urls.retain(|u| !u.trim().is_empty());
        session.active = session.active.min(session.urls.len().saturating_sub(1));
        session
    }

    pub fn save(&self) {
        if let Err(err) = paths::save_json(&Self::path(), self) {
            eprintln!("failed to save session: {err}");
        }
    }
}
