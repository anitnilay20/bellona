//! Bellona's three roles and who is on the other end of a connection.

use serde::{Deserialize, Serialize};

/// Bellona's three roles: the Captain (orchestrator), a Mate (coordinator) and a Bot
/// (worker). These are the names Bellona's agents, tools and skills use; a project may show
/// other names to the user (see [`NAME_SETS`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    #[default]
    #[serde(rename = "captain", alias = "orchestrator")]
    Orchestrator,
    #[serde(rename = "mate", alias = "coordinator")]
    Coordinator,
    #[serde(rename = "bot", alias = "worker")]
    Worker,
}

impl Role {
    pub const ALL: [Role; 3] = [Self::Orchestrator, Self::Coordinator, Self::Worker];

    /// Its id: `captain`, `mate` or `bot`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Orchestrator => "captain",
            Self::Coordinator => "mate",
            Self::Worker => "bot",
        }
    }

    /// Its name as Bellona's agents and tools say it: Captain, Mate, Bot.
    pub fn name(self) -> &'static str {
        NAME_SETS[0].names[self.index()]
    }

    /// From its id, or the older `orchestrator`, `coordinator`, `worker`.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        let raw = raw
            .strip_suffix('s')
            .filter(|r| *r == "bot")
            .unwrap_or(&raw);
        Some(match raw {
            "captain" | "orchestrator" => Self::Orchestrator,
            "mate" | "coordinator" => Self::Coordinator,
            "bot" | "worker" => Self::Worker,
            _ => return None,
        })
    }

    /// Bellona's own tools this role gets (the IDE's, terminal's and browser's are
    /// handed out separately).
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::Orchestrator => ORCHESTRATOR_TOOLS,
            Self::Coordinator => COORDINATOR_TOOLS,
            Self::Worker => WORKER_ROLE_TOOLS,
        }
    }

    /// Its index in [`crate::model::RoleIcons`]-style triples: orchestrator, coordinator,
    /// worker.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// A set of names a project can show for the three roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameSet {
    pub theme: &'static str,
    /// Captain, Mate, Bot in this set's words.
    pub names: [&'static str; 3],
}

/// The name sets a user can pick from. The first, Captain · Mate · Bot, is the default
/// and the names Bellona uses internally.
pub const NAME_SETS: &[NameSet] = &[
    NameSet {
        theme: "Ship",
        names: ["Captain", "Mate", "Bot"],
    },
    NameSet {
        theme: "Favorites",
        names: ["Elder", "Overseer", "Thrall"],
    },
    NameSet {
        theme: "Mythic",
        names: ["Apex", "Warden", "Pawn"],
    },
    NameSet {
        theme: "Roman",
        names: ["Rex", "Legate", "Scout"],
    },
    NameSet {
        theme: "Feudal",
        names: ["Crown", "Vassal", "Squire"],
    },
    NameSet {
        theme: "Tactical",
        names: ["Prime", "Marshal", "Grunt"],
    },
];

/// Everything: the Captain can do anything, and its skill tells it to delegate.
pub const ORCHESTRATOR_TOOLS: &[&str] = &[
    "list_needs",
    "quest_status",
    "mate_brief",
    "list_mates",
    "list_environments",
    "create_mate",
    "add_environment",
    "check_machine",
    "start_task",
    "ask_user",
    "answer_mate",
    "message_mate",
    "remove_mate",
    "change_setting",
    "get_settings",
    "post_feed",
    "read_feed",
    "remember",
];

/// A Mate's: the reads, full control of its Bots (answering their questions too), and
/// asking: up to the Captain, or the user when its settings say so.
pub const COORDINATOR_TOOLS: &[&str] = &[
    "list_needs",
    "quest_status",
    "mate_brief",
    "list_mates",
    "list_environments",
    "check_machine",
    "start_bot",
    "message_bot",
    "stop_bot",
    "merge_bot",
    "remove_bot",
    "answer_bot",
    "ask_up",
    "ask_user",
    "get_settings",
    "post_feed",
    "read_feed",
    "remember",
];

/// A worker's Command Center tools, beside its reporting tools on the workers' socket.
pub const WORKER_ROLE_TOOLS: &[&str] = &["get_settings"];

/// Who is calling, as the connection (not the agent) says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    pub role: Role,
    /// The project it works in; `None`: the one its coordinator belongs to, or the
    /// Command Center's only project.
    pub project: Option<String>,
    /// The coordinator it is, or works for.
    pub coordinator: Option<String>,
    /// A worker's task.
    pub task: Option<String>,
}

impl Caller {
    pub fn orchestrator(project: Option<String>) -> Self {
        Self {
            role: Role::Orchestrator,
            project,
            ..Self::default()
        }
    }

    pub fn coordinator(id: impl Into<String>) -> Self {
        Self {
            role: Role::Coordinator,
            coordinator: Some(id.into()),
            ..Self::default()
        }
    }

    pub fn worker(coordinator: impl Into<String>, task: impl Into<String>) -> Self {
        Self {
            role: Role::Worker,
            coordinator: Some(coordinator.into()),
            task: Some(task.into()),
            ..Self::default()
        }
    }

    /// How lessons and posts name it: "captain", "sso", "sso/T3".
    pub fn who(&self) -> String {
        match (&self.coordinator, &self.task) {
            (Some(c), Some(t)) => format!("{c}/{t}"),
            (Some(c), None) => c.clone(),
            _ => self.role.as_str().to_string(),
        }
    }

    /// Its project: the one named, else its coordinator's, else the only one.
    pub fn project_in(&self, s: &crate::model::Snapshot) -> Option<String> {
        if let Some(p) = &self.project {
            return Some(p.clone());
        }
        if let Some(c) = self.coordinator.as_deref().and_then(|c| s.coordinator(c)) {
            return Some(c.project.clone());
        }
        match s.projects.iter().filter(|p| !p.linked).collect::<Vec<_>>()[..] {
            [only] => Some(only.id.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_reads_its_settings_and_only_the_orchestrator_changes_setup() {
        for role in Role::ALL {
            assert!(role.tools().contains(&"get_settings"));
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert!(Role::Orchestrator.tools().contains(&"create_mate"));
        assert!(!Role::Coordinator.tools().contains(&"create_mate"));
        assert!(!Role::Worker.tools().contains(&"post_feed"));
        assert!(Role::Orchestrator.tools().contains(&"start_task"));
        assert!(!Role::Coordinator.tools().contains(&"start_task"));
        assert!(Role::Coordinator.tools().contains(&"start_bot"));
        assert!(!Role::Orchestrator.tools().contains(&"start_bot"));
        assert_eq!(Role::parse("Captain"), Some(Role::Orchestrator));
        assert_eq!(Role::parse("coordinator"), Some(Role::Coordinator));
        assert_eq!(Role::parse("bots"), Some(Role::Worker));
        assert_eq!(Role::parse("king"), None);
        assert_eq!(Role::Coordinator.name(), "Mate");
        assert_eq!(serde_json::to_string(&Role::Worker).unwrap(), "\"bot\"");
        assert_eq!(
            serde_json::from_str::<Role>("\"coordinator\"").unwrap(),
            Role::Coordinator
        );
        assert_eq!(Caller::worker("sso", "T3").who(), "sso/T3");
        assert_eq!(Caller::orchestrator(None).who(), "captain");
    }
}
