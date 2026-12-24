//! The base fixture data: rules, policies, coordinators, quests, needs and history.

use super::*;

pub(super) fn rules() -> Vec<Rule> {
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

pub(super) fn policies() -> Vec<ProjectPolicy> {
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

pub(super) fn base_coordinators() -> Vec<Coordinator> {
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

pub(super) fn base_quests() -> Vec<Quest> {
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

pub(super) fn base_needs() -> Vec<Need> {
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
pub(super) fn history(s: &mut Snapshot) {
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
