//! Questions on their way up, and answers on their way down. A Bot asks its Mate first; a
//! Mate answers it (`answer_bot`) or passes it up to the Captain (`ask_up`); the Captain
//! answers the Mate (`answer_mate`) or asks the user (`ask_user`). The agents decide who
//! answers; Bellona only carries the questions, and keeps the open ones in the project's
//! `.bellona/questions.json` so a restart doesn't lose them.

use std::path::Path;

use orchestrator_ui::orchestrator_core::agent::{Caller, EnvironmentDraft, QuestionDraft};
use orchestrator_ui::orchestrator_core::talk as core_talk;
use serde::{Deserialize, Serialize};

use super::*;

/// Where a project's open questions are kept, under `.bellona/`.
const FILE: &str = "questions.json";

/// A question a Mate passed up that the Captain hasn't answered yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct UpAsk {
    pub id: String,
    pub mate: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub recommended: usize,
    #[serde(default)]
    pub context: String,
    pub at: UnixSecs,
}

/// A change an agent asked for that waits for the user's yes in Inbox item `need`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Kept<T> {
    pub need: NeedId,
    pub change: T,
}

/// A project's open questions.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct OpenQuestions {
    /// What agents put in the user's Inbox (`ask_user`, and the changes below).
    #[serde(default)]
    pub needs: Vec<Need>,
    /// What Mates passed up (`ask_up`).
    #[serde(default)]
    pub asks: Vec<UpAsk>,
    /// The Captain's changes waiting for the user's yes (`remove_mate`, `change_setting`).
    #[serde(default)]
    pub crew: Vec<Kept<super::crew::CrewChange>>,
    /// Machines an agent asked to add to the environments (`add_environment`).
    #[serde(default)]
    pub adding: Vec<Kept<EnvironmentDraft>>,
}

/// `root`'s open questions (none when there's no file or it can't be read).
pub(crate) fn read_questions(root: &Path) -> OpenQuestions {
    std::fs::read_to_string(root.join(".bellona").join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Changes `root`'s open questions and saves them.
pub(super) fn change_questions<T>(root: &Path, change: impl FnOnce(&mut OpenQuestions) -> T) -> T {
    let mut questions = read_questions(root);
    let out = change(&mut questions);
    let dir = root.join(".bellona");
    let saved = std::fs::create_dir_all(&dir).and_then(|()| {
        let text = serde_json::to_string_pretty(&questions).map_err(std::io::Error::other)?;
        std::fs::write(dir.join(FILE), text)
    });
    if let Err(err) = saved {
        tracing::warn!(%err, "Couldn't save the open questions");
    }
    out
}

/// The first line of `text`, cut to a heading's length.
pub(super) fn heading_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(90) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_string(),
    }
}

impl CoreRuntime {
    /// Keeps `need`, a question an agent put in the Inbox, across a restart.
    pub(super) fn keep_question(&self, project: &str, need: &Need) {
        self.keep_asked(project, need, |_| {});
    }

    /// Keeps `need` across a restart, with what `also` adds (the change it waits on).
    pub(super) fn keep_asked(
        &self,
        project: &str,
        need: &Need,
        also: impl FnOnce(&mut OpenQuestions),
    ) {
        if let Ok(root) = self.project_root(project) {
            change_questions(&root, |q| {
                q.needs.retain(|n| n.id != need.id);
                q.needs.push(need.clone());
                also(q);
            });
        }
    }

    /// Forgets the kept question `id`, and the change it waited on, once it's answered.
    pub(super) fn drop_question(&self, project: &str, id: &str) {
        if let Ok(root) = self.project_root(project) {
            change_questions(&root, |q| {
                q.needs.retain(|n| n.id != id);
                q.crew.retain(|k| k.need != id);
                q.adding.retain(|k| k.need != id);
            });
        }
    }

    /// The question `ask` a Mate passed up, with its project.
    pub(super) fn up_ask(&self, ask: &str) -> Option<(ProjectId, UpAsk)> {
        let projects: Vec<(ProjectId, PathBuf)> = self
            .index()
            .projects
            .iter()
            .map(|(id, p)| (id.clone(), p.root.clone()))
            .collect();
        projects.into_iter().find_map(|(project, root)| {
            read_questions(&root)
                .asks
                .into_iter()
                .find(|a| a.id == ask)
                .map(|a| (project, a))
        })
    }

    /// `ask_up`: Mate `caller` passes `question` to the Captain, which answers it or asks
    /// the user. With no agent to run the Captain, it goes to the user's Inbox.
    pub(super) fn ask_up_for(
        &self,
        caller: &Caller,
        project: Option<&str>,
        question: QuestionDraft,
    ) -> anyhow::Result<String> {
        let mate = caller
            .coordinator
            .clone()
            .ok_or_else(|| anyhow!("Only a Mate passes questions up."))?;
        let project = project
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Bellona couldn't tell which project this is about."))?;
        let ask = UpAsk {
            id: format!("up-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            mate: mate.clone(),
            question: question.question.clone(),
            options: question.options.clone(),
            recommended: question.recommended,
            context: question.context.clone(),
            at: now(),
        };
        let text = core_talk::mate_asks_message(
            &mate,
            &ask.id,
            &ask.question,
            &ask.options,
            ask.recommended,
            &ask.context,
        );
        let heading = format!("{mate} asks: {}", heading_line(&ask.question));
        if !self.captain_turn(&project, &text, heading) {
            return self.ask_user_for(caller, Some(&project), question);
        }
        let root = self.project_root(&project)?;
        let id = ask.id.clone();
        change_questions(&root, |q| q.asks.push(ask));
        Ok(format!(
            "Passed up to the Captain (question {id}). Its answer comes back to you as a new \
             message."
        ))
    }

    /// `answer_mate`: the Captain's answer to question `ask` goes to the Mate that asked,
    /// as a turn in its chat.
    pub(super) fn answer_mate_for(&self, ask: &str, answer: &str) -> anyhow::Result<String> {
        let (project, up) = self
            .up_ask(ask)
            .ok_or_else(|| anyhow!("There's no open question {ask} from a Mate."))?;
        let waker = self
            .mate_waker(&project, &up.mate)
            .ok_or_else(|| anyhow!("{} can't run right now.", up.mate))?;
        let root = self.project_root(&project)?;
        change_questions(&root, |q| q.asks.retain(|a| a.id != ask));
        waker.tell(
            &core_talk::captain_answer_message(&up.question, answer),
            format!("The Captain answered: {}", heading_line(answer)),
        );
        Ok(format!("Passed to {}.", up.mate))
    }

    /// Runs the Captain of `project` once on `text`, its reply under `heading` in the
    /// conversation. `false` when no agent can run it.
    pub(super) fn captain_turn(&self, project: &str, text: &str, heading: String) -> bool {
        self.captain_turn_then(project, text, heading, || {})
    }

    /// [`Self::captain_turn`], and `done` runs once the turn is over, or at once when no
    /// agent can run it.
    pub(super) fn captain_turn_then(
        &self,
        project: &str,
        text: &str,
        heading: String,
        done: impl FnOnce() + Send + 'static,
    ) -> bool {
        let full_prompt = self.captain_prompt(Some(project), text, &TaskPicks::default());
        let delta_prompt = self.captain_delta_prompt(Some(project), text, &TaskPicks::default());
        let captain = Caller::orchestrator(Some(project.to_string()));
        let Some(spec) = self.agent_spec(project, None) else {
            done();
            return false;
        };
        let fallback = spec.command(
            &full_prompt,
            bellona_core::ApprovalMode::AskOnWriteShell,
            &captain,
        );
        if fallback.is_none() && self.tokio.is_none() {
            done();
            return false;
        }
        let busy = self.captain_busy(project);
        let done = move || {
            busy();
            done();
        };
        let mut answer =
            talk::orchestrator_line(Some(project), format!("{heading}\n\nLooking at it…"), now());
        answer.pending = true;
        let root = spec.root.clone();
        talk::save_lines(&root, std::slice::from_ref(&answer));
        let _ = self
            .events
            .send(vec![Event::Said(Box::new(answer.clone()))]);
        self.sessions.run(
            self.tokio,
            super::sessions::TurnRequest {
                project: project.to_string(),
                coordinator: None,
                root,
                options: spec.options,
                caller: captain,
                delta_prompt,
                full_prompt,
                fallback,
                urgent: false,
                answer,
                heading: Some(heading),
                events: self.events.clone(),
                done: Box::new(done),
            },
        );
        true
    }

    /// A Bot asked something (`need`, its question): its Mate looks first, and the Inbox
    /// item waits with it. `false` when no agent can run the Mate: the user gets it.
    pub(super) fn bot_asked(&self, project: &str, need: &Need) -> bool {
        let Some(waker) = self.mate_waker(project, &need.coordinator) else {
            return false;
        };
        let bot = need.asker.worker.clone().unwrap_or_else(|| "A Bot".into());
        let _ = self.events.send(vec![
            Event::NeedRaised(Box::new(need.clone())),
            Event::NeedDelegated {
                need: need.id.clone(),
            },
        ]);
        waker.tell(
            &core_talk::bot_asks_message(&bot, &need.question, &need.options),
            format!("{bot} asks: {}", heading_line(&need.question)),
        );
        true
    }

    /// The Inbox answer to a Bot's question its Mate was looking at: the Mate hears it was
    /// answered, so it doesn't answer again.
    pub(super) fn tell_mate_answered(&self, need: &Need, text: &str) {
        if need.state != NeedState::Delegated {
            return;
        }
        let bot = need
            .asker
            .worker
            .clone()
            .unwrap_or_else(|| "Your Bot".into());
        if let Some(waker) = self.mate_waker(&need.asker.project, &need.coordinator) {
            waker.note(&format!(
                "The user answered {bot}'s question \"{}\" in the Inbox: {text}",
                need.question
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_questions_are_kept_on_disk() {
        let root = std::env::temp_dir().join(format!("bellona-asks-{}", uuid::Uuid::new_v4()));
        assert!(read_questions(&root).asks.is_empty());
        change_questions(&root, |q| {
            q.asks.push(UpAsk {
                id: "up-1".into(),
                mate: "api".into(),
                question: "Which port?".into(),
                options: vec!["8080".into()],
                recommended: 0,
                context: String::new(),
                at: 1,
            })
        });
        let read = read_questions(&root);
        assert_eq!(read.asks.len(), 1);
        assert_eq!(read.asks[0].question, "Which port?");
        change_questions(&root, |q| q.asks.clear());
        assert!(read_questions(&root).asks.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_question_goes_up_to_the_captain_and_its_answer_down_to_the_mate() {
        use orchestrator_ui::orchestrator_core::runtime::Runtime;
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("bellona-up-{}", uuid::Uuid::new_v4()));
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
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions {
                program: Some(fake),
                ..Default::default()
            }),
        };
        let (s, ix) = load(&[project], &[agent], 50);
        let shared = Arc::new(RwLock::new(s));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
        // The next finished line, and every NeedRaised on the way.
        let mut raised: Vec<Need> = Vec::new();
        let mut said = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<Event>>| loop {
            for e in rx.blocking_recv().expect("a reply") {
                match e {
                    Event::Said(line) if !line.pending => return *line,
                    Event::NeedRaised(n) => raised.push(*n),
                    _ => {}
                }
            }
        };
        let mate = Caller {
            project: Some("p1".into()),
            ..Caller::coordinator("api")
        };
        let question = |ask: Option<String>| QuestionDraft {
            question: "Which port?".into(),
            options: vec!["8080".into(), "3000".into()],
            recommended: 0,
            context: "api-1 is setting up the server.".into(),
            ask,
        };

        // Only a Mate passes questions up; the Captain gets it as a turn.
        assert!(
            rt.ask_up(
                &Caller::orchestrator(Some("p1".into())),
                Some("p1"),
                question(None)
            )
            .is_err()
        );
        let up = rt.ask_up(&mate, Some("p1"), question(None)).unwrap();
        assert!(up.starts_with("Passed up to the Captain"), "{up}");
        let captain = said(&mut rx);
        assert!(captain.coordinator.is_none());
        assert!(
            captain.text.starts_with("api asks: Which port?"),
            "{}",
            captain.text
        );
        let open = read_questions(&dir).asks;
        assert_eq!(open.len(), 1);
        let id = open[0].id.clone();
        assert!(
            rt.captain_prompt(Some("p1"), "hi", &TaskPicks::default())
                .contains(&id)
        );

        // The Captain's answer goes to the Mate, in its chat.
        assert!(rt.answer_mate("up-nope", "8080").is_err());
        assert_eq!(rt.answer_mate(&id, "8080").unwrap(), "Passed to api.");
        let reply = said(&mut rx);
        assert_eq!(reply.coordinator.as_deref(), Some("api"));
        assert!(
            reply.text.starts_with("The Captain answered: 8080"),
            "{}",
            reply.text
        );
        assert!(read_questions(&dir).asks.is_empty());

        // Asked of the user for a Mate: the item carries the chain, is kept on disk, and
        // the answer comes back to the Captain to pass down.
        rt.ask_up(&mate, Some("p1"), question(None)).unwrap();
        said(&mut rx);
        let id = read_questions(&dir).asks[0].id.clone();
        let captain_caller = Caller::orchestrator(Some("p1".into()));
        rt.ask_user(&captain_caller, Some("p1"), question(Some(id.clone())))
            .unwrap();
        let need = loop {
            if let Some(n) = raised.iter().find(|n| n.id.ends_with(&format!("@{id}"))) {
                break n.clone();
            }
            for e in rx.blocking_recv().unwrap() {
                if let Event::NeedRaised(n) = e {
                    raised.push(*n);
                }
            }
        };
        assert_eq!(need.asker.coordinator, "api");
        assert!(read_questions(&dir).needs.iter().any(|n| n.id == need.id));
        rt.captain_answered(&need, "3000").unwrap();
        assert!(read_questions(&dir).needs.is_empty());
        let mut asked = None;
        for _ in 0..20 {
            let s = shared.read().unwrap();
            asked = s
                .talk
                .iter()
                .find(|l| l.text.contains("Pass it down with answer_mate"))
                .cloned();
            drop(s);
            if asked.is_some() {
                break;
            }
            for e in rx.blocking_recv().unwrap() {
                shared.write().unwrap().apply(e);
            }
        }
        assert!(asked.is_some(), "the Captain hears the answer");

        // A Bot's question goes to its Mate first; the Inbox item waits with it.
        let need = question_need(
            "p1",
            "api",
            "",
            "g1",
            Some("api-1".into()),
            "Which port?",
            &["8080".into()],
            now(),
        );
        assert!(rt.bot_asked("p1", &need));
        let mut delegated = false;
        let reply = loop {
            let mut done = None;
            for e in rx.blocking_recv().unwrap() {
                match e {
                    Event::NeedDelegated { need: id } if id == need.id => delegated = true,
                    // The Captain's turn from before may still be finishing.
                    Event::Said(line) if !line.pending && line.coordinator.is_some() => {
                        done = Some(*line)
                    }
                    _ => {}
                }
            }
            if let Some(line) = done {
                break line;
            }
        };
        assert!(delegated);
        assert_eq!(reply.coordinator.as_deref(), Some("api"));
        assert!(
            reply.text.starts_with("api-1 asks: Which port?"),
            "{}",
            reply.text
        );
        assert!(!rt.bot_asked(
            "p1",
            &Need {
                coordinator: "nobody".into(),
                ..need.clone()
            }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
