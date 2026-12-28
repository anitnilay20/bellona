//! After a restart, what waited with an agent goes back to it. A Bot's open question, or a
//! Bot that stopped on an error, goes back to its Mate (the Inbox item waits with it
//! again), and the questions Mates passed up that the Captain hadn't answered (or put to
//! the user) go back to the Captain in one turn. Without an agent to run them, they stay
//! with the user.

use std::time::Duration;

use orchestrator_ui::orchestrator_core::agent::{Caller, QuestionDraft};
use orchestrator_ui::orchestrator_core::talk as core_talk;

use super::asking::{change_questions, heading_line, read_questions};
use super::*;

/// How long after start-up the agents hear what still waits on them, so the app has set
/// itself up first.
const SETTLE: Duration = Duration::from_secs(5);

/// What went back after a restart.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Resumed {
    /// Inbox items that wait with their Mate again.
    pub to_mates: Vec<NeedId>,
    /// Projects whose Captain got the Mates' open questions.
    pub to_captains: Vec<ProjectId>,
    /// Mates' questions that went to the user's Inbox (no agent to run the Captain).
    pub to_user: Vec<String>,
}

impl CoreRuntime {
    /// Hands back what waited with agents, once, shortly after start-up.
    pub(in crate::app::orchestrator) fn start_resume(self: &Arc<Self>) {
        let Some(tokio) = self.tokio else { return };
        let me = Arc::downgrade(self);
        tokio.spawn(async move {
            tokio::time::sleep(SETTLE).await;
            if let Some(runtime) = me.upgrade() {
                runtime.resume_after_restart();
            }
        });
    }

    /// Hands back what waited with agents before the restart.
    pub(in crate::app::orchestrator) fn resume_after_restart(&self) -> Resumed {
        let mut out = Resumed::default();
        self.bots_back_to_mates(&mut out);
        self.asks_back_to_captains(&mut out);
        out
    }

    /// Open Bot questions and stopped Bots go back to their Mates.
    fn bots_back_to_mates(&self, out: &mut Resumed) {
        let open: Vec<(Need, String)> = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.needs
                .iter()
                .filter(|n| n.state == NeedState::Open)
                .filter(|n| n.id.starts_with("gate:") || n.id.starts_with("failed:"))
                .map(|n| {
                    let task = s
                        .quest(&n.quest)
                        .map(|q| q.title.clone())
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| n.question.clone());
                    (n.clone(), task)
                })
                .collect()
        };
        for (need, task) in open {
            let Some(waker) = self.mate_waker(&need.asker.project, &need.coordinator) else {
                continue;
            };
            let _ = self.events.send(vec![Event::NeedDelegated {
                need: need.id.clone(),
            }]);
            let bot = need.asker.worker.clone().unwrap_or_else(|| "A Bot".into());
            if need.id.starts_with("gate:") {
                waker.tell(
                    &format!(
                        "(Still open from before Bellona restarted.) {}",
                        core_talk::bot_asks_message(&bot, &need.question, &need.options)
                    ),
                    format!("{bot} asks: {}", heading_line(&need.question)),
                );
            } else {
                waker.bot_ended(
                    &task,
                    &format!(
                        "{bot} stopped on an error before Bellona restarted, and it's still \
                         stopped. The user's Inbox has it as: \"{}\"",
                        need.question.trim()
                    ),
                );
            }
            out.to_mates.push(need.id);
        }
    }

    /// The questions Mates passed up go back to each project's Captain in one turn, or to
    /// the user when no agent can run the Captain. One the Captain already put in the
    /// user's Inbox stays there.
    fn asks_back_to_captains(&self, out: &mut Resumed) {
        let projects: Vec<(ProjectId, PathBuf)> = self
            .index()
            .projects
            .iter()
            .map(|(id, p)| (id.clone(), p.root.clone()))
            .collect();
        for (project, root) in projects {
            let kept = read_questions(&root);
            let with_user = |ask: &str| {
                kept.needs
                    .iter()
                    .any(|n| n.id.ends_with(&format!("@{ask}")))
            };
            let asks: Vec<_> = kept
                .asks
                .iter()
                .filter(|a| !with_user(&a.id))
                .cloned()
                .collect();
            if asks.is_empty() {
                continue;
            }
            let mut text = String::from(
                "(From Bellona) Bellona restarted while these questions from Mates waited for \
                 you. They're still open.",
            );
            for a in &asks {
                text.push_str("\n\n");
                text.push_str(&core_talk::mate_asks_message(
                    &a.mate,
                    &a.id,
                    &a.question,
                    &a.options,
                    a.recommended,
                    &a.context,
                ));
            }
            let heading = match asks.as_slice() {
                [one] => format!("{} asks: {}", one.mate, heading_line(&one.question)),
                many => format!("{} questions from Mates, still open", many.len()),
            };
            if self.captain_turn(&project, &text, heading) {
                out.to_captains.push(project);
                continue;
            }
            for a in asks {
                let caller = Caller {
                    project: Some(project.clone()),
                    ..Caller::coordinator(&a.mate)
                };
                let question = QuestionDraft {
                    question: a.question.clone(),
                    options: a.options.clone(),
                    recommended: a.recommended,
                    context: a.context.clone(),
                    ask: None,
                };
                if self.ask_user_for(&caller, Some(&project), question).is_ok() {
                    change_questions(&root, |q| q.asks.retain(|x| x.id != a.id));
                    out.to_user.push(a.id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use tokio::sync::mpsc::UnboundedReceiver;

    use super::super::asking::UpAsk;
    use super::*;

    /// A project with Mate `api`, run by a fake agent when `agent`, a Bot question, a
    /// stopped Bot, an approval, a snoozed question and a Mate's question to the Captain
    /// left from before the restart.
    fn restarted(
        agent: bool,
    ) -> (
        PathBuf,
        Arc<RwLock<Snapshot>>,
        CoreRuntime,
        UnboundedReceiver<Vec<Event>>,
    ) {
        let dir = std::env::temp_dir().join(format!("bellona-resume-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\necho 'On it.'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: agent.then(|| ("acct".into(), "claude".into())),
            ..Default::default()
        };
        let account = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions {
                program: Some(fake),
                ..Default::default()
            }),
        };
        change_questions(&dir, |q| {
            q.asks.push(UpAsk {
                id: "up-1".into(),
                mate: "api".into(),
                question: "Which database?".into(),
                options: vec!["Postgres".into(), "SQLite".into()],
                recommended: 0,
                context: "api-2 is adding storage.".into(),
                at: 1,
            });
            // Already put to the user by the Captain: it stays in the Inbox.
            q.asks.push(UpAsk {
                id: "up-2".into(),
                mate: "api".into(),
                question: "Which region?".into(),
                options: Vec::new(),
                recommended: 0,
                context: String::new(),
                at: 2,
            });
            q.needs.push(Need {
                id: "captain:abc@up-2".into(),
                ..question_need(
                    "p1",
                    "api",
                    "",
                    "x",
                    None,
                    "Which region should api use?",
                    &[],
                    50,
                )
            });
        });
        let (mut s, ix) = load(&[project], &[account], 50);
        let gate = question_need(
            "p1",
            "api",
            "",
            "g1",
            Some("api-1".into()),
            "Which port?",
            &["8080".into()],
            50,
        );
        s.needs.extend([
            Need {
                id: "failed:t1:1".into(),
                question: "api-1 stopped. Try again?".into(),
                ..gate.clone()
            },
            Need {
                id: "approval:a1:t1".into(),
                ..gate.clone()
            },
            Need {
                id: "gate:g2".into(),
                state: NeedState::Snoozed,
                ..gate.clone()
            },
            gate,
        ]);
        let shared = Arc::new(RwLock::new(s));
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
        (dir, shared, rt, rx)
    }

    #[test]
    fn what_waited_with_agents_goes_back_to_them_after_a_restart() {
        let (dir, _shared, rt, mut rx) = restarted(true);
        let resumed = rt.resume_after_restart();
        assert_eq!(resumed.to_mates, vec!["failed:t1:1", "gate:g1"]);
        assert_eq!(resumed.to_captains, vec!["p1".to_string()]);
        assert!(resumed.to_user.is_empty());

        let (mut delegated, mut lines) = (Vec::new(), Vec::new());
        while lines.len() < 3 {
            for e in rx.blocking_recv().expect("events") {
                match e {
                    Event::NeedDelegated { need } => delegated.push(need),
                    Event::Said(line) if !line.pending => lines.push(*line),
                    _ => {}
                }
            }
        }
        assert_eq!(delegated, vec!["failed:t1:1", "gate:g1"]);
        let from = |who: Option<&str>, start: &str| {
            lines
                .iter()
                .any(|l| l.coordinator.as_deref() == who && l.text.starts_with(start))
        };
        assert!(from(Some("api"), "api-1 asks: Which port?"), "{lines:?}");
        assert!(from(Some("api"), "A Bot ended"), "{lines:?}");
        assert!(from(None, "api asks: Which database?"), "{lines:?}");
        // The one already with the user isn't brought up again.
        assert!(
            !lines.iter().any(|l| l.text.contains("2 questions")),
            "{lines:?}"
        );
        // The questions stay open until the Captain answers them with answer_mate.
        assert_eq!(read_questions(&dir).asks.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_agent_to_run_them_they_stay_with_the_user() {
        let (dir, shared, rt, _rx) = restarted(false);
        let resumed = rt.resume_after_restart();
        assert!(resumed.to_mates.is_empty());
        assert!(resumed.to_captains.is_empty());
        assert_eq!(resumed.to_user, vec!["up-1"]);
        assert!(
            shared
                .read()
                .unwrap()
                .needs
                .iter()
                .all(|n| n.state != NeedState::Delegated)
        );
        let kept = read_questions(&dir);
        assert_eq!(
            kept.asks.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["up-2"]
        );
        assert!(
            kept.needs
                .iter()
                .any(|n| n.question.contains("Which database?") && n.asker.coordinator == "api"),
            "{:?}",
            kept.needs
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
