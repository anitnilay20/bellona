//! Plans on disk, and whether a draft is still being written.
//!
//! Plans live in `<project>/.bellona/plans.jsonl`, one JSON object per line. Each change
//! appends the whole plan again; a later line with the same id wins when they're read
//! back, so the file is never rewritten in place.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::{Plan, PlanStatus};
use crate::model::{Snapshot, WorkerStatus};

/// Plans kept when the file is read back (the newest).
const KEEP: usize = 100;
/// How long a draft may wait for its Mate to start a Bot.
const NO_BOT_SECS: i64 = 15 * 60;

pub fn plans_path(root: &Path) -> PathBuf {
    root.join(".bellona").join("plans.jsonl")
}

/// Appends `plan` as it is now to the project's plans file.
pub fn save_plan(root: &Path, plan: &Plan) -> std::io::Result<()> {
    let path = plans_path(root);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    let json = serde_json::to_string(plan).map_err(std::io::Error::other)?;
    writeln!(f, "{json}")
}

/// The project's plans, oldest first: the latest version of each, newest [`KEEP`].
/// Lines that don't parse are skipped.
pub fn load_plans(root: &Path) -> Vec<Plan> {
    let Ok(raw) = std::fs::read_to_string(plans_path(root)) else {
        return Vec::new();
    };
    let mut plans: Vec<Plan> = Vec::new();
    for p in raw
        .lines()
        .filter_map(|l| serde_json::from_str::<Plan>(l).ok())
    {
        match plans.iter_mut().find(|x| x.id == p.id) {
            Some(slot) => *slot = p,
            None => plans.push(p),
        }
    }
    plans.sort_by_key(|p| p.created_at);
    let skip = plans.len().saturating_sub(KEEP);
    plans.split_off(skip)
}

impl Plan {
    /// Still being written: drafting, and its planning task is open with a Bot that
    /// hasn't failed or been stopped.
    pub fn drafting_now(&self, s: &Snapshot) -> bool {
        if self.status != PlanStatus::Drafting {
            return false;
        }
        let Some(id) = self.drafting_quest.as_deref() else {
            return true;
        };
        let Some(q) = s.quest(id) else {
            return false;
        };
        if q.stage.is_done() {
            return false;
        }
        let bots: Vec<WorkerStatus> = s
            .coordinators
            .iter()
            .flat_map(|c| &c.workers)
            .filter(|w| w.quest.as_deref() == Some(id))
            .map(|w| w.status)
            .collect();
        if bots.is_empty() {
            // Its Mate hasn't started a Bot: give it a while, then call the draft lost.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            return now - self.updated_at.max(self.created_at) < NO_BOT_SECS;
        }
        bots.iter()
            .any(|st| !matches!(st, WorkerStatus::Failed | WorkerStatus::Terminated))
    }

    /// The draft ended without a plan coming back (its task closed, or its Bots failed
    /// or were stopped).
    pub fn draft_lost(&self, s: &Snapshot) -> bool {
        self.status == PlanStatus::Drafting && !self.drafting_now(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(id: &str, title: &str, at: i64) -> Plan {
        Plan {
            id: id.into(),
            title: title.into(),
            created_at: at,
            ..Plan::default()
        }
    }

    #[test]
    fn the_latest_version_of_each_plan_is_read_back() {
        let dir = std::env::temp_dir().join(format!("bellona-plans-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_plan(&dir, &plan("a", "first", 1)).unwrap();
        save_plan(&dir, &plan("b", "second", 2)).unwrap();
        save_plan(&dir, &plan("a", "first, edited", 1)).unwrap();
        let back = load_plans(&dir);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].title, "first, edited");
        assert_eq!(back[1].title, "second");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_draft_whose_task_is_gone_is_lost() {
        let s = Snapshot::default();
        let mut p = plan("a", "x", 1);
        p.status = PlanStatus::Drafting;
        assert!(p.drafting_now(&s));
        p.drafting_quest = Some("q-gone".into());
        assert!(!p.drafting_now(&s));
        assert!(p.draft_lost(&s));
        p.status = PlanStatus::Proposed;
        assert!(!p.draft_lost(&s));
    }
}
