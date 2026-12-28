//! Roll-ups: when a task spans several Mates, the Captain writes one post that says where
//! the whole task stands, and that post leads the task's card on the board. The Mates'
//! posts about such tasks are gathered per project and handed to the Captain about once
//! a minute, when it isn't on another turn: the user's messages come first.

use std::time::Duration;

use orchestrator_ui::orchestrator_core::agent::Role;
use orchestrator_ui::orchestrator_core::record::{FeedPost, is_about};
use orchestrator_ui::orchestrator_core::talk::{RollUp, rollup_message};

use super::*;

/// How often the Captain hears the Mates' posts about the tasks they share.
const EVERY: Duration = Duration::from_secs(60);

/// A Mate's post the Captain hasn't rolled up: the task, the Mate, its status and text.
type Waiting = (QuestId, String, String, String);

/// What each project's Captain hasn't rolled up yet.
#[derive(Default)]
pub(crate) struct RollUps {
    waiting: HashMap<ProjectId, Vec<Waiting>>,
    /// How many Captain turns each project has running (the user's, roll-ups, Mates'
    /// questions); a roll-up waits until there are none.
    turns: HashMap<ProjectId, usize>,
    /// Wakes the background pump immediately when a Mate posts or a Captain turn frees up.
    notify: Arc<tokio::sync::Notify>,
    /// Whether the pump runs.
    started: bool,
}

impl RollUps {
    fn turn_started(&mut self, project: &str) {
        *self.turns.entry(project.to_string()).or_default() += 1;
    }

    fn turn_ended(&mut self, project: &str) {
        if let Some(n) = self.turns.get_mut(project) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.turns.remove(project);
                if self.waiting.contains_key(project) {
                    self.notify.notify_one();
                }
            }
        }
    }
}

impl CoreRuntime {
    /// A Captain turn in `project` starts; roll-ups wait for it. Call what this returns
    /// when the turn ends.
    pub(super) fn captain_busy(&self, project: &str) -> impl FnOnce() + Send + 'static {
        self.rollups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .turn_started(project);
        let rollups = self.rollups.clone();
        let project = project.to_string();
        move || {
            rollups
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .turn_ended(&project);
        }
    }

    /// A post reached the feed: a Mate's post about a task other Mates share waits for
    /// the Captain's next roll-up.
    pub(super) fn note_for_rollup(&self, post: &FeedPost) {
        if post.author.role != Role::Coordinator {
            return;
        }
        let Some(mate) = post.author.coordinator.clone() else {
            return;
        };
        let shared = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.quests
                .iter()
                .find(|q| {
                    q.coordinators.len() > 1
                        && is_about(&post.task, &q.id)
                        && (post.project.is_empty() || q.projects.contains(&post.project))
                })
                .map(|q| {
                    (
                        q.id.clone(),
                        q.projects.first().cloned().unwrap_or_default(),
                    )
                })
        };
        let Some((quest, theirs)) = shared else {
            return;
        };
        let project = match post.project.as_str() {
            "" => theirs,
            p => p.to_string(),
        };
        let mut r = self.rollups.lock().unwrap_or_else(PoisonError::into_inner);
        r.waiting.entry(project).or_default().push((
            quest,
            mate,
            post.status.as_str().to_string(),
            post.text.clone(),
        ));
        r.notify.notify_one();
    }

    /// Hands Captains the Mates' posts as soon as they arrive (with a short coalesce
    /// window, plus a periodic fallback tick), for as long as the runtime lives.
    pub(in crate::app::orchestrator) fn start_rollups(self: &Arc<Self>) {
        let Some(tokio) = self.tokio else { return };
        let notify = {
            let mut r = self.rollups.lock().unwrap_or_else(PoisonError::into_inner);
            if r.started {
                return;
            }
            r.started = true;
            r.notify.clone()
        };
        let me = Arc::downgrade(self);
        tokio.spawn(async move {
            let mut tick = tokio::time::interval(EVERY);
            tick.tick().await;
            // Wakeups gather for a moment, and passes are at least MIN_GAP apart: a busy
            // Bot can't turn every line it says into an agent turn.
            const MIN_GAP: Duration = Duration::from_secs(8);
            let mut last = tokio::time::Instant::now();
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    _ = notify.notified() => {
                        let gap = MIN_GAP.saturating_sub(last.elapsed()).max(Duration::from_millis(1200));
                        tokio::time::sleep(gap).await;
                    }
                }
                last = tokio::time::Instant::now();
                let Some(runtime) = me.upgrade() else { break };
                runtime.hand_out_rollups();
            }
        });
    }

    /// Gives each project's Captain that isn't on a turn a roll-up turn about the shared
    /// tasks' new posts. Returns the projects.
    pub(in crate::app::orchestrator) fn hand_out_rollups(&self) -> Vec<ProjectId> {
        let due: Vec<(ProjectId, Vec<Waiting>)> = {
            let mut r = self.rollups.lock().unwrap_or_else(PoisonError::into_inner);
            let ready: Vec<ProjectId> = r
                .waiting
                .keys()
                .filter(|p| !r.turns.contains_key(*p))
                .cloned()
                .collect();
            // Counted from here, not only once the turn runs, so the next tick can't pick
            // the project again in between.
            ready
                .into_iter()
                .filter_map(|p| {
                    let posts = r.waiting.remove(&p)?;
                    r.turn_started(&p);
                    Some((p, posts))
                })
                .collect()
        };
        due.into_iter()
            .map(|(project, posts)| {
                let tasks = self.rollup_tasks(posts);
                let rollups = self.rollups.clone();
                let done_project = project.clone();
                let done = move || {
                    rollups
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .turn_ended(&done_project);
                };
                let heading = match tasks.as_slice() {
                    [one] => format!("Roll-up: {}", one.title),
                    many => format!("Roll-up of {} shared tasks", many.len()),
                };
                self.captain_turn_then(&project, &rollup_message(&tasks), heading, done);
                project
            })
            .collect()
    }

    /// `posts` grouped by task, in the order they came, with each task's title and Mates.
    fn rollup_tasks(&self, posts: Vec<Waiting>) -> Vec<RollUp> {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        let mut tasks: Vec<RollUp> = Vec::new();
        for (quest, mate, status, text) in posts {
            let at = match tasks.iter().position(|t| t.quest == quest) {
                Some(i) => i,
                None => {
                    let q = s.quest(&quest);
                    tasks.push(RollUp {
                        quest: quest.clone(),
                        title: q.map(|q| q.title.clone()).unwrap_or_default(),
                        mates: q.map(|q| q.coordinators.clone()).unwrap_or_default(),
                        posts: Vec::new(),
                    });
                    tasks.len() - 1
                }
            };
            tasks[at].posts.push((mate, status, text));
        }
        tasks
    }
}

#[cfg(test)]
mod tests {
    use orchestrator_ui::orchestrator_core::agent::TaskDraft;
    use orchestrator_ui::orchestrator_core::record::{FeedAuthor, FeedStatus};
    use orchestrator_ui::orchestrator_core::runtime::Runtime;

    use super::*;

    #[test]
    fn a_task_two_mates_share_is_one_quest_the_captain_rolls_up() {
        let (rt, shared, mut rx, tokio, dir) = super::super::crew::tests::two_mates();
        // Applies what the runtime sent until `until` holds (or 10 s pass).
        let mut follow = |until: &dyn Fn(&Snapshot, &Event) -> bool| {
            tokio.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        for e in rx.recv().await.unwrap() {
                            let mut s = shared.write().unwrap();
                            let hit = until(&s, &e);
                            s.apply(e);
                            if hit {
                                return;
                            }
                        }
                    }
                })
                .await
                .expect("in time")
            })
        };
        let task = |mate: &str, quest: Option<&str>| TaskDraft {
            text: format!("{mate}'s part of SSO"),
            mate: mate.into(),
            machine: None,
            quest: quest.map(str::to_string),
        };
        let said = rt.start_task(Some("p1"), task("api", None)).unwrap();
        let quest = said
            .split("(task ")
            .nth(1)
            .and_then(|r| r.split(')').next())
            .unwrap()
            .to_string();
        follow(&|_, e| matches!(e, Event::QuestUpdated(q) if q.id == quest));

        // Web joins the same task: one quest with both Mates.
        let err = rt
            .start_task(Some("p1"), task("api", Some(&quest)))
            .unwrap_err();
        assert!(err.to_string().contains("already works on"), "{err}");
        let said = rt
            .start_task(Some("p1"), task("web", Some(&quest)))
            .unwrap();
        assert!(said.contains("its share"), "{said}");
        follow(
            &|_, e| matches!(e, Event::QuestUpdated(q) if q.id == quest && q.coordinators.len() == 2),
        );
        assert_eq!(
            shared.read().unwrap().quest(&quest).unwrap().coordinators,
            vec!["api", "web"]
        );

        // A post about it waits for the Captain's roll-up; one about nothing shared doesn't.
        let post = |mate: &str, task: &str| FeedPost {
            id: format!("f-{mate}"),
            project: "p1".into(),
            task: task.into(),
            status: FeedStatus::Building,
            text: format!("{mate} is building"),
            author: FeedAuthor {
                role: Role::Coordinator,
                coordinator: Some(mate.into()),
            },
            replaces: None,
            at: 100,
        };
        rt.note_for_rollup(&post("api", "something-else"));
        assert!(rt.hand_out_rollups().is_empty());
        rt.note_for_rollup(&post("web", &quest));
        assert_eq!(rt.hand_out_rollups(), vec!["p1".to_string()]);
        // One turn at a time: the next post waits for this one to end.
        rt.note_for_rollup(&post("api", &quest));
        assert!(rt.hand_out_rollups().is_empty());
        follow(&|_, e| matches!(e, Event::Said(l) if !l.pending && l.text.starts_with("Roll-up")));
        let mut turn = None;
        for _ in 0..50 {
            turn = rt.hand_out_rollups().pop();
            if turn.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(turn.as_deref(), Some("p1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_roll_up_waits_while_the_captain_answers_the_user() {
        use orchestrator_ui::orchestrator_core::model::SourceKind;
        use orchestrator_ui::orchestrator_core::runtime::DispatchRequest;
        use std::os::unix::fs::PermissionsExt as _;
        let (rt, _shared, mut rx, tokio, dir) = super::super::crew::tests::two_mates();
        // A Captain that takes a moment to answer.
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\nsleep 1\necho 'All good.'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        rt.rollups
            .lock()
            .unwrap()
            .waiting
            .entry("p1".into())
            .or_default()
            .push(("q1".into(), "web".into(), "building".into(), "On it".into()));

        rt.ask_question(
            DispatchRequest {
                text: "How is it going?".into(),
                attachments: Vec::new(),
                source_kind: SourceKind::Text,
                picks: Default::default(),
            },
            None,
        )
        .unwrap();
        assert!(
            rt.hand_out_rollups().is_empty(),
            "the user's turn comes first"
        );

        // The answer comes in, then the roll-up goes.
        tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    for e in rx.recv().await.unwrap() {
                        if let Event::Said(l) = e
                            && !l.pending
                            && l.text.contains("All good")
                        {
                            return;
                        }
                    }
                }
            })
            .await
            .expect("in time")
        });
        let mut turn = None;
        for _ in 0..50 {
            turn = rt.hand_out_rollups().pop();
            if turn.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(turn.as_deref(), Some("p1"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
