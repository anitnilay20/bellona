use anyhow::Result;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::path::Path;
use uuid::Uuid;

use crate::hierarchy::{HierarchyBus, HierarchyEvent};
use crate::state::{SandboxDenialRecord, StateStore};

/// Deterministic domain glob boundary gate.
/// Validates changed file paths (from local worktrees or CodeRabbit Cloud patches)
/// against a Coordinator's `domain_glob_scope` plus any active `fs:lease:<path>` grants.
/// A domain glob that starts with `!` takes paths out of the scope (a coordinator's
/// exclusions and protected paths); a lease still lets one in.
pub struct GlobGate {
    allowed: GlobSet,
    excluded: GlobSet,
    leased: GlobSet,
    /// Only exclusions were given: everything else is in scope.
    open: bool,
}

impl GlobGate {
    pub fn new(domain_globs: &[&str], active_leases: &[&str]) -> Result<Self> {
        let (mut allowed, mut excluded, mut leased) = (
            GlobSetBuilder::new(),
            GlobSetBuilder::new(),
            GlobSetBuilder::new(),
        );
        let mut open = true;
        for g in domain_globs {
            match g.strip_prefix('!') {
                Some(rest) => {
                    excluded.add(Glob::new(rest.trim())?);
                }
                None => {
                    open = false;
                    allowed.add(Glob::new(g)?);
                }
            }
        }
        for g in active_leases {
            leased.add(Glob::new(g)?);
        }
        Ok(Self {
            allowed: allowed.build()?,
            excluded: excluded.build()?,
            leased: leased.build()?,
            open,
        })
    }

    /// Whether the gate lets `path` through.
    pub fn allows(&self, path: &str) -> bool {
        self.leased.is_match(path)
            || ((self.open || self.allowed.is_match(path)) && !self.excluded.is_match(path))
    }

    /// Returns any file paths that violate the Coordinator's domain boundary.
    pub fn check_paths<'a>(&self, changed_paths: &'a [String]) -> Vec<&'a str> {
        changed_paths
            .iter()
            .filter(|p| !self.allows(p))
            .map(String::as_str)
            .collect()
    }

    /// Checks `changed_paths`, emits `HierarchyEvent::SandboxDenied`, and records any
    /// violations in `StateStore` so the UI can surface a one-click lease approval (#12).
    pub fn enforce_and_record<'a>(
        &self,
        store: Option<&StateStore>,
        bus: Option<&HierarchyBus>,
        worker_id: &str,
        domain: &str,
        changed_paths: &'a [String],
    ) -> Vec<&'a str> {
        let violations = self.check_paths(changed_paths);
        for &path in &violations {
            let denial_id = format!("denial-{}", Uuid::new_v4());
            let reason = format!("Path `{path}` is outside `{domain}` glob scope");
            if let Some(store) = store {
                let _ = store.record_sandbox_denial(&SandboxDenialRecord {
                    denial_id: denial_id.clone(),
                    worker_id: worker_id.to_string(),
                    domain: domain.to_string(),
                    blocked_path: path.to_string(),
                    reason: reason.clone(),
                    kind: "glob_scope".to_string(),
                    resolved: false,
                });
            }
            if let Some(bus) = bus {
                bus.publish(HierarchyEvent::SandboxDenied {
                    denial_id,
                    worker_id: worker_id.to_string(),
                    domain: domain.to_string(),
                    blocked_path: path.to_string(),
                    reason,
                    kind: "glob_scope".to_string(),
                });
            }
        }
        violations
    }
}

/// Grants a temporary path lease for `path_pattern` and resolves the denial in SQLite (#12).
pub fn grant_temporary_lease(
    store: &StateStore,
    epic_id: &str,
    denial_id: &str,
    worker_id: &str,
    path_pattern: &str,
) -> Result<String> {
    let lease_id = format!("lease-{}", Uuid::new_v4());
    store.record_path_lease(&lease_id, epic_id, path_pattern, worker_id, "granted")?;
    store.resolve_sandbox_denial(denial_id)?;
    Ok(lease_id)
}

/// Generates a macOS Seatbelt (`sandbox-exec -p`) SBPL profile restricting
/// filesystem writes strictly to the assigned Soldier/Worker worktree and temp dirs.
pub fn generate_macos_seatbelt_profile(worktree_path: &Path) -> String {
    let wt = worktree_path.display();
    format!(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write* (subpath \"/\"))\n\
         (allow file-write* (subpath \"{wt}\"))\n\
         (allow file-write* (subpath \"/tmp\"))\n\
         (allow file-write* (subpath \"/private/tmp\"))\n\
         (allow file-write* (subpath \"/private/var/folders\"))\n\
         (deny file-read* (subpath \"/Users\"))\n\
         (allow file-read* (subpath \"{wt}\"))\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_gate_blocks_out_of_scope_unless_leased() {
        let gate = GlobGate::new(&["crates/bellona-core/**"], &[]).unwrap();
        let files = vec![
            "crates/bellona-core/src/worktree.rs".to_string(),
            "Cargo.toml".to_string(),
            "crates/bellona-ui/src/main.rs".to_string(),
        ];
        let violations = gate.check_paths(&files);
        assert_eq!(
            violations,
            vec!["Cargo.toml", "crates/bellona-ui/src/main.rs"]
        );

        let gate_with_lease = GlobGate::new(&["crates/bellona-core/**"], &["Cargo.toml"]).unwrap();
        assert_eq!(
            gate_with_lease.check_paths(&files),
            vec!["crates/bellona-ui/src/main.rs"]
        );
    }

    #[test]
    fn a_bang_glob_takes_paths_out_of_the_scope_unless_leased() {
        let gate = GlobGate::new(
            &["services/payments/**", "!services/payments/migrations/**"],
            &[],
        )
        .unwrap();
        assert!(gate.allows("services/payments/src/charge.rs"));
        assert!(!gate.allows("services/payments/migrations/001.sql"));
        assert!(!gate.allows("web/app.ts"));
        let leased = GlobGate::new(
            &["services/payments/**", "!services/payments/migrations/**"],
            &["services/payments/migrations/002.sql"],
        )
        .unwrap();
        assert!(leased.allows("services/payments/migrations/002.sql"));
        // Only exclusions: everything else is in scope.
        let open = GlobGate::new(&["!secrets/**"], &[]).unwrap();
        assert!(open.allows("src/main.rs"));
        assert!(!open.allows("secrets/key.pem"));
    }

    #[test]
    fn seatbelt_profile_scopes_writes_to_worktree() {
        let prof = generate_macos_seatbelt_profile(Path::new("/repo/.bellona/worktrees/core/w1"));
        assert!(prof.contains("(deny file-write* (subpath \"/\"))"));
        assert!(
            prof.contains("(allow file-write* (subpath \"/repo/.bellona/worktrees/core/w1\"))")
        );
    }
}
