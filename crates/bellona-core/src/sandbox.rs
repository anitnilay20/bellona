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
                    // What a coordinator owns: `*` stays in one folder (`*` is the files
                    // at the top, not every file), `**` crosses folders. Exclusions and
                    // protected paths keep the wider meaning: they only take more out.
                    allowed.add(
                        globset::GlobBuilder::new(g)
                            .literal_separator(true)
                            .build()?,
                    );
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

/// A macOS Seatbelt profile (`sandbox-exec -p`) that lets a program do anything except
/// write to the `protected` globs inside `worktree` (matched like [`GlobGate`]: `*`
/// crosses folders). For agents that can't ask before they act: their edits and shell
/// commands alike fail on a protected path. `None` when nothing is protected.
pub fn protected_paths_profile(worktree: &Path, protected: &[String]) -> Option<String> {
    let globs: Vec<&str> = protected
        .iter()
        .map(|g| g.trim().trim_start_matches("./").trim_end_matches('/'))
        .filter(|g| !g.is_empty())
        .collect();
    if globs.is_empty() {
        return None;
    }
    // Seatbelt sees resolved paths (/private/var/…), so deny under both spellings.
    let mut roots = vec![worktree.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(worktree)
        && real != worktree
    {
        roots.push(real);
    }
    let mut profile = String::from("(version 1)\n(allow default)\n");
    for root in &roots {
        let root = root.display().to_string();
        let root = root.trim_end_matches('/');
        for glob in &globs {
            if !glob.contains(['*', '?', '[', '{']) {
                profile.push_str(&format!(
                    "(deny file-write* (subpath \"{}\"))\n",
                    sbpl_string(&format!("{root}/{glob}"))
                ));
            } else {
                profile.push_str(&format!(
                    "(deny file-write* (regex #\"^{}/{}(/.*)?$\"))\n",
                    regex_escape(root),
                    glob_regex(glob)
                ));
            }
        }
    }
    Some(profile)
}

fn sbpl_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn regex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if ".^$|()[]{}*+?\\\"".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A glob as the regex Seatbelt matches, with globset's default meaning.
fn glob_regex(glob: &str) -> String {
    let mut out = String::new();
    let mut chars = glob.chars().peekable();
    let mut in_class = false;
    let mut in_alt = false;
    while let Some(c) = chars.next() {
        match c {
            _ if in_class => {
                if c == ']' {
                    in_class = false;
                }
                if c == '"' || c == '\\' {
                    out.push('\\');
                }
                out.push(c);
            }
            '*' => {
                while chars.peek() == Some(&'*') {
                    chars.next();
                }
                out.push_str(".*");
            }
            '?' => out.push('.'),
            '[' => {
                in_class = true;
                out.push('[');
                if chars.peek() == Some(&'!') {
                    chars.next();
                    out.push('^');
                }
            }
            '{' => {
                in_alt = true;
                out.push('(');
            }
            '}' if in_alt => {
                in_alt = false;
                out.push(')');
            }
            ',' if in_alt => out.push('|'),
            other => out.push_str(&regex_escape(&other.to_string())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_star_in_scope_is_the_files_at_the_top_not_every_file() {
        let gate = GlobGate::new(&["packages/common/**", ".*", "*", "!**/.env*"], &[]).unwrap();
        assert!(gate.allows("README.md"));
        assert!(gate.allows(".prettierrc"));
        assert!(gate.allows("packages/common/src/a.ts"));
        assert!(!gate.allows("scripts/sso/setup.sh"));
        assert!(!gate.allows("apps/web/src/index.ts"));
        assert!(!gate.allows("packages/common/.env.local"));
        let wide = GlobGate::new(&["packages/ast-grep-*/**"], &[]).unwrap();
        assert!(wide.allows("packages/ast-grep-core/src/lib.rs"));
        assert!(!wide.allows("packages/ast/x/grep-core/lib.rs"));
    }

    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn under_the_profile_a_program_cant_write_protected_files() {
        use std::process::Command;
        let sandboxed = |profile: &str, script: &str| {
            Command::new("/usr/bin/sandbox-exec")
                .args(["-p", profile, "/bin/sh", "-c", script])
                .output()
        };
        // Sandboxes don't nest: skip where this test itself runs sandboxed.
        if !sandboxed("(version 1)(allow default)", "true").is_ok_and(|o| o.status.success()) {
            eprintln!("skipped: sandbox-exec isn't available here");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path();
        std::fs::create_dir_all(wt.join("db")).unwrap();
        std::fs::write(wt.join("db/schema.sql"), "keep").unwrap();
        let profile = protected_paths_profile(wt, &["db/**".into(), "*.lock".into()]).unwrap();
        let out = sandboxed(
            &profile,
            &format!(
                "cd '{}' && echo ok > a.txt && echo x >> db/schema.sql; \
                 mv db/schema.sql gone.sql; touch Cargo.lock; cat db/schema.sql",
                wt.display()
            ),
        )
        .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "keep");
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "ok\n");
        assert_eq!(
            std::fs::read_to_string(wt.join("db/schema.sql")).unwrap(),
            "keep"
        );
        assert!(!wt.join("gone.sql").exists());
        assert!(!wt.join("Cargo.lock").exists());
    }

    #[test]
    fn protected_paths_profile_denies_only_the_protected_writes() {
        assert_eq!(
            protected_paths_profile(Path::new("/wt"), &[" ".into()]),
            None
        );
        let p = protected_paths_profile(
            Path::new("/wt/a.b"),
            &[
                "secrets/".into(),
                "*.lock".into(),
                "db/{schema,seed}.sql".into(),
            ],
        )
        .unwrap();
        assert!(p.starts_with("(version 1)\n(allow default)\n"));
        assert!(p.contains("(deny file-write* (subpath \"/wt/a.b/secrets\"))"));
        assert!(p.contains("(deny file-write* (regex #\"^/wt/a\\.b/.*\\.lock(/.*)?$\"))"));
        assert!(p.contains("(regex #\"^/wt/a\\.b/db/(schema|seed)\\.sql(/.*)?$\")"));
        assert!(!p.contains("file-read"));
    }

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
