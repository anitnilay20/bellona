//! The Rules editor's storage (§7G). Team rules (routing, review, merge, protected paths)
//! and approval modes live in the repository's `.bellona/project.json`; enabled routing
//! rules are mirrored into its `routing_rules`, which pick each worker's agent. The
//! project's daily cap is the state store's `project` budget policy. Everything else
//! (autonomy, budget, limit and account rules, worker limits, cleanup, accounts) is the
//! user's own, in `ProjectSettings::orchestrator`, which the app saves when it sees
//! [`Event::RulesChanged`] / [`Event::PolicyChanged`] ([`apply_personal`]).

use bellona_core::settings::{AccountPinSettings, OrchestratorProjectSettings};
use bellona_core::{
    ApprovalMode, ProjectConfig, ProjectRule, RoleApprovalPolicy, RoleNames, RoleSvgPaths,
    RoutingRule, StateStore, discover_workspace_domains,
};
use orchestrator_ui::orchestrator_core::rules::{Storage, routing_tag, rule_agent};

use anyhow::Context as _;

use super::*;

fn section_key(section: RuleSection) -> String {
    serde_json::to_value(section)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn section_of(key: &str) -> Option<RuleSection> {
    serde_json::from_value(Value::String(key.to_string())).ok()
}

fn to_rule(project: &str, r: &ProjectRule) -> Option<Rule> {
    Some(Rule {
        id: r.id.clone(),
        project: project.into(),
        section: section_of(&r.section)?,
        sentence: r.sentence.clone(),
        when: r.when.clone(),
        then: r.then.clone(),
        enabled: r.enabled,
        last_fired_at: None,
        fired_this_week: 0,
    })
}

fn to_stored(r: &Rule) -> ProjectRule {
    ProjectRule {
        id: r.id.clone(),
        section: section_key(r.section),
        sentence: r.sentence.clone(),
        when: r.when.clone(),
        then: r.then.clone(),
        enabled: r.enabled,
    }
}

/// The routing table's provider for an agent id.
fn provider(agent: &str) -> String {
    match agent {
        "gemini" => "agy".into(),
        other => other.into(),
    }
}

pub(super) fn mode(a: Autonomy) -> ApprovalMode {
    match a {
        Autonomy::ReadOnlyPlan => ApprovalMode::ReadOnlyPlan,
        Autonomy::AskOnWrite => ApprovalMode::AskOnWriteShell,
        Autonomy::ScopedAutoApprove => ApprovalMode::ScopedAutoApprove,
        Autonomy::FullAccess => ApprovalMode::FullAccess,
    }
}

pub(super) fn autonomy_of(m: ApprovalMode) -> Autonomy {
    match m {
        ApprovalMode::ReadOnlyPlan => Autonomy::ReadOnlyPlan,
        ApprovalMode::AskOnWriteShell => Autonomy::AskOnWrite,
        ApprovalMode::ScopedAutoApprove => Autonomy::ScopedAutoApprove,
        ApprovalMode::FullAccess => Autonomy::FullAccess,
    }
}

/// A project's rules: its team rules, routing entries no editor rule owns yet, and the
/// user's own rules.
pub(super) fn project_rules(project: &ProjectRef, cfg: Option<&ProjectConfig>) -> Vec<Rule> {
    let pid = project.id.as_str();
    let mut rules: Vec<Rule> = cfg
        .map(|c| c.rules.iter().filter_map(|r| to_rule(pid, r)).collect())
        .unwrap_or_default();
    let owned: Vec<String> = rules
        .iter()
        .filter_map(routing_tag)
        .map(|t| t.to_lowercase())
        .collect();
    if let Some(cfg) = cfg {
        for r in cfg
            .routing_rules
            .iter()
            .filter(|r| !owned.contains(&r.tag.to_lowercase()))
        {
            rules.push(Rule {
                id: format!("routing-{}", norm(&r.tag)),
                project: pid.into(),
                section: RuleSection::Routing,
                sentence: if r.instruction.trim().is_empty() {
                    format!("Send {} work to {}", r.tag, r.provider)
                } else {
                    r.instruction.clone()
                },
                when: format!("task.area = {}", r.tag),
                then: format!("agent: {}", r.provider),
                enabled: true,
                last_fired_at: None,
                fired_this_week: 0,
            });
        }
    }
    rules.extend(
        project
            .personal
            .rules
            .iter()
            .filter_map(|r| to_rule(pid, r)),
    );
    rules
}

/// A project's policy, without its budget (see [`with_budget`]).
pub(super) fn project_policy(project: &ProjectRef, cfg: Option<&ProjectConfig>) -> ProjectPolicy {
    let p = &project.personal;
    let approval = cfg.map(|c| c.approval_policy.clone()).unwrap_or_default();
    ProjectPolicy {
        project: project.id.clone(),
        approval: autonomy_of(approval.project_mode),
        coordinator_approval: approval.coordinator_mode.map(autonomy_of),
        worker_approval: approval.worker_mode.map(autonomy_of),
        budgets: Vec::new(),
        max_parallel_workers: p
            .max_parallel_workers
            .unwrap_or(ProjectPolicy::default().max_parallel_workers),
        archive_on_merge: p.archive_worktree_on_merge,
        delete_branch_on_merge: p.delete_branch_after_merge,
        auto_answer_after_min: p.auto_answer_after_min,
        accounts: p
            .accounts
            .iter()
            .map(|a| AccountPin {
                agent: a.agent.clone(),
                account: a.account.clone(),
                fallback: a.fallback.clone(),
            })
            .collect(),
        on_window_limit: match p.on_window_limit.as_deref() {
            Some("switch") => WindowAction::Switch,
            Some("pause") => WindowAction::Pause,
            _ => WindowAction::Ask,
        },
    }
}

/// Adds the project's daily cap from its state store, with what it has spent.
pub(super) fn with_budget(policy: &mut ProjectPolicy, name: &str, store: &StateStore, spent: f64) {
    let budget = store.get_budget_policy("project").unwrap_or_default();
    if let Some(cap) = budget.limit_usd.filter(|l| *l > 0.0) {
        policy.budgets = vec![Budget {
            scope: policy.project.clone(),
            label: name.into(),
            cap_usd: cap,
            used_usd: spent,
            pause: budget.auto_pause,
        }];
    }
}

/// Rebuilds `routing_rules` from the editor's routing rules: entries an editor rule owns
/// (by tag) are replaced by the enabled ones; the rest are kept.
fn sync_routing(cfg: &mut ProjectConfig) {
    let editor: Vec<Rule> = cfg.rules.iter().filter_map(|r| to_rule("", r)).collect();
    let owned: Vec<String> = editor
        .iter()
        .filter_map(routing_tag)
        .map(|t| t.to_lowercase())
        .collect();
    cfg.routing_rules
        .retain(|r| !owned.contains(&r.tag.to_lowercase()));
    for rule in editor
        .iter()
        .filter(|r| r.enabled && r.section == RuleSection::Routing)
    {
        if let (Some(tag), Some(agent)) = (routing_tag(rule), rule_agent(rule)) {
            cfg.routing_rules.push(RoutingRule {
                tag,
                instruction: rule.sentence.clone(),
                provider: provider(&agent),
            });
        }
    }
}

/// `project`'s config, or a new one that keeps the domains the project already shows:
/// those saved at onboarding, else the discovered ones. Saving a rule, a mode or a
/// coordinator to a project without a `.bellona` config mustn't swap the domains it was
/// onboarded with for freshly discovered ones. A config that's there but broken is an
/// error: saving must never replace it.
pub(super) fn project_config(project: &ProjectRef) -> anyhow::Result<ProjectConfig> {
    Ok(match ProjectConfig::load_if_present(&project.root)? {
        Some(c) => c,
        None => {
            let mut c = config(&project.root);
            c.domains = domains(project);
            c
        }
    })
}

/// The repository's config, or a new one for a project onboarded without it.
pub(super) fn config(root: &Path) -> ProjectConfig {
    ProjectConfig::load(root).unwrap_or_else(|_| ProjectConfig {
        project_path: root.to_path_buf(),
        initial_provider: "anthropic".into(),
        connected_providers: vec!["anthropic".into()],
        domains: discover_workspace_domains(root),
        routing_rules: Vec::new(),
        compression_enabled: true,
        seatbelt_enabled: true,
        cow_worktrees_enabled: true,
        roles: RoleNames::default(),
        custom_svg_paths: RoleSvgPaths::default(),
        approval_policy: RoleApprovalPolicy::default(),
        role_capabilities: Default::default(),
        rules: Vec::new(),
        coordinators: Vec::new(),
    })
}

/// Saves `f`'s changes to the user's settings for this project: the personal rules from
/// [`Event::RulesChanged`] and the personal parts of [`Event::PolicyChanged`].
pub(crate) fn apply_personal(settings: &mut OrchestratorProjectSettings, event: &Event) {
    match event {
        Event::RulesChanged { rules, .. } => {
            settings.rules = rules
                .iter()
                .filter(|r| r.section.storage() == Storage::Personal)
                .map(to_stored)
                .collect();
        }
        Event::PolicyChanged(p) => {
            settings.max_parallel_workers = Some(p.max_parallel_workers);
            settings.archive_worktree_on_merge = p.archive_on_merge;
            settings.delete_branch_after_merge = p.delete_branch_on_merge;
            settings.auto_answer_after_min = p.auto_answer_after_min;
            settings.accounts = p
                .accounts
                .iter()
                .map(|a| AccountPinSettings {
                    agent: a.agent.clone(),
                    account: a.account.clone(),
                    fallback: a.fallback.clone(),
                })
                .collect();
            settings.on_window_limit = Some(
                match p.on_window_limit {
                    WindowAction::Ask => "ask",
                    WindowAction::Switch => "switch",
                    WindowAction::Pause => "pause",
                }
                .into(),
            );
        }
        _ => {}
    }
}

impl CoreRuntime {
    pub(super) fn project_ref(&self, project: &str) -> anyhow::Result<ProjectRef> {
        self.index()
            .projects
            .get(project)
            .cloned()
            .ok_or_else(|| anyhow!("No project {project}."))
    }

    fn current_rules(&self, project: &str) -> Vec<Rule> {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .rules
            .iter()
            .filter(|r| r.project == project)
            .cloned()
            .collect()
    }

    /// Saves the team rules among `rules` to the repository, first dropping the routing
    /// entry for `removed_tag`. Routing entries shown from `routing_rules` become the
    /// editor's own rules here, and `routing_rules` is rebuilt from them.
    fn save_team_rules(
        &self,
        project: &ProjectRef,
        rules: &[Rule],
        removed_tag: Option<String>,
    ) -> anyhow::Result<()> {
        let mut cfg = project_config(project)?;
        if let Some(tag) = removed_tag {
            cfg.routing_rules
                .retain(|r| !r.tag.eq_ignore_ascii_case(&tag));
        }
        cfg.rules = rules
            .iter()
            .filter(|r| r.section.storage() == Storage::Team)
            .map(to_stored)
            .collect();
        sync_routing(&mut cfg);
        cfg.save(&project.root).with_context(|| {
            format!(
                "Couldn't save {}",
                ProjectConfig::config_path(&project.root).display()
            )
        })
    }

    /// Applies `events` now and passes them on to the app, which saves the personal
    /// parts to the user's settings (applying them twice changes nothing).
    pub(super) fn publish(&self, events: Vec<Event>) {
        self.send(events.clone());
        let _ = self.events.send(events);
    }

    /// The approval modes `project`'s Autonomy rules grant, by each coordinator's domain
    /// id and name (what the engine's workers carry).
    pub(super) fn granted_modes(&self, project: &str) -> HashMap<String, ApprovalMode> {
        let granted: Vec<(String, Autonomy)> = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.coordinators
                .iter()
                .filter(|c| c.project == project)
                .filter_map(|c| {
                    orchestrator_ui::orchestrator_core::levels::granted(&s.rules, &c.id)
                        .map(|g| (c.id.clone(), g))
                })
                .collect()
        };
        let ix = self.index();
        let mut modes = HashMap::new();
        for (id, g) in granted {
            if let Some((_, domain, name)) = ix.coordinators.get(&id) {
                modes.insert(domain.clone(), mode(g));
                modes.insert(name.clone(), mode(g));
            }
        }
        modes
    }

    /// Hands `project`'s engine, when it's open, the grants its rules make now.
    fn sync_grants(&self, project: &str) {
        let engine = self
            .engines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(project)
            .cloned();
        if let Some(engine) = engine {
            engine.set_granted_modes(self.granted_modes(project));
        }
    }

    pub(super) fn put_rule(&self, rule: Rule) -> anyhow::Result<()> {
        let project = self.project_ref(&rule.project)?;
        let mut rules = self.current_rules(&project.id);
        // A routing rule's old tag, when an edit changes it.
        let old_tag = rules
            .iter()
            .find(|r| r.id == rule.id)
            .and_then(routing_tag)
            .filter(|t| Some(t) != routing_tag(&rule).as_ref());
        match rules.iter_mut().find(|r| r.id == rule.id) {
            Some(slot) => *slot = rule.clone(),
            None => rules.push(rule.clone()),
        }
        if rule.section.storage() == Storage::Team {
            self.save_team_rules(&project, &rules, old_tag)?;
        }
        self.publish(vec![Event::RulesChanged {
            project: project.id.clone(),
            rules,
        }]);
        self.sync_grants(&project.id);
        Ok(())
    }

    pub(super) fn drop_rule(&self, project: &str, id: &str) -> anyhow::Result<()> {
        let project = self.project_ref(project)?;
        let mut rules = self.current_rules(&project.id);
        let Some(gone) = rules
            .iter()
            .position(|r| r.id == id)
            .map(|ix| rules.remove(ix))
        else {
            bail!("No rule {id}.");
        };
        if gone.section.storage() == Storage::Team {
            self.save_team_rules(&project, &rules, routing_tag(&gone))?;
        }
        self.publish(vec![Event::RulesChanged {
            project: project.id.clone(),
            rules,
        }]);
        self.sync_grants(&project.id);
        Ok(())
    }

    pub(super) fn put_policy(&self, policy: ProjectPolicy) -> anyhow::Result<()> {
        let project = self.project_ref(&policy.project)?;
        let before = self
            .snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .policy(&project.id);
        let approval_changed = before.approval != policy.approval
            || before.coordinator_approval != policy.coordinator_approval
            || before.worker_approval != policy.worker_approval;
        if approval_changed {
            let mut cfg = project_config(&project)?;
            cfg.approval_policy = RoleApprovalPolicy {
                project_mode: mode(policy.approval),
                coordinator_mode: policy.coordinator_approval.map(mode),
                worker_mode: policy.worker_approval.map(mode),
            };
            cfg.save(&project.root)?;
        }
        let cap = |p: &ProjectPolicy| {
            p.budgets
                .iter()
                .find(|b| b.scope == project.id)
                .map(|b| (b.cap_usd, b.pause))
        };
        if cap(&before) != cap(&policy) {
            if policy.budgets.iter().any(|b| b.scope != project.id) {
                bail!("Bellona caps spending per project only.");
            }
            let engine = self.engine(&project.id)?;
            let mut stored = engine.store.get_budget_policy("project")?;
            match cap(&policy) {
                Some((usd, pause)) => {
                    stored.limit_usd = Some(usd);
                    stored.auto_pause = pause;
                }
                None => stored.limit_usd = None,
            }
            engine.store.set_budget_policy(&stored)?;
        }
        self.publish(vec![Event::PolicyChanged(Box::new(policy))]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str, section: RuleSection, when: &str, then: &str, enabled: bool) -> Rule {
        Rule {
            id: id.into(),
            project: "p".into(),
            section,
            sentence: format!("{id} sentence"),
            when: when.into(),
            then: then.into(),
            enabled,
            last_fired_at: None,
            fired_this_week: 0,
        }
    }

    #[test]
    fn routing_rules_mirror_the_editor() {
        let mut cfg = config(Path::new("/nonexistent-bellona-test"));
        cfg.routing_rules = vec![
            RoutingRule {
                tag: "auth".into(),
                instruction: "old".into(),
                provider: "claude".into(),
            },
            RoutingRule {
                tag: "web".into(),
                instruction: "keep".into(),
                provider: "codex".into(),
            },
        ];
        cfg.rules = vec![
            to_stored(&rule(
                "a",
                RuleSection::Routing,
                "task.area = auth",
                "agent: gemini",
                true,
            )),
            to_stored(&rule(
                "b",
                RuleSection::Routing,
                "task.area = api",
                "agent: codex",
                false,
            )),
            to_stored(&rule("c", RuleSection::Merge, "", "merge: squash", true)),
        ];
        sync_routing(&mut cfg);
        let tags: Vec<(&str, &str)> = cfg
            .routing_rules
            .iter()
            .map(|r| (r.tag.as_str(), r.provider.as_str()))
            .collect();
        assert_eq!(tags, vec![("web", "codex"), ("auth", "agy")]);

        let project = ProjectRef {
            id: "p".into(),
            ..Default::default()
        };
        let shown = project_rules(&project, Some(&cfg));
        // The editor's three, plus the routing entry none of them owns.
        let ids: Vec<&str> = shown.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c", "routing-web"]);
    }

    #[test]
    fn saving_without_a_config_keeps_the_onboarded_domains() {
        let dir = tempfile::tempdir().unwrap();
        // Discovery would find `web`; the user onboarded the project with `api` instead.
        std::fs::create_dir_all(dir.path().join("web/src")).unwrap();
        std::fs::write(dir.path().join("web/package.json"), "{}").unwrap();
        let api = DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "onboarding".into(),
        };
        let mut project = ProjectRef {
            id: "p".into(),
            root: dir.path().to_path_buf(),
            saved_domains: vec![api.clone()],
            ..Default::default()
        };
        let mut cfg = project_config(&project).unwrap();
        assert_eq!(cfg.domains, vec![api.clone()]);

        // Once the config exists, it wins over what onboarding saved.
        cfg.rules = vec![to_stored(&rule(
            "m",
            RuleSection::Merge,
            "",
            "merge: squash",
            true,
        ))];
        cfg.save(dir.path()).unwrap();
        project.saved_domains.clear();
        let back = project_config(&project).unwrap();
        assert_eq!(back.domains, vec![api]);
        assert_eq!(back.rules.len(), 1);

        // A config that's there but broken is an error, so nothing saves over it.
        let path = ProjectConfig::config_path(dir.path());
        std::fs::write(&path, "{ not json").unwrap();
        assert!(project_config(&project).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");

        // With nothing saved at onboarding, a new config starts from discovery.
        let bare = tempfile::tempdir().unwrap();
        let fresh = ProjectRef {
            root: bare.path().to_path_buf(),
            ..Default::default()
        };
        assert_eq!(
            project_config(&fresh).unwrap().domains,
            discover_workspace_domains(bare.path())
        );
    }

    #[test]
    fn personal_settings_round_trip() {
        let mut settings = OrchestratorProjectSettings::default();
        let rules = vec![
            rule(
                "budget",
                RuleSection::Budgets,
                "spend ≥ $5 a day",
                "action: pause",
                true,
            ),
            rule("merge", RuleSection::Merge, "", "merge: squash", true),
        ];
        apply_personal(
            &mut settings,
            &Event::RulesChanged {
                project: "p".into(),
                rules,
            },
        );
        assert_eq!(settings.rules.len(), 1);
        assert_eq!(settings.rules[0].section, "budgets");

        let policy = ProjectPolicy {
            project: "p".into(),
            max_parallel_workers: 8,
            archive_on_merge: true,
            auto_answer_after_min: Some(30),
            accounts: vec![AccountPin {
                agent: "claude".into(),
                account: Some("a1".into()),
                fallback: Some("a2".into()),
            }],
            on_window_limit: WindowAction::Switch,
            ..Default::default()
        };
        apply_personal(
            &mut settings,
            &Event::PolicyChanged(Box::new(policy.clone())),
        );
        let project = ProjectRef {
            id: "p".into(),
            personal: settings,
            ..Default::default()
        };
        let back = project_policy(&project, None);
        assert_eq!(back.max_parallel_workers, 8);
        assert!(back.archive_on_merge);
        assert_eq!(back.auto_answer_after_min, Some(30));
        assert_eq!(back.accounts, policy.accounts);
        assert_eq!(back.on_window_limit, WindowAction::Switch);
        assert_eq!(project_rules(&project, None).len(), 1);
    }
}
