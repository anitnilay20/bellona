//! What to tell the user (§7J): new waiting items, failures and merges since the last
//! check, grouped into one system banner and one in-app toast, plus a single reminder for
//! an item that's still waiting after the reminder threshold (R11).

use std::collections::HashSet;

use crate::derive;
use crate::model::{CiState, NeedId, NeedKind, QuestId, SideState, Snapshot, Stage, UnixSecs};

/// What the user has already been told about.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    needs: HashSet<NeedId>,
    failed: HashSet<QuestId>,
    merged: HashSet<QuestId>,
    reminded: HashSet<NeedId>,
}

/// What's new since the last [`Seen::update`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notices {
    pub needs: Vec<NeedId>,
    pub failed: Vec<QuestId>,
    pub merged: Vec<QuestId>,
    /// Items waiting past the reminder threshold, told once each.
    pub reminders: Vec<NeedId>,
}

/// The one in-app toast for a batch: its text and what its single button opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub action: ToastAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastAction {
    /// Open the Inbox at this item.
    Need(NeedId),
    /// Open this quest.
    Quest(QuestId),
}

impl ToastAction {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Need(_) => "Open",
            Self::Quest(_) => "View",
        }
    }
}

fn failed(q: &crate::model::Quest) -> bool {
    q.side == Some(SideState::Failed) || q.prs.iter().any(|p| p.ci == CiState::Failing)
}

impl Seen {
    /// Everything in `s` counts as already told, so opening the app doesn't replay it.
    pub fn new(s: &Snapshot, now: UnixSecs) -> Self {
        let mut seen = Self::default();
        seen.update(s, now, None);
        seen.reminded.extend(
            s.needs
                .iter()
                .filter(|n| n.reminded_at.is_some())
                .map(|n| n.id.clone()),
        );
        seen
    }

    /// What's new in `s`. With `remind_after` (seconds), an item open that long is
    /// reminded about once.
    pub fn update(&mut self, s: &Snapshot, now: UnixSecs, remind_after: Option<i64>) -> Notices {
        let open = derive::open_needs(s, now);
        let mut notices = Notices::default();
        for n in &open {
            // A level-up offer waits quietly in the Inbox: no banner, sound or reminder.
            if n.kind == NeedKind::Level {
                continue;
            }
            if self.needs.insert(n.id.clone()) {
                notices.needs.push(n.id.clone());
            } else if let Some(after) = remind_after
                && n.reminded_at.is_none()
                && now - n.created_at >= after
                && self.reminded.insert(n.id.clone())
            {
                notices.reminders.push(n.id.clone());
            }
        }
        // An item that leaves and comes back (Undo, a snooze running out) isn't new.
        for q in &s.quests {
            if failed(q) && self.failed.insert(q.id.clone()) {
                notices.failed.push(q.id.clone());
            }
            if q.stage == Stage::Merged && self.merged.insert(q.id.clone()) {
                notices.merged.push(q.id.clone());
            }
        }
        notices
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Notices {
    pub fn is_empty(&self) -> bool {
        self.needs.is_empty()
            && self.failed.is_empty()
            && self.merged.is_empty()
            && self.reminders.is_empty()
    }

    /// The grouped system banner: `2 need you · 1 failed · 4 merged`, and one line of
    /// detail about the most pressing part.
    pub fn banner(&self, s: &Snapshot) -> Option<(String, String)> {
        let mut parts = Vec::new();
        if !self.needs.is_empty() {
            parts.push(format!("{} need you", self.needs.len()));
        }
        if !self.reminders.is_empty() {
            parts.push(format!("{} still waiting", self.reminders.len()));
        }
        if !self.failed.is_empty() {
            parts.push(format!("{} failed", self.failed.len()));
        }
        if !self.merged.is_empty() {
            parts.push(format!("{} merged", self.merged.len()));
        }
        if parts.is_empty() {
            return None;
        }
        let need = |id: &NeedId| s.needs.iter().find(|n| &n.id == id);
        let quest = |id: &QuestId| s.quest(id).map(|q| q.title.clone());
        let detail = self
            .needs
            .first()
            .or(self.reminders.first())
            .and_then(need)
            .map(|n| {
                format!(
                    "{}: {}",
                    n.asker.coordinator,
                    crate::text::question_title(&n.question)
                )
            })
            .or_else(|| {
                self.failed
                    .first()
                    .and_then(quest)
                    .map(|t| format!("{t} failed"))
            })
            .or_else(|| {
                self.merged
                    .first()
                    .and_then(quest)
                    .map(|t| format!("{t} merged"))
            })
            .unwrap_or_default();
        Some((parts.join(" · "), detail))
    }

    /// The single in-app toast: the most pressing notice, with one action.
    pub fn toast(&self, s: &Snapshot) -> Option<Toast> {
        let need = self
            .needs
            .first()
            .map(|id| (id, false))
            .or(self.reminders.first().map(|id| (id, true)));
        if let Some((id, reminder)) = need
            && let Some(n) = s.needs.iter().find(|n| &n.id == id)
        {
            let more = self.needs.len() + self.reminders.len() - 1;
            let lead = if reminder {
                "Still waiting".to_string()
            } else {
                format!("{} needs you", n.asker.coordinator)
            };
            let tail = if more > 0 {
                format!(" (+{})", count(more, "more", "more"))
            } else {
                String::new()
            };
            return Some(Toast {
                text: format!("{lead}: {}{tail}", crate::text::question_title(&n.question)),
                action: ToastAction::Need(id.clone()),
            });
        }
        let (id, verb) = self
            .failed
            .first()
            .map(|id| (id, "failed"))
            .or(self.merged.first().map(|id| (id, "merged")))?;
        let title = s.quest(id).map_or(id.as_str(), |q| q.title.as_str());
        Some(Toast {
            text: format!("{title} {verb}"),
            action: ToastAction::Quest(id.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOW, Scenario, snapshot};
    use crate::model::{NeedState, Stage};

    #[test]
    fn tells_each_thing_once() {
        let mut s = snapshot(Scenario::Normal);
        let mut seen = Seen::new(&s, NOW);
        assert!(seen.update(&s, NOW, None).is_empty());

        // A new item, a merge and a failure arrive.
        let mut need = s.needs[0].clone();
        need.id = "new-need".into();
        need.state = NeedState::Open;
        need.created_at = NOW;
        need.reminded_at = None;
        s.needs.push(need);
        let merged = s
            .quests
            .iter()
            .position(|q| q.stage != Stage::Merged)
            .unwrap();
        s.quests[merged].stage = Stage::Merged;
        let failed = s
            .quests
            .iter()
            .position(|q| q.stage != Stage::Merged && !super::failed(q))
            .unwrap();
        s.quests[failed].side = Some(SideState::Failed);

        let n = seen.update(&s, NOW, None);
        assert_eq!(n.needs, vec!["new-need".to_string()]);
        assert_eq!(n.merged.len(), 1);
        assert_eq!(n.failed.len(), 1);
        let (title, detail) = n.banner(&s).unwrap();
        assert_eq!(title, "1 need you · 1 failed · 1 merged");
        assert!(!detail.is_empty());
        let toast = n.toast(&s).unwrap();
        assert_eq!(toast.action, ToastAction::Need("new-need".into()));
        assert_eq!(toast.action.label(), "Open");

        // Nothing again; then, past the threshold, one reminder and never another.
        assert!(seen.update(&s, NOW, None).is_empty());
        let later = NOW + 31 * 60;
        let n = seen.update(&s, later, Some(30 * 60));
        assert!(n.reminders.contains(&"new-need".to_string()));
        assert!(n.banner(&s).unwrap().0.contains("still waiting"));
        assert!(seen.update(&s, later + 3600, Some(30 * 60)).is_empty());
    }
}
