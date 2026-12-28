//! The Captain's hold on its Mates: writing to one (`message_mate`), removing one
//! (`remove_mate`, once the user says yes) and changing settings (`change_setting`). A
//! setting change that lets agents do more without asking waits for the user's yes in the
//! Inbox; the rest apply at once. What waits is kept with the project's open questions,
//! so a restart doesn't lose it, and is checked again against the settings of the moment
//! when the user says yes.

use anyhow::Context as _;
use bellona_core::ProjectConfig;
use orchestrator_ui::orchestrator_core::agent::{SettingChange, change_mate, change_policy};
use orchestrator_ui::orchestrator_core::coordinators::{CoordinatorDraft, is_setup_id};
use orchestrator_ui::orchestrator_core::talk as core_talk;
use serde::{Deserialize, Serialize};

use super::asking::Kept;
use super::*;

/// The Inbox items the Captain's changes wait on.
pub(super) const KIND: &str = "crew";

/// A change of the Captain's that waits for the user's yes: what it asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub(crate) enum CrewChange {
    Remove {
        mate: CoordinatorId,
    },
    Setting {
        setting: String,
        value: String,
        /// The Mate whose setting it is; the project's when `None`.
        #[serde(default)]
        mate: Option<CoordinatorId>,
    },
}

/// A setting change worked out against the settings of the moment, ready to save.
enum Prepared {
    Policy(ProjectPolicy),
    Mate(CoordinatorDraft),
}

impl CrewChange {
    /// What it changes, for the user.
    fn what(&self) -> String {
        match self {
            CrewChange::Remove { mate } => format!("removing {mate}"),
            CrewChange::Setting {
                setting,
                value,
                mate: Some(mate),
            } => format!("{mate}'s {setting} to {}", shown(value)),
            CrewChange::Setting { setting, value, .. } => {
                format!("the project's {setting} to {}", shown(value))
            }
        }
    }
}

impl CoreRuntime {
    /// The project the Captain works in, and Mate `mate`'s checked to be in it.
    fn captains_mate(&self, project: Option<&str>, mate: &str) -> anyhow::Result<ProjectId> {
        let mate = mate.trim();
        let theirs = self
            .index()
            .project_of(mate)
            .ok_or_else(|| anyhow!("There's no Mate {mate}. list_mates shows them."))?;
        if project.is_some_and(|p| p != theirs) {
            bail!("{mate} is in another project; list_mates shows yours.");
        }
        Ok(theirs)
    }

    /// `message_mate`: Mate `mate` gets a turn on `text`, in its chat.
    pub(super) fn message_mate_for(
        &self,
        project: Option<&str>,
        mate: &str,
        text: &str,
    ) -> anyhow::Result<String> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Say what to tell it.");
        }
        let project = self.captains_mate(project, mate)?;
        let waker = self
            .mate_waker(&project, mate.trim())
            .ok_or_else(|| anyhow!("{mate} can't run right now: no agent is set up for it."))?;
        waker.tell(
            &core_talk::captain_note_message(text),
            format!("From the Captain: {}", heading(text)),
        );
        Ok(format!(
            "Sent to {mate}; it's on it now. Its reply shows in its chat and its posts."
        ))
    }

    /// `remove_mate`: asks the user in the Inbox; the Mate goes once they say yes.
    pub(super) fn remove_mate_for(
        &self,
        project: Option<&str>,
        mate: &str,
    ) -> anyhow::Result<String> {
        let mate = mate.trim().to_string();
        let project = self.captains_mate(project, &mate)?;
        if is_setup_id(&mate) {
            bail!("{mate} sets Bellona up for the project and can't be removed.");
        }
        let running = self.running_bots(&mate).len();
        let question = match running {
            0 => format!("Remove the Mate {mate}?"),
            n => format!(
                "Remove the Mate {mate}? Its {n} running Bot{} stop{} (worktrees and branches stay).",
                if n == 1 { "" } else { "s" },
                if n == 1 { "s" } else { "" }
            ),
        };
        self.ask_crew(
            &project,
            question,
            vec!["Remove it".into(), "Keep it".into()],
            "The Captain asked. Its tasks and chat stay in the history.",
            CrewChange::Remove { mate: mate.clone() },
        );
        Ok(format!(
            "Asked the user to confirm removing {mate} in their Inbox. It stays until they say \
             yes; tell them it's waiting there."
        ))
    }

    /// `change_setting`: applies at once, or asks the user first when it lets agents do
    /// more without asking.
    pub(super) fn change_setting_for(
        &self,
        project: Option<&str>,
        change: SettingChange,
    ) -> anyhow::Result<String> {
        let change = CrewChange::Setting {
            setting: change.setting,
            value: change.value,
            mate: change.mate.map(|m| m.trim().to_string()),
        };
        let (project, prepared, wider) = self.prepare_setting(project, &change)?;
        if wider.is_empty() {
            return self.save_setting(prepared, &change);
        }
        self.ask_crew(
            &project,
            format!("Change {}?", change.what()),
            vec!["Change it".into(), "Leave it".into()],
            &format!("The Captain asked. With it, {}.", wider.join("; ")),
            change,
        );
        Ok(format!(
            "That lets agents do more without asking ({}), so it waits for the user's yes in \
             their Inbox. Tell them it's waiting there.",
            wider.join("; ")
        ))
    }

    /// Works out setting `change` against the settings of the moment: its project, the
    /// settings to save, and how it lets agents do more without asking.
    fn prepare_setting(
        &self,
        project: Option<&str>,
        change: &CrewChange,
    ) -> anyhow::Result<(ProjectId, Prepared, Vec<String>)> {
        let CrewChange::Setting {
            setting,
            value,
            mate,
        } = change
        else {
            bail!("That isn't a setting.");
        };
        match mate.as_deref() {
            Some(mate) => {
                let project = self.captains_mate(project, mate)?;
                let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                let mut draft = CoordinatorDraft::of(
                    s.coordinator(mate)
                        .ok_or_else(|| anyhow!("There's no Mate {mate}."))?,
                );
                let wider = change_mate(&mut draft, setting, value).map_err(anyhow::Error::msg)?;
                draft.validate(&s).map_err(anyhow::Error::msg)?;
                Ok((project, Prepared::Mate(draft), wider))
            }
            None => {
                let project = project
                    .map(str::to_string)
                    .or_else(|| self.pick_project(""))
                    .ok_or_else(|| anyhow!("Bellona couldn't tell which project this is."))?;
                let mut policy = self
                    .snapshot
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .policy(&project);
                let wider =
                    change_policy(&mut policy, setting, value).map_err(anyhow::Error::msg)?;
                Ok((project, Prepared::Policy(policy), wider))
            }
        }
    }

    /// Saves a prepared setting change. Returns what was done.
    fn save_setting(&self, prepared: Prepared, change: &CrewChange) -> anyhow::Result<String> {
        match prepared {
            Prepared::Policy(policy) => self.put_policy(policy)?,
            Prepared::Mate(draft) => {
                self.put_coordinator(draft)?;
            }
        }
        Ok(format!("Changed {}.", change.what()))
    }

    /// Puts a change of the Captain's in the Inbox, until the user says.
    fn ask_crew(
        &self,
        project: &str,
        question: String,
        options: Vec<String>,
        why: &str,
        change: CrewChange,
    ) {
        let mut need = base_need(
            format!("{KIND}:{}", uuid::Uuid::new_v4()),
            NeedKind::Approval,
            project,
            "",
            "",
            question,
            options,
            now(),
        );
        need.why.text = Some(why.into());
        self.keep_asked(project, &need, |q| {
            q.crew.push(Kept {
                need: need.id.clone(),
                change: change.clone(),
            });
        });
        self.index().crew.insert(need.id.clone(), change);
        self.send([Event::NeedRaised(Box::new(need))]);
    }

    /// The user answered one of the Captain's changes: carried out on yes.
    pub(super) fn crew_answered(&self, need: &Need, choice: Option<usize>) -> anyhow::Result<()> {
        let Some(change) = self.index().crew.remove(&need.id) else {
            bail!("That request isn't waiting any more.");
        };
        let project = need.asker.project.clone();
        self.drop_question(&project, &need.id);
        let text = if choice == Some(0) {
            self.apply_crew(&project, &change)?
        } else {
            match &change {
                CrewChange::Remove { mate } => format!("Okay, {mate} stays."),
                CrewChange::Setting { .. } => format!("Okay, I didn't change {}.", change.what()),
            }
        };
        self.say(
            Some(&project),
            vec![talk::orchestrator_line(Some(&project), text, now())],
        );
        Ok(())
    }

    /// Carries out `change` in `project`, once the user said yes; a setting is worked out
    /// again first, so changes made while it waited stay. Returns what was done.
    fn apply_crew(&self, project: &str, change: &CrewChange) -> anyhow::Result<String> {
        match change {
            CrewChange::Remove { mate } => self.remove_mate_now(mate),
            CrewChange::Setting { .. } => {
                let (_, prepared, _) = self.prepare_setting(Some(project), change)?;
                self.save_setting(prepared, change)
            }
        }
    }

    /// Mate `mate`'s Bots that are running or waiting to: their task ids.
    fn running_bots(&self, mate: &str) -> Vec<String> {
        let running: Vec<String> = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.coordinator(mate)
                .map(|c| {
                    c.workers
                        .iter()
                        .filter(|w| {
                            matches!(w.status, WorkerStatus::Running | WorkerStatus::Queued)
                        })
                        .map(|w| w.slug.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        self.index()
            .workers
            .iter()
            .filter(|(_, (c, slug, _))| c == mate && running.contains(slug))
            .map(|(task, _)| task.clone())
            .collect()
    }

    /// Stops Mate `mate`'s Bots and takes it out of its project's settings.
    fn remove_mate_now(&self, mate: &str) -> anyhow::Result<String> {
        let (project, domain) = self
            .index()
            .coordinators
            .get(mate)
            .map(|(p, d, _)| (p.clone(), d.clone()))
            .ok_or_else(|| anyhow!("There's no Mate {mate} any more."))?;
        let mut stopped = 0;
        for task in self.running_bots(mate) {
            if self.stop_task(&project, &task)? {
                stopped += 1;
            }
        }
        let project_ref = self.project_ref(&project)?;
        let mut cfg = rules::project_config(&project_ref)?;
        // Without a saved list the project's areas come from discovery: save them first,
        // or the Mate would come back on the next load.
        if cfg.domains.is_empty() {
            cfg.domains = domains(&project_ref);
        }
        cfg.domains.retain(|d| d.id != domain);
        cfg.coordinators.retain(|c| c.id != domain);
        cfg.save(&project_ref.root).with_context(|| {
            format!(
                "Couldn't save {}",
                ProjectConfig::config_path(&project_ref.root).display()
            )
        })?;
        self.index().coordinators.remove(mate);
        self.publish(vec![Event::CoordinatorRemoved {
            coordinator: mate.to_string(),
        }]);
        Ok(match stopped {
            0 => format!("Removed the Mate {mate}."),
            n => format!(
                "Removed the Mate {mate} and stopped its {n} Bot{}; their worktrees and branches \
                 stay.",
                if n == 1 { "" } else { "s" }
            ),
        })
    }
}

/// A value as the user reads it in a question.
fn shown(value: &str) -> String {
    match value.trim() {
        "" => "nothing".into(),
        v => format!("\"{v}\""),
    }
}

/// The first line of `text`, cut short for a heading.
fn heading(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_string(),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The runtime, its shared snapshot, its events, the tokio runtime its turns run on,
    /// and the project's folder.
    pub(in crate::app::orchestrator) type Harness = (
        Arc<CoreRuntime>,
        Arc<RwLock<Snapshot>>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<Event>>,
        &'static tokio::runtime::Runtime,
        PathBuf,
    );

    /// A project with Mates api and web, a stand-in agent for their turns, the runtime,
    /// its shared snapshot and its events.
    pub(in crate::app::orchestrator) fn two_mates() -> Harness {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("bellona-crew-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\necho 'On it.'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let domain = |id: &str| bellona_core::DiscoveredDomain {
            id: id.into(),
            name: id.to_uppercase(),
            glob_scope: format!("{id}/**"),
            source: "saved".into(),
        };
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![domain("api"), domain("web")],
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
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = Arc::new(CoreRuntime::new(shared.clone(), ix, tx, Some(tokio)));
        (rt, shared, rx, tokio, dir)
    }

    fn crew_need(shared: &Arc<RwLock<Snapshot>>) -> Need {
        shared
            .read()
            .unwrap()
            .needs
            .iter()
            .rev()
            .find(|n| n.id.starts_with("crew:") && n.state == NeedState::Open)
            .cloned()
            .expect("a crew item")
    }

    fn change(setting: &str, value: &str, mate: Option<&str>) -> SettingChange {
        SettingChange {
            setting: setting.into(),
            value: value.into(),
            mate: mate.map(str::to_string),
        }
    }

    #[test]
    fn the_captains_waiting_changes_survive_a_restart_and_keep_later_edits() {
        let (rt, _shared, _rx, tokio, dir) = two_mates();
        rt.change_setting_for(Some("p1"), change("max_workers", "1", Some("api")))
            .unwrap();
        // Two changes wait for the user's yes, then one applies at once in between.
        rt.change_setting_for(Some("p1"), change("max_workers", "none", Some("api")))
            .unwrap();
        rt.remove_mate_for(Some("p1"), "web").unwrap();
        rt.change_setting_for(
            Some("p1"),
            change("brief", "Owns the public API", Some("api")),
        )
        .unwrap();
        let kept = super::super::asking::read_questions(&dir);
        assert_eq!((kept.needs.len(), kept.crew.len()), (2, 2));

        // A restart: a new runtime from what's on disk still has both.
        let agents: Vec<AccountRef> = rt.index().accounts.values().cloned().collect();
        let (s, ix) = load(&[rt.project_ref("p1").unwrap()], &agents, 70);
        drop(rt);
        let shared = Arc::new(RwLock::new(s));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = Arc::new(CoreRuntime::new(shared.clone(), ix, tx, Some(tokio)));
        let waiting: Vec<Need> = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .filter(|n| n.id.starts_with("crew:") && n.state == NeedState::Open)
            .cloned()
            .collect();
        assert_eq!(waiting.len(), 2);
        for need in &waiting {
            rt.crew_answered(need, Some(0)).unwrap();
        }

        // Both carried out, and the brief set while they waited stays.
        let s = shared.read().unwrap();
        let api = s.coordinator("api").unwrap();
        assert_eq!(api.guards.max_workers, None);
        assert_eq!(api.memory.brief, "Owns the public API");
        assert!(s.coordinator("web").is_none());
        drop(s);
        let kept = super::super::asking::read_questions(&dir);
        assert!(kept.needs.is_empty() && kept.crew.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_machine_to_add_waits_across_a_restart() {
        use orchestrator_ui::orchestrator_core::agent::EnvironmentDraft;
        use orchestrator_ui::orchestrator_core::runtime::Runtime as _;
        let (rt, _shared, _rx, tokio, dir) = two_mates();
        let draft = EnvironmentDraft {
            name: "buildbox".into(),
            host: "buildbox.test".into(),
            user: String::new(),
            port: 22,
            identity_file: None,
        };
        rt.add_environment(draft.clone()).unwrap();

        let agents: Vec<AccountRef> = rt.index().accounts.values().cloned().collect();
        let (s, ix) = load(&[rt.project_ref("p1").unwrap()], &agents, 70);
        drop(rt);
        let need = s
            .needs
            .iter()
            .find(|n| n.id.starts_with("environment:"))
            .cloned()
            .expect("still in the Inbox");
        assert_eq!(ix.adding.get(&need.id), Some(&draft));
        let shared = Arc::new(RwLock::new(s));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared, ix, tx, Some(tokio));
        // "Don't add it": nothing is saved, and the kept request is gone.
        rt.environment_answered(&need, Some(1)).unwrap();
        let kept = super::super::asking::read_questions(&dir);
        assert!(kept.needs.is_empty() && kept.adding.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_captain_changes_settings_and_removes_a_mate_with_the_users_yes() {
        let (rt, shared, mut rx, tokio, dir) = two_mates();
        let guards = |id: &str| {
            shared
                .read()
                .unwrap()
                .coordinator(id)
                .unwrap()
                .guards
                .clone()
        };

        // Narrowing applies at once and is saved.
        let said = rt
            .change_setting_for(Some("p1"), change("max_workers", "1", Some("api")))
            .unwrap();
        assert!(said.starts_with("Changed api's max_workers"), "{said}");
        assert_eq!(guards("api").max_workers, Some(1));
        let saved = std::fs::read_to_string(dir.join(".bellona").join("project.json")).unwrap();
        assert!(saved.contains("\"api\""), "{saved}");

        // Widening waits for the user's yes; no leaves it, yes changes it.
        let said = rt
            .change_setting_for(Some("p1"), change("max_workers", "none", Some("api")))
            .unwrap();
        assert!(said.contains("Inbox"), "{said}");
        assert_eq!(guards("api").max_workers, Some(1));
        rt.crew_answered(&crew_need(&shared), Some(1)).unwrap();
        assert_eq!(guards("api").max_workers, Some(1));
        rt.change_setting_for(Some("p1"), change("max_workers", "none", Some("api")))
            .unwrap();
        rt.crew_answered(&crew_need(&shared), Some(0)).unwrap();
        assert_eq!(guards("api").max_workers, None);

        // The project's settings.
        rt.change_setting_for(Some("p1"), change("max_parallel_workers", "2", None))
            .unwrap();
        assert_eq!(shared.read().unwrap().policy("p1").max_parallel_workers, 2);
        let err = rt
            .change_setting_for(Some("p1"), change("approval", "sometimes", None))
            .unwrap_err();
        assert!(err.to_string().contains("approval level"), "{err}");

        // Mates of another project, and ones that don't exist.
        let err = rt
            .change_setting_for(Some("p2"), change("brief", "x", Some("api")))
            .unwrap_err();
        assert!(err.to_string().contains("another project"), "{err}");
        assert!(rt.remove_mate_for(Some("p1"), "nobody").is_err());

        // Removing waits for the user, then the Mate is gone, also after a reload.
        let said = rt.remove_mate_for(Some("p1"), "web").unwrap();
        assert!(said.contains("Inbox"), "{said}");
        assert!(shared.read().unwrap().coordinator("web").is_some());
        // The Command Center reloads every ten seconds; the request still waits after one.
        let agents: Vec<AccountRef> = rt.index().accounts.values().cloned().collect();
        let (_, index) = load(&[rt.project_ref("p1").unwrap()], &agents, 60);
        rt.set_index(index);
        rt.crew_answered(&crew_need(&shared), Some(0)).unwrap();
        assert!(shared.read().unwrap().coordinator("web").is_none());
        let project = rt.project_ref("p1").unwrap();
        let (reloaded, _) = load(&[project], &[], 60);
        assert!(reloaded.coordinator("web").is_none());
        assert!(reloaded.coordinator("api").is_some());

        // A message gives the Mate a turn on it.
        let said = rt
            .message_mate_for(Some("p1"), "api", "Use the v2 API")
            .unwrap();
        assert!(said.starts_with("Sent to api"), "{said}");
        let heard = tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    for e in rx.recv().await.unwrap() {
                        if let Event::Said(l) = e
                            && !l.pending
                            && l.coordinator.as_deref() == Some("api")
                            && l.text.contains("From the Captain")
                        {
                            return l;
                        }
                    }
                }
            })
            .await
            .expect("the Mate's turn")
        });
        assert!(heard.text.contains("On it."), "{}", heard.text);
        let _ = std::fs::remove_dir_all(dir);
    }
}
