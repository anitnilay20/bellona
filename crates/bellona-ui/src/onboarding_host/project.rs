//! A finished setup draft in the app's schema: `.bellona/project.json`
//! (`ProjectConfig`, shared with the team) and the personal `ProjectSettings`.
//!
//! The app names agents by program (`claude`, `codex`, `gemini`…) in routing rules and
//! coordinator specs, so those use the agent's program; personal settings use its uuid.

use std::path::{Path, PathBuf};

use bellona_core::settings::{OrchestratorProjectSettings, ProjectSettings};
use bellona_core::{
    ApprovalMode, CoordinatorSpec, DiscoveredDomain, ProjectConfig, ProjectRule,
    RoleApprovalPolicy, RoleNames, RoleSvgPaths, RoutingRule,
};
use onboarding_core::{
    AgentSpec, Autonomy, Domain, ProjectDraft, ProjectStep, RuleSource, ScanSource, ScanState,
    UnitIcon, UnitTier, launch,
};
use uuid::Uuid;

/// A stable uuid for a setup agent id: the id itself when it is one, else derived from it
/// (setup names new agents `codex`, `codex-2`… before they're saved).
pub fn agent_uuid(id: &str) -> Uuid {
    Uuid::parse_str(id).unwrap_or_else(|_| {
        use std::hash::{Hash, Hasher};
        let mut a = std::collections::hash_map::DefaultHasher::new();
        ("bellona-agent", id).hash(&mut a);
        let mut b = std::collections::hash_map::DefaultHasher::new();
        (id, "bellona-agent-2").hash(&mut b);
        let n = (u128::from(a.finish()) << 64) | u128::from(b.finish());
        // A version-4-shaped uuid so it reads like the others.
        uuid::Builder::from_random_bytes(n.to_be_bytes()).into_uuid()
    })
}

/// How the app names the agent in rules: its program for CLIs, else its name.
pub fn program_of(spec: &AgentSpec) -> String {
    spec.cli
        .as_ref()
        .and_then(|c| {
            Path::new(c.binary.trim())
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| spec.display_name.clone())
}

fn mode(a: Autonomy) -> ApprovalMode {
    match a {
        Autonomy::ReadOnlyPlan => ApprovalMode::ReadOnlyPlan,
        Autonomy::AskOnWrite => ApprovalMode::AskOnWriteShell,
        Autonomy::ScopedAutoApprove => ApprovalMode::ScopedAutoApprove,
        Autonomy::FullAccess => ApprovalMode::FullAccess,
    }
}

fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "domain".into() } else { s }
}

fn rule(id: &str, section: &str, sentence: String, when: String, then: &str) -> ProjectRule {
    ProjectRule {
        id: id.into(),
        section: section.into(),
        sentence,
        when,
        then: then.into(),
        enabled: true,
    }
}

/// `.bellona/project.json` for the draft. An existing config's other fields (MCP role
/// bindings, rules the user wrote) are kept; setup owns the rest.
pub fn config(draft: &ProjectDraft, agents: &[AgentSpec]) -> ProjectConfig {
    let root = draft.key.path.clone();
    let agent = |id: &str| {
        agents
            .iter()
            .find(|a| a.id == id || agent_uuid(&a.id) == agent_uuid(id))
    };
    let program = |id: &str| agent(id).map(program_of).unwrap_or_else(|| id.to_string());
    let existing = ProjectConfig::load_if_present(&root).ok().flatten();
    let allowed: Vec<String> = draft.allowed_agents.iter().map(|a| program(a)).collect();
    let default = draft.default_agent.as_deref().map(program);
    let s = &draft.safety;

    let domains: Vec<DiscoveredDomain> = draft
        .domains
        .iter()
        .map(|d| DiscoveredDomain {
            id: slug(&d.name),
            name: d.name.clone(),
            glob_scope: d.globs.first().cloned().unwrap_or_default(),
            source: "setup".into(),
        })
        .collect();
    let coordinators: Vec<CoordinatorSpec> = draft
        .domains
        .iter()
        .map(|d| {
            let id = slug(&d.name);
            let old = existing.as_ref().and_then(|c| c.coordinator(&id)).cloned();
            CoordinatorSpec {
                id: id.clone(),
                include: d.globs.iter().skip(1).cloned().collect(),
                protected: s.protected_paths.clone(),
                autonomy_cap: d.autonomy_override.map(mode),
                budget_usd: d.cap_override,
                max_workers: d.workers_override,
                ask_before_merge: d.ask_before_merge,
                created_by: "user".into(),
                ..old.unwrap_or_default()
            }
        })
        .collect();

    // Team rules: protected paths and review. Personal ones (budget, limits) go in
    // personal settings.
    let mut rules: Vec<ProjectRule> = existing
        .as_ref()
        .map(|c| {
            c.rules
                .iter()
                .filter(|r| !r.id.starts_with("setup-"))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    for (i, glob) in s.protected_paths.iter().enumerate() {
        rules.push(rule(
            &format!("setup-protected-{i}"),
            "paths",
            format!("Ask before writing `{glob}`"),
            format!("path ~ {glob}"),
            "ask: user",
        ));
    }
    if let Some(reviewer) = s.review_agent.as_deref() {
        let p = program(reviewer);
        rules.push(rule(
            "setup-review",
            "review",
            format!("Every PR is reviewed by {p} before it reaches me"),
            "pr.opened".into(),
            &format!("reviewer: {p}"),
        ));
    }

    let routing_rules: Vec<RoutingRule> = draft
        .rules
        .iter()
        .map(|r| RoutingRule {
            tag: r.when.clone(),
            instruction: r.when.clone(),
            provider: program(&r.agent),
        })
        .collect();

    let name = |tier: UnitTier| {
        draft
            .units
            .iter()
            .find(|u| u.tier == tier)
            .map(|u| u.name.clone())
            .unwrap_or_default()
    };
    let icon = |tier: UnitTier| launch::icon_path(draft, tier).map(|p| root.join(p));

    let base = existing.unwrap_or_else(|| ProjectConfig {
        project_path: root.clone(),
        initial_provider: String::new(),
        connected_providers: Vec::new(),
        domains: Vec::new(),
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
    });
    ProjectConfig {
        project_path: root.clone(),
        initial_provider: default.clone().unwrap_or_default(),
        connected_providers: allowed,
        domains,
        routing_rules,
        compression_enabled: draft.compression,
        seatbelt_enabled: s.sandbox.unwrap_or(false),
        cow_worktrees_enabled: s.worktree_per_worker,
        roles: RoleNames {
            orchestrator: name(UnitTier::Orchestrator),
            coordinator: name(UnitTier::Coordinator),
            worker: name(UnitTier::Worker),
        },
        custom_svg_paths: RoleSvgPaths {
            orchestrator: icon(UnitTier::Orchestrator),
            coordinator: icon(UnitTier::Coordinator),
            worker: icon(UnitTier::Worker),
        },
        approval_policy: RoleApprovalPolicy {
            project_mode: mode(s.autonomy),
            ..base.approval_policy.clone()
        },
        rules,
        coordinators,
        ..base
    }
}

/// The personal settings for a newly launched project.
pub fn settings(draft: &ProjectDraft, config: &ProjectConfig) -> ProjectSettings {
    let s = &draft.safety;
    let mut personal = Vec::new();
    if let Some(cap) = s.daily_cap_usd {
        personal.push(rule(
            "setup-budget",
            "budgets",
            format!("Pause when spend reaches ${cap} a day"),
            format!("spend ≥ ${cap} a day"),
            "action: pause",
        ));
    }
    ProjectSettings {
        id: Uuid::new_v4(),
        name: draft.name.clone(),
        default_agent: draft.default_agent.as_deref().map(agent_uuid),
        available_agents: draft.allowed_agents.iter().map(|a| agent_uuid(a)).collect(),
        project_locations: vec![draft.key.path.clone()],
        plugins: Vec::new(),
        skills: Vec::new(),
        rules: Vec::new(),
        routing_rules: config.routing_rules.clone(),
        compression_enabled: config.compression_enabled,
        seatbelt_enabled: config.seatbelt_enabled,
        cow_worktrees_enabled: config.cow_worktrees_enabled,
        roles: config.roles.clone(),
        custom_svg_paths: config.custom_svg_paths.clone(),
        orchestrator: OrchestratorProjectSettings {
            rules: personal,
            max_parallel_workers: Some(s.max_workers),
            ..Default::default()
        },
    }
}

fn autonomy(m: &ApprovalMode) -> Autonomy {
    match m {
        ApprovalMode::ReadOnlyPlan => Autonomy::ReadOnlyPlan,
        ApprovalMode::AskOnWriteShell => Autonomy::AskOnWrite,
        ApprovalMode::ScopedAutoApprove => Autonomy::ScopedAutoApprove,
        ApprovalMode::FullAccess => Autonomy::FullAccess,
    }
}

/// An existing project as a setup draft on `step`, so setup can edit it in place (the
/// reverse of [`config`] and [`settings`]). Agents named by program map back to the
/// connected agent with that program.
pub fn draft_from(
    root: &Path,
    cfg: &ProjectConfig,
    personal: Option<&ProjectSettings>,
    agents: &[AgentSpec],
    step: ProjectStep,
) -> ProjectDraft {
    let id_of = |prog: &str| {
        agents
            .iter()
            .find(|a| program_of(a) == prog || a.id == prog)
            .map(|a| a.id.clone())
            .unwrap_or_else(|| prog.to_string())
    };
    let id_of_uuid = |u: &Uuid| {
        agents
            .iter()
            .find(|a| agent_uuid(&a.id) == *u)
            .map(|a| a.id.clone())
    };
    let mut d = ProjectDraft::new(root.to_path_buf());
    d.step = step;
    if let Some(p) = personal {
        d.name = p.name.clone();
    }
    d.scan = ScanState::Done {
        source: ScanSource::Manifest,
    };
    d.domains_edited = true;
    d.domains = cfg
        .domains
        .iter()
        .enumerate()
        .map(|(i, dom)| {
            let co = cfg.coordinator(&dom.id);
            let mut globs = vec![dom.glob_scope.clone()];
            if let Some(c) = co {
                globs.extend(c.include.iter().cloned());
            }
            globs.retain(|g| !g.is_empty());
            Domain {
                name: dom.name.clone(),
                globs,
                file_count: 0,
                colour_slot: (i % 8) as u8,
                autonomy_override: co.and_then(|c| c.autonomy_cap.as_ref()).map(autonomy),
                cap_override: co.and_then(|c| c.budget_usd),
                workers_override: co.and_then(|c| c.max_workers),
                ask_before_merge: co.is_some_and(|c| c.ask_before_merge),
            }
        })
        .collect();
    d.allowed_agents = match personal {
        Some(p) if !p.available_agents.is_empty() => {
            p.available_agents.iter().filter_map(id_of_uuid).collect()
        }
        _ => cfg.connected_providers.iter().map(|p| id_of(p)).collect(),
    };
    d.default_agent = personal
        .and_then(|p| p.default_agent.as_ref())
        .and_then(id_of_uuid)
        .or_else(|| (!cfg.initial_provider.is_empty()).then(|| id_of(&cfg.initial_provider)));
    d.rules = cfg
        .routing_rules
        .iter()
        .map(|r| onboarding_core::RoutingRule {
            when: if r.instruction.is_empty() {
                r.tag.clone()
            } else {
                r.instruction.clone()
            },
            agent: id_of(&r.provider),
            source: RuleSource::User,
        })
        .collect();
    let s = &mut d.safety;
    s.sandbox = cfg!(target_os = "macos").then_some(cfg.seatbelt_enabled);
    s.worktree_per_worker = cfg.cow_worktrees_enabled;
    s.autonomy = autonomy(&cfg.approval_policy.project_mode);
    let protected: Vec<String> = cfg
        .rules
        .iter()
        .filter(|r| r.id.starts_with("setup-protected-"))
        .filter_map(|r| r.when.strip_prefix("path ~ ").map(str::to_string))
        .collect();
    if !protected.is_empty() {
        s.protected_paths = protected;
    }
    s.review_agent = cfg
        .rules
        .iter()
        .find(|r| r.id == "setup-review")
        .and_then(|r| r.then.strip_prefix("reviewer: "))
        .map(|p| id_of(p.trim()));
    if let Some(p) = personal {
        if let Some(w) = p.orchestrator.max_parallel_workers {
            s.max_workers = w;
        }
        s.daily_cap_usd = p
            .orchestrator
            .rules
            .iter()
            .find(|r| r.id == "setup-budget")
            .and_then(|r| {
                let digits: String = r
                    .when
                    .chars()
                    .skip_while(|c| !c.is_ascii_digit())
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                digits.parse().ok()
            });
    }
    let names = [
        &cfg.roles.orchestrator,
        &cfg.roles.coordinator,
        &cfg.roles.worker,
    ];
    let icons = [
        &cfg.custom_svg_paths.orchestrator,
        &cfg.custom_svg_paths.coordinator,
        &cfg.custom_svg_paths.worker,
    ];
    for (i, unit) in d.units.iter_mut().enumerate() {
        if !names[i].is_empty() {
            unit.name = names[i].clone();
        }
        if let Some(path) = icons[i].as_ref().filter(|p| p.is_file()) {
            unit.icon = UnitIcon::Uploaded { path: path.clone() };
        }
    }
    d.compression = cfg.compression_enabled;
    d
}

/// The repo files Bellona owns for a project (removed with it). The repo's code is
/// never touched; worktrees only on request.
pub fn owned_paths(root: &Path) -> Vec<PathBuf> {
    let b = root.join(".bellona");
    vec![
        b.join("project.json"),
        b.join("brief.md"),
        b.join("rules"),
        b.join("imported"),
        b.join("icons"),
        // The Command Center's state for the project, and its MCP socket.
        b.join("bellona.db"),
        b.join("bellona.db-shm"),
        b.join("bellona.db-wal"),
        b.join("mcp.sock"),
    ]
}

#[cfg(test)]
mod tests {
    use super::{agent_uuid, config, draft_from, settings};
    use onboarding_core::fixtures;

    #[test]
    fn derived_agent_ids_are_stable_and_real_ones_pass_through() {
        assert_eq!(agent_uuid("codex"), agent_uuid("codex"));
        assert_ne!(agent_uuid("codex"), agent_uuid("claude"));
        let u = uuid::Uuid::new_v4();
        assert_eq!(agent_uuid(&u.to_string()), u);
    }

    #[test]
    fn a_draft_becomes_the_app_schema() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = fixtures::draft();
        d.key.path = dir.path().to_path_buf();
        let agents = fixtures::agents();
        d.allowed_agents = agents.iter().map(|a| a.id.clone()).collect();
        d.default_agent = Some("codex".into());
        d.safety.daily_cap_usd = Some(25);
        d.safety.review_agent = Some("coderabbit".into());
        let c = config(&d, &agents);
        assert_eq!(c.domains.len(), 5);
        assert_eq!(c.coordinators.len(), 5);
        assert_eq!(c.initial_provider, "codex");
        assert!(c.rules.iter().any(|r| r.section == "review"));
        // It loads as the app reads it (written directly: `save` would also add the
        // temp folder to the real project registry).
        let file = dir.path().join(".bellona").join("project.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, serde_json::to_string_pretty(&c).unwrap()).unwrap();
        let back = bellona_core::ProjectConfig::load(dir.path()).unwrap();
        assert_eq!(back.domains, c.domains);
        let s = settings(&d, &c);
        assert_eq!(s.default_agent, Some(agent_uuid("codex")));
        assert_eq!(s.orchestrator.rules[0].section, "budgets");

        // And comes back as a draft to edit.
        let again = draft_from(dir.path(), &back, Some(&s), &agents, d.step);
        assert_eq!(again.domains.len(), 5);
        assert_eq!(again.default_agent.as_deref(), Some("codex"));
        assert_eq!(again.safety.daily_cap_usd, Some(25));
        assert_eq!(again.safety.review_agent.as_deref(), Some("coderabbit"));
        assert_eq!(again.rules.len(), d.rules.len());
    }
}
