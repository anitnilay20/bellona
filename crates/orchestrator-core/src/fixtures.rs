//! The quiet / normal / busy / fire datasets from the design prototype (`Main.dc.html`,
//! `buildModel(scenario, 0)`), for tests and the standalone window. The fake "now" is
//! 10:26 UTC on 2026-12-19; the user last looked at 09:40.

use crate::model::*;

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

fn rules() -> Vec<Rule> {
    use RuleSection::*;
    [
        (
            "ask-before-session-changes",
            Autonomy,
            1,
            "Ask me before changing how sessions work",
            "change touches auth/session/**",
            "ask: user",
        ),
        (
            "ask-before-db-migrations",
            Autonomy,
            2,
            "Ask me before running database migrations",
            "command matches migrate",
            "ask: user",
        ),
        (
            "budget-cap",
            Budgets,
            1,
            "Pause a coordinator at its daily budget",
            "coordinator.spend ≥ daily cap",
            "action: pause",
        ),
        (
            "merge-on-green",
            Merge,
            4,
            "Merge when CI is green and review approves",
            "ci = green and review = approved",
            "merge: squash",
        ),
        (
            "review-by-coderabbit",
            Review,
            9,
            "Every PR gets a CodeRabbit review",
            "pr.opened",
            "reviewer: coderabbit",
        ),
        (
            "ask-before-prod-infra",
            Autonomy,
            3,
            "Ask me before touching production infrastructure",
            "change touches infra/prod/**",
            "ask: user",
        ),
        (
            "retry-flaky-once",
            Autonomy,
            3,
            "Retry a flaky CI job once before asking",
            "ci.failed and test is flaky",
            "retry: once",
        ),
        (
            "usage-window-ask",
            Accounts,
            1,
            "Ask me when an account nears its usage window",
            "account.window ≥ 90%",
            "ask: user",
        ),
        (
            "heavy-to-claude",
            Routing,
            12,
            "Send heavy tasks to Claude",
            "task.size ≥ large",
            "agent: claude",
        ),
    ]
    .into_iter()
    .map(|(id, section, fired, sentence, when, then)| Rule {
        id: id.into(),
        project: "acme-platform".into(),
        section,
        sentence: sentence.into(),
        when: when.into(),
        then: then.into(),
        enabled: true,
        last_fired_at: None,
        fired_this_week: fired,
    })
    .collect()
}

fn policies() -> Vec<ProjectPolicy> {
    let budget = |scope: &str, cap, used, pause| Budget {
        scope: scope.into(),
        label: scope.into(),
        cap_usd: cap,
        used_usd: used,
        pause,
    };
    vec![ProjectPolicy {
        project: "acme-platform".into(),
        approval: Autonomy::AskOnWrite,
        coordinator_approval: Some(Autonomy::ScopedAutoApprove),
        worker_approval: None,
        budgets: vec![
            budget("acme-platform", 40.0, 14.0, true),
            budget("api", 15.0, 6.2, true),
            budget("billing", 10.0, 9.1, false),
        ],
        max_parallel_workers: 6,
        archive_on_merge: true,
        delete_branch_on_merge: true,
        auto_answer_after_min: None,
        accounts: vec![
            AccountPin {
                agent: "claude".into(),
                account: Some("claude-work".into()),
                fallback: Some("claude-personal".into()),
            },
            AccountPin {
                agent: "codex".into(),
                account: Some("codex-work".into()),
                fallback: None,
            },
        ],
        on_window_limit: WindowAction::Ask,
    }]
}

fn base_coordinators() -> Vec<Coordinator> {
    use Autonomy::*;
    use WorkerStatus::*;
    vec![
        coord(
            "api",
            "acme-platform",
            4,
            72,
            "api/**",
            100,
            "claude",
            "claude-work",
            ScopedAutoApprove,
            vec![
                w("rate-limit-mw", "claude", PausedBudget, 61, Some("q-rate")),
                w("rl-tests", "codex", Queued, 0, Some("q-rate")),
                w("openapi-sync", "codex", Completed, 34, Some("q-rate")),
                w("audit-export-api", "claude", Running, 48, Some("q-audit")),
            ],
        ),
        coord(
            "web",
            "acme-platform",
            3,
            40,
            "apps/web/**",
            38,
            "codex",
            "codex-work",
            ScopedAutoApprove,
            vec![
                w("csv-export-ui", "codex", Running, 55, Some("q-csv")),
                w("csv-e2e-fix", "codex", Running, 22, Some("q-csv")),
                w("dark-mode-settings", "codex", Completed, 70, Some("q-dark")),
                w("settings-a11y", "codex", Running, 31, Some("q-dark")),
                w("nav-polish", "claude", Queued, 0, None),
            ],
        ),
        coord(
            "billing",
            "acme-platform",
            5,
            15,
            "services/billing/**",
            62,
            "claude",
            "claude-work",
            AskOnWrite,
            vec![
                w("csv-export-api", "claude", Running, 66, Some("q-csv")),
                w("csv-export-tests", "claude", Running, 29, Some("q-csv")),
                w(
                    "webhook-flaky-test",
                    "claude",
                    Completed,
                    81,
                    Some("q-webhook"),
                ),
                w("invoice-rounding", "codex", Running, 12, None),
            ],
        ),
        coord(
            "auth",
            "acme-platform",
            2,
            88,
            "services/auth/**",
            44,
            "claude",
            "claude-work",
            AskOnWrite,
            vec![
                w("fix-sso-loop", "claude", WaitingDecision, 58, Some("q-sso")),
                w("session-tests", "codex", Running, 19, Some("q-sso")),
                w("oidc-refresh", "claude", Running, 40, Some("q-sso")),
            ],
        ),
        coord(
            "infra",
            "acme-platform",
            3,
            55,
            "infra/**",
            21,
            "gemini",
            "gemini-work",
            ReadOnlyPlan,
            vec![
                w("ci-cache", "gemini", Running, 36, None),
                w("deploy-preview", "gemini", Running, 44, None),
                w("tf-drift", "gemini", Completed, 27, None),
            ],
        ),
        coord(
            "ios",
            "acme-mobile",
            2,
            30,
            "ios/**",
            51,
            "claude",
            "claude-personal",
            ScopedAutoApprove,
            vec![
                w("rn-080-ios", "claude", Conflict, 63, Some("q-rn")),
                w("xcode-16", "codex", Running, 25, Some("q-rn")),
                w("push-permissions", "codex", Running, 14, None),
            ],
        ),
        coord(
            "android",
            "acme-mobile",
            2,
            47,
            "android/**",
            49,
            "claude",
            "claude-personal",
            ScopedAutoApprove,
            vec![
                w("rn-080-android", "claude", Conflict, 59, Some("q-rn")),
                w("gradle-9", "codex", Running, 33, Some("q-rn")),
                w("notif-channels", "gemini", Running, 18, None),
            ],
        ),
        coord(
            "docs",
            "docs-site",
            1,
            60,
            "content/**",
            12,
            "gemini",
            "gemini-work",
            ReadOnlyPlan,
            vec![
                w("usage-export-docs", "gemini", Running, 20, Some("q-csv")),
                w("api-ref-regen", "gemini", Running, 9, None),
            ],
        ),
    ]
}

fn base_quests() -> Vec<Quest> {
    use CiState::{Failing, Green};
    use EventKind::*;
    use ReviewState::Approved;
    use SourceKind::*;
    let platform = &["acme-platform"][..];
    let mut dark_pr = pr(1839, "feat/settings-dark", "web", Green, Approved);
    dark_pr.merged = true;
    vec![
        quest(
            "q-sso",
            "Fix SSO redirect loop",
            "LIN-482",
            Linear,
            platform,
            &["auth"],
            Stage::Building,
            Some(SideState::Needs),
            vec![],
            vec![
                ev(
                    at(10, 12),
                    Question,
                    "Needs you",
                    "use the existing session cookie or rotate it? (escalated by auth)",
                    rule("ask-before-session-changes"),
                ),
                ev(
                    at(9, 48),
                    Decision,
                    "Decided",
                    "reproduce with a worktree per IdP (Okta, Entra)",
                    by_coord("auth"),
                ),
                ev(
                    at(9, 31),
                    Dispatch,
                    "Quest started",
                    "routed to auth · Claude (heavy)",
                    Actor::orchestrator(),
                ),
            ],
        ),
        quest(
            "q-csv",
            "Usage-based billing CSV export",
            "Slack thread",
            Slack,
            &["acme-platform", "docs-site"],
            &["billing", "web", "docs"],
            Stage::Ci,
            None,
            vec![
                pr(1842, "feat/usage-csv-api", "billing", Green, Approved),
                pr(
                    1843,
                    "feat/usage-csv-ui",
                    "web",
                    Failing,
                    ReviewState::Pending,
                ),
            ],
            vec![
                ev(
                    at(10, 20),
                    Ci,
                    "CI failing",
                    "#1843 usage-csv-ui · e2e export-download flaky",
                    by_coord("web"),
                ),
                ev(
                    at(10, 4),
                    Pr,
                    "PR opened",
                    "#1843 usage-csv-ui · CodeRabbit review requested",
                    rule("review-by-coderabbit"),
                ),
                ev(
                    at(9, 55),
                    Pr,
                    "PR opened",
                    "#1842 usage-csv-api · CI green · CodeRabbit approved",
                    by_coord("billing"),
                ),
                ev(
                    at(9, 20),
                    Contract,
                    "Contract agreed",
                    "billing ↔ web: GET /usage/export?format=csv, cursor paging",
                    by_coord("billing ↔ web"),
                ),
                ev(
                    at(9, 2),
                    Dispatch,
                    "Quest split",
                    "billing (Claude) + web (Codex) + docs (Gemini)",
                    dispatcher(),
                ),
            ],
        ),
        quest(
            "q-rn",
            "Bump React Native to 0.80",
            "GH #311",
            GitHub,
            &["acme-mobile"],
            &["ios", "android"],
            Stage::Building,
            Some(SideState::Conflict),
            vec![],
            vec![
                ev(
                    at(10, 8),
                    Question,
                    "Conflict",
                    "ios and android both touched package.json · leases overlap",
                    rule("state-conflict"),
                ),
                ev(
                    at(9, 40),
                    Decision,
                    "Lease granted",
                    "android gets android/**, ios gets ios/** · root shared",
                    Actor::orchestrator(),
                ),
            ],
        ),
        quest(
            "q-webhook",
            "Flaky test in payments webhook",
            "Sentry",
            Sentry,
            platform,
            &["billing"],
            Stage::Review,
            None,
            vec![],
            vec![
                ev(
                    at(10, 15),
                    Review,
                    "Review",
                    "CodeRabbit found 2 issues · retry jitter, unawaited promise",
                    Actor::new(ActorKind::Reviewer, "coderabbit"),
                ),
                ev(
                    at(9, 50),
                    Decision,
                    "Decided",
                    "quarantine the test, then fix the race",
                    by_coord("billing"),
                ),
            ],
        ),
        quest(
            "q-dark",
            "Dark mode for settings",
            "LIN-470",
            Linear,
            platform,
            &["web"],
            Stage::Merged,
            None,
            vec![dark_pr],
            vec![
                ev(
                    at(10, 1),
                    Merged,
                    "Merged",
                    "#1839 settings-dark · auto-merged: CI green + CodeRabbit approved",
                    rule("merge-on-green"),
                ),
                ev(
                    at(9, 12),
                    Pr,
                    "PR opened",
                    "#1839 settings-dark",
                    by_coord("web"),
                ),
            ],
        ),
        quest(
            "q-rate",
            "Rate-limit public API",
            "LIN-455",
            Linear,
            platform,
            &["api"],
            Stage::Building,
            Some(SideState::Paused),
            vec![],
            vec![
                ev(
                    at(9, 58),
                    Question,
                    "Paused",
                    "api budget at 100% ($40 of $40)",
                    rule("budget-cap"),
                ),
                ev(
                    at(8, 40),
                    Dispatch,
                    "Quest started",
                    "routed to api · Claude (heavy)",
                    Actor::orchestrator(),
                ),
            ],
        ),
    ]
}

fn base_needs() -> Vec<Need> {
    let mut sso = need(NeedSpec {
        id: "n-sso",
        kind: NeedKind::Question,
        asker: asker(
            "acme-platform",
            "auth",
            Some(("fix-sso-loop", "claude")),
            None,
        ),
        question: "Use the existing session cookie or rotate it on redirect?",
        why: why(Some("ask-before-session-changes"), None),
        rec: "Rotate it",
        alt: "Keep existing",
        age_min: 34,
        coord: "auth",
        quest: "q-sso",
    });
    sso.reminded_at = Some(at(10, 22));
    sso.escalated_via = Some(by_coord("auth"));
    vec![
        sso,
        need(NeedSpec {
            id: "n-rn",
            kind: NeedKind::Conflict,
            asker: asker("acme-mobile", "ios ↔ android", None, Some("package.json")),
            question: "Both areas changed package.json. Keep the ios lockfile or the android one?",
            why: why(None, Some("the ios and android coordinators disagree")),
            rec: "Keep ios",
            alt: "Keep android",
            age_min: 6,
            coord: "ios",
            quest: "q-rn",
        }),
        need(NeedSpec {
            id: "n-rate",
            kind: NeedKind::Budget,
            asker: asker(
                "acme-platform",
                "api",
                Some(("rate-limit-mw", "claude")),
                None,
            ),
            question: "api reached its $40 budget. Raise by $10 or leave it paused?",
            why: why(Some("budget-cap"), Some("100% used")),
            rec: "Raise by $10",
            alt: "Leave paused",
            age_min: 22,
            coord: "api",
            quest: "q-rate",
        }),
    ]
}

/// What every scenario shares: coordinator memory, quest spend, and an item answered
/// earlier today (before the user last looked, so the digest doesn't count it).
fn history(s: &mut Snapshot) {
    let memory = |brief: &str, notes: &[(&str, UnixSecs, &str, Option<u64>)]| CoordinatorMemory {
        brief: brief.into(),
        notes: notes
            .iter()
            .map(|(quest, finished_at, note, kib)| HandoffNote {
                quest: (*quest).into(),
                finished_at: *finished_at,
                note: (*note).into(),
                chat_bytes: kib.map(|k| k * 1024),
            })
            .collect(),
    };
    for c in &mut s.coordinators {
        c.memory = match c.id.as_str() {
            "billing" => memory(
                "Owns invoicing, usage metering and the payments webhook in billing/**. \
                 Stripe is the source of truth; we mirror it, never the other way round.\n\n\
                 Exports page with a cursor, never offset: big tenants time out. Money is \
                 integer cents end to end.\n\n\
                 Agreed with web: usage endpoints live under /usage and return CSV or JSON by \
                 the format parameter.",
                &[
                    (
                        "Proration on plan change",
                        DAY - 86_400 + 16 * 3600,
                        "Prorate by second, round once at the end. Tests pin three edge cases.",
                        Some(412),
                    ),
                    (
                        "Retry failed invoice emails",
                        DAY - 2 * 86_400 + 11 * 3600,
                        "Retries with jitter, at most 3; the 4th goes to the support queue.",
                        None,
                    ),
                ],
            ),
            "web" => memory(
                "Owns the web app in web/**: settings, billing pages and the dashboard. \
                 Components come from the design system; no one-off styles.\n\n\
                 E2E tests run in CI on every PR. The export-download test is flaky under load.",
                &[(
                    "Dark mode for settings",
                    at(10, 1),
                    "Tokens only, no hex. Charts follow the theme through CSS variables.",
                    Some(268),
                )],
            ),
            "auth" => memory(
                "Owns sign-in, sessions and SSO in auth/**. Session changes need the user's \
                 approval (rule ask-before-session-changes).",
                &[],
            ),
            _ => continue,
        };
    }
    for q in &mut s.quests {
        (q.spend_usd, q.estimate_usd) = match q.id.as_str() {
            "q-csv" => (6.4, Some(12.0)),
            "q-sso" => (2.1, Some(5.0)),
            "q-rn" => (3.3, Some(4.0)),
            "q-webhook" => (1.2, Some(3.0)),
            "q-dark" => (2.8, Some(3.0)),
            "q-rate" => (4.0, Some(6.0)),
            _ => continue,
        };
    }
    if s.quest("q-dark").is_some() {
        let mut done = need(NeedSpec {
            id: "n-dark-merge",
            kind: NeedKind::Pr,
            asker: asker(
                "acme-platform",
                "web",
                Some(("settings-dark", "codex")),
                None,
            ),
            question: "Merge #1839 settings-dark now, or wait for the design review?",
            why: why(Some("merge-on-green"), None),
            rec: "Merge now",
            alt: "Wait for design",
            age_min: 76,
            coord: "web",
            quest: "q-dark",
        });
        done.state = NeedState::Answered;
        done.answer = Some(NeedAnswer {
            option: Some(0),
            text: None,
            by: Actor::user(),
            at: at(9, 14),
        });
        s.needs.push(done);
    }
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

fn quiet(s: &mut Snapshot) {
    s.projects.retain(|p| p.id == "acme-platform");
    s.coordinators.retain(|c| c.project == "acme-platform");
    for c in &mut s.coordinators {
        c.workers = if c.id == "web" {
            vec![
                w(
                    "dark-mode-settings",
                    "codex",
                    WorkerStatus::Running,
                    40,
                    Some("q-dark"),
                ),
                w(
                    "settings-a11y",
                    "codex",
                    WorkerStatus::Running,
                    18,
                    Some("q-dark"),
                ),
            ]
        } else {
            Vec::new()
        };
    }
    s.quests = vec![quest(
        "q-dark",
        "Dark mode for settings",
        "LIN-470",
        SourceKind::Linear,
        &["acme-platform"],
        &["web"],
        Stage::Building,
        None,
        vec![],
        vec![ev(
            at(10, 2),
            EventKind::Dispatch,
            "Quest started",
            "routed to web · Codex (small fix)",
            Actor::orchestrator(),
        )],
    )];
    s.needs.clear();
    s.spend_today_usd = 2.0;
    for a in &mut s.accounts {
        a.window_pct = a.window_pct.min(20);
    }
}

fn busy(s: &mut Snapshot) {
    use EventKind::*;
    use SourceKind::*;
    const EXTRA: [&str; 5] = [
        "perf-pass",
        "lint-sweep",
        "dep-bump",
        "test-split",
        "telemetry",
    ];
    const AGENTS: [&str; 3] = ["claude", "codex", "gemini"];
    for (i, c) in s.coordinators.iter_mut().enumerate() {
        for (k, name) in EXTRA.iter().enumerate() {
            let status = if k == 4 {
                WorkerStatus::Queued
            } else {
                WorkerStatus::Running
            };
            let slug = format!("{name}-{}", i + 1);
            c.workers
                .push(w(&slug, AGENTS[k % 3], status, 10 + k as u8 * 15, None));
        }
    }
    let platform = &["acme-platform"][..];
    s.quests.extend([
        quest(
            "q-pg",
            "Migrate to Postgres 17",
            "LIN-490",
            Linear,
            platform,
            &["infra"],
            Stage::Building,
            None,
            vec![],
            vec![ev(
                at(9, 10),
                Dispatch,
                "Quest started",
                "routed to infra · Gemini",
                Actor::orchestrator(),
            )],
        ),
        quest(
            "q-checkout",
            "Checkout redesign",
            "LIN-471",
            Linear,
            platform,
            &["web", "billing"],
            Stage::Review,
            None,
            vec![],
            vec![ev(
                at(9, 44),
                Decision,
                "Decided",
                "ship behind a flag",
                by_coord("web"),
            )],
        ),
        quest(
            "q-push",
            "Push notifications",
            "GH #318",
            GitHub,
            &["acme-mobile"],
            &["ios", "android"],
            Stage::Planning,
            None,
            vec![],
            vec![ev(
                at(10, 18),
                Dispatch,
                "Planning",
                "ios + android · contract pending",
                dispatcher(),
            )],
        ),
        quest(
            "q-sdk",
            "SDK docs refresh",
            "Slack thread",
            Slack,
            &["docs-site"],
            &["docs"],
            Stage::Building,
            None,
            vec![],
            vec![ev(
                at(9, 30),
                Dispatch,
                "Quest started",
                "routed to docs · Gemini",
                Actor::orchestrator(),
            )],
        ),
        quest(
            "q-audit",
            "Audit log export",
            "LIN-488",
            Linear,
            platform,
            &["api", "web"],
            Stage::PrOpen,
            None,
            vec![pr(
                1845,
                "feat/audit-export",
                "api",
                CiState::Pending,
                ReviewState::Pending,
            )],
            vec![ev(
                at(10, 11),
                Pr,
                "PR opened",
                "#1845 audit-export",
                by_coord("api"),
            )],
        ),
        quest(
            "q-retry",
            "Retry policy for webhooks",
            "Sentry",
            Sentry,
            platform,
            &["billing"],
            Stage::Planning,
            None,
            vec![],
            vec![ev(
                at(10, 19),
                Dispatch,
                "Planning",
                "billing · Claude",
                dispatcher(),
            )],
        ),
    ]);
    s.needs.extend([
        need(NeedSpec {
            id: "n-deploy",
            kind: NeedKind::Approval,
            asker: asker(
                "acme-platform",
                "infra",
                Some(("deploy-preview", "gemini")),
                None,
            ),
            question: "Run terraform apply on the preview stack?",
            why: why(Some("ask-before-prod-infra"), None),
            rec: "Approve",
            alt: "Deny",
            age_min: 3,
            coord: "infra",
            quest: "q-pg",
        }),
        need(NeedSpec {
            id: "n-pr",
            kind: NeedKind::Pr,
            asker: asker("acme-platform", "api", None, Some("#1845 audit-export")),
            question: "Merge #1845? CI green, CodeRabbit approved, but it touches a migration.",
            why: why(Some("ask-before-db-migrations"), None),
            rec: "Merge",
            alt: "Hold",
            age_min: 9,
            coord: "api",
            quest: "q-audit",
        }),
    ]);
    s.spend_today_usd = 41.0;
    s.accounts[0].window_pct = 84;
}

fn fire(s: &mut Snapshot) {
    for p in s.quests.iter_mut().flat_map(|q| q.prs.iter_mut()) {
        if !p.merged {
            p.ci = CiState::Failing;
        }
    }
    let webhook = s.quests.iter_mut().find(|q| q.id == "q-webhook").unwrap();
    webhook.prs = vec![pr(
        1844,
        "fix/webhook-flaky",
        "billing",
        CiState::Failing,
        ReviewState::ChangesRequested,
    )];
    webhook.stage = Stage::Ci;
    s.needs.extend([
        need(NeedSpec {
            id: "n-deploy",
            kind: NeedKind::Approval,
            asker: asker("acme-platform", "infra", Some(("deploy-preview", "gemini")), None),
            question: "CI runners are out of disk. Approve resizing the runner pool?",
            why: why(Some("ask-before-prod-infra"), None),
            rec: "Approve",
            alt: "Deny",
            age_min: 2,
            coord: "infra",
            quest: "q-csv",
        }),
        need(NeedSpec {
            id: "n-sandbox",
            kind: NeedKind::Sandbox,
            asker: asker("acme-platform", "web", Some(("csv-e2e-fix", "codex")), None),
            question: "Worker tried to edit api/openapi.yaml, outside web/**. Allow once?",
            why: why(None, Some("protected path outside the area")),
            rec: "Deny, ask api",
            alt: "Allow once",
            age_min: 5,
            coord: "web",
            quest: "q-csv",
        }),
        need(NeedSpec {
            id: "n-limit",
            kind: NeedKind::Limit,
            asker: asker("acme-platform", "web", None, Some("Claude work account")),
            question: "Claude work account hits its 5 h window in ~20 min. Switch web to the personal account, or wait?",
            why: why(Some("usage-window-ask"), Some("91% of the window used")),
            rec: "Switch to personal",
            alt: "Wait for reset",
            age_min: 1,
            coord: "web",
            quest: "q-csv",
        }),
        need(NeedSpec {
            id: "n-access",
            kind: NeedKind::Access,
            asker: asker("docs-site", "docs", None, Some("Docs workspace orchestrator")),
            question: "docs-site needs dispatch permission for the CSV export docs. Request a link?",
            why: why(None, Some("project owned by another orchestrator")),
            rec: "Request link",
            alt: "Skip docs",
            age_min: 11,
            coord: "docs",
            quest: "q-csv",
        }),
    ]);
    for c in &mut s.coordinators {
        if c.id == "infra" || c.id == "web" {
            c.workers[1].status = WorkerStatus::WaitingApproval;
        }
    }
    s.spend_today_usd = 23.0;
    s.accounts[0].window_pct = 91;
}

/// The events for one step of the standalone window's Simulate button (spec §5.7), applied
/// on top of the steps before it. Step 6 is a reset: reload [`snapshot`]. Nothing happens in
/// [`Scenario::Quiet`].
pub fn simulate(s: &Snapshot, step: u8) -> Vec<crate::runtime::Event> {
    use crate::runtime::Event;
    if s.quest("q-csv").is_none() {
        return Vec::new();
    }
    let csv_event = |at: UnixSecs, kind, verb: &str, text: &str, by| Event::QuestEventAdded {
        quest: "q-csv".into(),
        event: QuestEvent {
            id: format!("ev-sim-{step}"),
            ..ev(at, kind, verb, text, by)
        },
    };
    match step {
        // CI passes on retry.
        1 => {
            let mut events: Vec<Event> = s
                .quest("q-csv")
                .into_iter()
                .flat_map(|q| &q.prs)
                .filter(|p| p.num == 1843)
                .map(|p| Event::PrUpdated {
                    quest: "q-csv".into(),
                    pr: PullRequest {
                        ci: CiState::Green,
                        review: ReviewState::Approved,
                        ..p.clone()
                    },
                })
                .collect();
            events.push(csv_event(
                at(10, 26),
                EventKind::Ci,
                "CI green",
                "#1843 usage-csv-ui · e2e passed on retry · CodeRabbit approved",
                by_coord("web"),
            ));
            events
        }
        // The SSO question is answered; auth resumes.
        2 => vec![
            Event::NeedAnswered {
                need: "n-sso".into(),
                answer: NeedAnswer {
                    option: Some(0),
                    text: None,
                    by: Actor::user(),
                    at: at(10, 27),
                },
            },
            Event::QuestStageChanged {
                quest: "q-sso".into(),
                stage: Stage::Review,
                side: None,
            },
            Event::QuestEventAdded {
                quest: "q-sso".into(),
                event: QuestEvent {
                    id: "ev-sim-2".into(),
                    ..ev(
                        at(10, 27),
                        EventKind::Decision,
                        "You decided",
                        "rotate the session cookie · auth resumed · 2 workers",
                        Actor::user(),
                    )
                },
            },
            Event::WorkerStatusChanged {
                coordinator: "auth".into(),
                worker: "fix-sso-loop".into(),
                status: WorkerStatus::Running,
            },
        ],
        // infra asks to deploy the preview.
        3 => vec![
            Event::NeedRaised(Box::new(need(NeedSpec {
                id: "n-sim",
                kind: NeedKind::Approval,
                asker: asker(
                    "acme-platform",
                    "infra",
                    Some(("deploy-preview", "gemini")),
                    None,
                ),
                question: "Deploy the CSV export to the preview environment?",
                why: why(Some("ask-before-prod-infra"), None),
                rec: "Approve",
                alt: "Not now",
                age_min: 0,
                coord: "infra",
                quest: "q-csv",
            }))),
            Event::WorkerStatusChanged {
                coordinator: "infra".into(),
                worker: "deploy-preview".into(),
                status: WorkerStatus::WaitingApproval,
            },
        ],
        // The CSV quest merges.
        4 => {
            let mut events = vec![Event::QuestStageChanged {
                quest: "q-csv".into(),
                stage: Stage::Merged,
                side: None,
            }];
            for p in s.quest("q-csv").into_iter().flat_map(|q| &q.prs) {
                events.push(Event::PrUpdated {
                    quest: "q-csv".into(),
                    pr: PullRequest {
                        merged: true,
                        ..p.clone()
                    },
                });
            }
            events.push(csv_event(
                at(10, 31),
                EventKind::Merged,
                "Merged",
                "#1842 + #1843 · auto-merged: CI green + CodeRabbit approved",
                rule("merge-on-green"),
            ));
            for (c, w) in s.workers() {
                if w.quest.as_deref() == Some("q-csv") {
                    events.push(Event::WorkerStatusChanged {
                        coordinator: c.id.clone(),
                        worker: w.slug.clone(),
                        status: WorkerStatus::Completed,
                    });
                }
            }
            events
        }
        5 => vec![Event::WorkspacePaused(Some(PauseMode::All))],
        _ => Vec::new(),
    }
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
    fn dispatch(&self, request: crate::runtime::DispatchRequest) -> anyhow::Result<()> {
        use std::sync::atomic::Ordering;
        let n = self.dispatched.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("q-new-{n}");
        let title = request
            .text
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            anyhow::bail!("nothing to dispatch");
        }
        let mut q = quest(
            &id,
            &title,
            request.attachments.first().map_or("Text", |a| a.as_str()),
            request.source_kind,
            &[],
            &[],
            Stage::Intake,
            None,
            Vec::new(),
            Vec::new(),
        );
        q.events.push(QuestEvent {
            id: format!("ev-{id}"),
            ..ev(
                NOW,
                EventKind::Dispatch,
                "Dispatched",
                "Routing to a coordinator",
                Actor::user(),
            )
        });
        self.send([crate::runtime::Event::QuestUpdated(Box::new(q))])
    }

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
