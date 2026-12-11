use anyhow::Result;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::path::Path;

/// Deterministic domain glob boundary gate.
/// Validates changed file paths (from local worktrees or CodeRabbit Cloud patches)
/// against a Coordinator's `domain_glob_scope` plus any active `fs:lease:<path>` grants.
pub struct GlobGate {
    allowed: GlobSet,
}

impl GlobGate {
    pub fn new(domain_globs: &[&str], active_leases: &[&str]) -> Result<Self> {
        let mut builder = GlobSetBuilder::new();
        for g in domain_globs.iter().chain(active_leases.iter()) {
            builder.add(Glob::new(g)?);
        }
        Ok(Self {
            allowed: builder.build()?,
        })
    }

    /// Returns any file paths that violate the Coordinator's domain boundary.
    pub fn check_paths<'a>(&self, changed_paths: &'a [String]) -> Vec<&'a str> {
        changed_paths
            .iter()
            .filter(|p| !self.allowed.is_match(p.as_str()))
            .map(String::as_str)
            .collect()
    }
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
        assert_eq!(violations, vec!["Cargo.toml", "crates/bellona-ui/src/main.rs"]);

        let gate_with_lease =
            GlobGate::new(&["crates/bellona-core/**"], &["Cargo.toml"]).unwrap();
        assert_eq!(
            gate_with_lease.check_paths(&files),
            vec!["crates/bellona-ui/src/main.rs"]
        );
    }

    #[test]
    fn seatbelt_profile_scopes_writes_to_worktree() {
        let prof = generate_macos_seatbelt_profile(Path::new("/repo/.bellona/worktrees/core/w1"));
        assert!(prof.contains("(deny file-write* (subpath \"/\"))"));
        assert!(prof.contains("(allow file-write* (subpath \"/repo/.bellona/worktrees/core/w1\"))"));
    }
}
