//! Values every screen derives from a [`Snapshot`], each computed in one place: the health
//! line, the Needs-you order, emotes, worker units, board lanes, card borders and map lines.
//!
//! Colors come back as theme [`Token`]s (or a coordinator id, for identity colors), never as
//! hex, so the UI can switch themes. Amber ([`Token::Warn`]) only ever means "needs you" and
//! red ([`Token::Bad`]) only "broken".

use std::collections::BTreeSet;

use crate::model::*;

/// A usage window at or above this percentage shows the limit chip.
pub const LIMIT_CHIP_PCT: u8 = 70;

/// A theme color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    Foreground,
    SidebarForeground,
    MutedForeground,
    Popover,
    Border,
    Ok,
    OkBackground,
    /// Needs you.
    Warn,
    /// Broken.
    Bad,
    Info,
}

/// The pill for a worker's last checks.
pub fn checks_pill(checks: &Checks) -> (&'static str, Token) {
    if checks.passed {
        ("Checks passed", Token::Ok)
    } else {
        ("Checks failed", Token::Bad)
    }
}

/// A worker's status as the user should see it: running workers of a paused workspace,
/// project or quest read as [`WorkerStatus::PausedByUser`].
pub fn effective_status(s: &Snapshot, c: &Coordinator, w: &Worker) -> WorkerStatus {
    if w.status == WorkerStatus::Running && is_held(s, c, w) {
        WorkerStatus::PausedByUser
    } else {
        w.status
    }
}

fn is_held(s: &Snapshot, c: &Coordinator, w: &Worker) -> bool {
    s.workspace.paused == Some(PauseMode::All)
        || s.project(&c.project).is_some_and(|p| p.paused)
        || w.quest
            .as_deref()
            .and_then(|q| s.quest(q))
            .is_some_and(|q| q.paused)
}

/// Waiting items still on the user, in triage order: by kind ([`NeedKind`]'s order), then
/// oldest first. Snoozed items come back once their snooze runs out.
pub fn open_needs(s: &Snapshot, now: UnixSecs) -> Vec<&Need> {
    let mut needs: Vec<&Need> = s
        .needs
        .iter()
        .filter(|n| match n.state {
            NeedState::Open => true,
            NeedState::Snoozed => n.snoozed_until.is_some_and(|t| t <= now),
            NeedState::Delegated | NeedState::Answered => false,
        })
        .collect();
    needs.sort_by_key(|n| (n.kind, n.created_at));
    needs
}

/// Conflicts and sandbox denials are red; every other kind is amber.
pub fn kind_tone(kind: NeedKind) -> Token {
    match kind {
        NeedKind::Conflict | NeedKind::Sandbox => Token::Bad,
        _ => Token::Warn,
    }
}

/// Coordinators with an unmerged PR whose CI is failing, or a worker whose run failed.
pub fn failing_coordinators(s: &Snapshot) -> BTreeSet<&str> {
    s.quests
        .iter()
        .flat_map(|q| &q.prs)
        .filter(|p| p.ci == CiState::Failing && !p.merged)
        .map(|p| p.coordinator.as_str())
        .chain(
            s.workers()
                .filter(|(_, w)| w.status == WorkerStatus::Failed)
                .map(|(c, _)| c.id.as_str()),
        )
        .collect()
}

/// The health line at the top of the Command Center.
#[derive(Clone, Debug, PartialEq)]
pub struct Health<'a> {
    pub agents: usize,
    pub working: usize,
    /// Open waiting items.
    pub needs: usize,
    /// Distinct coordinators with failing CI or a failed worker.
    pub failing: usize,
    pub spend_usd: f64,
    pub limit: Option<LimitChip<'a>>,
    pub since_looked: usize,
    /// When set, the UI replaces the line with [`Health::paused_text`].
    pub paused: Option<PauseMode>,
}

impl Health<'_> {
    pub fn needs_tone(&self) -> Token {
        if self.needs > 0 {
            Token::Warn
        } else {
            Token::Foreground
        }
    }

    pub fn failing_tone(&self) -> Token {
        if self.failing > 0 {
            Token::Bad
        } else {
            Token::Foreground
        }
    }

    /// `"27 agents · 17 working · 3 waiting on you · 1 failing · $14 today"`.
    pub fn text(&self) -> String {
        format!(
            "{} agents · {} working · {} waiting on you · {} failing · ${:.0} today",
            self.agents, self.working, self.needs, self.failing, self.spend_usd
        )
    }

    /// The neutral line shown instead while the workspace is paused (followed by Resume).
    pub fn paused_text(&self) -> Option<String> {
        self.paused.map(|mode| match mode {
            PauseMode::All => format!("Paused by you · {} agents holding", self.agents),
            PauseMode::Dispatch => format!(
                "New dispatches paused by you · {} still running · nothing new starts",
                crate::agent::shown().n_bots(self.working)
            ),
        })
    }
}

/// The account closest to its usage-window limit, once at or above [`LIMIT_CHIP_PCT`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimitChip<'a> {
    pub account: &'a AgentAccount,
}

impl LimitChip<'_> {
    /// `"Claude work · 72% of 5 h window"`, given the agent's display name.
    pub fn text(&self, agent_name: &str) -> String {
        format!(
            "{} · {}% of {} h window",
            crate::text::account_name(agent_name, &self.account.label),
            self.account.window_pct,
            self.account.window_hours
        )
    }
}

pub fn health(s: &Snapshot, now: UnixSecs) -> Health<'_> {
    let mut agents = 0;
    let mut working = 0;
    for (c, w) in s.workers() {
        agents += 1;
        if effective_status(s, c, w) == WorkerStatus::Running {
            working += 1;
        }
    }
    Health {
        agents,
        working,
        needs: open_needs(s, now).len(),
        failing: failing_coordinators(s).len(),
        spend_usd: s.spend_today_usd,
        limit: limit_chip(s),
        since_looked: since_looked(s),
        paused: s.workspace.paused,
    }
}

pub fn limit_chip(s: &Snapshot) -> Option<LimitChip<'_>> {
    s.accounts
        .iter()
        .filter(|a| a.window_pct >= LIMIT_CHIP_PCT)
        .max_by_key(|a| a.window_pct)
        .map(|account| LimitChip { account })
}

/// Quest events after the user last looked.
pub fn since_looked(s: &Snapshot) -> usize {
    s.quests
        .iter()
        .flat_map(|q| &q.events)
        .filter(|e| e.at > s.workspace.last_looked_at)
        .count()
}

/// Quests the dispatcher is still routing (Intake or Planning). Zero while paused.
pub fn dispatcher_routing(s: &Snapshot) -> usize {
    if s.workspace.paused.is_some() {
        return 0;
    }
    s.quests
        .iter()
        .filter(|q| q.stage <= Stage::Planning)
        .count()
}

/// The badge on a coordinator node, highest priority first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Emote {
    /// `!`: it has an open waiting item.
    NeedsYou,
    /// `⚠`: a PR it owns is failing CI.
    Failing,
    /// `?`: a worker waits on the coordinator.
    Waiting,
    /// `…`
    Working,
    /// `✓`: a quest of its merged.
    Done,
    /// `zz`
    Idle,
}

impl Emote {
    pub fn glyph(self) -> &'static str {
        match self {
            Self::NeedsYou => "!",
            Self::Failing => "⚠",
            Self::Waiting => "?",
            Self::Working => "…",
            Self::Done => "✓",
            Self::Idle => "zz",
        }
    }

    /// The badge fill (`None`: the popover surface).
    pub fn fill(self) -> Option<Token> {
        match self {
            Self::NeedsYou => Some(Token::Warn),
            Self::Failing => Some(Token::Bad),
            Self::Waiting => Some(Token::Info),
            Self::Done => Some(Token::Ok),
            Self::Working | Self::Idle => None,
        }
    }
}

pub fn emote(s: &Snapshot, c: &Coordinator, now: UnixSecs) -> Emote {
    if open_needs(s, now).iter().any(|n| n.coordinator == c.id) {
        return Emote::NeedsYou;
    }
    if failing_coordinators(s).contains(c.id.as_str()) {
        return Emote::Failing;
    }
    let statuses: Vec<WorkerStatus> = c
        .workers
        .iter()
        .map(|w| effective_status(s, c, w))
        .collect();
    if statuses.iter().any(|st| st.is_waiting()) {
        return Emote::Waiting;
    }
    if statuses.contains(&WorkerStatus::Running) {
        return Emote::Working;
    }
    let merged = s
        .quests
        .iter()
        .any(|q| q.stage == Stage::Merged && q.coordinators.contains(&c.id));
    if merged { Emote::Done } else { Emote::Idle }
}

/// How a worker unit is drawn: the fill and ring show status only. The agent is a separate
/// inner dot in its identity color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitStyle {
    pub fill: Token,
    pub ring: Option<Token>,
}

pub fn unit_style(status: WorkerStatus) -> UnitStyle {
    let (fill, ring) = match status {
        WorkerStatus::Running => (Token::SidebarForeground, None),
        WorkerStatus::Queued => (Token::Popover, Some(Token::Border)),
        WorkerStatus::Completed => (Token::OkBackground, Some(Token::Ok)),
        WorkerStatus::Conflict => (Token::Popover, Some(Token::Bad)),
        WorkerStatus::WaitingApproval
        | WorkerStatus::WaitingDecision
        | WorkerStatus::PausedBudget => (Token::Popover, Some(Token::Warn)),
        WorkerStatus::PausedByUser => (Token::Popover, Some(Token::SidebarForeground)),
        WorkerStatus::Terminated => (Token::Popover, None),
        WorkerStatus::Failed => (Token::Popover, Some(Token::Bad)),
    };
    UnitStyle { fill, ring }
}

/// A Quest board lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    Planning,
    Building,
    Review,
    PrCi,
    Merged,
}

impl Lane {
    pub const ALL: [Lane; 5] = [
        Lane::Planning,
        Lane::Building,
        Lane::Review,
        Lane::PrCi,
        Lane::Merged,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Planning => "Planning",
            Self::Building => "Building",
            Self::Review => "Review",
            Self::PrCi => "PR / CI",
            Self::Merged => "Done",
        }
    }
}

pub fn lane(stage: Stage) -> Lane {
    match stage {
        Stage::Intake | Stage::Planning => Lane::Planning,
        Stage::Building => Lane::Building,
        Stage::Review => Lane::Review,
        Stage::PrOpen | Stage::Ci => Lane::PrCi,
        Stage::Merged | Stage::Closed => Lane::Merged,
    }
}

fn has_failing_pr(q: &Quest) -> bool {
    q.prs.iter().any(|p| p.ci == CiState::Failing && !p.merged)
}

/// The pill at the right of a quest card, if any.
pub fn quest_side_pill(q: &Quest) -> Option<(&'static str, Token)> {
    match q.side {
        Some(SideState::Needs) => Some(("Needs you", Token::Warn)),
        Some(SideState::Conflict) => Some(("Conflict", Token::Bad)),
        Some(SideState::Paused) => Some(("Paused · budget", Token::Warn)),
        Some(SideState::Blocked) => Some(("Blocked", Token::Warn)),
        Some(SideState::Failed) => Some(("Failed", Token::Bad)),
        Some(SideState::Cancelled) => Some(("Cancelled", Token::MutedForeground)),
        None if has_failing_pr(q) => Some(("CI failing", Token::Bad)),
        None => None,
    }
}

pub fn quest_border(q: &Quest) -> Token {
    match (q.side, quest_side_pill(q)) {
        (Some(SideState::Needs), _) => Token::Warn,
        (Some(SideState::Cancelled), _) => Token::Border,
        (_, Some((_, Token::Bad))) => Token::Bad,
        _ if q.stage.is_done() => Token::Ok,
        _ => Token::Border,
    }
}

/// The color of a quest's filled stage pips.
pub fn pip_tone(q: &Quest) -> Token {
    if q.stage.is_done() {
        return Token::Ok;
    }
    match q.side {
        Some(SideState::Needs | SideState::Paused) => Token::Warn,
        Some(SideState::Conflict) => Token::Bad,
        _ => Token::SidebarForeground,
    }
}

/// `#1842 CI ✓ · CR ✓` pills: green when merged or green and approved, red when failing.
pub fn pr_tone(pr: &PullRequest) -> Token {
    if pr.merged {
        Token::Ok
    } else if pr.ci == CiState::Failing {
        Token::Bad
    } else if pr.ci == CiState::Green && pr.review == ReviewState::Approved {
        Token::Ok
    } else {
        Token::MutedForeground
    }
}

/// XP is earned only for a quest merged without rework.
pub fn earns_xp(q: &Quest) -> bool {
    q.stage == Stage::Merged
        && q.prs
            .iter()
            .all(|p| p.merged && !p.reworked && p.review != ReviewState::ChangesRequested)
}

/// A node on the map.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MapNode {
    Orchestrator,
    Dispatcher,
    Coordinator(CoordinatorId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// Orchestrator → coordinator with an active quest, in the coordinator's identity color.
    Dispatch,
    /// Coordinator → orchestrator while it has an open waiting item.
    Need,
    /// Coordinator ↔ coordinator on a shared quest.
    Link { conflict: bool },
    /// Orchestrator ↔ dispatcher while routing.
    Dispatcher,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LineColor {
    /// The identity color of this coordinator.
    Identity(CoordinatorId),
    Token(Token),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MapLine {
    pub from: MapNode,
    pub to: MapNode,
    pub kind: LineKind,
}

impl MapLine {
    pub fn color(&self) -> LineColor {
        match (&self.kind, &self.to) {
            (LineKind::Dispatch, MapNode::Coordinator(id)) => LineColor::Identity(id.clone()),
            (LineKind::Need, _) => LineColor::Token(Token::Warn),
            (LineKind::Link { conflict: true }, _) => LineColor::Token(Token::Bad),
            _ => LineColor::Token(Token::SidebarForeground),
        }
    }

    /// Dash and gap lengths in px (`None`: solid).
    pub fn dash(&self) -> Option<(f32, f32)> {
        match self.kind {
            LineKind::Dispatch => None,
            LineKind::Need => Some((3.0, 5.0)),
            LineKind::Link { conflict: false } => Some((6.0, 4.0)),
            LineKind::Link { conflict: true } => Some((2.0, 4.0)),
            LineKind::Dispatcher => Some((2.0, 3.0)),
        }
    }

    pub fn opacity(&self) -> f32 {
        match self.kind {
            LineKind::Dispatch => 0.28,
            LineKind::Need | LineKind::Link { conflict: true } => 0.9,
            LineKind::Link { conflict: false } => 0.45,
            LineKind::Dispatcher => 0.7,
        }
    }
}

/// Lines exist only while work flows. Dispatch lines go while the workspace (either mode) or
/// the coordinator's project is paused; need and link lines stay.
pub fn map_lines(s: &Snapshot, now: UnixSecs) -> Vec<MapLine> {
    let needs = open_needs(s, now);
    let mut lines = Vec::new();
    for c in &s.coordinators {
        let active = s
            .quests
            .iter()
            .any(|q| q.stage < Stage::Merged && q.coordinators.contains(&c.id));
        let project_paused = s.project(&c.project).is_some_and(|p| p.paused);
        if active && s.workspace.paused.is_none() && !project_paused {
            lines.push(MapLine {
                from: MapNode::Orchestrator,
                to: MapNode::Coordinator(c.id.clone()),
                kind: LineKind::Dispatch,
            });
        }
        if needs.iter().any(|n| n.coordinator == c.id) {
            lines.push(MapLine {
                from: MapNode::Coordinator(c.id.clone()),
                to: MapNode::Orchestrator,
                kind: LineKind::Need,
            });
        }
    }
    for q in s.quests.iter().filter(|q| q.stage < Stage::Merged) {
        for pair in q.coordinators.windows(2) {
            if s.coordinator(&pair[0]).is_none() || s.coordinator(&pair[1]).is_none() {
                continue;
            }
            lines.push(MapLine {
                from: MapNode::Coordinator(pair[0].clone()),
                to: MapNode::Coordinator(pair[1].clone()),
                kind: LineKind::Link {
                    conflict: q.side == Some(SideState::Conflict),
                },
            });
        }
    }
    if dispatcher_routing(s) > 0 {
        lines.push(MapLine {
            from: MapNode::Orchestrator,
            to: MapNode::Dispatcher,
            kind: LineKind::Dispatcher,
        });
    }
    lines
}

/// Which limit is closer: the coordinator's budget or its account's usage window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuelLimit {
    Budget,
    Window,
}

/// The Fuel bar: the lower of budget left and usage window left, 0–100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fuel {
    pub pct: u8,
    pub limited_by: FuelLimit,
}

pub fn fuel(s: &Snapshot, c: &Coordinator) -> Fuel {
    let budget_left = 100 - c.budget_pct.min(100);
    let window_left = 100 - s.account(&c.account).map_or(0, |a| a.window_pct.min(100));
    if window_left < budget_left {
        Fuel {
            pct: window_left,
            limited_by: FuelLimit::Window,
        }
    } else {
        Fuel {
            pct: budget_left,
            limited_by: FuelLimit::Budget,
        }
    }
}

/// Worktrees a coordinator's workers hold, and their size on disk. Queued and terminated
/// workers hold none.
pub fn worktrees(c: &Coordinator) -> (usize, u64) {
    c.workers
        .iter()
        .filter(|w| !matches!(w.status, WorkerStatus::Queued | WorkerStatus::Terminated))
        .fold((0, 0), |(n, bytes), w| (n + 1, bytes + w.disk_bytes))
}

/// The quests a coordinator is on that haven't merged, newest activity first.
pub fn active_quests<'a>(s: &'a Snapshot, c: &Coordinator) -> Vec<&'a Quest> {
    let mut quests: Vec<&Quest> = s
        .quests
        .iter()
        .filter(|q| q.stage < Stage::Merged && q.coordinators.contains(&c.id))
        .collect();
    quests.sort_by_key(|q| std::cmp::Reverse(q.events.first().map_or(0, |e| e.at)));
    quests
}

/// Has work in hand: an active quest, or a worker that hasn't finished. "Show inactive"
/// off hides the rest from the map.
pub fn is_active(s: &Snapshot, c: &Coordinator) -> bool {
    !active_quests(s, c).is_empty() || c.workers.iter().any(|w| !w.status.is_finished())
}

/// Health, Stamina and Fuel (§8), each 0–100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Share of its unmerged PRs whose CI isn't failing (100 with none).
    pub health: u8,
    /// Context left in its busiest live worker.
    pub stamina: u8,
    pub fuel: Fuel,
}

pub fn stats(s: &Snapshot, c: &Coordinator) -> Stats {
    let prs: Vec<&PullRequest> = s
        .quests
        .iter()
        .flat_map(|q| q.prs.iter())
        .filter(|p| p.coordinator == c.id && !p.merged)
        .collect();
    let health = if prs.is_empty() {
        100
    } else {
        let ok = prs.iter().filter(|p| p.ci != CiState::Failing).count();
        (ok * 100 / prs.len()) as u8
    };
    let stamina = 100
        - c.workers
            .iter()
            .filter(|w| !w.status.is_finished())
            .map(|w| w.ctx_pct.min(100))
            .max()
            .unwrap_or(0);
    Stats {
        health,
        stamina,
        fuel: fuel(s, c),
    }
}

/// The roster card's blocking line: what stops this coordinator, if anything. `Warn` for a
/// waiting item (it links to the Inbox), `Bad` for failing CI.
pub fn blocking(s: &Snapshot, c: &Coordinator, now: UnixSecs) -> Option<(Token, String)> {
    if let Some(need) = open_needs(s, now)
        .into_iter()
        .find(|n| n.coordinator == c.id)
    {
        return Some((Token::Warn, format!("Waiting on you: {}", need.question)));
    }
    let failing = s
        .quests
        .iter()
        .flat_map(|q| q.prs.iter())
        .find(|p| p.coordinator == c.id && !p.merged && p.ci == CiState::Failing)?;
    Some((Token::Bad, format!("CI failing on #{}", failing.num)))
}

#[cfg(test)]
mod roster_tests {
    use super::*;
    use crate::fixtures::{Scenario, snapshot};

    #[test]
    fn stats_and_blocking() {
        let s = snapshot(Scenario::Normal);
        let web = s.coordinator("web").unwrap();
        let st = stats(&s, web);
        assert!(st.health < 100, "web owns the failing #1843");
        assert!(st.stamina <= 100);
        let (tone, text) = blocking(&s, web, crate::fixtures::NOW).unwrap();
        assert_eq!(tone, Token::Bad);
        assert_eq!(text, "CI failing on #1843");
        let auth = s.coordinator("auth").unwrap();
        assert_eq!(
            blocking(&s, auth, crate::fixtures::NOW).unwrap().0,
            Token::Warn
        );
        assert!(!active_quests(&s, auth).is_empty());
        assert!(is_active(&s, auth));
    }
    #[test]
    fn a_failed_worker_counts_as_failing_and_finished() {
        let mut s = snapshot(Scenario::Normal);
        let before = failing_coordinators(&s).len();
        let c = s
            .coordinators
            .iter_mut()
            .find(|c| !c.workers.is_empty() && c.id != "web")
            .unwrap();
        let id = c.id.clone();
        c.workers[0].status = WorkerStatus::Failed;
        assert!(WorkerStatus::Failed.is_finished());
        assert_eq!(WorkerStatus::Failed.label(), "Failed");
        let failing = failing_coordinators(&s);
        assert!(failing.contains(id.as_str()));
        assert_eq!(failing.len(), before + 1);
    }
}
