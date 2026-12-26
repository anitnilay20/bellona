//! The daily recap (§7I): what merged, what it cost, what's still open. Built from the
//! snapshot alone, for the day that contains `now` (shifted by the user's UTC offset).

use std::collections::BTreeMap;

use crate::model::{ActorKind, EventKind, NeedId, NeedState, QuestId, Snapshot, Stage, UnixSecs};
use crate::text;

const DAY: i64 = 86_400;
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];

/// Something still open: what it says, and the quest (and waiting item) it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenItem {
    pub text: String,
    /// Where it stands ("Review", "Needs you").
    pub stage: String,
    pub quest: QuestId,
    /// The waiting item, when it is one.
    pub need: Option<NeedId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recap {
    /// PRs merged today.
    pub merged: u32,
    /// Days in a row, up to today, with at least one merge.
    pub streak_days: u32,
    /// Six `(label, value)` pairs.
    pub stats: Vec<(String, String)>,
    /// The last seven days, oldest first, today last.
    pub week: Vec<DayBar>,
    pub spend_by_agent: Vec<(String, f64)>,
    pub spend_by_project: Vec<(String, f64)>,
    /// Each account's usage window, highest first: `(name, percent)`.
    pub window_peaks: Vec<(String, u8)>,
    /// Quests that merged today.
    pub finished: Vec<String>,
    /// `auth · Lv 3 · 40% to Lv 4`, for coordinators that worked today.
    pub coordinators: Vec<String>,
    /// Waiting items and unfinished quests going into the night.
    pub still_open: Vec<OpenItem>,
    /// `Cleanup: 6 worktrees archived · 3 merged branches deleted · 4.1 GB freed`.
    pub cleanup: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayBar {
    pub label: &'static str,
    pub merged: u32,
    pub needs: u32,
}

impl Recap {
    /// `4 PRs merged today · 3-day streak` (the streak only when `streak` and non-zero).
    pub fn headline(&self, streak: bool) -> String {
        let mut line = match self.merged {
            0 => "Nothing merged today".to_string(),
            1 => "1 PR merged today".to_string(),
            n => format!("{n} PRs merged today"),
        };
        if streak && self.streak_days > 0 {
            line.push_str(&format!(" · {}-day streak", self.streak_days));
        }
        line
    }
}

/// The day number of `at`, in the user's time zone.
fn day_of(at: UnixSecs, offset: i64) -> i64 {
    (at + offset).div_euclid(DAY)
}

/// The recap for the day containing `now`. `utc_offset` is the user's offset from UTC in
/// seconds.
pub fn recap(s: &Snapshot, now: UnixSecs, utc_offset: i64) -> Recap {
    let today = day_of(now, utc_offset);
    let on = |at: UnixSecs, day: i64| day_of(at, utc_offset) == day;

    let merges: Vec<(i64, &str)> = s
        .quests
        .iter()
        .flat_map(|q| {
            q.events
                .iter()
                .filter(|e| e.kind == EventKind::Merged)
                .map(move |e| (day_of(e.at, utc_offset), q.id.as_str()))
        })
        .collect();
    let merged_on = |day: i64| merges.iter().filter(|(d, _)| *d == day).count() as u32;
    let merged = merged_on(today);
    let first = if merged > 0 { today } else { today - 1 };
    let streak_days = (0..)
        .map(|back| first - back)
        .take_while(|day| merged_on(*day) > 0)
        .count() as u32;

    let week = (today - 6..=today)
        .map(|day| DayBar {
            // Day 0 (1 Jan 1970) was a Thursday.
            label: WEEKDAYS[day.rem_euclid(7) as usize],
            merged: merged_on(day),
            needs: s.needs.iter().filter(|n| on(n.created_at, day)).count() as u32,
        })
        .collect();

    let answered_today = s
        .needs
        .iter()
        .filter_map(|n| n.answer.as_ref())
        .filter(|a| on(a.at, today));
    let (by_you, by_agents) = answered_today.fold((0, 0), |(you, agents), a| {
        if a.by.kind == ActorKind::User {
            (you + 1, agents)
        } else {
            (you, agents + 1)
        }
    });
    let opened = s
        .quests
        .iter()
        .flat_map(|q| &q.events)
        .filter(|e| e.kind == EventKind::Pr && on(e.at, today))
        .count();
    let workers_today = s
        .workers()
        .filter(|(_, w)| w.last_activity_at.is_some_and(|at| on(at, today)))
        .count();
    let stats = vec![
        ("PRs merged".into(), merged.to_string()),
        ("PRs opened".into(), opened.to_string()),
        ("Answered by you".into(), by_you.to_string()),
        ("Handled without you".into(), by_agents.to_string()),
        (
            format!("{} ran", crate::agent::shown().bots()),
            workers_today.to_string(),
        ),
        ("Spent".into(), format!("${:.2}", s.spend_today_usd)),
    ];

    let mut by_agent: BTreeMap<String, f64> = BTreeMap::new();
    let mut by_project: BTreeMap<String, f64> = BTreeMap::new();
    for (c, w) in s.workers() {
        if w.spend_usd > 0.0 {
            *by_agent
                .entry(text::agent_name(&w.agent).to_string())
                .or_default() += w.spend_usd;
            let project = s.project(&c.project).map_or(&c.project, |p| &p.name);
            *by_project.entry(project.clone()).or_default() += w.spend_usd;
        }
    }
    let sorted = |map: BTreeMap<String, f64>| {
        let mut v: Vec<_> = map.into_iter().collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    };

    let mut window_peaks: Vec<(String, u8)> = s
        .accounts
        .iter()
        .filter(|a| a.window_pct > 0)
        .map(|a| {
            (
                text::account_name(text::agent_name(&a.agent), &a.label),
                a.window_pct,
            )
        })
        .collect();
    window_peaks.sort_by_key(|(_, pct)| std::cmp::Reverse(*pct));

    let finished = s
        .quests
        .iter()
        .filter(|q| {
            q.stage == Stage::Merged
                && q.events
                    .iter()
                    .any(|e| e.kind == EventKind::Merged && on(e.at, today))
        })
        .map(|q| q.title.clone())
        .collect();

    let busy: Vec<&str> = merges
        .iter()
        .filter(|(d, _)| *d == today)
        .filter_map(|(_, quest)| s.quest(quest))
        .flat_map(|q| q.coordinators.iter().map(String::as_str))
        .collect();
    let coordinators = s
        .coordinators
        .iter()
        .filter(|c| busy.contains(&c.id.as_str()))
        .map(|c| format!("{} · {}", c.id, text::level_text(c)))
        .collect();

    let mut still_open: Vec<OpenItem> = s
        .needs
        .iter()
        .filter(|n| matches!(n.state, NeedState::Open | NeedState::Snoozed))
        .map(|n| OpenItem {
            text: n.question.clone(),
            stage: n.kind.label().to_string(),
            quest: n.quest.clone(),
            need: Some(n.id.clone()),
        })
        .collect();
    still_open.extend(
        s.quests
            .iter()
            .filter(|q| !q.stage.is_done() && q.side != Some(crate::model::SideState::Failed))
            .map(|q| OpenItem {
                text: q.title.clone(),
                stage: q.stage.label().to_string(),
                quest: q.id.clone(),
                need: None,
            }),
    );

    let c = s.cleanup;
    let cleanup =
        (c.worktrees_archived > 0 || c.branches_deleted > 0 || c.bytes_freed > 0).then(|| {
            format!(
                "Cleanup: {} worktree{} archived · {} merged branch{} deleted · {} freed",
                c.worktrees_archived,
                if c.worktrees_archived == 1 { "" } else { "s" },
                c.branches_deleted,
                if c.branches_deleted == 1 { "" } else { "es" },
                text::bytes(c.bytes_freed),
            )
        });

    Recap {
        merged,
        streak_days,
        stats,
        week,
        spend_by_agent: sorted(by_agent),
        spend_by_project: sorted(by_project),
        window_peaks,
        finished,
        coordinators,
        still_open,
        cleanup,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOW, Scenario, snapshot};
    use crate::model::*;

    fn merged_event(at: UnixSecs) -> QuestEvent {
        QuestEvent {
            id: format!("m-{at}"),
            at,
            kind: EventKind::Merged,
            verb: "Merged".into(),
            text: String::new(),
            by: Actor::orchestrator(),
        }
    }

    #[test]
    fn recaps_the_day() {
        let mut s = snapshot(Scenario::Normal);
        // Merges today, yesterday and the day before: a three-day streak.
        let q = &mut s.quests[0];
        q.events
            .extend([NOW - 60, NOW - DAY, NOW - 2 * DAY].map(merged_event));
        let r = recap(&s, NOW, 0);
        assert!(r.merged >= 1);
        assert!(r.streak_days >= 3);
        assert!(r.headline(true).contains("-day streak"));
        assert!(!r.headline(false).contains("streak"));
        assert_eq!(r.stats.len(), 6);
        assert_eq!(r.week.len(), 7);
        assert_eq!(r.week.last().map(|d| d.merged), Some(r.merged));
        assert!(!r.spend_by_agent.is_empty());
        assert!(!r.window_peaks.is_empty());
        assert!(r.window_peaks.windows(2).all(|w| w[0].1 >= w[1].1));
        assert_eq!(
            r.cleanup.as_deref(),
            Some("Cleanup: 6 worktrees archived · 3 merged branches deleted · 4.1 GB freed")
        );
        assert!(!r.still_open.is_empty());
    }

    #[test]
    fn an_empty_day() {
        let r = recap(&Snapshot::default(), NOW, 0);
        assert_eq!(r.merged, 0);
        assert_eq!(r.streak_days, 0);
        assert_eq!(r.headline(true), "Nothing merged today");
        assert!(r.cleanup.is_none());
        assert!(r.finished.is_empty());
    }
}
