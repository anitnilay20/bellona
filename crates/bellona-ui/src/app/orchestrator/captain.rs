//! The Captain: every message the user sends the orchestrator goes to it. It runs as the
//! project's own agent with its skill and Bellona's Captain tools, and decides what the
//! message means: answer, start work on a Mate (`start_task`), set up first, or ask the
//! user (`ask_user`). Bellona's code only carries out what it calls.

use orchestrator_ui::orchestrator_core::agent::{Caller, QuestionDraft, TaskDraft};
use orchestrator_ui::orchestrator_core::talk;

use super::*;

/// The Inbox items the Captain asks; their answers go back to it.
pub(super) const KIND: &str = "captain";

impl CoreRuntime {
    /// What the Captain reads for `text`: its skill, then the turn's facts.
    pub(super) fn captain_prompt(
        &self,
        project: Option<&str>,
        text: &str,
        picks: &TaskPicks,
    ) -> String {
        let skill = bellona_core::skills::role_skill_text("captain").unwrap_or_default();
        // Questions Mates passed up that it hasn't answered (also after a restart).
        let open: Vec<String> = project
            .and_then(|p| self.project_root(p).ok())
            .map(|root| super::asking::read_questions(&root).asks)
            .unwrap_or_default()
            .iter()
            .map(|a| format!("- {} from {}: \"{}\"", a.id, a.mate, a.question))
            .collect();
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        let briefing = talk::captain_briefing(&s, project, text, &picks_note(&s, picks));
        if open.is_empty() {
            format!("{skill}\n\n{briefing}")
        } else {
            format!(
                "{skill}\n\n{briefing}\n\nQuestions Mates passed up that you haven't answered \
                 (answer_mate, or ask_user with its ask id):\n{}",
                open.join("\n")
            )
        }
    }

    /// Compact delta prompt for a warm or resumed Captain session (omits skill and 30-line
    /// transcript replay, keeping provider KV prompt cache hot).
    pub(super) fn captain_delta_prompt(
        &self,
        project: Option<&str>,
        text: &str,
        picks: &TaskPicks,
    ) -> String {
        let open: Vec<String> = project
            .and_then(|p| self.project_root(p).ok())
            .map(|root| super::asking::read_questions(&root).asks)
            .unwrap_or_default()
            .iter()
            .map(|a| format!("- {} from {}: \"{}\"", a.id, a.mate, a.question))
            .collect();
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        let delta = talk::captain_delta_briefing(&s, project, text, &picks_note(&s, picks));
        if open.is_empty() {
            delta
        } else {
            format!(
                "{delta}\n\nOpen Mate questions waiting on you:\n{}",
                open.join("\n")
            )
        }
    }

    /// Remembers what the user picked for their latest message, for `start_task`.
    pub(super) fn keep_picks(&self, project: &str, picks: &TaskPicks) {
        self.index()
            .captain_picks
            .insert(project.to_string(), picks.clone());
    }

    /// `start_task`: the Captain hands `task` to its Mate.
    pub(super) fn start_task_for(&self, task: TaskDraft) -> anyhow::Result<String> {
        let mate = task.mate.trim().to_string();
        let project = self.index().project_of(&mate).ok_or_else(|| {
            anyhow!("There's no Mate {mate}. list_mates shows them; create_mate makes one.")
        })?;
        let mut picks = self
            .index()
            .captain_picks
            .get(&project)
            .cloned()
            .unwrap_or_default();
        if let Some(name) = task
            .machine
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let env = s
                .environments
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(name) || e.id == name)
                .ok_or_else(|| {
                    anyhow!(
                        "There's no machine called {name}. list_environments shows them; \
                         add_environment adds one."
                    )
                })?;
            picks.environment = Some(env.id.clone());
        }
        if let Some(shared) = task
            .quest
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
        {
            let quest = self.join_task(&mate, shared, &task.text, picks, "the Captain")?;
            return Ok(format!(
                "Handed {mate} its share of task {quest}. You'll get the Mates' posts about it \
                 to roll up into one post that covers the whole task."
            ));
        }
        let quest = self.hand_to_mate(&mate, &task.text, picks, "the Captain")?;
        if orchestrator_ui::orchestrator_core::coordinators::is_plan_id(&mate) {
            let now = now();
            let plan = orchestrator_ui::orchestrator_core::plan::Plan {
                id: format!("plan-{}", uuid::Uuid::new_v4().simple()),
                title: task
                    .text
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or(task.text.as_str())
                    .trim()
                    .chars()
                    .take(80)
                    .collect(),
                goal: task.text.trim().to_string(),
                summary: String::new(),
                steps: Vec::new(),
                risks: Vec::new(),
                open_questions: Vec::new(),
                author: "captain".into(),
                project: Some(project.clone()),
                line_id: None,
                drafting_quest: Some(quest.clone()),
                status: orchestrator_ui::orchestrator_core::plan::PlanStatus::Drafting,
                created_at: now,
                updated_at: now,
            };
            self.publish_plan(plan);
        }
        Ok(format!(
            "Handed to {mate} (task {quest}). It plans the work and starts its Bots; their \
             progress comes back through {mate}, and you can check it with quest_status. If \
             another Mate has a share of this work, start_task it with quest {quest}."
        ))
    }

    /// `propose_plan`: attaches proposed tasks to the Captain's active pending reply (or
    /// starts a new line) and saves the structured [`Plan`] so the map and chat show it
    /// waiting for Go.
    pub(super) fn propose_plan_for(
        &self,
        project: Option<&str>,
        mut plan: orchestrator_ui::orchestrator_core::plan::Plan,
    ) -> anyhow::Result<String> {
        if plan.steps.is_empty() {
            bail!("propose_plan needs at least one step.");
        }
        let now = now();
        let tasks = plan.to_proposed_tasks();
        let mut drafting;
        // The draft this plan finishes. The file is where plans are first written, so it
        // has one the runtime's own copy may not show yet.
        let saved = project
            .and_then(|p| self.index().projects.get(p).map(|p| p.root.clone()))
            .map(|root| orchestrator_ui::orchestrator_core::plan::load_plans(&root))
            .unwrap_or_default();
        let line = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            for step in &plan.steps {
                if step.needs_new_mate {
                    continue;
                }
                if let Some(mate) = step.mate.as_deref()
                    && s.coordinator(mate)
                        .is_none_or(|c| project.is_some_and(|p| c.project != p))
                {
                    bail!(
                        "There's no Mate {mate} in this project. list_mates shows them; \
                         leave mate out (or set needs_new_mate: true) if a new Mate is needed."
                    );
                }
            }
            // Reuse an existing drafting plan for this project when present.
            drafting = false;
            // The file's copy of a plan is the latest; the runtime's fills in the rest.
            let known = s
                .plans
                .iter()
                .filter(|p| !saved.iter().any(|f| f.id == p.id))
                .chain(saved.iter());
            if let Some(draft) = known.rev().find(|p| {
                p.status == orchestrator_ui::orchestrator_core::plan::PlanStatus::Drafting
                    && (project.is_none() || p.project.as_deref() == project)
            }) {
                plan.id = draft.id.clone();
                plan.drafting_quest = draft.drafting_quest.clone();
                plan.created_at = draft.created_at;
                drafting = true;
            }
            if let Some(pending) = s.talk.iter().rev().find(|l| {
                l.from == TalkFrom::Orchestrator
                    && l.coordinator.is_none()
                    && l.pending
                    && (project.is_none() || l.project.as_deref() == project)
            }) {
                let mut updated = pending.clone();
                updated.tasks = tasks;
                updated
            } else {
                let summary_text = if plan.summary.trim().is_empty() {
                    plan.title.clone()
                } else {
                    plan.summary.clone()
                };
                let mut line = super::talk::orchestrator_line(project, summary_text, now);
                line.tasks = tasks;
                line
            }
        };
        if plan.id.is_empty() {
            plan.id = format!("plan-{}", uuid::Uuid::new_v4().simple());
        }
        if plan.author.is_empty() {
            plan.author = "captain".into();
        }
        plan.project = project.map(str::to_string);
        plan.line_id = Some(line.id.clone());
        plan.status = orchestrator_ui::orchestrator_core::plan::PlanStatus::Proposed;
        if plan.created_at == 0 {
            plan.created_at = now;
        }
        plan.updated_at = now;
        let n = plan.steps.len();
        // The draft is in: its planning task is done (its Bot handed in and left).
        let drafted = drafting.then(|| plan.drafting_quest.clone()).flatten();
        self.say(project, vec![line]);
        self.publish_plan(plan);
        if let Some(q) = drafted
            && let Err(err) = orchestrator_ui::orchestrator_core::runtime::Runtime::quest_command(
                self,
                &q,
                orchestrator_ui::orchestrator_core::runtime::QuestCommand::Close,
            )
        {
            tracing::warn!(%err, "Couldn't close the planning task");
        }
        Ok(format!(
            "Proposed {n} step(s) on the map and in your reply. Wait for the user to press Go; \
             do not call start_task for them."
        ))
    }

    /// `submit_plan`: the `plan` Mate hands a complete structured plan up to the Captain.
    /// Bellona persists it in `Snapshot.plans`, publishes it in the Captain's chat with
    /// full fidelity (no roll-up truncation), and returns confirmation.
    pub(super) fn submit_plan_for(
        &self,
        caller: &Caller,
        project: Option<&str>,
        mut plan: orchestrator_ui::orchestrator_core::plan::Plan,
    ) -> anyhow::Result<String> {
        if plan.id.is_empty() {
            plan.id = format!("plan-{}", uuid::Uuid::new_v4().simple());
        }
        if plan.author.is_empty() {
            plan.author = caller
                .coordinator
                .clone()
                .unwrap_or_else(|| "plan".to_string());
        }
        let msg = self.propose_plan_for(project, {
            plan.updated_at = now();
            plan.clone()
        })?;
        Ok(format!(
            "Plan handed to the Captain and shown to the user. {msg}"
        ))
    }

    /// Persists edits to a [`Plan`] (reordered/edited steps, inline answers, status).
    pub(super) fn update_plan_for(
        &self,
        mut plan: orchestrator_ui::orchestrator_core::plan::Plan,
    ) -> anyhow::Result<()> {
        plan.updated_at = now();
        self.publish_plan(plan);
        Ok(())
    }

    /// Saves `plan` in its project's `.bellona/plans.jsonl` (so a restart or a reload
    /// keeps it) and shows it.
    fn publish_plan(&self, plan: orchestrator_ui::orchestrator_core::plan::Plan) {
        let root = plan
            .project
            .as_deref()
            .and_then(|p| self.index().projects.get(p).map(|p| p.root.clone()));
        if let Some(root) = root
            && let Err(err) = orchestrator_ui::orchestrator_core::plan::save_plan(&root, &plan)
        {
            tracing::warn!(%err, "Couldn't save a plan");
        }
        let _ = self.events.send(vec![Event::PlanUpdated(Box::new(plan))]);
    }

    /// `ask_user`: a question in the user's Inbox; the answer comes back to the Captain.
    pub(super) fn ask_user_for(
        &self,
        caller: &Caller,
        project: Option<&str>,
        question: QuestionDraft,
    ) -> anyhow::Result<String> {
        let project = project
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Bellona couldn't tell which project this is about."))?;
        let QuestionDraft {
            question,
            options,
            recommended,
            context,
            ask,
        } = question;
        // The Captain asking for a Mate: the Mate's question rides on the item, so the
        // answer comes back to the Captain with it.
        let up = match &ask {
            Some(id) => Some(
                self.up_ask(id)
                    .map(|(_, a)| a)
                    .ok_or_else(|| anyhow!("There's no open question {id} from a Mate."))?,
            ),
            None => None,
        };
        let asker = caller.coordinator.clone().unwrap_or_default();
        let id = match &ask {
            Some(ask) => format!("{KIND}:{}@{ask}", uuid::Uuid::new_v4().simple()),
            None => format!("{KIND}:{}", uuid::Uuid::new_v4().simple()),
        };
        let mut need = base_need(
            id,
            NeedKind::Question,
            &project,
            &asker,
            "",
            question,
            options,
            now(),
        );
        need.recommended = recommended;
        need.asker.detail = Some(caller.role.name().to_string());
        // A Mate asks the user itself; it doesn't come through the Captain.
        if !asker.is_empty() {
            need.escalated_via = None;
        }
        need.why.text = Some(if context.trim().is_empty() {
            format!("The {} asked.", caller.role.name())
        } else {
            context
        });
        if let Some(up) = &up {
            need.asker.coordinator = up.mate.clone();
            need.asker.detail = Some(format!("{} → {}", up.mate, caller.role.name()));
            need.escalated_via = Some(Actor::orchestrator());
        }
        // Kept across a restart until it's answered.
        self.keep_question(&project, &need);
        // On the event channel: it comes from an MCP call, and the UI has to wake for it.
        let _ = self.events.send(vec![Event::NeedRaised(Box::new(need))]);
        Ok(
            "It's in the user's Inbox. Tell them in your reply; their answer comes back to you \
            as a new message."
                .into(),
        )
    }

    /// The user answered a question the Captain or a Mate asked: the one that asked gets
    /// the answer as a new turn (a Mate in its own chat).
    pub(super) fn captain_answered(&self, need: &Need, text: &str) -> anyhow::Result<()> {
        self.drop_question(&need.asker.project, &need.id);
        let lesson = "Save a lesson with remember if the same kind of question could come again.";
        // Asked for a Mate: the Captain passes it down.
        if let Some((_, ask)) = need.id.split_once('@') {
            return self.ask_question(
                DispatchRequest {
                    text: format!(
                        "(Answer from the Inbox) You asked for {} (question {ask}): \"{}\". The \
                         user answered: {text}\n\nPass it down with answer_mate (ask \"{ask}\"). \
                         {lesson}",
                        need.asker.coordinator, need.question
                    ),
                    attachments: Vec::new(),
                    source_kind: SourceKind::Text,
                    picks: TaskPicks::default(),
                },
                None,
            );
        }
        let mate = Some(need.asker.coordinator.as_str())
            .filter(|c| !c.is_empty() && self.index().coordinators.contains_key(*c));
        self.ask_question(
            DispatchRequest {
                text: format!(
                    "(Answer from the Inbox) You asked: \"{}\". The user answered: {text}\n\n\
                     {lesson}",
                    need.question
                ),
                attachments: Vec::new(),
                source_kind: SourceKind::Text,
                picks: TaskPicks::default(),
            },
            mate,
        )
    }
}

/// What the user picked in the input, in words: "run on sso-dev, with codex".
fn picks_note(s: &Snapshot, picks: &TaskPicks) -> String {
    let mut parts = Vec::new();
    if let Some(id) = &picks.environment {
        let name = s
            .environments
            .iter()
            .find(|e| &e.id == id)
            .map_or(id.as_str(), |e| e.name.as_str());
        parts.push(format!("run on {name}"));
    }
    if let Some(agent) = &picks.agent {
        parts.push(format!("with {agent}"));
    }
    if let Some(model) = &picks.model {
        parts.push(format!("model {model}"));
    }
    if let Some(effort) = &picks.effort {
        parts.push(format!("{effort} effort"));
    }
    if let Some(mode) = picks.mode {
        parts.push(format!("its Bots may: {}", mode.label()));
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_read_as_words() {
        let mut s = Snapshot::default();
        s.environments.push(RunEnvironment {
            id: "e1".into(),
            name: "sso-dev".into(),
            kind: RunEnvironmentKind::Ssh,
        });
        let picks = TaskPicks {
            environment: Some("e1".into()),
            agent: Some("codex".into()),
            ..Default::default()
        };
        assert_eq!(picks_note(&s, &picks), "run on sso-dev, with codex");
        assert_eq!(picks_note(&s, &TaskPicks::default()), "");
    }

    #[test]
    fn the_captain_starts_work_on_a_mate_and_asks_the_user() {
        use orchestrator_ui::orchestrator_core::runtime::Runtime;
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("bellona-captain-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        // A stand-in agent for the Mate's turn.
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\necho 'Started a Bot for it.'\n").unwrap();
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
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = CoreRuntime::new(shared.clone(), ix, tx, Some(tokio));
        let task = |mate: &str, machine: Option<&str>| TaskDraft {
            quest: None,
            text: "Add rate limits".into(),
            mate: mate.into(),
            machine: machine.map(str::to_string),
        };

        // A Mate that doesn't exist, a machine that doesn't, a Mate of another project.
        let err = rt.start_task(Some("p1"), task("nobody", None)).unwrap_err();
        assert!(err.to_string().contains("create_mate"), "{err}");
        let err = rt
            .start_task(Some("p1"), task("api", Some("mars")))
            .unwrap_err();
        assert!(err.to_string().contains("add_environment"), "{err}");
        let err = rt.start_task(Some("p2"), task("api", None)).unwrap_err();
        assert!(err.to_string().contains("another project"), "{err}");

        // The named Mate gets it, with what the user picked for the message.
        rt.keep_picks(
            "p1",
            &TaskPicks {
                agent: Some("claude".into()),
                ..Default::default()
            },
        );
        // The named Mate gets it as a task of its own, and runs to plan it.
        let said = rt.start_task(Some("p1"), task("api", None)).unwrap();
        assert!(said.starts_with("Handed to api"), "{said}");
        let said_ok = |id: &str| said.contains(id);
        let (quest, mate_said) = tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                let (mut quest, mut said) = (None, None);
                while quest.is_none() || said.is_none() {
                    for e in rx.recv().await.unwrap() {
                        match e {
                            // The one opened for it (the engine's own updates come too).
                            Event::QuestUpdated(q) if said_ok(&q.id) => quest = Some(q),
                            Event::Said(l) if !l.pending => said = Some(l),
                            _ => {}
                        }
                    }
                }
                (quest.unwrap(), said.unwrap())
            })
            .await
            .expect("the task and the Mate's reply")
        });
        assert_eq!(quest.title, "Add rate limits");
        assert_eq!(rt.index().mate_tasks.get(&quest.id).unwrap().mate, "api");
        assert_eq!(mate_said.coordinator.as_deref(), Some("api"));
        assert!(
            mate_said
                .text
                .starts_with("New task from the Captain: Add rate limits")
        );
        assert!(
            mate_said.text.ends_with("Started a Bot for it."),
            "{}",
            mate_said.text
        );
        assert_eq!(
            rt.index()
                .mate_tasks
                .get(&quest.id)
                .and_then(|t| t.picks.agent.clone()),
            Some("claude".into())
        );

        // A question goes to the Inbox as the Captain's.
        let said = rt
            .ask_user(
                &Caller::orchestrator(Some("p1".into())),
                Some("p1"),
                QuestionDraft {
                    ask: None,
                    question: "Which machine?".into(),
                    options: vec!["sso-dev".into(), "This computer".into()],
                    recommended: 0,
                    context: "The user said 'run it remotely'.".into(),
                },
            )
            .unwrap();
        assert!(said.contains("Inbox"));
        let need = tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    for e in rx.recv().await.unwrap() {
                        if let Event::NeedRaised(n) = e
                            && n.id.starts_with("captain:")
                        {
                            return n;
                        }
                    }
                }
            })
            .await
            .expect("the question is raised")
        });
        assert_eq!(need.question, "Which machine?");
        assert_eq!(need.recommended, 0);
        assert_eq!(need.asker.detail.as_deref(), Some("Captain"));
        // The worker it started may still be writing there.
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn plan_flow_validates_read_only_mate_and_accepts_rich_and_legacy_shapes() {
        use orchestrator_ui::orchestrator_core::agent::{Command, tools};
        use orchestrator_ui::orchestrator_core::coordinators::plan_draft;
        use orchestrator_ui::orchestrator_core::plan::PlanStatus;

        let s = Snapshot::default();
        let draft = plan_draft(&s, "p1");
        assert!(draft.scope.is_empty());
        assert!(draft.guards.protected.iter().any(|g| g == "**"));
        assert!(draft.validate(&s).is_ok());

        let legacy = tools::parse(
            "propose_plan",
            &serde_json::json!({
                "tasks": [
                    { "text": "Add SSO endpoint", "mate": "api", "reason": "Owns auth" }
                ]
            }),
        )
        .unwrap();
        let Command::ProposePlan { plan, .. } = legacy else {
            panic!("expected ProposePlan");
        };
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].title, "Add SSO endpoint");
        assert_eq!(plan.steps[0].mate.as_deref(), Some("api"));
        assert_eq!(plan.status, PlanStatus::Proposed);

        let rich = tools::parse(
            "submit_plan",
            &serde_json::json!({
                "title": "SSO Rollout",
                "goal": "Support SAML login",
                "summary": "Backend first, then login button.",
                "steps": [
                    { "id": "api-1", "title": "Add ACS route", "mate": "api", "effort": "S" },
                    { "id": "web-1", "title": "Add SSO button", "mate": "web", "depends_on": ["api-1"] }
                ],
                "risks": ["IdP clock skew"],
                "open_questions": ["Which IdP first?"]
            }),
        )
        .unwrap();
        let Command::SubmitPlan { plan, .. } = rich else {
            panic!("expected SubmitPlan");
        };
        assert_eq!(plan.title, "SSO Rollout");
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.dependency_order(), vec![0, 1]);
        assert_eq!(plan.risks, vec!["IdP clock skew"]);
        assert_eq!(plan.open_questions.len(), 1);
    }
}
