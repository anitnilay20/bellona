//! The quiet / normal / busy / fire datasets from the design prototype (`Main.dc.html`,
//! `buildModel(scenario, 0)`), for tests and the standalone window. The fake "now" is
//! 10:26 UTC on 2026-12-19; the user last looked at 09:40.

use crate::model::*;

mod data;
mod scenarios;

use data::*;
pub use scenarios::*;

/// 2026-12-19T00:00:00Z.
const DAY: UnixSecs = 1_797_638_400;
/// The fixtures' "now": 10:26.
pub const NOW: UnixSecs = DAY + 10 * 3600 + 26 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scenario {
    /// One project, one quest, two workers, nothing waiting.
    Quiet,
    /// Three projects, six quests, three waiting items.
    Normal,
    /// Normal plus five workers per coordinator and six more quests.
    Busy,
    /// Normal with CI failing everywhere and seven waiting items.
    Fire,
}

impl Scenario {
    pub const ALL: [Scenario; 4] = [
        Scenario::Quiet,
        Scenario::Normal,
        Scenario::Busy,
        Scenario::Fire,
    ];
}

const fn at(h: i64, m: i64) -> UnixSecs {
    DAY + h * 3600 + m * 60
}

fn w(slug: &str, agent: &str, status: WorkerStatus, ctx: u8, quest: Option<&str>) -> Worker {
    let mib = 180 + (slug.len() as u64 * 37) % 420;
    Worker {
        slug: slug.into(),
        agent: agent.into(),
        model: match agent {
            "claude" => Some("sonnet-5.5".into()),
            "codex" => Some("gpt-5-codex".into()),
            "gemini" => Some("gemini-2.5-pro".into()),
            _ => None,
        },
        status,
        ctx_pct: ctx,
        worktree: Some(format!("wt/{slug}")),
        disk_bytes: mib * 1024 * 1024,
        quest: quest.map(Into::into),
        last_activity_at: Some(NOW - 60 * ((slug.len() as i64 * 7) % 45 + 1)),
        spend_usd: 0.4 + (slug.len() % 7) as f64 * 0.35,
        progress: None,
        checks: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn coord(
    id: &str,
    project: &str,
    level: u8,
    xp: u8,
    scope: &str,
    budget: u8,
    agent: &str,
    account: &str,
    autonomy: Autonomy,
    workers: Vec<Worker>,
) -> Coordinator {
    Coordinator {
        id: id.into(),
        title: id.into(),
        project: project.into(),
        scope: vec![scope.into()],
        agent: agent.into(),
        account: account.into(),
        autonomy,
        budget_pct: budget,
        level,
        xp_pct: xp,
        memory: CoordinatorMemory::default(),
        workers,
        guards: Guards::default(),
    }
}

fn ev(at: UnixSecs, kind: EventKind, verb: &str, text: &str, by: Actor) -> QuestEvent {
    QuestEvent {
        id: String::new(),
        at,
        kind,
        verb: verb.into(),
        text: text.into(),
        by,
    }
}

fn rule(id: &str) -> Actor {
    Actor::new(ActorKind::Rule, id)
}

fn by_coord(id: &str) -> Actor {
    Actor::new(ActorKind::Coordinator, id)
}

fn dispatcher() -> Actor {
    Actor::new(ActorKind::Dispatcher, "gemini-flash")
}

fn pr(num: u32, branch: &str, coord: &str, ci: CiState, review: ReviewState) -> PullRequest {
    PullRequest {
        num,
        repo: "acme/acme-platform".into(),
        branch: branch.into(),
        coordinator: coord.into(),
        ci,
        review,
        findings: None,
        merged: false,
        reworked: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn quest(
    id: &str,
    title: &str,
    source: &str,
    source_kind: SourceKind,
    projects: &[&str],
    coords: &[&str],
    stage: Stage,
    side: Option<SideState>,
    prs: Vec<PullRequest>,
    events: Vec<QuestEvent>,
) -> Quest {
    Quest {
        id: id.into(),
        title: title.into(),
        source: source.into(),
        source_kind,
        projects: projects.iter().map(|s| s.to_string()).collect(),
        coordinators: coords.iter().map(|s| s.to_string()).collect(),
        stage,
        side,
        paused: false,
        prs,
        events,
        spend_usd: 0.0,
        estimate_usd: None,
    }
}

struct NeedSpec<'a> {
    id: &'a str,
    kind: NeedKind,
    asker: Asker,
    question: &'a str,
    why: Why,
    rec: &'a str,
    alt: &'a str,
    age_min: i64,
    coord: &'a str,
    quest: &'a str,
}

fn need(n: NeedSpec) -> Need {
    Need {
        id: n.id.into(),
        kind: n.kind,
        asker: n.asker,
        question: n.question.into(),
        why: n.why,
        options: vec![n.rec.into(), n.alt.into()],
        recommended: 0,
        blocked: Vec::new(),
        created_at: NOW - n.age_min * 60,
        coordinator: n.coord.into(),
        quest: n.quest.into(),
        escalated_via: None,
        state: NeedState::Open,
        snoozed_until: None,
        answer: None,
        reminded_at: None,
        auto_answer_at: None,
    }
}

fn asker(project: &str, coord: &str, worker: Option<(&str, &str)>, detail: Option<&str>) -> Asker {
    Asker {
        project: project.into(),
        coordinator: coord.into(),
        worker: worker.map(|(w, _)| w.into()),
        agent: worker.map(|(_, a)| a.into()),
        detail: detail.map(Into::into),
    }
}

fn why(rule: Option<&str>, text: Option<&str>) -> Why {
    Why {
        rule: rule.map(Into::into),
        text: text.map(Into::into),
    }
}

fn projects() -> Vec<Project> {
    let p = |id: &str, stack: &str, linked| Project {
        id: id.into(),
        name: id.into(),
        stack: stack.into(),
        linked,
        paused: false,
        icons: Default::default(),
        names: Default::default(),
    };
    vec![
        p("acme-platform", "Rust + TS", false),
        p("acme-mobile", "React Native", false),
        p("docs-site", "Next.js", true),
    ]
}

fn workspace() -> Workspace {
    Workspace {
        id: "ws-main".into(),
        name: "All projects".into(),
        projects: vec![
            "acme-platform".into(),
            "acme-mobile".into(),
            "docs-site".into(),
        ],
        links: vec![OrchestratorLink {
            workspace: "Docs workspace".into(),
            projects: vec!["docs-site".into()],
            perms: vec![LinkPerm::Read, LinkPerm::Dispatch],
            granted_at: at(9, 15),
        }],
        paused: None,
        last_looked_at: at(9, 40),
    }
}

fn accounts() -> Vec<AgentAccount> {
    let a = |id: &str, agent: &str, label: &str, pct, hours, resets| AgentAccount {
        id: id.into(),
        agent: agent.into(),
        label: label.into(),
        window_pct: pct,
        window_hours: hours,
        resets_at: resets,
    };
    vec![
        a("claude-work", "claude", "work", 72, 5, at(13, 40)),
        a("claude-personal", "claude", "personal", 12, 5, at(12, 5)),
        a("codex-work", "codex", "work", 35, 5, at(14, 10)),
        a("gemini-work", "gemini", "work", 41, 24, at(24, 0)),
    ]
}

/// The dataset for one scenario.
pub fn snapshot(scenario: Scenario) -> Snapshot {
    let mut s = Snapshot {
        workspace: workspace(),
        projects: projects(),
        accounts: accounts(),
        rules: rules(),
        coordinators: base_coordinators(),
        quests: base_quests(),
        needs: base_needs(),
        spend_today_usd: 14.0,
        policies: policies(),
        cleanup: Cleanup {
            worktrees_archived: 6,
            branches_deleted: 3,
            bytes_freed: 4_402_341_478,
        },
        talk: Vec::new(),
        environments: Vec::new(),
        feed: Vec::new(),
        plans: Vec::new(),
    };
    match scenario {
        Scenario::Normal => {}
        Scenario::Quiet => quiet(&mut s),
        Scenario::Busy => busy(&mut s),
        Scenario::Fire => fire(&mut s),
    }
    history(&mut s);
    let mut n = 0;
    for e in s.quests.iter_mut().flat_map(|q| q.events.iter_mut()) {
        n += 1;
        e.id = format!("ev-{n}");
    }
    s
}

/// A [`crate::runtime::Runtime`] for tests and the standalone window: every call becomes
/// the events a real runtime would send, applied at once to the shared snapshot, at the
/// fixtures' fixed [`NOW`]. Nothing is dispatched to real agents.
pub struct FixtureRuntime {
    snapshot: std::sync::Arc<std::sync::RwLock<Snapshot>>,
    dispatched: std::sync::atomic::AtomicU32,
}

impl FixtureRuntime {
    pub fn new(snapshot: std::sync::Arc<std::sync::RwLock<Snapshot>>) -> Self {
        Self {
            snapshot,
            dispatched: std::sync::atomic::AtomicU32::new(0),
        }
    }

    fn send(&self, events: impl IntoIterator<Item = crate::runtime::Event>) -> anyhow::Result<()> {
        let mut s = self
            .snapshot
            .write()
            .map_err(|_| anyhow::anyhow!("the fixture snapshot is poisoned"))?;
        for event in events {
            s.apply(event);
        }
        Ok(())
    }

    fn project_rules(&self, project: &str) -> anyhow::Result<Vec<Rule>> {
        let s = self
            .snapshot
            .read()
            .map_err(|_| anyhow::anyhow!("the fixture snapshot is poisoned"))?;
        Ok(s.rules
            .iter()
            .filter(|r| r.project == project)
            .cloned()
            .collect())
    }

    /// The rule a level-up answer saves, if `need` is one and the answer accepts it.
    fn level_rule(&self, need: &str, answer: &NeedAnswer) -> Option<Rule> {
        let s = self.snapshot.read().ok()?;
        let n = s.needs.iter().find(|n| n.id == need)?;
        crate::levels::rule_for(&s, n, answer)
    }

    fn need_exists(&self, need: &str) -> anyhow::Result<()> {
        let s = self
            .snapshot
            .read()
            .map_err(|_| anyhow::anyhow!("the fixture snapshot is poisoned"))?;
        if s.needs.iter().any(|n| n.id == need) {
            Ok(())
        } else {
            Err(anyhow::anyhow!("no waiting item {need}"))
        }
    }
}

impl crate::runtime::Runtime for FixtureRuntime {
    fn ask_coordinator(
        &self,
        coordinator: &str,
        request: crate::runtime::DispatchRequest,
    ) -> anyhow::Result<()> {
        use std::sync::atomic::Ordering;
        let n = self.dispatched.fetch_add(1, Ordering::Relaxed) + 1;
        let text = request.text.trim().to_string();
        let (answer, quest) = {
            let s = self
                .snapshot
                .read()
                .map_err(|_| anyhow::anyhow!("the fixture snapshot is poisoned"))?;
            let c = s
                .coordinator(coordinator)
                .ok_or_else(|| anyhow::anyhow!("no coordinator {coordinator}"))?;
            crate::talk::coordinator_reply(&s, c, &text)
        };
        let line = |id: String, at, from, text: String, quest: Option<QuestId>, asked| TalkLine {
            id,
            at,
            from,
            text,
            project: None,
            quest,
            worker: None,
            pending: false,
            asked,
            coordinator: Some(coordinator.to_string()),
            tasks: Vec::new(),
        };
        self.send([
            crate::runtime::Event::Said(Box::new(line(
                format!("ask-{n}"),
                NOW,
                TalkFrom::User,
                text.clone(),
                None,
                None,
            ))),
            crate::runtime::Event::Said(Box::new(line(
                format!("reply-{n}"),
                NOW + 1,
                TalkFrom::Orchestrator,
                answer,
                quest,
                Some(text),
            ))),
        ])
    }

    fn ask(&self, request: crate::runtime::DispatchRequest) -> anyhow::Result<()> {
        use std::sync::atomic::Ordering;
        let n = self.dispatched.fetch_add(1, Ordering::Relaxed) + 1;
        let text = request.text.trim().to_string();
        if text.is_empty() {
            anyhow::bail!("nothing to ask");
        }
        let (answer, quest) = {
            let s = self
                .snapshot
                .read()
                .map_err(|_| anyhow::anyhow!("the fixture snapshot is poisoned"))?;
            crate::talk::status_reply(&s, None, &text)
        };
        let line = |id: String, at, from, text: String, quest: Option<QuestId>, asked| TalkLine {
            id,
            at,
            from,
            text,
            project: None,
            quest,
            worker: None,
            pending: false,
            asked,
            coordinator: None,
            tasks: Vec::new(),
        };
        self.send([
            crate::runtime::Event::Said(Box::new(line(
                format!("ask-{n}"),
                NOW,
                TalkFrom::User,
                text.clone(),
                None,
                None,
            ))),
            crate::runtime::Event::Said(Box::new(line(
                format!("reply-{n}"),
                NOW + 1,
                TalkFrom::Orchestrator,
                answer,
                quest,
                Some(text),
            ))),
        ])
    }

    fn answer(&self, need: &str, answer: NeedAnswer, _remember: bool) -> anyhow::Result<()> {
        self.need_exists(need)?;
        if let Some(rule) = self.level_rule(need, &answer) {
            self.save_rule(rule)?;
        }
        self.send([crate::runtime::Event::NeedAnswered {
            need: need.into(),
            answer,
        }])
    }

    fn snooze(&self, need: &str, until: UnixSecs) -> anyhow::Result<()> {
        self.need_exists(need)?;
        self.send([crate::runtime::Event::NeedSnoozed {
            need: need.into(),
            until,
        }])
    }

    fn delegate(&self, need: &str) -> anyhow::Result<()> {
        self.need_exists(need)?;
        self.send([crate::runtime::Event::NeedDelegated { need: need.into() }])
    }

    fn reopen(&self, need: &str) -> anyhow::Result<()> {
        self.need_exists(need)?;
        let level = self.snapshot.read().ok().and_then(|s| {
            let n = s.needs.iter().find(|n| n.id == need)?;
            Some((n.asker.project.clone(), crate::levels::rule_id(n)?))
        });
        if let Some((project, rule)) = level {
            let _ = self.remove_rule(&project, &rule);
        }
        self.send([crate::runtime::Event::NeedReopened { need: need.into() }])
    }

    fn pause(&self, scope: crate::runtime::PauseScope) -> anyhow::Result<()> {
        self.send([pause_event(scope, true)])
    }

    fn resume(&self, scope: crate::runtime::PauseScope) -> anyhow::Result<()> {
        self.send([pause_event(scope, false)])
    }

    fn save_rule(&self, rule: Rule) -> anyhow::Result<()> {
        let project = rule.project.clone();
        let mut rules = self.project_rules(&project)?;
        match rules.iter_mut().find(|r| r.id == rule.id) {
            Some(slot) => *slot = rule,
            None => rules.push(rule),
        }
        self.send([crate::runtime::Event::RulesChanged { project, rules }])
    }

    fn remove_rule(&self, project: &str, rule: &str) -> anyhow::Result<()> {
        let mut rules = self.project_rules(project)?;
        rules.retain(|r| r.id != rule);
        self.send([crate::runtime::Event::RulesChanged {
            project: project.into(),
            rules,
        }])
    }

    fn set_policy(&self, policy: ProjectPolicy) -> anyhow::Result<()> {
        self.send([crate::runtime::Event::PolicyChanged(Box::new(policy))])
    }

    fn quest_command(
        &self,
        quest: &str,
        command: crate::runtime::QuestCommand,
    ) -> anyhow::Result<()> {
        use crate::runtime::{Event, QuestCommand};
        let mut q = self
            .snapshot
            .read()
            .map_err(|_| anyhow::anyhow!("the fixture snapshot is poisoned"))?
            .quest(quest)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no quest {quest}"))?;
        let (verb, text) = match command {
            QuestCommand::Reprioritize { first: true } => {
                ("Reprioritized", "moved ahead of queued work".to_string())
            }
            QuestCommand::Reprioritize { first: false } => {
                ("Reprioritized", "moved behind queued work".to_string())
            }
            QuestCommand::Reassign { from, to } => {
                for c in q.coordinators.iter_mut().filter(|c| **c == from) {
                    *c = to.clone();
                }
                ("Reassigned", format!("{from}'s part handed to {to}"))
            }
            QuestCommand::Cancel => {
                q.side = Some(SideState::Failed);
                ("Cancelled", "workers stopped · PRs closed".to_string())
            }
            QuestCommand::Close => {
                q.stage = Stage::Closed;
                ("Closed", "nothing more to do".to_string())
            }
        };
        q.events.insert(
            0,
            QuestEvent {
                id: format!("ev-{quest}-{}", q.events.len() + 1),
                ..ev(NOW, EventKind::Decision, verb, &text, Actor::user())
            },
        );
        self.send([Event::QuestUpdated(Box::new(q))])
    }
}

fn pause_event(scope: crate::runtime::PauseScope, paused: bool) -> crate::runtime::Event {
    use crate::runtime::{Event, PauseScope};
    match scope {
        PauseScope::Workspace(mode) => Event::WorkspacePaused(paused.then_some(mode)),
        PauseScope::Project(project) => Event::ProjectPaused { project, paused },
        PauseScope::Quest(quest) => Event::QuestPaused { quest, paused },
    }
}
