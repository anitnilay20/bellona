use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeCheckResult {
    pub clean: bool,
    pub tree_oid: Option<String>,
    pub conflicting_files: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeDiffStats {
    pub changed_files: Vec<String>,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub domain: String,
    pub branch: String,
    pub path: PathBuf,
    pub ahead: usize,
    pub behind: usize,
    pub dirty_files: usize,
}

pub struct WorktreeManager {
    repo_root: PathBuf,
}

impl WorktreeManager {
    pub fn new(repo_root: impl AsRef<Path>) -> Self {
        Self {
            repo_root: repo_root.as_ref().to_path_buf(),
        }
    }

    /// Creates an isolated Git worktree at `.bellona/worktrees/<domain>/<task-id>`
    /// using native `git worktree add` (preserving hooks, sparse-checkout, LFS, submodules)
    /// and Copy-on-Write clones `target/` or `node_modules/` if present.
    pub fn create_worktree(&self, domain: &str, task_id: Uuid, base_ref: &str) -> Result<PathBuf> {
        let wt_dir = self
            .repo_root
            .join(".bellona")
            .join("worktrees")
            .join(domain)
            .join(task_id.to_string());

        if let Some(parent) = wt_dir.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let branch_name = format!("bellona/{domain}/{task_id}");
        let wt_str = wt_dir.to_str().context("Non-UTF8 worktree path")?;

        let out = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "add", "-b", &branch_name, wt_str, base_ref])
            .output()
            .context("Failed to execute git worktree add")?;

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!("git worktree add failed: {stderr}");
        }

        // Spawn APFS Copy-on-Write cache clone in the background into a staging sibling and
        // atomically rename into place if the agent hasn't created the cache dir yet. This
        // keeps worktree creation at ~50 ms instead of blocking 10-25 s on huge target/ dirs.
        spawn_cache_clone_bg(self.repo_root.clone(), wt_dir.clone());

        Ok(wt_dir)
    }

    /// Claims a pre-warmed spare worktree from `.bellona/worktrees/_warm/` in ~30 ms if
    /// one is ready (`git worktree move` + branch rename + `git reset --hard base_ref`),
    /// falling back to [`Self::create_worktree`] on a cold miss.
    pub fn claim_or_create_worktree(
        &self,
        domain: &str,
        task_id: Uuid,
        base_ref: &str,
    ) -> Result<PathBuf> {
        let warm_root = self
            .repo_root
            .join(".bellona")
            .join("worktrees")
            .join("_warm");
        let warm_entry = std::fs::read_dir(&warm_root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| !n.starts_with('.'))
            });

        // The spare was made from HEAD as it was then: reset it to `base_ref` as the main
        // repository sees it now (in the spare, "HEAD" would mean its own old commit).
        let base = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["rev-parse", "--verify"])
            .arg(format!("{base_ref}^{{commit}}"))
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|c| !c.is_empty());
        if let Some(warm_dir) = warm_entry
            && let Some(base) = base
            && let Some(warm_id) = warm_dir.file_name().and_then(|n| n.to_str())
        {
            let wt_dir = self
                .repo_root
                .join(".bellona")
                .join("worktrees")
                .join(domain)
                .join(task_id.to_string());
            if let Some(parent) = wt_dir.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let old_branch = format!("bellona/_warm/{warm_id}");
            let new_branch = format!("bellona/{domain}/{task_id}");
            let moved = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["worktree", "move"])
                .arg(&warm_dir)
                .arg(&wt_dir)
                .output();
            if moved.is_ok_and(|o| o.status.success()) {
                let renamed = Command::new("git")
                    .current_dir(&self.repo_root)
                    .args(["branch", "-M", &old_branch, &new_branch])
                    .output()
                    .is_ok_and(|o| o.status.success());
                let reset = renamed
                    && Command::new("git")
                        .current_dir(&wt_dir)
                        .args(["reset", "--hard", &base])
                        .output()
                        .is_ok_and(|o| o.status.success());
                if reset {
                    return Ok(wt_dir);
                }
                // Roll back broken warm worktree and create a clean one below.
                let _ = Command::new("git")
                    .current_dir(&self.repo_root)
                    .args(["worktree", "remove", "--force"])
                    .arg(&wt_dir)
                    .output();
                for b in [&new_branch, &old_branch] {
                    let _ = Command::new("git")
                        .current_dir(&self.repo_root)
                        .args(["branch", "-D", b])
                        .output();
                }
            }
        }

        self.create_worktree(domain, task_id, base_ref)
    }

    /// Pre-warms one spare worktree under `.bellona/worktrees/_warm/` (with CoW caches
    /// already cloned) if none exists yet. Safe to call in the background.
    pub fn prewarm_worktree(&self, base_ref: &str) -> Result<Option<PathBuf>> {
        let warm_root = self
            .repo_root
            .join(".bellona")
            .join("worktrees")
            .join("_warm");
        std::fs::create_dir_all(&warm_root)?;
        // One prewarm at a time; a lock left by a quit app is taken over after a while.
        let lock = warm_root.join(".prewarm.lock");
        if std::fs::create_dir(&lock).is_err() {
            if !older_than(&lock, STALE_WARMING) {
                return Ok(None);
            }
            let _ = std::fs::remove_dir(&lock);
            if std::fs::create_dir(&lock).is_err() {
                return Ok(None);
            }
        }
        let made = self.prewarm_locked(&warm_root, base_ref);
        let _ = std::fs::remove_dir(&lock);
        made
    }

    fn prewarm_locked(&self, warm_root: &Path, base_ref: &str) -> Result<Option<PathBuf>> {
        for e in std::fs::read_dir(warm_root)?.flatten() {
            let p = e.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if !p.is_dir() || name == ".prewarm.lock" {
                continue;
            }
            if !name.starts_with('.') {
                // A spare is ready already.
                return Ok(None);
            }
            // A half-made spare from an app that quit mid-prewarm (we hold the lock, so
            // nothing is making it now): take it apart.
            let _ = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["worktree", "remove", "--force"])
                .arg(&p)
                .output();
            let _ = std::fs::remove_dir_all(&p);
            if let Some(id) = name
                .strip_prefix('.')
                .and_then(|n| n.strip_suffix(".warming"))
            {
                let _ = Command::new("git")
                    .current_dir(&self.repo_root)
                    .args(["branch", "-D", &format!("bellona/_warm/{id}")])
                    .output();
            }
        }
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "prune"])
            .output();
        let warm_id = Uuid::new_v4();
        let staging = warm_root.join(format!(".{warm_id}.warming"));
        let ready = warm_root.join(warm_id.to_string());
        let branch = format!("bellona/_warm/{warm_id}");

        let out = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "add", "-b", &branch])
            .arg(&staging)
            .arg(base_ref)
            .output()
            .context("Failed to execute git worktree add for prewarm")?;
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&staging);
            return Ok(None);
        }
        clone_caches_sync(&self.repo_root, &staging);
        let moved = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["worktree", "move"])
            .arg(&staging)
            .arg(&ready)
            .output();
        if !moved.is_ok_and(|o| o.status.success()) {
            let _ = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["worktree", "remove", "--force"])
                .arg(&staging)
                .output();
            let _ = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["branch", "-D", &branch])
                .output();
            return Ok(None);
        }
        Ok(Some(ready))
    }

    /// Prunes and removes a Worker's isolated worktree and its temporary branch.
    pub fn remove_worktree(&self, domain: &str, task_id: Uuid) -> Result<()> {
        let wt_dir = self
            .repo_root
            .join(".bellona")
            .join("worktrees")
            .join(domain)
            .join(task_id.to_string());

        if wt_dir.exists() {
            let wt_str = wt_dir.to_str().context("Non-UTF8 worktree path")?;
            let _ = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["worktree", "remove", "--force", wt_str])
                .output();
        }

        let branch_name = format!("bellona/{domain}/{task_id}");
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["branch", "-D", &branch_name])
            .output();

        Ok(())
    }

    /// Runs `git merge-tree --write-tree` (Git 2.38+ in-memory zero-index merge check)
    /// between two refs/branches to detect file/symbol conflicts before touching any branch.
    pub fn merge_tree_dry_run(&self, ref_a: &str, ref_b: &str) -> Result<MergeCheckResult> {
        let out = Command::new("git")
            .current_dir(&self.repo_root)
            .args([
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                "-z",
                "--",
                ref_a,
                ref_b,
            ])
            .output()
            .context("Failed to execute git merge-tree --write-tree")?;

        // A missing ref can also exit with status 1, but produces no tree.
        if !matches!(out.status.code(), Some(0 | 1)) || out.stdout.is_empty() {
            bail!(
                "git merge-tree failed for {ref_a} and {ref_b} ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }

        // With messages suppressed, Git emits the tree ID followed by NUL-delimited
        // paths. Whitespace and even a leading "CONFLICT" are part of the filename.
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut fields = stdout.split_terminator('\0');
        let tree = fields
            .next()
            .filter(|s| !s.is_empty())
            .context("git merge-tree returned no tree ID")?;
        Ok(MergeCheckResult {
            clean: out.status.success(),
            tree_oid: Some(tree.to_owned()),
            conflicting_files: fields.map(str::to_owned).collect(),
        })
    }

    /// Collects changed file paths and `+add/-del` line counts inside a Worker worktree.
    pub fn diff_stats(&self, worktree_path: &Path) -> Result<WorktreeDiffStats> {
        let out = Command::new("git")
            .current_dir(worktree_path)
            .args(["diff", "--numstat", "HEAD"])
            .output()
            .context("Failed to execute git diff --numstat")?;

        let mut stats = WorktreeDiffStats::default();
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() == 3 {
                    let add = parts[0].parse::<usize>().unwrap_or(0);
                    let del = parts[1].parse::<usize>().unwrap_or(0);
                    stats.additions += add;
                    stats.deletions += del;
                    stats.changed_files.push(parts[2].to_string());
                }
            }
        }
        Ok(stats)
    }

    /// Lists all modified, added, or untracked relative paths inside a Worker worktree.
    pub fn changed_files(&self, worktree_path: &Path) -> Result<Vec<String>> {
        let out = Command::new("git")
            .current_dir(worktree_path)
            .args(["status", "--porcelain=v1", "-uall"])
            .output()
            .context("Failed to execute git status")?;

        let mut files = Vec::new();
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if line.len() > 3 {
                    let path = line[3..].trim();
                    let clean = path.rsplit(" -> ").next().unwrap_or(path).to_string();
                    files.push(clean);
                }
            }
        }
        Ok(files)
    }

    /// Stages and commits any uncommitted changes in a Worker worktree.
    /// Returns `Some(commit_oid)` if a commit was created, or `None` if clean.
    pub fn commit_worktree_changes(
        &self,
        worktree_path: &Path,
        message: &str,
    ) -> Result<Option<String>> {
        let changed = self.changed_files(worktree_path)?;
        if changed.is_empty() {
            return Ok(None);
        }

        let add = Command::new("git")
            .current_dir(worktree_path)
            .args(["add", "-A"])
            .output()
            .context("Failed to stage worktree changes")?;
        if !add.status.success() {
            bail!(
                "git add -A failed: {}",
                String::from_utf8_lossy(&add.stderr)
            );
        }

        let commit = Command::new("git")
            .current_dir(worktree_path)
            .args([
                "-c",
                "user.name=Bellona",
                "-c",
                "user.email=bellona@local",
                "commit",
                "-m",
                message,
            ])
            .output()
            .context("Failed to commit worktree changes")?;
        if !commit.status.success() {
            bail!(
                "git commit failed: {}",
                String::from_utf8_lossy(&commit.stderr)
            );
        }

        let rev = Command::new("git")
            .current_dir(worktree_path)
            .args(["rev-parse", "HEAD"])
            .output()?;
        Ok(Some(
            String::from_utf8_lossy(&rev.stdout).trim().to_string(),
        ))
    }

    /// Performs a zero-index `git merge-tree --write-tree` check and, if clean, creates a
    /// merge commit on `target_branch` via `git commit-tree` + `git update-ref` without
    /// altering the checked-out working tree.
    pub fn merge_branch_into_target(
        &self,
        source_branch: &str,
        target_branch: &str,
    ) -> Result<MergeCheckResult> {
        let target_ref = format!("refs/heads/{target_branch}");
        let target_exists = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["rev-parse", "--verify", &target_ref])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);

        if !target_exists {
            let head_oid = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["rev-parse", "HEAD"])
                .output()?;
            let head_str = String::from_utf8_lossy(&head_oid.stdout).trim().to_string();
            let create = Command::new("git")
                .current_dir(&self.repo_root)
                .args(["update-ref", &target_ref, &head_str])
                .output()?;
            if !create.status.success() {
                bail!(
                    "Failed to initialize target branch {target_branch}: {}",
                    String::from_utf8_lossy(&create.stderr)
                );
            }
        }

        let check = self.merge_tree_dry_run(target_branch, source_branch)?;
        if !check.clean {
            return Ok(check);
        }

        let tree_oid = check
            .tree_oid
            .as_deref()
            .context("merge-tree clean result missing tree OID")?;

        let target_oid = String::from_utf8_lossy(
            &Command::new("git")
                .current_dir(&self.repo_root)
                .args(["rev-parse", &target_ref])
                .output()?
                .stdout,
        )
        .trim()
        .to_string();
        let source_oid = String::from_utf8_lossy(
            &Command::new("git")
                .current_dir(&self.repo_root)
                .args(["rev-parse", source_branch])
                .output()?
                .stdout,
        )
        .trim()
        .to_string();

        let msg = format!("Merge {source_branch} into {target_branch}");
        let commit_out = Command::new("git")
            .current_dir(&self.repo_root)
            .args([
                "-c",
                "user.name=Bellona",
                "-c",
                "user.email=bellona@local",
                "commit-tree",
                tree_oid,
                "-p",
                &target_oid,
                "-p",
                &source_oid,
                "-m",
                &msg,
            ])
            .output()
            .context("Failed to create merge commit via git commit-tree")?;
        if !commit_out.status.success() {
            bail!(
                "git commit-tree failed: {}",
                String::from_utf8_lossy(&commit_out.stderr)
            );
        }
        let new_commit = String::from_utf8_lossy(&commit_out.stdout)
            .trim()
            .to_string();

        let update_out = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["update-ref", &target_ref, &new_commit, &target_oid])
            .output()?;
        if !update_out.status.success() {
            bail!(
                "git update-ref failed: {}",
                String::from_utf8_lossy(&update_out.stderr)
            );
        }

        Ok(check)
    }

    /// Snapshots the current working tree (including untracked files via a temporary index)
    /// and returns `(tree_oid, head_commit_oid)` for pre-turn rewind checkpoints (#2).
    pub fn snapshot_tree(&self, worktree_path: &Path) -> Result<(String, String)> {
        let _ = Command::new("git")
            .current_dir(worktree_path)
            .args(["add", "-A"])
            .output()?;
        let tree_out = Command::new("git")
            .current_dir(worktree_path)
            .args(["write-tree"])
            .output()
            .context("Failed to execute git write-tree")?;
        if !tree_out.status.success() {
            bail!(
                "git write-tree failed: {}",
                String::from_utf8_lossy(&tree_out.stderr)
            );
        }
        let tree_oid = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();

        let head_out = Command::new("git")
            .current_dir(worktree_path)
            .args(["rev-parse", "HEAD"])
            .output()?;
        let commit_oid = String::from_utf8_lossy(&head_out.stdout).trim().to_string();
        Ok((tree_oid, commit_oid))
    }

    /// Restores `worktree_path` to a saved `tree_oid` checkpoint (#2).
    pub fn rewind_to_checkpoint(&self, worktree_path: &Path, tree_oid: &str) -> Result<()> {
        let read_tree = Command::new("git")
            .current_dir(worktree_path)
            .args(["read-tree", "--reset", "-u", tree_oid])
            .output()
            .context("Failed to execute git read-tree")?;
        if !read_tree.status.success() {
            bail!(
                "git read-tree failed: {}",
                String::from_utf8_lossy(&read_tree.stderr)
            );
        }
        let _ = Command::new("git")
            .current_dir(worktree_path)
            .args(["clean", "-fd"])
            .output();
        Ok(())
    }

    /// Forks a new isolated worktree from `base_ref` (commit/branch) for a resumed/forked session (#2).
    pub fn fork_worktree_from(
        &self,
        new_domain: &str,
        new_task_id: Uuid,
        base_ref: &str,
    ) -> Result<PathBuf> {
        self.create_worktree(new_domain, new_task_id, base_ref)
    }

    /// Rebases `worktree_path` onto `onto_ref` (e.g. `main` or `HEAD`).
    pub fn rebase_worktree(&self, worktree_path: &Path, onto_ref: &str) -> Result<()> {
        let out = Command::new("git")
            .current_dir(worktree_path)
            .args(["rebase", onto_ref])
            .output()
            .context("Failed to execute git rebase")?;
        if !out.status.success() {
            let _ = Command::new("git")
                .current_dir(worktree_path)
                .args(["rebase", "--abort"])
                .output();
            bail!(
                "git rebase onto {onto_ref} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    }

    /// Lists all active Bellona worktrees under `.bellona/worktrees/` with ahead/behind & dirty counts (#6).
    pub fn list_worktrees(&self) -> Result<Vec<WorktreeInfo>> {
        let root_wt = self.repo_root.join(".bellona").join("worktrees");
        if !root_wt.is_dir() {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        let Ok(domains) = std::fs::read_dir(&root_wt) else {
            return Ok(Vec::new());
        };
        for dom_entry in domains.flatten() {
            let dom_path = dom_entry.path();
            if !dom_path.is_dir() {
                continue;
            }
            let domain = dom_entry.file_name().to_string_lossy().to_string();
            let Ok(tasks) = std::fs::read_dir(&dom_path) else {
                continue;
            };
            for task_entry in tasks.flatten() {
                let wt_path = task_entry.path();
                if !wt_path.is_dir() {
                    continue;
                }
                let branch = Command::new("git")
                    .current_dir(&wt_path)
                    .args(["rev-parse", "--abbrev-ref", "HEAD"])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_else(|_| format!("bellona/{domain}"));

                let dirty_files = Command::new("git")
                    .current_dir(&wt_path)
                    .args(["status", "--porcelain"])
                    .output()
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .filter(|l| !l.trim().is_empty())
                            .count()
                    })
                    .unwrap_or(0);

                let (ahead, behind) = Command::new("git")
                    .current_dir(&self.repo_root)
                    .args([
                        "rev-list",
                        "--left-right",
                        "--count",
                        &format!("HEAD...{branch}"),
                    ])
                    .output()
                    .ok()
                    .and_then(|o| {
                        let s = String::from_utf8_lossy(&o.stdout);
                        let mut parts = s.split_whitespace();
                        let b: usize = parts.next()?.parse().ok()?;
                        let a: usize = parts.next()?.parse().ok()?;
                        Some((a, b))
                    })
                    .unwrap_or((0, 0));

                results.push(WorktreeInfo {
                    domain: domain.clone(),
                    branch,
                    path: wt_path,
                    ahead,
                    behind,
                    dirty_files,
                });
            }
        }
        Ok(results)
    }
}

/// How long a prewarm may take before its lock and leftovers count as abandoned.
const STALE_WARMING: std::time::Duration = std::time::Duration::from_secs(15 * 60);

fn older_than(path: &Path, age: std::time::Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|e| e > age)
}

fn clone_caches_sync(repo_root: &Path, wt_dir: &Path) {
    for cache_dir in ["target", "node_modules", ".venv"] {
        let src = repo_root.join(cache_dir);
        let dst = wt_dir.join(cache_dir);
        if src.is_dir() && !dst.exists() {
            // Staged next to the worktree, not in it: git, search and the Bot's tools
            // never see a half-made copy.
            let Some(name) = wt_dir.file_name().and_then(|n| n.to_str()) else {
                return;
            };
            let tmp = wt_dir.with_file_name(format!(".{name}.{cache_dir}.bellona-cow"));
            let _ = std::fs::remove_dir_all(&tmp);
            if clone_dir_cow(&src, &tmp).is_ok() {
                if dst.exists() || std::fs::rename(&tmp, &dst).is_err() {
                    let _ = std::fs::remove_dir_all(&tmp);
                }
            } else {
                let _ = std::fs::remove_dir_all(&tmp);
            }
        }
    }
}

fn spawn_cache_clone_bg(repo_root: PathBuf, wt_dir: PathBuf) {
    let any_cache = ["target", "node_modules", ".venv"]
        .iter()
        .any(|c| repo_root.join(c).is_dir());
    if !any_cache {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("bellona-cow-cache".into())
        .spawn(move || {
            if wt_dir.is_dir() {
                clone_caches_sync(&repo_root, &wt_dir);
            }
        });
}

/// Instant Copy-on-Write directory clone (`cp -c` APFS clonefile on macOS,
/// `cp --reflink=auto` on Linux) so parallel Workers never hit Cargo/npm file locks.
fn clone_dir_cow(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    let args = ["-cR"];
    #[cfg(not(target_os = "macos"))]
    let args = ["-R", "--reflink=auto"];

    let status = Command::new("cp").args(args).arg(src).arg(dst).status()?;

    if !status.success() {
        bail!(
            "CoW clone failed from {} to {}",
            src.display(),
            dst.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn worktree_lifecycle_and_merge_tree_conflict_detection() {
        let tmp = std::env::temp_dir().join(format!("bellona-wt-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        git(&tmp, &["init", "-b", "main"]);
        git(&tmp, &["config", "user.email", "test@bellona.dev"]);
        git(&tmp, &["config", "user.name", "Bellona Test"]);
        std::fs::write(tmp.join("shared.rs"), "pub fn val() -> i32 { 1 }\n").unwrap();
        // These would be ambiguous in Git's human-readable conflict report.
        let paths = [" leading space ", "CONFLICT.txt", "notes\n日本語.txt"];
        for path in paths {
            std::fs::write(tmp.join(path), "base\n").unwrap();
        }
        git(&tmp, &["add", "."]);
        git(&tmp, &["commit", "-m", "init"]);

        let mgr = WorktreeManager::new(&tmp);
        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let wt_a = mgr.create_worktree("core", id_a, "main").unwrap();
        let wt_b = mgr.create_worktree("ui", id_b, "main").unwrap();

        // Non-conflicting vs conflicting edits
        std::fs::write(wt_a.join("shared.rs"), "pub fn val() -> i32 { 2 }\n").unwrap();
        for path in paths {
            std::fs::write(wt_a.join(path), "worker a\n").unwrap();
        }
        git(&wt_a, &["commit", "-am", "worker A"]);

        // Before worker B touches shared.rs, merge-tree is clean
        let branch_a = format!("bellona/core/{id_a}");
        let branch_b = format!("bellona/ui/{id_b}");
        let clean = mgr.merge_tree_dry_run(&branch_a, &branch_b).unwrap();
        assert!(clean.clean);
        assert!(clean.conflicting_files.is_empty());
        git(
            &tmp,
            &["cat-file", "-e", clean.tree_oid.as_deref().unwrap()],
        );

        // Once worker B modifies the same line, merge-tree catches the conflict in memory
        std::fs::write(wt_b.join("shared.rs"), "pub fn val() -> i32 { 3 }\n").unwrap();
        for path in paths {
            std::fs::write(wt_b.join(path), "worker b\n").unwrap();
        }
        git(&wt_b, &["commit", "-am", "worker B"]);
        let check = mgr.merge_tree_dry_run(&branch_a, &branch_b).unwrap();
        assert!(!check.clean);
        assert_eq!(
            check.conflicting_files,
            [
                " leading space ",
                "CONFLICT.txt",
                "notes\n日本語.txt",
                "shared.rs"
            ]
        );

        let err = mgr
            .merge_tree_dry_run("main", "missing-worker")
            .unwrap_err();
        assert!(err.to_string().contains("missing-worker"));

        mgr.remove_worktree("core", id_a).unwrap();
        mgr.remove_worktree("ui", id_b).unwrap();

        // Pre-warmed worktree is claimed in place without another `git worktree add`.
        let warmed = mgr.prewarm_worktree("main").unwrap();
        assert!(warmed.is_some());
        assert!(
            mgr.prewarm_worktree("main").unwrap().is_none(),
            "idempotent"
        );
        let id_c = Uuid::new_v4();
        let wt_c = mgr.claim_or_create_worktree("fast", id_c, "main").unwrap();
        assert!(wt_c.join("shared.rs").is_file());
        mgr.remove_worktree("fast", id_c).unwrap();

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_claimed_spare_starts_from_the_current_head_and_leftovers_dont_block_prewarm() {
        let tmp = std::env::temp_dir().join(format!("bellona-warm-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        git(&tmp, &["init", "-b", "main"]);
        git(&tmp, &["config", "user.email", "test@bellona.dev"]);
        git(&tmp, &["config", "user.name", "Bellona Test"]);
        std::fs::write(tmp.join("a.txt"), "one\n").unwrap();
        git(&tmp, &["add", "."]);
        git(&tmp, &["commit", "-m", "one"]);
        let mgr = WorktreeManager::new(&tmp);

        // A half-made spare left by an app that quit mid-prewarm, with a stale lock.
        let warm_root = tmp.join(".bellona").join("worktrees").join("_warm");
        std::fs::create_dir_all(warm_root.join(".dead.warming")).unwrap();
        assert!(
            mgr.prewarm_worktree("HEAD").unwrap().is_some(),
            "leftover doesn't block"
        );
        assert!(
            !warm_root.join(".dead.warming").exists(),
            "leftover cleared"
        );
        assert!(!warm_root.join(".prewarm.lock").exists(), "lock released");

        // The spare was made at "one"; main moves on before a Bot claims it.
        std::fs::write(tmp.join("a.txt"), "two\n").unwrap();
        git(&tmp, &["commit", "-am", "two"]);
        let id = Uuid::new_v4();
        let wt = mgr.claim_or_create_worktree("core", id, "HEAD").unwrap();
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "two\n");
        let branch = Command::new("git")
            .current_dir(&wt)
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&branch.stdout).trim(),
            format!("bellona/core/{id}")
        );
        mgr.remove_worktree("core", id).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
