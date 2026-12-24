use super::*;
use crate::fixtures;

fn line(at: UnixSecs, kind: WorkerLineKind, text: &str) -> WorkerLine {
    WorkerLine {
        at,
        kind,
        text: text.into(),
    }
}

fn talk(id: &str, at: UnixSecs, from: TalkFrom, text: &str) -> crate::model::TalkLine {
    crate::model::TalkLine {
        id: id.into(),
        at,
        from,
        text: text.into(),
        project: None,
        quest: None,
        worker: None,
        pending: false,
        asked: None,
        coordinator: None,
        tasks: Vec::new(),
    }
}

#[test]
fn paths_are_cut_to_their_last_two_parts() {
    assert_eq!(
        depath("Added a line to /private/tmp/claude/s8/acme-shop/README.md, done."),
        "Added a line to acme-shop/README.md, done."
    );
    assert_eq!(depath("see (~/code/app/src/main.rs)"), "see (src/main.rs)");
    assert_eq!(depath("a/b and /usr is fine"), "a/b and /usr is fine");
    assert!(!sentence("Working in /private/tmp/x/y/z/wt").contains("/private"));
}

#[test]
fn a_gap_or_an_ending_starts_a_new_burst() {
    let lines = vec![
        line(100, WorkerLineKind::Started, "Worker started"),
        line(160, WorkerLineKind::Output, "Reading the routes"),
        line(
            160 + BURST_GAP + 1,
            WorkerLineKind::Output,
            "Edited api/routes.rs",
        ),
        line(600, WorkerLineKind::Failed, "Error: tests failed"),
        line(950, WorkerLineKind::Started, "Continuing with your message"),
        line(990, WorkerLineKind::Output, "Fixed it"),
    ];
    assert_eq!(bursts(&lines), [0..2, 2..4, 4..6]);
    // The user's message joins the run it starts.
    let lines = vec![
        line(100, WorkerLineKind::Failed, "Error: not logged in"),
        line(200, WorkerLineKind::User, "Try again"),
        line(201, WorkerLineKind::Started, "Continuing with your message"),
        line(220, WorkerLineKind::Finished, "Done"),
    ];
    assert_eq!(bursts(&lines), [0..1, 1..4]);
}

#[test]
fn worker_bursts_lead_with_what_happened() {
    let mut s = fixtures::snapshot(fixtures::Scenario::Normal);
    s.needs.clear();
    let (c, mut w) = s
        .workers()
        .next()
        .map(|(c, w)| (c.clone(), w.clone()))
        .unwrap();
    w.status = WorkerStatus::Running;
    let lines = vec![
        line(100, WorkerLineKind::Started, "Worker started"),
        line(110, WorkerLineKind::Output, "Running on sso-dev over SSH."),
        line(
            120,
            WorkerLineKind::Output,
            "Error: Not logged in. Run `codex login` or set CODEX_API_KEY.",
        ),
        line(
            130,
            WorkerLineKind::Failed,
            "Codex stopped (exit code 1).\n\nwarning: untrusted\nError: Not logged in. Run `codex login`.",
        ),
        line(
            2000,
            WorkerLineKind::Started,
            "Continuing with your message",
        ),
        line(
            2010,
            WorkerLineKind::Output,
            "Edited /home/me/acme/api/routes.rs to add /health",
        ),
        line(2020, WorkerLineKind::ChecksPassed, "cargo test: 12 passed"),
    ];
    let posts = worker_posts(&s, &c, &w, &lines);
    assert_eq!(posts.len(), 2);
    let failed = &posts[0];
    assert_eq!(failed.status, PostStatus::Failed);
    assert_eq!(failed.verb, "Failed.");
    assert!(
        failed.sentence.starts_with("Error: Not logged in"),
        "{}",
        failed.sentence
    );
    assert_eq!(failed.place, "sso-dev");
    let newest = &posts[1];
    assert!(
        newest
            .sentence
            .starts_with("Edited api/routes.rs to add /health; checks passing"),
        "{}",
        newest.sentence
    );
    assert_eq!(newest.lines[0].kind, WorkerLineKind::ChecksPassed);
    assert!(newest.log().contains("/home/me/acme/api/routes.rs"));
}

#[test]
fn a_worker_that_never_got_going_could_not_start() {
    let s = fixtures::snapshot(fixtures::Scenario::Normal);
    let (c, w) = s
        .workers()
        .next()
        .map(|(c, w)| (c.clone(), w.clone()))
        .unwrap();
    let lines = vec![
        line(100, WorkerLineKind::Started, "Worker started"),
        line(
            101,
            WorkerLineKind::Output,
            "Copying the worktree to devbox over SSH…",
        ),
        line(
            102,
            WorkerLineKind::Failed,
            "devbox has no clone of this project.",
        ),
    ];
    let p = &worker_posts(&s, &c, &w, &lines)[0];
    assert_eq!(p.verb, "Could not start.");
}

#[test]
fn filters_narrow_and_counts_stay_put() {
    let mut s = fixtures::snapshot(fixtures::Scenario::Normal);
    s.talk.clear();
    s.talk
        .push(talk("u1", 1, TalkFrom::User, "how is billing going?"));
    s.talk.push(talk(
        "o1",
        2,
        TalkFrom::Orchestrator,
        "Billing is halfway. The refunds worker is on tests.",
    ));
    let posts = chat_posts(&s);
    let reply = posts.iter().find(|p| p.id == "t:o1").unwrap();
    assert_eq!(reply.source, Source::Orchestrator);
    assert_eq!(reply.verb, "Replied to you.");
    assert_eq!(reply.sentence, "Billing is halfway.");
    assert_eq!(reply.messages.len(), 2);
    assert!(reply.messages[0].from_user);
    let (status, source) = counts(&posts);
    assert_eq!(source.get(&Source::Orchestrator), Some(&1));
    let only = PostFilter {
        source: Some(Source::Orchestrator),
        ..Default::default()
    };
    assert_eq!(posts.iter().filter(|p| only.keeps(p, |_| None)).count(), 1);
    let search = PostFilter {
        search: "REFUNDS".into(),
        ..Default::default()
    };
    assert!(search.keeps(reply, |_| None));
    assert_eq!(counts(&posts).0, status);
}

#[test]
fn an_agents_posts_are_one_card_per_task_with_its_versions() {
    use crate::agent::Role;
    use crate::record::{FeedAuthor, FeedPost, FeedStatus};
    let mut s = fixtures::snapshot(fixtures::Scenario::Normal);
    let c = s.coordinators[0].clone();
    let quest = s.quests[0].id.clone();
    let post = |id: &str, status, text: &str, at| FeedPost {
        id: id.into(),
        project: c.project.clone(),
        task: quest.clone(),
        status,
        text: text.into(),
        author: FeedAuthor {
            role: Role::Coordinator,
            coordinator: Some(c.id.clone()),
        },
        replaces: None,
        at,
    };
    s.feed = vec![
        post("f1", FeedStatus::Building, "Two Bots are on it.", 10),
        post(
            "f2",
            FeedStatus::Blocked,
            "One Bot can't clone on sso-dev.",
            20,
        ),
    ];
    let cards = feed_posts(&s);
    let [card] = cards.as_slice() else {
        panic!("{cards:?}");
    };
    assert_eq!(card.source, Source::Coordinator);
    assert_eq!(card.status, PostStatus::Blocked);
    assert_eq!(card.verb, "Blocked.");
    assert_eq!(card.sentence, "One Bot can't clone on sso-dev.");
    assert_eq!(card.quest.as_deref(), Some(quest.as_str()));
    assert_eq!(card.coordinator.as_deref(), Some(c.id.as_str()));
    assert_eq!(card.messages.len(), 2);
    assert_eq!(card.messages[0].text, "[building] Two Bots are on it.");
    assert_eq!((card.started_at, card.last_at), (10, 20));
    assert!(StatusFilter::NeedsYou.keeps(card.status));
}
