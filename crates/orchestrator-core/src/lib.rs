//! UI-free orchestration domain model, radial layout, and project snapshot loader.

use std::path::{Path, PathBuf};

use bellona_core::{
    ApprovalDecision, ApprovalMode, BudgetPolicy, CodeRabbitBackend, CompactionRecord,
    CompactionResult, CompactionTurn, CoreEngine, DecisionGateRecord, DependencyContractRecord,
    DiscoveredDomain, FileDiff, HookLogRecord, LinkedWorkspace, MergeCheckResult,
    PreMergeGateReport, ProjectConfig, ProjectSpendSummary, RoleApprovalPolicy, RoleNames,
    RoleSvgPaths, RootOrchestratorConfig, SandboxDenialRecord, SshHostConfig, SshRemoteBackend,
    StateStore, ToolApprovalRecord, UnitSpendSummary, WorkerRecord, WorkerTimelineRecord,
    WorktreeInfo, WorktreeManager, apply_approval_decision, compact_conversation,
    discard_worktree_hunk, discover_workspace_domains, grant_temporary_lease,
    inspect_worktree_diffs, load_multi_project_rollup, run_pre_merge_gate_preview,
    stage_worktree_hunk,
};

pub const WORLD_W: f32 = 1360.0;
pub const WORLD_H: f32 = 820.0;
pub const ROOT_X: f32 = 680.0;
pub const ROOT_Y: f32 = 440.0;

#[derive(Clone, Debug)]
pub struct CoordinatorNode {
    pub name: String,
    pub paths: Vec<String>,
    pub x: f32,
    pub y: f32,
    pub repo_cwd: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ProjectSnapshot {
    pub project_name: String,
    pub project_cwd: Option<PathBuf>,
    pub role_names: RoleNames,
    pub custom_svg_paths: RoleSvgPaths,
    pub approval_policy: RoleApprovalPolicy,
    pub coordinators: Vec<CoordinatorNode>,
    pub worktrees: Vec<WorktreeInfo>,
    pub contracts: Vec<DependencyContractRecord>,
    pub sandbox_denials: Vec<SandboxDenialRecord>,
    pub decision_gates: Vec<DecisionGateRecord>,
    pub tool_approvals: Vec<ToolApprovalRecord>,
    pub workers: Vec<WorkerRecord>,
    pub hook_logs: Vec<HookLogRecord>,
    pub compactions: Vec<CompactionRecord>,
    pub spend: ProjectSpendSummary,
    pub budget: BudgetPolicy,
    pub active_domains: Vec<String>,
    pub multi_project_enabled: bool,
    pub linked_workspaces: Vec<LinkedWorkspace>,
}

impl ProjectSnapshot {
    pub fn empty() -> Self {
        Self {
            project_name: "No Project".into(),
            project_cwd: None,
            role_names: RoleNames::default(),
            custom_svg_paths: RoleSvgPaths::default(),
            approval_policy: RoleApprovalPolicy::default(),
            coordinators: Vec::new(),
            worktrees: Vec::new(),
            contracts: Vec::new(),
            sandbox_denials: Vec::new(),
            decision_gates: Vec::new(),
            tool_approvals: Vec::new(),
            workers: Vec::new(),
            hook_logs: Vec::new(),
            compactions: Vec::new(),
            spend: ProjectSpendSummary::default(),
            budget: BudgetPolicy::default(),
            active_domains: Vec::new(),
            multi_project_enabled: false,
            linked_workspaces: Vec::new(),
        }
    }

    pub fn load(project_name: impl Into<String>, project_cwd: Option<&Path>) -> Self {
        Self::load_with_domains(project_name, project_cwd, &[])
    }

    pub fn load_with_domains(
        project_name: impl Into<String>,
        project_cwd: Option<&Path>,
        saved_domains: &[DiscoveredDomain],
    ) -> Self {
        let proj_name_str = project_name.into();
        let root_cfg = RootOrchestratorConfig::load();
        if root_cfg.enabled && root_cfg.linked_workspaces.len() > 1 {
            return Self::from_multi_root(&proj_name_str, project_cwd, &root_cfg);
        }

        let Some(cwd) = project_cwd else {
            return Self::empty();
        };
        let config = ProjectConfig::load(cwd).ok();
        let domains: Vec<DiscoveredDomain> = config
            .as_ref()
            .map(|c| c.domains.clone())
            .filter(|d| !d.is_empty())
            .or_else(|| (!saved_domains.is_empty()).then(|| saved_domains.to_vec()))
            .unwrap_or_else(|| discover_workspace_domains(cwd));
        let role_names = config.as_ref().map(|c| c.roles.clone()).unwrap_or_default();
        let custom_svg_paths = config
            .as_ref()
            .map(|c| c.custom_svg_paths.clone())
            .unwrap_or_default();
        let approval_policy = config
            .as_ref()
            .map(|c| c.approval_policy.clone())
            .unwrap_or_default();
        let total = domains.len();
        let coordinators: Vec<CoordinatorNode> = domains
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                let (x, y) = cluster_coords(i, total);
                CoordinatorNode {
                    name: d.name,
                    paths: vec![d.glob_scope],
                    x,
                    y,
                    repo_cwd: Some(cwd.to_path_buf()),
                }
            })
            .collect();

        let worktrees = WorktreeManager::new(cwd)
            .list_worktrees()
            .unwrap_or_default();
        let db_path = cwd.join(".bellona").join("bellona.db");
        let mut contracts = Vec::new();
        let mut sandbox_denials = Vec::new();
        let mut decision_gates = Vec::new();
        let mut tool_approvals = Vec::new();
        let mut workers = Vec::new();
        let mut hook_logs = Vec::new();
        let mut compactions = Vec::new();
        let mut spend = ProjectSpendSummary::default();
        let mut budget = BudgetPolicy::default();
        let mut active_domains = Vec::new();

        if db_path.is_file()
            && let Ok(store) = StateStore::open(&db_path)
        {
            active_domains = store
                .list_active_worker_coordinators("epic-cow-worktrees")
                .unwrap_or_default();
            contracts = store.list_dependency_contracts().unwrap_or_default();
            sandbox_denials = store.list_open_sandbox_denials().unwrap_or_default();
            decision_gates = store.list_open_decision_gates().unwrap_or_default();
            tool_approvals = store.list_pending_tool_approvals().unwrap_or_default();
            workers = store.list_workers().unwrap_or_default();
            hook_logs = store.list_hook_logs(None).unwrap_or_default();
            spend = store.query_project_spend().unwrap_or_default();
            budget = store.get_budget_policy("project").unwrap_or_default();
            for c in &coordinators {
                if let Ok(mut list) = store.list_compactions(&c.name) {
                    compactions.append(&mut list);
                }
            }
        }

        Self {
            project_name: proj_name_str,
            project_cwd: Some(cwd.to_path_buf()),
            role_names,
            custom_svg_paths,
            approval_policy,
            coordinators,
            worktrees,
            contracts,
            sandbox_denials,
            decision_gates,
            tool_approvals,
            workers,
            hook_logs,
            compactions,
            spend,
            budget,
            active_domains,
            multi_project_enabled: root_cfg.enabled,
            linked_workspaces: root_cfg.linked_workspaces,
        }
    }

    fn from_multi_root(
        fallback_name: &str,
        primary_cwd: Option<&Path>,
        root_cfg: &RootOrchestratorConfig,
    ) -> Self {
        let rollup =
            load_multi_project_rollup(&root_cfg.linked_workspaces, &root_cfg.cross_repo_contracts);
        let total = rollup.domains.len();
        let coordinators = rollup
            .domains
            .into_iter()
            .enumerate()
            .map(|(i, (_ws_name, ws_root, d))| {
                let (x, y) = cluster_coords(i, total);
                CoordinatorNode {
                    name: d.name,
                    paths: vec![d.glob_scope],
                    x,
                    y,
                    repo_cwd: Some(ws_root),
                }
            })
            .collect();

        let mut worktrees = Vec::new();
        for ws in &root_cfg.linked_workspaces {
            if let Ok(mut wts) = WorktreeManager::new(&ws.repo_root).list_worktrees() {
                worktrees.append(&mut wts);
            }
        }

        Self {
            project_name: format!(
                "Root ({} repos · {})",
                root_cfg.linked_workspaces.len(),
                fallback_name
            ),
            project_cwd: primary_cwd.map(PathBuf::from).or_else(|| {
                root_cfg
                    .linked_workspaces
                    .first()
                    .map(|w| w.repo_root.clone())
            }),
            role_names: RoleNames::default(),
            custom_svg_paths: RoleSvgPaths::default(),
            approval_policy: RoleApprovalPolicy::default(),
            coordinators,
            worktrees,
            contracts: rollup.contracts,
            sandbox_denials: Vec::new(),
            decision_gates: rollup.open_gates,
            tool_approvals: Vec::new(),
            workers: Vec::new(),
            hook_logs: Vec::new(),
            compactions: Vec::new(),
            spend: rollup.spend,
            budget: BudgetPolicy::default(),
            active_domains: rollup.active_domains,
            multi_project_enabled: true,
            linked_workspaces: root_cfg.linked_workspaces.clone(),
        }
    }
}

pub fn create_domain_worktree(cwd: &Path, domain: &str) -> std::result::Result<PathBuf, String> {
    let safe: String = domain
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    WorktreeManager::new(cwd)
        .create_worktree(&safe, uuid::Uuid::new_v4(), "HEAD")
        .map_err(|e| e.to_string())
}

pub fn rebase_domain_worktree(cwd: &Path, wt_path: &Path) -> std::result::Result<(), String> {
    WorktreeManager::new(cwd)
        .rebase_worktree(wt_path, "HEAD")
        .map_err(|e| e.to_string())
}

pub fn merge_domain_worktree(
    cwd: &Path,
    branch: &str,
) -> std::result::Result<MergeCheckResult, String> {
    let head_branch = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "main".to_string());
    WorktreeManager::new(cwd)
        .merge_branch_into_target(branch, &head_branch)
        .map_err(|e| e.to_string())
}

pub fn cleanup_domain_worktree(
    cwd: &Path,
    wt_path: &Path,
    branch: &str,
) -> std::result::Result<(), String> {
    if let Some(wt_str) = wt_path.to_str() {
        let _ = std::process::Command::new("git")
            .current_dir(cwd)
            .args(["worktree", "remove", "--force", wt_str])
            .output();
    }
    let _ = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["branch", "-D", branch])
        .output();
    Ok(())
}

pub fn set_contract_approval(
    cwd: &Path,
    contract_id: &str,
    approved: bool,
) -> std::result::Result<(), String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    let status = if approved { "approved" } else { "rejected" };
    store
        .set_dependency_contract_status(contract_id, status, None)
        .map_err(|e| e.to_string())
}

pub fn approve_temp_lease(
    cwd: &Path,
    denial_id: &str,
    worker_id: &str,
    path_pattern: &str,
) -> std::result::Result<String, String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    grant_temporary_lease(
        &store,
        "epic-cow-worktrees",
        denial_id,
        worker_id,
        path_pattern,
    )
    .map_err(|e| e.to_string())
}

/// Queries live per-unit token & USD cost totals for a Coordinator/Worker (#5).
pub fn query_unit_ledger(cwd: &Path, unit_or_domain: &str) -> UnitSpendSummary {
    StateStore::open(cwd.join(".bellona").join("bellona.db"))
        .ok()
        .and_then(|s| s.query_unit_spend(unit_or_domain).ok())
        .unwrap_or_default()
}

/// Updates the project spend cap and auto-pause guardrail (#5).
pub fn update_budget_cap(
    cwd: &Path,
    limit_usd: Option<f64>,
    auto_pause: bool,
) -> std::result::Result<(), String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    store
        .set_budget_policy(&BudgetPolicy {
            scope_id: "project".into(),
            limit_usd,
            warn_ratio: 0.80,
            auto_pause,
        })
        .map_err(|e| e.to_string())
}

/// Triggers manual `/compact` context compaction for a Worker/Coordinator (#1).
pub fn compact_domain_context(
    cwd: &Path,
    domain: &str,
    worktree_path: Option<&Path>,
) -> std::result::Result<CompactionResult, String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    let timeline = store.list_worker_timeline(domain).unwrap_or_default();
    let turns: Vec<CompactionTurn> = if timeline.is_empty() {
        vec![CompactionTurn {
            role: "system".into(),
            content: format!("Coordinator session `{domain}` context checkpoint"),
            tool_name: None,
            file_paths: Vec::new(),
        }]
    } else {
        timeline
            .into_iter()
            .rev()
            .map(|t| CompactionTurn {
                role: t.kind.clone(),
                content: t.message,
                tool_name: (t.kind == "output").then(|| t.backend.clone()),
                file_paths: Vec::new(),
            })
            .collect()
    };
    let active_diffs = worktree_path
        .and_then(|wt| WorktreeManager::new(cwd).changed_files(wt).ok())
        .unwrap_or_default();

    let res = compact_conversation(&turns, &active_diffs, 2);
    let _ = store.record_compaction(&CompactionRecord {
        compaction_id: uuid::Uuid::new_v4().to_string(),
        unit_id: domain.to_string(),
        domain: domain.to_string(),
        tokens_before: res.tokens_before,
        tokens_after: res.tokens_after,
        tokens_saved: res.tokens_saved,
        summary_markdown: res.summary_markdown.clone(),
        preserved_files: res.preserved_paths.clone(),
    });
    if res.tokens_saved > 0 {
        let _ = store.record_turn_ledger(
            "epic-cow-worktrees",
            domain,
            domain,
            "compactor",
            "compaction",
            0,
            0,
            0,
            res.tokens_saved,
            0.0,
        );
    }
    Ok(res)
}

/// Answers a paused `DecisionGate` and resumes the Worker (#7).
pub fn answer_decision_gate(
    cwd: &Path,
    gate_id: &str,
    answer: &str,
) -> std::result::Result<String, String> {
    let engine = CoreEngine::open_workspace(cwd).map_err(|e| e.to_string())?;
    let gate = engine
        .reply_decision_gate(gate_id, answer, "user")
        .map_err(|e| e.to_string())?;
    if let Some(g) = gate {
        // If this worker is a CodeRabbit Cloud task, deliver the answer via `coderabbit code resume`
        if let Ok(workers) = engine.store.list_workers()
            && let Some(w) = workers.iter().find(|w| w.task_id == g.task_id)
            && w.backend.contains("CodeRabbit")
        {
            let _ = CodeRabbitBackend::resume_with_answer_sync(
                Path::new(&w.worktree_path),
                &w.task_id,
                answer,
            );
        }
        Ok(format!("Delivered reply to {} and resumed", g.domain))
    } else {
        Err("Decision gate not found".into())
    }
}

/// Resolves an inline Worker tool approval card (`AllowOnce`, `AllowForSession`, `Deny`) (#11).
pub fn resolve_worker_tool_approval(
    cwd: &Path,
    approval_id: &str,
    task_id: &str,
    decision: ApprovalDecision,
) -> std::result::Result<(), String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    apply_approval_decision(&store, approval_id, decision).map_err(|e| e.to_string())?;
    let new_status = match decision {
        ApprovalDecision::Deny => "waiting_approval",
        ApprovalDecision::AllowOnce | ApprovalDecision::AllowForSession => "running",
    };
    let _ = store.update_worker_status(task_id, new_status, false);
    Ok(())
}

/// Sets the project's default approval mode (#11).
pub fn update_project_approval_mode(
    cwd: &Path,
    mode: ApprovalMode,
) -> std::result::Result<(), String> {
    let mut cfg = ProjectConfig::load(cwd).unwrap_or_else(|_| ProjectConfig {
        project_path: cwd.to_path_buf(),
        initial_provider: "anthropic".into(),
        connected_providers: vec!["anthropic".into()],
        domains: discover_workspace_domains(cwd),
        routing_rules: Vec::new(),
        compression_enabled: true,
        seatbelt_enabled: true,
        cow_worktrees_enabled: true,
        roles: RoleNames::default(),
        custom_svg_paths: RoleSvgPaths::default(),
        approval_policy: RoleApprovalPolicy::default(),
        role_capabilities: Default::default(),
    });
    cfg.approval_policy.project_mode = mode;
    cfg.save(cwd).map_err(|e| e.to_string())
}

/// Lists worker timeline events for a domain or worker (#10).
pub fn load_domain_timeline(cwd: &Path, domain: &str) -> Vec<WorkerTimelineRecord> {
    StateStore::open(cwd.join(".bellona").join("bellona.db"))
        .ok()
        .and_then(|s| s.list_worker_timeline(domain).ok())
        .unwrap_or_default()
}

/// Records a dispatched remote SSH or CodeRabbit Cloud worker on the 2.5D Command Map
/// and starts its execution in an isolated worktree (#10).
pub fn register_dispatched_worker(
    cwd: &Path,
    domain: &str,
    backend_kind: &str,
    ssh_host: Option<&str>,
    prompt: &str,
) -> std::result::Result<String, String> {
    let wt_path = create_domain_worktree(cwd, domain)?;
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    let task_id = uuid::Uuid::new_v4().to_string();
    let backend_label = match (backend_kind, ssh_host) {
        ("ssh", Some(h)) => format!("SshRemote ({h})"),
        ("coderabbit", _) => "CodeRabbitCloud".into(),
        _ => "LocalCli".into(),
    };
    store
        .upsert_worker(&WorkerRecord {
            task_id: task_id.clone(),
            epic_id: "epic-cow-worktrees".into(),
            coordinator_id: domain.to_string(),
            code: format!("w-{}", &task_id[..6]),
            title: prompt.chars().take(72).collect(),
            backend: backend_label.clone(),
            model: "default".into(),
            worktree_path: wt_path.display().to_string(),
            status: "running".into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        })
        .map_err(|e| e.to_string())?;
    let _ = store.append_worker_timeline(&WorkerTimelineRecord {
        task_id: task_id.clone(),
        domain: domain.to_string(),
        backend: backend_label.clone(),
        kind: "dispatched".into(),
        message: format!("Dispatched `{prompt}` via {backend_label}"),
    });
    Ok(format!(
        "Dispatched {backend_label} worker in {}",
        wt_path.display()
    ))
}

pub fn fetch_remote_or_cloud_patch(
    wt_path: &Path,
    ssh_host: Option<&str>,
    external_id: Option<&str>,
) -> std::result::Result<String, String> {
    if let Some(dest) = ssh_host {
        let ssh = SshRemoteBackend::new(SshHostConfig::new(dest, "."));
        let patch = ssh.fetch_remote_patch_sync().map_err(|e| e.to_string())?;
        SshRemoteBackend::apply_patch_to_worktree(wt_path, &patch).map_err(|e| e.to_string())?;
        Ok(format!(
            "Fetched and applied SSH patch ({} bytes)",
            patch.len()
        ))
    } else {
        let patch = CodeRabbitBackend::fetch_cloud_patch_sync(wt_path, external_id)
            .map_err(|e| e.to_string())?;
        Ok(format!(
            "Fetched cloud/worktree patch ({} bytes)",
            patch.len()
        ))
    }
}

pub fn deliver_worker_changes(wt_path: &Path, branch: &str) -> std::result::Result<String, String> {
    CodeRabbitBackend::deliver_branch_sync(wt_path, branch).map_err(|e| e.to_string())
}

/// Diff review & hunk operations (#13).
pub fn inspect_diffs_for_worktree(wt_path: &Path) -> Vec<FileDiff> {
    inspect_worktree_diffs(wt_path).unwrap_or_default()
}

pub fn stage_hunk_in_worktree(wt_path: &Path, patch: &str) -> std::result::Result<(), String> {
    stage_worktree_hunk(wt_path, patch).map_err(|e| e.to_string())
}

pub fn discard_hunk_in_worktree(wt_path: &Path, patch: &str) -> std::result::Result<(), String> {
    discard_worktree_hunk(wt_path, patch).map_err(|e| e.to_string())
}

pub fn preview_worktree_merge_gate(
    cwd: &Path,
    domain: &str,
    wt_path: &Path,
    source_branch: &str,
    run_coderabbit: bool,
) -> std::result::Result<PreMergeGateReport, String> {
    let head_branch = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "main".to_string());
    let store = StateStore::open(cwd.join(".bellona").join("bellona.db")).ok();
    run_pre_merge_gate_preview(
        cwd,
        store.as_ref(),
        domain,
        wt_path,
        source_branch,
        &head_branch,
        run_coderabbit,
    )
    .map_err(|e| e.to_string())
}

/// Multi-Project Root Orchestrator management (#20).
pub fn toggle_multi_project_root(
    enabled: bool,
    primary: Option<(&str, &Path)>,
) -> std::result::Result<(), String> {
    let mut cfg = RootOrchestratorConfig::load();
    cfg.enabled = enabled;
    if let Some((name, path)) = primary {
        cfg.link_workspace(name, path);
    }
    cfg.save().map_err(|e| e.to_string())
}

pub fn toggle_workspace_in_root(name: &str, path: &Path) -> std::result::Result<bool, String> {
    let mut cfg = RootOrchestratorConfig::load();
    let exists = cfg.linked_workspaces.iter().any(|w| w.repo_root == path);
    if exists {
        cfg.unlink_workspace(path);
    } else {
        cfg.link_workspace(name, path);
        if cfg.linked_workspaces.len() > 1 {
            cfg.enabled = true;
        }
    }
    cfg.save().map_err(|e| e.to_string())?;
    Ok(!exists)
}

pub fn create_cross_repo_contract(
    src: &str,
    dst: &str,
    interface_req: &str,
) -> std::result::Result<(), String> {
    let mut cfg = RootOrchestratorConfig::load();
    cfg.request_cross_repo_contract(src, dst, interface_req, None);
    cfg.save().map_err(|e| e.to_string())
}

pub fn resolve_any_contract(
    cwd: &Path,
    contract_id: &str,
    approved: bool,
) -> std::result::Result<(), String> {
    let mut root_cfg = RootOrchestratorConfig::load();
    if root_cfg.set_cross_repo_contract_status(contract_id, approved) {
        return root_cfg.save().map_err(|e| e.to_string());
    }
    set_contract_approval(cwd, contract_id, approved)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactKind {
    Markdown,
    Mermaid,
    Html,
}

impl ArtifactKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Mermaid => "Mermaid",
            Self::Html => "HTML",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ArtifactItem {
    pub title: String,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub kind: ArtifactKind,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MermaidGraph {
    pub diagram_type: String,
    pub nodes: Vec<String>,
    pub edges: Vec<MermaidEdge>,
}

/// Discovers markdown, Mermaid, and HTML artifacts in `.bellona/artifacts/` and key root docs.
pub fn discover_project_artifacts(cwd: &Path) -> Vec<ArtifactItem> {
    let mut items = Vec::new();
    let artifacts_dir = cwd.join(".bellona").join("artifacts");
    if artifacts_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(&artifacts_dir)
    {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        for path in paths.into_iter().take(24) {
            if let Some(item) = read_artifact_file(cwd, &path) {
                items.push(item);
            }
        }
    }

    for doc in ["ROADMAP.md", "DESIGN.md", "README.md", "AGENTS.md"] {
        let path = cwd.join(doc);
        if path.is_file()
            && let Some(item) = read_artifact_file(cwd, &path)
        {
            items.push(item);
        }
    }
    items
}

/// Persists a structured worker/orchestrator artifact under `.bellona/artifacts/`.
pub fn write_artifact(cwd: &Path, filename: &str, content: &str) -> std::io::Result<PathBuf> {
    let dir = cwd.join(".bellona").join("artifacts");
    std::fs::create_dir_all(&dir)?;
    let safe_name: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(safe_name);
    std::fs::write(&path, content)?;
    Ok(path)
}

fn read_artifact_file(cwd: &Path, path: &Path) -> Option<ArtifactItem> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let kind = match ext.as_str() {
        "md" | "markdown" => ArtifactKind::Markdown,
        "mmd" | "mermaid" => ArtifactKind::Mermaid,
        "html" | "htm" => ArtifactKind::Html,
        _ => return None,
    };
    let content = std::fs::read_to_string(path).ok()?;
    let rel_path = path.strip_prefix(cwd).unwrap_or(path).display().to_string();
    let title = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact")
        .to_string();
    Some(ArtifactItem {
        title,
        rel_path,
        abs_path: path.to_path_buf(),
        kind,
        content,
    })
}

/// Extracts fenced ```` ```mermaid ```` blocks from markdown content.
pub fn extract_mermaid_blocks(markdown: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut in_block = false;
    let mut current = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !in_block {
            if trimmed.starts_with("```mermaid") {
                in_block = true;
                current.clear();
            }
        } else if trimmed.starts_with("```") {
            in_block = false;
            let joined = current.join("\n");
            if !joined.trim().is_empty() {
                blocks.push(joined);
            }
        } else {
            current.push(line);
        }
    }
    blocks
}

/// Parses common Mermaid flowchart/graph/sequence edges for native GPUI preview.
pub fn parse_mermaid_graph(source: &str) -> MermaidGraph {
    let mut graph = MermaidGraph::default();
    let mut push_node = |n: String| {
        if !n.is_empty() && !graph.nodes.contains(&n) {
            graph.nodes.push(n);
        }
    };

    for (ix, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if ix == 0
            || line.starts_with("flowchart")
            || line.starts_with("graph")
            || line.starts_with("sequenceDiagram")
            || line.starts_with("stateDiagram")
        {
            if graph.diagram_type.is_empty() {
                graph.diagram_type = line.to_string();
            }
            continue;
        }
        let mut matched = false;
        for arrow in ["-->", "->>", "-.->", "==>", "->"] {
            if let Some((lhs, rhs)) = line.split_once(arrow) {
                let (label, target_raw) = if let Some(rest) = rhs.trim().strip_prefix('|')
                    && let Some((lbl, tgt)) = rest.split_once('|')
                {
                    (Some(lbl.trim().to_string()), tgt)
                } else {
                    (None, rhs)
                };
                let from = clean_mermaid_node(lhs);
                let to = clean_mermaid_node(target_raw);
                if !from.is_empty() && !to.is_empty() {
                    push_node(from.clone());
                    push_node(to.clone());
                    graph.edges.push(MermaidEdge { from, to, label });
                }
                matched = true;
                break;
            }
        }
        if !matched
            && !line.contains('{')
            && !line.contains('}')
            && !line.starts_with("subgraph")
            && line != "end"
        {
            let node = clean_mermaid_node(line);
            if !node.is_empty() {
                push_node(node);
            }
        }
    }
    graph
}

fn clean_mermaid_node(raw: &str) -> String {
    let s = raw.trim().trim_end_matches(';').trim();
    if let Some((_, inner)) = s.split_once('[') {
        return inner
            .trim_end_matches(']')
            .trim_matches('"')
            .trim()
            .to_string();
    }
    if let Some((_, inner)) = s.split_once('(') {
        return inner
            .trim_end_matches(')')
            .trim_matches('"')
            .trim()
            .to_string();
    }
    s.trim_matches('"').trim().to_string()
}

/// Computes concentric radial orbit coordinates around `(ROOT_X, ROOT_Y)`.
pub fn cluster_coords(idx: usize, total: usize) -> (f32, f32) {
    let mut ring = 0usize;
    let mut start = 0usize;
    loop {
        let cap = 8 + ring * 8;
        if idx < start + cap {
            let in_ring = idx - start;
            let count_in_ring = (total - start).min(cap).max(1);
            let angle = (in_ring as f32 / count_in_ring as f32) * std::f32::consts::TAU
                - std::f32::consts::FRAC_PI_2
                + (ring as f32) * 0.22;
            let base_r = 250.0 + (ring as f32) * 185.0;
            let x = ROOT_X + angle.cos() * base_r * 1.28;
            let y = ROOT_Y + angle.sin() * base_r * 0.86;
            return (x, y);
        }
        start += cap;
        ring += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_snapshot_has_no_coordinators() {
        let snap = ProjectSnapshot::empty();
        assert!(snap.project_cwd.is_none());
        assert!(snap.coordinators.is_empty());
    }

    #[test]
    fn command_map_uses_saved_scan_before_manifest_discovery() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(root.join("src")).unwrap();
        let domains = [DiscoveredDomain {
            id: "weather".into(),
            name: "Weather CLI".into(),
            glob_scope: "tools/weather/**".into(),
            source: "ai:rovo".into(),
        }];
        let saved = ProjectSnapshot::load_with_domains("test", Some(&root), &domains);
        let fallback = ProjectSnapshot::load("test", Some(&root));
        std::fs::remove_dir(root.join("src")).unwrap();
        std::fs::remove_dir(root).unwrap();
        assert_eq!(saved.coordinators.len(), 1);
        assert_eq!(saved.coordinators[0].name, "Weather CLI");
        assert_eq!(saved.coordinators[0].paths, ["tools/weather/**"]);
        assert!(fallback.coordinators.iter().any(|c| c.paths == ["src/**"]));
    }

    #[test]
    fn radial_coords_place_clusters_around_root() {
        let (x0, y0) = cluster_coords(0, 4);
        assert!((x0 - ROOT_X).abs() < 1.0);
        assert!(y0 < ROOT_Y);
    }

    #[test]
    fn extracts_and_parses_mermaid_graph() {
        let md =
            "# Plan\n```mermaid\nflowchart TD\n  A[Orchestrator] -->|assigns| B[Worker]\n```\n";
        let blocks = extract_mermaid_blocks(md);
        assert_eq!(blocks.len(), 1);
        let graph = parse_mermaid_graph(&blocks[0]);
        assert_eq!(graph.diagram_type, "flowchart TD");
        assert_eq!(graph.nodes, vec!["Orchestrator", "Worker"]);
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].label.as_deref(), Some("assigns"));
    }

    #[test]
    fn writes_and_discovers_artifacts() {
        let dir = std::env::temp_dir().join(format!("orch-artifacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_artifact(&dir, "report.md", "# Report\nOk").unwrap();
        assert!(path.is_file());
        let found = discover_project_artifacts(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "report.md");
        assert_eq!(found[0].kind, ArtifactKind::Markdown);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
