//! Derived values for the Inbox, Quest detail and the Coordinator view (§6 B, D, E), each
//! computed once here so the screens and the agent tools agree.

use crate::derive::{Token, open_needs, pr_tone};
use crate::model::*;
use crate::text;

// ------------------------------------------------------------------------- Inbox

/// A group in the Inbox sidebar: every open item, one kind, or a handled list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InboxFilter {
    All,
    Kind(NeedKind),
    Snoozed,
    Delegated,
    AnsweredToday,
}

impl InboxFilter {
    /// The sidebar, top to bottom: All, the kinds in triage order, then the handled lists.
    pub fn sidebar() -> Vec<Self> {
        let mut groups = vec![Self::All];
        groups.extend(NeedKind::ALL.map(Self::Kind));
        groups.extend([Self::Snoozed, Self::Delegated, Self::AnsweredToday]);
        groups
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Kind(kind) => kind.plural(),
            Self::Snoozed => "Snoozed",
            Self::Delegated => "Delegated",
            Self::AnsweredToday => "Answered today",
        }
    }

    /// Lists items still waiting on the user (the keys act on these).
    pub fn is_open(self) -> bool {
        matches!(self, Self::All | Self::Kind(_))
    }

    /// A stable key for element ids.
    pub fn key(self) -> String {
        match self {
            Self::Kind(kind) => format!("{kind:?}").to_lowercase(),
            other => format!("{other:?}").to_lowercase(),
        }
    }
}

fn day_start(now: UnixSecs) -> UnixSecs {
    now - now.rem_euclid(86_400)
}

/// The items in one Inbox group. Open groups use the Needs-you order; snoozed items come
/// back soonest first; delegated and answered ones newest first.
pub fn inbox_needs(s: &Snapshot, now: UnixSecs, filter: InboxFilter) -> Vec<&Need> {
    let mut needs: Vec<&Need> = match filter {
        InboxFilter::All => return open_needs(s, now),
        InboxFilter::Kind(kind) => {
            return open_needs(s, now)
                .into_iter()
                .filter(|n| n.kind == kind)
                .collect();
        }
        InboxFilter::Snoozed => s
            .needs
            .iter()
            .filter(|n| n.state == NeedState::Snoozed && n.snoozed_until.is_some_and(|t| t > now))
            .collect(),
        InboxFilter::Delegated => s
            .needs
            .iter()
            .filter(|n| n.state == NeedState::Delegated)
            .collect(),
        InboxFilter::AnsweredToday => s
            .needs
            .iter()
            .filter(|n| {
                n.state == NeedState::Answered
                    && n.answer.as_ref().is_some_and(|a| a.at >= day_start(now))
            })
            .collect(),
    };
    match filter {
        InboxFilter::Snoozed => needs.sort_by_key(|n| n.snoozed_until),
        InboxFilter::AnsweredToday => {
            needs.sort_by_key(|n| std::cmp::Reverse(n.answer.as_ref().map_or(0, |a| a.at)))
        }
        _ => needs.sort_by_key(|n| std::cmp::Reverse(n.created_at)),
    }
    needs
}

/// Whether `need` is a Bot's question or failure that went to its Mate first.
fn is_with_mate(need: &Need) -> bool {
    (need.id.starts_with("gate:") || need.id.starts_with("failed:")) && !need.coordinator.is_empty()
}

/// The one-line receipt a handled item collapses to: `Answered “Keep ios” · 10:26`.
pub fn receipt(need: &Need) -> String {
    match need.state {
        NeedState::Open => "Waiting".into(),
        NeedState::Snoozed => match need.snoozed_until {
            Some(until) => format!("Snoozed until {}", text::clock(until)),
            None => "Snoozed".into(),
        },
        // A Bot's question or failure its Mate is looking at first.
        NeedState::Delegated if is_with_mate(need) => {
            format!(
                "With {} · it asks you if it can't settle it",
                need.coordinator
            )
        }
        NeedState::Delegated => format!(
            "Handed to the {} · it will ping you",
            crate::agent::shown().captain
        ),
        NeedState::Answered => {
            let Some(answer) = &need.answer else {
                return "Answered".into();
            };
            let who = match answer.by.kind {
                ActorKind::User => String::new(),
                ActorKind::Rule => "A rule ".to_string(),
                _ => format!("The {} ", crate::agent::shown().captain),
            };
            let verb = if who.is_empty() {
                "Answered"
            } else {
                "answered"
            };
            let what = match (
                &answer.text,
                answer.option.and_then(|i| need.options.get(i)),
            ) {
                (Some(text), _) => format!(" “{text}”"),
                (None, Some(option)) => format!(" “{option}”"),
                (None, None) => String::new(),
            };
            format!("{who}{verb}{what} · {}", text::clock(answer.at))
        }
    }
}

/// The evidence pills on a full Inbox card: the quest's open PRs (CI and review), the
/// coordinator's budget for budget items, and the usage window for limit items.
pub fn evidence(s: &Snapshot, need: &Need) -> Vec<(String, Token)> {
    let mut pills = Vec::new();
    if let Some(q) = s.quest(&need.quest) {
        pills.extend(
            q.prs
                .iter()
                .filter(|p| !p.merged)
                .map(|p| (text::pr_text(p), pr_tone(p))),
        );
    }
    let coordinator = s.coordinator(&need.coordinator);
    match need.kind {
        NeedKind::Budget => {
            if let Some(c) = coordinator {
                pills.push((format!("budget {}% used today", c.budget_pct), Token::Warn));
            }
        }
        NeedKind::Limit => {
            if let Some(a) = coordinator.and_then(|c| s.account(&c.account)) {
                pills.push((
                    format!(
                        "{} · {}% of {} h window",
                        text::account_name(text::agent_name(&a.agent), &a.label),
                        a.window_pct,
                        a.window_hours
                    ),
                    Token::Warn,
                ));
            }
        }
        NeedKind::Conflict | NeedKind::Sandbox => {
            if let Some(detail) = &need.asker.detail {
                pills.push((detail.clone(), Token::MutedForeground));
            }
        }
        _ => {}
    }
    pills
}

/// The open item a quest is waiting on, if any (Quest detail's "Answer the blocking
/// question").
pub fn quest_need<'a>(s: &'a Snapshot, q: &Quest, now: UnixSecs) -> Option<&'a Need> {
    open_needs(s, now).into_iter().find(|n| n.quest == q.id)
}

// ------------------------------------------------------------------ Quest detail

/// The 7 segments of the stage track: done in `sidebar.foreground`, the current one
/// `info` (`bad` while CI fails or the quest is in conflict), later ones `border`; all
/// `ok` once merged.
pub fn stage_track(q: &Quest) -> [Token; 7] {
    let current = crate::text::stage_index(q.stage);
    let failing = q.prs.iter().any(|p| !p.merged && p.ci == CiState::Failing)
        || matches!(q.side, Some(SideState::Conflict | SideState::Failed));
    std::array::from_fn(|i| {
        if q.stage.is_done() {
            Token::Ok
        } else if i < current {
            Token::SidebarForeground
        } else if i == current && failing {
            Token::Bad
        } else if i == current {
            Token::Info
        } else {
            Token::Border
        }
    })
}

/// The pill at the right of the stage track: `CI failing · #1843`, `CI running`,
/// `CI green` or `All merged`. `None` before the first PR.
pub fn ci_summary(q: &Quest) -> Option<(String, Token)> {
    if q.prs.is_empty() {
        return None;
    }
    let open: Vec<&PullRequest> = q.prs.iter().filter(|p| !p.merged).collect();
    if open.is_empty() {
        return Some(("All merged".into(), Token::Ok));
    }
    let failing: Vec<String> = open
        .iter()
        .filter(|p| p.ci == CiState::Failing)
        .map(|p| format!("#{}", p.num))
        .collect();
    if !failing.is_empty() {
        return Some((format!("CI failing · {}", failing.join(", ")), Token::Bad));
    }
    if open.iter().any(|p| p.ci == CiState::Pending) {
        return Some(("CI running".into(), Token::Info));
    }
    Some(("CI green".into(), Token::Ok))
}

/// One objective (a PR) as a 4-segment health bar: opened, CI green, review approved,
/// merged. Returns the filled count and its color.
pub fn objective(pr: &PullRequest) -> (usize, Token) {
    let filled = if pr.merged {
        4
    } else {
        1 + usize::from(pr.ci == CiState::Green) + usize::from(pr.review == ReviewState::Approved)
    };
    (filled, pr_tone(pr))
}

/// `started 09:02 · $6.40 of $12 estimate`.
pub fn quest_started(q: &Quest) -> String {
    let started = q.events.iter().map(|e| e.at).min();
    let spend = match q.estimate_usd {
        Some(est) => format!("${:.2} of ${est:.0} estimate", q.spend_usd),
        None => format!("${:.2} spent", q.spend_usd),
    };
    match started {
        Some(at) => format!("started {} · {spend}", text::clock(at)),
        None => spend,
    }
}

/// Words in `text` (split on anything but letters, digits and `-`).
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|w| !w.is_empty())
}

/// The coordinators an event belongs to: the coordinator(s) that did it, the owner of the
/// worker that did it, the owner of a PR it names (`#1843`), or the coordinators it names.
/// Empty when it names none (it then shows in every column).
pub fn event_owners(s: &Snapshot, q: &Quest, e: &QuestEvent) -> Vec<CoordinatorId> {
    let on_quest = |id: &str| q.coordinators.iter().any(|c| c == id);
    match e.by.kind {
        ActorKind::Coordinator => {
            if let Some(id) = &e.by.id {
                let owners: Vec<String> = id
                    .split('↔')
                    .map(str::trim)
                    .filter(|c| on_quest(c))
                    .map(String::from)
                    .collect();
                if !owners.is_empty() {
                    return owners;
                }
            }
        }
        ActorKind::Worker => {
            if let Some((c, _)) = s.workers().find(|(_, w)| Some(&w.slug) == e.by.id.as_ref()) {
                return vec![c.id.clone()];
            }
        }
        _ => {}
    }
    for word in words(&e.text) {
        if let Some(num) = word.strip_prefix('#').or(Some(word))
            && let Ok(num) = num.parse::<u32>()
            && let Some(pr) = q.prs.iter().find(|p| p.num == num)
        {
            return vec![pr.coordinator.clone()];
        }
    }
    q.coordinators
        .iter()
        .filter(|c| words(&e.text).any(|w| w == c.as_str()))
        .cloned()
        .collect()
}

/// One column per coordinator on the quest, in the quest's order, with its events newest
/// first.
pub fn quest_columns<'a>(s: &Snapshot, q: &'a Quest) -> Vec<(&'a str, Vec<&'a QuestEvent>)> {
    let owners: Vec<Vec<CoordinatorId>> = q.events.iter().map(|e| event_owners(s, q, e)).collect();
    q.coordinators
        .iter()
        .map(|c| {
            let events = q
                .events
                .iter()
                .zip(&owners)
                .filter(|(_, o)| o.is_empty() || o.contains(c))
                .map(|(e, _)| e)
                .collect();
            (c.as_str(), events)
        })
        .collect()
}

/// A row of the PR table: a PR, or a coordinator's part with no PR yet (muted).
pub enum PrRow<'a> {
    Pr(&'a PullRequest),
    NoPr(&'a str),
}

pub fn pr_rows(q: &Quest) -> Vec<PrRow<'_>> {
    let mut rows: Vec<PrRow> = q.prs.iter().map(PrRow::Pr).collect();
    rows.extend(
        q.coordinators
            .iter()
            .filter(|c| !q.prs.iter().any(|p| &p.coordinator == *c))
            .map(|c| PrRow::NoPr(c)),
    );
    rows
}

/// The Merge cell: `Merged`, `Ready`, `Blocked by CI`, `Changes requested` or `Waiting`.
pub fn merge_state(pr: &PullRequest) -> (&'static str, Token) {
    if pr.merged {
        ("Merged", Token::Ok)
    } else if pr.ci == CiState::Failing {
        ("Blocked by CI", Token::Bad)
    } else if pr.review == ReviewState::ChangesRequested {
        ("Changes requested", Token::MutedForeground)
    } else if pr.ci == CiState::Green && pr.review == ReviewState::Approved {
        ("Ready", Token::Ok)
    } else {
        ("Waiting", Token::MutedForeground)
    }
}

/// Coordinators that could take over `from`'s part: the others in its project, not on the
/// quest already.
pub fn reassign_candidates<'a>(s: &'a Snapshot, q: &Quest, from: &str) -> Vec<&'a Coordinator> {
    let Some(project) = s.coordinator(from).map(|c| c.project.as_str()) else {
        return Vec::new();
    };
    s.coordinators
        .iter()
        .filter(|c| c.project == project && !q.coordinators.contains(&c.id))
        .collect()
}

// -------------------------------------------------------------- Coordinator view

/// The coordinator's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CoordinatorTab {
    #[default]
    ActiveQuests,
    Questions,
    DecisionLog,
    Links,
    Memory,
}

impl CoordinatorTab {
    pub const ALL: [Self; 5] = [
        Self::ActiveQuests,
        Self::Questions,
        Self::DecisionLog,
        Self::Links,
        Self::Memory,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ActiveQuests => "Active quests",
            Self::Questions => "Questions",
            Self::DecisionLog => "Decision log",
            Self::Links => "Links",
            Self::Memory => "Memory",
        }
    }
}

fn involves(need: &Need, c: &str) -> bool {
    need.coordinator == c || need.asker.coordinator.split('↔').any(|x| x.trim() == c)
}

/// Items this coordinator passed up to the user (every state), newest first.
pub fn passed_up<'a>(s: &'a Snapshot, c: &Coordinator) -> Vec<&'a Need> {
    let mut needs: Vec<&Need> = s.needs.iter().filter(|n| involves(n, &c.id)).collect();
    needs.sort_by_key(|n| std::cmp::Reverse(n.created_at));
    needs
}

/// Workers waiting on this coordinator (a decision or an approval it hasn't given).
pub fn waiting_workers<'a>(s: &Snapshot, c: &'a Coordinator) -> Vec<&'a Worker> {
    c.workers
        .iter()
        .filter(|w| crate::derive::effective_status(s, c, w).is_waiting())
        .collect()
}

/// Events of `kind` owned by this coordinator, across its quests, newest first.
pub fn coordinator_events<'a>(
    s: &'a Snapshot,
    c: &Coordinator,
    kind: EventKind,
) -> Vec<(&'a Quest, &'a QuestEvent)> {
    let mut events: Vec<(&Quest, &QuestEvent)> = s
        .quests
        .iter()
        .filter(|q| q.coordinators.contains(&c.id))
        .flat_map(|q| q.events.iter().map(move |e| (q, e)))
        .filter(|(q, e)| e.kind == kind && event_owners(s, q, e).contains(&c.id))
        .collect();
    events.sort_by_key(|(_, e)| std::cmp::Reverse(e.at));
    events
}

/// Unmerged quests this coordinator shares with others, and who it shares them with.
pub fn shared_quests<'a>(s: &'a Snapshot, c: &Coordinator) -> Vec<(&'a Quest, Vec<&'a str>)> {
    s.quests
        .iter()
        .filter(|q| q.stage < Stage::Merged && q.coordinators.contains(&c.id))
        .filter_map(|q| {
            let others: Vec<&str> = q
                .coordinators
                .iter()
                .filter(|o| **o != c.id)
                .map(String::as_str)
                .collect();
            (!others.is_empty()).then_some((q, others))
        })
        .collect()
}

/// Open file conflicts involving this coordinator.
pub fn conflicts<'a>(s: &'a Snapshot, c: &Coordinator, now: UnixSecs) -> Vec<&'a Need> {
    open_needs(s, now)
        .into_iter()
        .filter(|n| n.kind == NeedKind::Conflict && involves(n, &c.id))
        .collect()
}

/// `12 min ago`, or `just now`.
pub fn ago(at: UnixSecs, now: UnixSecs) -> String {
    let secs = now - at;
    if secs < 60 {
        "just now".into()
    } else {
        format!("{} ago", text::minutes(secs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOW, Scenario, snapshot};

    #[test]
    fn inbox_groups() {
        let s = snapshot(Scenario::Fire);
        let all = inbox_needs(&s, NOW, InboxFilter::All);
        assert_eq!(all.len(), 7);
        let kinds: usize = NeedKind::ALL
            .iter()
            .map(|k| inbox_needs(&s, NOW, InboxFilter::Kind(*k)).len())
            .sum();
        assert_eq!(kinds, 7, "every open item is in exactly one kind");
        let answered = inbox_needs(&s, NOW, InboxFilter::AnsweredToday);
        assert_eq!(answered.len(), 1);
        assert_eq!(receipt(answered[0]), "Answered “Merge now” · 09:14");
        assert_eq!(InboxFilter::sidebar().len(), 13);
    }

    #[test]
    fn quest_detail_values() {
        let s = snapshot(Scenario::Normal);
        let q = s.quest("q-csv").unwrap();
        let track = stage_track(q);
        assert_eq!(track[5], Token::Bad, "current stage CI, failing");
        assert_eq!(track[0], Token::SidebarForeground);
        assert_eq!(track[6], Token::Border);
        assert_eq!(
            ci_summary(q).unwrap(),
            ("CI failing · #1843".into(), Token::Bad)
        );
        let columns = quest_columns(&s, q);
        let names: Vec<&str> = columns.iter().map(|(c, _)| *c).collect();
        assert_eq!(names, ["billing", "web", "docs"]);
        // The contract shows for both sides; the #1843 CI event only for web.
        let has = |c: usize, verb: &str| columns[c].1.iter().any(|e| e.verb == verb);
        assert!(has(0, "Contract agreed") && has(1, "Contract agreed"));
        assert!(has(1, "CI failing") && !has(0, "CI failing"));
        assert!(has(2, "Quest split"), "the split names docs");
        assert_eq!(pr_rows(q).len(), 3, "two PRs and docs with no PR yet");
        let ui = q.prs.iter().find(|p| p.num == 1843).unwrap();
        assert_eq!(objective(ui).0, 1);
        assert_eq!(merge_state(ui).0, "Blocked by CI");
        assert_eq!(quest_started(q), "started 09:02 · $6.40 of $12 estimate");
    }

    #[test]
    fn coordinator_tabs() {
        let s = snapshot(Scenario::Normal);
        let billing = s.coordinator("billing").unwrap();
        assert!(!billing.memory.brief.is_empty());
        let contracts = coordinator_events(&s, billing, EventKind::Contract);
        assert_eq!(contracts.len(), 1);
        let decisions = coordinator_events(&s, billing, EventKind::Decision);
        assert_eq!(
            decisions[0].1.text,
            "quarantine the test, then fix the race"
        );
        let shared = shared_quests(&s, billing);
        assert_eq!(shared[0].1, ["web", "docs"]);
        let ios = s.coordinator("ios").unwrap();
        assert_eq!(conflicts(&s, ios, NOW).len(), 1);
        assert!(!passed_up(&s, ios).is_empty());
        assert_eq!(ago(NOW - 300, NOW), "5 min ago");
    }
}
