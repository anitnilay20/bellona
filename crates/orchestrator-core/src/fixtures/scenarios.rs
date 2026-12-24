//! Fixture scenarios: quiet, busy, fire and the simulation step.

use super::*;

pub(super) fn quiet(s: &mut Snapshot) {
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

pub(super) fn busy(s: &mut Snapshot) {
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

pub(super) fn fire(s: &mut Snapshot) {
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
