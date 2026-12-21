use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::config_dir::config_root;
use crate::discovery::{DiscoveredDomain, discover_workspace_domains};
use crate::ledger::{NamedSpend, ProjectSpendSummary};
use crate::project_config::ProjectConfig;
use crate::state::{DecisionGateRecord, DependencyContractRecord, StateStore};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedWorkspace {
    pub name: String,
    pub repo_root: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RootOrchestratorConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub linked_workspaces: Vec<LinkedWorkspace>,
    #[serde(default)]
    pub cross_repo_contracts: Vec<DependencyContractRecord>,
}

impl RootOrchestratorConfig {
    pub fn config_path() -> PathBuf {
        config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("root_orchestrator.json")
    }

    pub fn load() -> Self {
        let p = Self::config_path();
        std::fs::read_to_string(&p)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let p = Self::config_path();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn link_workspace(&mut self, name: impl Into<String>, repo_root: impl AsRef<Path>) {
        let root = repo_root.as_ref().to_path_buf();
        if !self.linked_workspaces.iter().any(|w| w.repo_root == root) {
            self.linked_workspaces.push(LinkedWorkspace {
                name: name.into(),
                repo_root: root,
            });
        }
    }

    pub fn unlink_workspace(&mut self, repo_root: &Path) {
        self.linked_workspaces.retain(|w| w.repo_root != repo_root);
    }

    /// Raises or updates a cross-repository `DependencyRequest` / `ContractProposal`
    /// between `repo_a:domain_x` and `repo_b:domain_y` (#20).
    pub fn request_cross_repo_contract(
        &mut self,
        source_repo_domain: impl Into<String>,
        target_repo_domain: impl Into<String>,
        requested_interface: impl Into<String>,
        interface_diff: Option<String>,
    ) -> DependencyContractRecord {
        let status = if interface_diff.is_some() {
            "proposed"
        } else {
            "pending"
        };
        let rec = DependencyContractRecord {
            contract_id: Uuid::new_v4().to_string(),
            source_coordinator: source_repo_domain.into(),
            target_coordinator: target_repo_domain.into(),
            requested_interface: requested_interface.into(),
            interface_diff,
            status: status.into(),
        };
        self.cross_repo_contracts.insert(0, rec.clone());
        rec
    }

    pub fn set_cross_repo_contract_status(&mut self, contract_id: &str, approved: bool) -> bool {
        if let Some(c) = self
            .cross_repo_contracts
            .iter_mut()
            .find(|c| c.contract_id == contract_id)
        {
            c.status = if approved { "approved" } else { "rejected" }.into();
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MultiProjectRollup {
    pub workspaces: Vec<LinkedWorkspace>,
    pub domains: Vec<(String, PathBuf, DiscoveredDomain)>,
    pub active_domains: Vec<String>,
    pub open_gates: Vec<DecisionGateRecord>,
    pub contracts: Vec<DependencyContractRecord>,
    pub spend: ProjectSpendSummary,
}

/// Aggregates `.bellona/project.json` domains, SQLite token/cost ledgers, active statuses,
/// and cross-repo contracts across multiple linked Git repositories (#20).
pub fn load_multi_project_rollup(
    workspaces: &[LinkedWorkspace],
    cross_contracts: &[DependencyContractRecord],
) -> MultiProjectRollup {
    let mut rollup = MultiProjectRollup {
        workspaces: workspaces.to_vec(),
        contracts: cross_contracts.to_vec(),
        ..Default::default()
    };

    let multi = workspaces.len() > 1;
    for ws in workspaces {
        let cfg = ProjectConfig::load(&ws.repo_root).ok();
        let repo_domains = cfg
            .as_ref()
            .map(|c| c.domains.clone())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| discover_workspace_domains(&ws.repo_root));

        for mut d in repo_domains {
            if multi {
                d.name = format!("{} / {}", ws.name, d.name);
            }
            rollup
                .domains
                .push((ws.name.clone(), ws.repo_root.clone(), d));
        }

        let db_path = ws.repo_root.join(".bellona").join("bellona.db");
        if db_path.is_file()
            && let Ok(store) = StateStore::open(&db_path)
        {
            if let Ok(active) = store.list_active_worker_coordinators("epic-cow-worktrees") {
                for a in active {
                    let label = if multi {
                        format!("{} / {a}", ws.name)
                    } else {
                        a
                    };
                    rollup.active_domains.push(label);
                }
            }
            if let Ok(gates) = store.list_open_decision_gates() {
                for mut g in gates {
                    if multi {
                        g.domain = format!("{} / {}", ws.name, g.domain);
                    }
                    rollup.open_gates.push(g);
                }
            }
            if let Ok(cts) = store.list_dependency_contracts() {
                for mut ct in cts {
                    if multi {
                        ct.source_coordinator = format!("{} / {}", ws.name, ct.source_coordinator);
                        ct.target_coordinator = format!("{} / {}", ws.name, ct.target_coordinator);
                    }
                    rollup.contracts.push(ct);
                }
            }
            if let Ok(sp) = store.query_project_spend() {
                rollup.spend.input_tokens += sp.input_tokens;
                rollup.spend.output_tokens += sp.output_tokens;
                rollup.spend.cached_tokens += sp.cached_tokens;
                rollup.spend.tokens_saved += sp.tokens_saved;
                rollup.spend.cost_usd += sp.cost_usd;
                rollup.spend.by_domain.push(NamedSpend {
                    name: ws.name.clone(),
                    total_tokens: sp.input_tokens + sp.output_tokens,
                    cost_usd: sp.cost_usd,
                });
                for p in sp.by_provider {
                    if let Some(existing) = rollup
                        .spend
                        .by_provider
                        .iter_mut()
                        .find(|x| x.name == p.name)
                    {
                        existing.total_tokens += p.total_tokens;
                        existing.cost_usd += p.cost_usd;
                    } else {
                        rollup.spend.by_provider.push(p);
                    }
                }
            }
        }
    }

    rollup
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::RoleApprovalPolicy;
    use crate::project_config::{RoleCapabilityBindings, RoleNames, RoleSvgPaths};

    #[test]
    fn rolls_up_domains_ledgers_and_cross_repo_contracts_across_projects() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        for (dir, dom_name, cost) in [
            (dir_a.path(), "Auth API", 0.45),
            (dir_b.path(), "Web Dashboard", 0.30),
        ] {
            let cfg = ProjectConfig {
                project_path: dir.to_path_buf(),
                initial_provider: "anthropic".into(),
                connected_providers: vec!["anthropic".into()],
                domains: vec![DiscoveredDomain {
                    id: dom_name.to_lowercase(),
                    name: dom_name.into(),
                    glob_scope: "src/**".into(),
                    source: "scan".into(),
                }],
                routing_rules: Vec::new(),
                compression_enabled: true,
                seatbelt_enabled: true,
                cow_worktrees_enabled: true,
                roles: RoleNames::default(),
                custom_svg_paths: RoleSvgPaths::default(),
                approval_policy: RoleApprovalPolicy::default(),
                role_capabilities: RoleCapabilityBindings::default(),
                rules: Vec::new(),
                coordinators: Vec::new(),
            };
            std::fs::create_dir_all(dir.join(".bellona")).unwrap();
            std::fs::write(
                ProjectConfig::config_path(dir),
                serde_json::to_string(&cfg).unwrap(),
            )
            .unwrap();

            let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
            store
                .record_turn_ledger(
                    "epic-cow-worktrees",
                    "t-1",
                    dom_name,
                    "anthropic",
                    "claude-sonnet",
                    10_000,
                    2_000,
                    0,
                    500,
                    cost,
                )
                .unwrap();
        }

        let mut root_cfg = RootOrchestratorConfig::default();
        root_cfg.link_workspace("backend-repo", dir_a.path());
        root_cfg.link_workspace("frontend-repo", dir_b.path());
        let ct = root_cfg.request_cross_repo_contract(
            "frontend-repo / Web Dashboard",
            "backend-repo / Auth API",
            "Add OAuth token refresh endpoint",
            Some("+ POST /v1/oauth/refresh".into()),
        );
        assert_eq!(ct.status, "proposed");

        let rollup =
            load_multi_project_rollup(&root_cfg.linked_workspaces, &root_cfg.cross_repo_contracts);
        assert_eq!(rollup.domains.len(), 2);
        assert_eq!(rollup.domains[0].2.name, "backend-repo / Auth API");
        assert_eq!(rollup.domains[1].2.name, "frontend-repo / Web Dashboard");
        assert!((rollup.spend.cost_usd - 0.75).abs() < 1e-6);
        assert_eq!(rollup.contracts.len(), 1);
    }
}
