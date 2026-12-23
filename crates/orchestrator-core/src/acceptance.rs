//! The design handoff's acceptance checks (spec v2 §11), run against the fixtures.

use crate::derive::*;
use crate::fixtures::{NOW, Scenario, snapshot};
use crate::model::*;

fn kinds(s: &Snapshot) -> Vec<NeedKind> {
    open_needs(s, NOW).iter().map(|n| n.kind).collect()
}

fn count(lines: &[MapLine], pred: impl Fn(&LineKind) -> bool) -> usize {
    lines.iter().filter(|l| pred(&l.kind)).count()
}

#[test]
fn normal() {
    let s = snapshot(Scenario::Normal);
    let h = health(&s, NOW);
    assert_eq!(
        h.text(),
        "27 agents · 17 working · 3 waiting on you · 1 failing · $14 today"
    );
    assert_eq!(h.needs_tone(), Token::Warn);
    assert_eq!(h.failing_tone(), Token::Bad);
    assert_eq!(
        h.limit.map(|l| l.text("Claude")).as_deref(),
        Some("Claude work · 72% of 5 h window")
    );
    assert_eq!(h.since_looked, 10);
    assert_eq!(
        kinds(&s),
        [NeedKind::Conflict, NeedKind::Question, NeedKind::Budget]
    );
    assert!(open_needs(&s, NOW)[1].reminded_at.is_some());
    assert_eq!(dispatcher_routing(&s), 0);

    let lines = map_lines(&s, NOW);
    assert_eq!(lines.len(), 13);
    assert_eq!(count(&lines, |k| *k == LineKind::Dispatch), 7);
    assert_eq!(count(&lines, |k| *k == LineKind::Need), 3);
    assert_eq!(
        count(&lines, |k| *k == LineKind::Link { conflict: false }),
        2
    );
    assert_eq!(
        count(&lines, |k| *k == LineKind::Link { conflict: true }),
        1
    );
}

#[test]
fn quiet() {
    let s = snapshot(Scenario::Quiet);
    let h = health(&s, NOW);
    assert_eq!((h.agents, h.working, h.needs, h.failing), (2, 2, 0, 0));
    assert!(h.limit.is_none());
    assert_eq!(h.since_looked, 1);
    let lines = map_lines(&s, NOW);
    assert_eq!(
        lines,
        [MapLine {
            from: MapNode::Orchestrator,
            to: MapNode::Coordinator("web".into()),
            kind: LineKind::Dispatch,
        }]
    );
    assert_eq!(lines[0].color(), LineColor::Identity("web".into()));
}

#[test]
fn busy() {
    let s = snapshot(Scenario::Busy);
    let h = health(&s, NOW);
    assert_eq!(
        h.text(),
        "67 agents · 49 working · 5 waiting on you · 1 failing · $41 today"
    );
    assert_eq!(h.limit.unwrap().account.window_pct, 84);
    assert_eq!(dispatcher_routing(&s), 2);
    let lines = map_lines(&s, NOW);
    assert_eq!(lines.len(), 19);
    assert_eq!(count(&lines, |k| *k == LineKind::Dispatcher), 1);
}

#[test]
fn fire() {
    let s = snapshot(Scenario::Fire);
    use NeedKind::*;
    assert_eq!(
        kinds(&s),
        [Conflict, Sandbox, Approval, Limit, Question, Budget, Access]
    );
    let h = health(&s, NOW);
    assert_eq!(h.failing, 2);
    assert_eq!(h.working, 15);
    assert_eq!(h.limit.unwrap().account.window_pct, 91);
    let red_pills = s
        .quests
        .iter()
        .flat_map(|q| &q.prs)
        .filter(|p| pr_tone(p) == Token::Bad)
        .count();
    assert_eq!(red_pills, 3);
}

#[test]
fn kind_pills_are_amber_except_conflict_and_sandbox() {
    for kind in NeedKind::ALL {
        let red = matches!(kind, NeedKind::Conflict | NeedKind::Sandbox);
        assert_eq!(kind_tone(kind), if red { Token::Bad } else { Token::Warn });
    }
}

#[test]
fn answering_removes_a_card_and_undo_restores_it() {
    let mut s = snapshot(Scenario::Normal);
    s.apply(crate::runtime::Event::NeedAnswered {
        need: "n-sso".into(),
        answer: NeedAnswer {
            option: Some(0),
            text: None,
            by: Actor::user(),
            at: NOW,
        },
    });
    assert_eq!(health(&s, NOW).needs, 2);
    let auth = s.coordinator("auth").unwrap();
    assert_ne!(emote(&s, auth, NOW), Emote::NeedsYou);
    s.apply(crate::runtime::Event::NeedReopened {
        need: "n-sso".into(),
    });
    assert_eq!(kinds(&s)[1], NeedKind::Question);
}

#[test]
fn snoozed_cards_return_when_the_snooze_ends() {
    let mut s = snapshot(Scenario::Normal);
    s.apply(crate::runtime::Event::NeedSnoozed {
        need: "n-rate".into(),
        until: NOW + 3600,
    });
    assert_eq!(open_needs(&s, NOW).len(), 2);
    assert_eq!(open_needs(&s, NOW + 3600).len(), 3);
}

#[test]
fn stop_new_dispatches_keeps_workers_running() {
    let mut s = snapshot(Scenario::Normal);
    s.apply(crate::runtime::Event::WorkspacePaused(Some(
        PauseMode::Dispatch,
    )));
    let h = health(&s, NOW);
    assert_eq!(h.working, 17);
    assert_eq!(
        h.paused_text().as_deref(),
        Some("New dispatches paused by you · 17 workers still running · nothing new starts")
    );
    let lines = map_lines(&s, NOW);
    assert_eq!(count(&lines, |k| *k == LineKind::Dispatch), 0);
    assert_eq!(lines.len(), 6, "need and link lines stay");
}

#[test]
fn pause_all_holds_every_running_worker_and_resume_restores() {
    let mut s = snapshot(Scenario::Normal);
    s.apply(crate::runtime::Event::WorkspacePaused(Some(PauseMode::All)));
    let h = health(&s, NOW);
    assert_eq!(h.working, 0);
    assert_eq!(
        h.paused_text().as_deref(),
        Some("Paused by you · 27 agents holding")
    );
    let held = s
        .workers()
        .filter(|(c, w)| effective_status(&s, c, w) == WorkerStatus::PausedByUser)
        .count();
    assert_eq!(held, 17);
    assert_eq!(map_lines(&s, NOW).len(), 6);

    s.apply(crate::runtime::Event::WorkspacePaused(None));
    assert_eq!(health(&s, NOW).working, 17);
}

#[test]
fn pausing_one_project_pauses_only_its_workers() {
    let mut s = snapshot(Scenario::Normal);
    s.apply(crate::runtime::Event::ProjectPaused {
        project: "acme-mobile".into(),
        paused: true,
    });
    assert_eq!(health(&s, NOW).working, 13);
    assert_eq!(map_lines(&s, NOW).len(), 11);
    assert!(health(&s, NOW).paused.is_none());
}

#[test]
fn emotes_follow_priority() {
    let s = snapshot(Scenario::Normal);
    let e = |id| emote(&s, s.coordinator(id).unwrap(), NOW);
    assert_eq!(e("auth"), Emote::NeedsYou);
    assert_eq!(e("web"), Emote::Failing);
    assert_eq!(e("billing"), Emote::Working);
    assert_eq!(e("android"), Emote::Working);
    let quiet = snapshot(Scenario::Quiet);
    assert_eq!(
        emote(&quiet, quiet.coordinator("api").unwrap(), NOW),
        Emote::Idle
    );
}

#[test]
fn board_lanes_and_borders() {
    let s = snapshot(Scenario::Normal);
    let q = |id| s.quest(id).unwrap();
    assert_eq!(lane(q("q-csv").stage), Lane::PrCi);
    assert_eq!(lane(q("q-dark").stage), Lane::Merged);
    assert_eq!(quest_border(q("q-sso")), Token::Warn);
    assert_eq!(quest_border(q("q-rn")), Token::Bad);
    assert_eq!(quest_border(q("q-csv")), Token::Bad);
    assert_eq!(quest_border(q("q-dark")), Token::Ok);
    assert_eq!(quest_border(q("q-rate")), Token::Border);
    assert!(earns_xp(q("q-dark")));
}

#[test]
fn units_show_status_only() {
    assert_eq!(
        unit_style(WorkerStatus::Running).fill,
        Token::SidebarForeground
    );
    assert_eq!(
        unit_style(WorkerStatus::PausedByUser).ring,
        Some(Token::SidebarForeground)
    );
    assert_eq!(unit_style(WorkerStatus::Conflict).ring, Some(Token::Bad));
}

#[test]
fn fuel_takes_the_lower_limit() {
    let s = snapshot(Scenario::Normal);
    let billing = s.coordinator("billing").unwrap();
    assert_eq!(
        fuel(&s, billing),
        Fuel {
            pct: 28,
            limited_by: FuelLimit::Window
        }
    );
    let docs = s.coordinator("docs").unwrap();
    assert_eq!(
        fuel(&s, docs),
        Fuel {
            pct: 59,
            limited_by: FuelLimit::Window
        }
    );
}

#[test]
fn simulate_walks_the_normal_scenario() {
    use crate::fixtures::simulate;
    let mut s = snapshot(Scenario::Normal);
    let step = |s: &mut Snapshot, n| {
        for e in simulate(s, n) {
            s.apply(e);
        }
    };
    step(&mut s, 1);
    assert_eq!(health(&s, NOW).failing, 0);
    step(&mut s, 2);
    assert_eq!(kinds(&s), [NeedKind::Conflict, NeedKind::Budget]);
    assert_eq!(s.quest("q-sso").unwrap().stage, Stage::Review);
    step(&mut s, 3);
    assert_eq!(kinds(&s)[1], NeedKind::Approval);
    step(&mut s, 4);
    assert_eq!(s.quest("q-csv").unwrap().stage, Stage::Merged);
    assert!(s.quest("q-csv").unwrap().prs.iter().all(|p| p.merged));
    step(&mut s, 5);
    assert_eq!(health(&s, NOW).working, 0);
    assert!(simulate(&snapshot(Scenario::Quiet), 1).is_empty());
}

#[test]
fn fixture_runtime_turns_calls_into_events() {
    use crate::fixtures::FixtureRuntime;
    use crate::runtime::{DispatchRequest, PauseScope, Runtime};
    use std::sync::{Arc, RwLock};

    let shared = Arc::new(RwLock::new(snapshot(Scenario::Normal)));
    let rt = FixtureRuntime::new(shared.clone());
    let first = open_needs(&shared.read().unwrap(), NOW)[0].id.clone();
    let answer = NeedAnswer {
        option: Some(0),
        text: None,
        by: Actor::user(),
        at: NOW,
    };
    rt.answer(&first, answer.clone(), false).unwrap();
    assert_eq!(open_needs(&shared.read().unwrap(), NOW).len(), 2);
    rt.reopen(&first).unwrap();
    assert_eq!(open_needs(&shared.read().unwrap(), NOW).len(), 3);
    assert!(rt.answer("no-such-need", answer, false).is_err());

    rt.pause(PauseScope::Workspace(PauseMode::All)).unwrap();
    assert_eq!(health(&shared.read().unwrap(), NOW).working, 0);
    rt.resume(PauseScope::Workspace(PauseMode::All)).unwrap();
    assert_eq!(health(&shared.read().unwrap(), NOW).working, 17);

    rt.dispatch(DispatchRequest {
        text: "Add dark mode to settings".into(),
        attachments: vec![],
        source_kind: SourceKind::Text,
        picks: Default::default(),
    })
    .unwrap();
    let s = shared.read().unwrap();
    let q = s.quest("q-new-1").unwrap();
    assert_eq!(
        (q.title.as_str(), q.stage),
        ("Add dark mode to settings", Stage::Intake)
    );
    assert!(
        rt.dispatch(DispatchRequest {
            text: "  ".into(),
            attachments: vec![],
            source_kind: SourceKind::Text,
            picks: Default::default(),
        })
        .is_err()
    );
}

#[test]
fn a_workers_report_keeps_what_it_left_out() {
    let mut s = snapshot(Scenario::Normal);
    let (coordinator, worker) = {
        let c = &s.coordinators[0];
        (c.id.clone(), c.workers[0].slug.clone())
    };
    let report =
        |progress: Option<&str>, checks: Option<Checks>| crate::runtime::Event::WorkerReported {
            coordinator: coordinator.clone(),
            worker: worker.clone(),
            progress: progress.map(String::from),
            checks,
            at: NOW + 5,
        };
    s.apply(report(Some("Wiring the login form"), None));
    s.apply(report(
        None,
        Some(Checks {
            passed: false,
            summary: "cargo test: 2 failed".into(),
        }),
    ));
    let w = &s.coordinator(&coordinator).unwrap().workers[0];
    assert_eq!(w.progress.as_deref(), Some("Wiring the login form"));
    assert_eq!(w.checks.as_ref().map(|c| c.passed), Some(false));
    assert_eq!(w.last_activity_at, Some(NOW + 5));
    assert_eq!(
        checks_pill(w.checks.as_ref().unwrap()),
        ("Checks failed", Token::Bad)
    );
}
