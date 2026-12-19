use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::hooks::{HookContextPayload, HookPhase, run_phase_hooks};
use crate::state::StateStore;
use crate::worktree::{MergeCheckResult, WorktreeManager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLineKind {
    Context,
    Addition,
    Deletion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_lineno: Option<usize>,
    pub new_lineno: Option<usize>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideBySideRow {
    pub left_lineno: Option<usize>,
    pub left_text: String,
    pub left_kind: DiffLineKind,
    pub right_lineno: Option<usize>,
    pub right_text: String,
    pub right_kind: DiffLineKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub header: String,
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
    pub lines: Vec<DiffLine>,
    /// Raw unified diff text for this hunk alone (used for `git apply` stage/discard).
    pub raw_patch: String,
}

impl DiffHunk {
    /// Converts a unified hunk into aligned side-by-side rows for split-pane review.
    pub fn side_by_side_rows(&self) -> Vec<SideBySideRow> {
        let mut rows = Vec::new();
        let mut idx = 0;
        while idx < self.lines.len() {
            match self.lines[idx].kind {
                DiffLineKind::Context => {
                    let l = &self.lines[idx];
                    rows.push(SideBySideRow {
                        left_lineno: l.old_lineno,
                        left_text: l.content.clone(),
                        left_kind: DiffLineKind::Context,
                        right_lineno: l.new_lineno,
                        right_text: l.content.clone(),
                        right_kind: DiffLineKind::Context,
                    });
                    idx += 1;
                }
                DiffLineKind::Deletion => {
                    let del_start = idx;
                    while idx < self.lines.len() && self.lines[idx].kind == DiffLineKind::Deletion {
                        idx += 1;
                    }
                    let dels = &self.lines[del_start..idx];
                    let add_start = idx;
                    while idx < self.lines.len() && self.lines[idx].kind == DiffLineKind::Addition {
                        idx += 1;
                    }
                    let adds = &self.lines[add_start..idx];
                    let count = dels.len().max(adds.len());
                    for k in 0..count {
                        let d = dels.get(k);
                        let a = adds.get(k);
                        rows.push(SideBySideRow {
                            left_lineno: d.and_then(|x| x.old_lineno),
                            left_text: d.map(|x| x.content.clone()).unwrap_or_default(),
                            left_kind: if d.is_some() {
                                DiffLineKind::Deletion
                            } else {
                                DiffLineKind::Context
                            },
                            right_lineno: a.and_then(|x| x.new_lineno),
                            right_text: a.map(|x| x.content.clone()).unwrap_or_default(),
                            right_kind: if a.is_some() {
                                DiffLineKind::Addition
                            } else {
                                DiffLineKind::Context
                            },
                        });
                    }
                }
                DiffLineKind::Addition => {
                    let a = &self.lines[idx];
                    rows.push(SideBySideRow {
                        left_lineno: None,
                        left_text: String::new(),
                        left_kind: DiffLineKind::Context,
                        right_lineno: a.new_lineno,
                        right_text: a.content.clone(),
                        right_kind: DiffLineKind::Addition,
                    });
                    idx += 1;
                }
            }
        }
        rows
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    pub additions: usize,
    pub deletions: usize,
    pub hunks: Vec<DiffHunk>,
}

/// Collects and parses unified + side-by-side diffs for all modified files in a Worker worktree.
pub fn inspect_worktree_diffs(worktree_path: &Path) -> Result<Vec<FileDiff>> {
    let out = Command::new("git")
        .current_dir(worktree_path)
        .args(["diff", "--no-color", "--unified=3", "HEAD"])
        .output()
        .context("Failed to execute git diff HEAD")?;
    let raw = String::from_utf8_lossy(&out.stdout);
    Ok(parse_unified_diff(&raw))
}

type PendingHunk = (
    String,
    usize,
    usize,
    usize,
    usize,
    Vec<DiffLine>,
    Vec<String>,
);

pub fn parse_unified_diff(raw: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut file_header_lines: Vec<String> = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_hunks: Vec<DiffHunk> = Vec::new();
    let mut active_hunk: Option<PendingHunk> = None;
    let mut old_ln = 0usize;
    let mut new_ln = 0usize;

    let flush_hunk = |hunks: &mut Vec<DiffHunk>, file_hdr: &[String], hunk: Option<PendingHunk>| {
        if let Some((hdr, os, ol, ns, nl, lines, raw_lines)) = hunk {
            let mut patch = file_hdr.join("\n");
            patch.push('\n');
            patch.push_str(&hdr);
            patch.push('\n');
            patch.push_str(&raw_lines.join("\n"));
            patch.push('\n');
            hunks.push(DiffHunk {
                header: hdr,
                old_start: os,
                old_lines: ol,
                new_start: ns,
                new_lines: nl,
                lines,
                raw_patch: patch,
            });
        }
    };

    let flush_file = |files: &mut Vec<FileDiff>, path: Option<String>, hunks: Vec<DiffHunk>| {
        if let Some(p) = path {
            let mut additions = 0;
            let mut deletions = 0;
            for h in &hunks {
                for l in &h.lines {
                    match l.kind {
                        DiffLineKind::Addition => additions += 1,
                        DiffLineKind::Deletion => deletions += 1,
                        DiffLineKind::Context => {}
                    }
                }
            }
            files.push(FileDiff {
                path: p,
                additions,
                deletions,
                hunks,
            });
        }
    };

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush_hunk(&mut current_hunks, &file_header_lines, active_hunk.take());
            flush_file(
                &mut files,
                current_path.take(),
                std::mem::take(&mut current_hunks),
            );
            file_header_lines.clear();
            file_header_lines.push(line.to_string());
            let b_part = rest.rsplit(" b/").next().unwrap_or(rest);
            current_path = Some(b_part.trim().to_string());
        } else if active_hunk.is_none()
            && (line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("new file")
                || line.starts_with("deleted file"))
        {
            file_header_lines.push(line.to_string());
            if let Some(p) = line.strip_prefix("+++ b/") {
                current_path = Some(p.trim().to_string());
            }
        } else if line.starts_with("@@ ") {
            flush_hunk(&mut current_hunks, &file_header_lines, active_hunk.take());
            let (os, ol, ns, nl) = parse_hunk_coords(line);
            old_ln = os;
            new_ln = ns;
            active_hunk = Some((line.to_string(), os, ol, ns, nl, Vec::new(), Vec::new()));
        } else if let Some((_, _, _, _, _, ref mut lines, ref mut raw_lines)) = active_hunk {
            if line.starts_with("\\ No newline") {
                raw_lines.push(line.to_string());
                continue;
            }
            raw_lines.push(line.to_string());
            if let Some(added) = line.strip_prefix('+') {
                lines.push(DiffLine {
                    kind: DiffLineKind::Addition,
                    old_lineno: None,
                    new_lineno: Some(new_ln),
                    content: added.to_string(),
                });
                new_ln += 1;
            } else if let Some(removed) = line.strip_prefix('-') {
                lines.push(DiffLine {
                    kind: DiffLineKind::Deletion,
                    old_lineno: Some(old_ln),
                    new_lineno: None,
                    content: removed.to_string(),
                });
                old_ln += 1;
            } else {
                let ctx = line.strip_prefix(' ').unwrap_or(line);
                lines.push(DiffLine {
                    kind: DiffLineKind::Context,
                    old_lineno: Some(old_ln),
                    new_lineno: Some(new_ln),
                    content: ctx.to_string(),
                });
                old_ln += 1;
                new_ln += 1;
            }
        }
    }

    flush_hunk(&mut current_hunks, &file_header_lines, active_hunk.take());
    flush_file(&mut files, current_path, current_hunks);
    files
}

fn parse_hunk_coords(header: &str) -> (usize, usize, usize, usize) {
    let body = header
        .trim_start_matches("@@")
        .split("@@")
        .next()
        .unwrap_or("")
        .trim();
    let mut parts = body.split_whitespace();
    let old_part = parts.next().unwrap_or("-1,1").trim_start_matches('-');
    let new_part = parts.next().unwrap_or("+1,1").trim_start_matches('+');
    let parse_pair = |s: &str| -> (usize, usize) {
        match s.split_once(',') {
            Some((a, b)) => (a.parse().unwrap_or(1), b.parse().unwrap_or(1)),
            None => (s.parse().unwrap_or(1), 1),
        }
    };
    let (os, ol) = parse_pair(old_part);
    let (ns, nl) = parse_pair(new_part);
    (os, ol, ns, nl)
}

/// Stages a single hunk into the worktree Git index (`git apply --cached`).
pub fn stage_worktree_hunk(worktree_path: &Path, hunk_patch: &str) -> Result<()> {
    run_git_apply(
        worktree_path,
        &["apply", "--cached", "--unidiff-zero", "-"],
        hunk_patch,
    )
}

/// Discards a single hunk from the worktree working tree (`git apply -R`).
pub fn discard_worktree_hunk(worktree_path: &Path, hunk_patch: &str) -> Result<()> {
    run_git_apply(
        worktree_path,
        &["apply", "-R", "--unidiff-zero", "-"],
        hunk_patch,
    )
}

fn run_git_apply(worktree_path: &Path, args: &[&str], patch: &str) -> Result<()> {
    let mut child = Command::new("git")
        .current_dir(worktree_path)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Failed to spawn git apply")?;

    if let Some(mut sin) = child.stdin.take() {
        sin.write_all(patch.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "git apply failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreMergeGateReport {
    pub merge_clean: bool,
    pub conflicting_files: Vec<String>,
    pub hook_blocked: bool,
    pub hook_reason: Option<String>,
    pub coderabbit_passed: bool,
    pub coderabbit_findings: Vec<String>,
}

/// Runs the Pre-Merge Gate (#13): `git merge-tree --write-tree` conflict preview,
/// `PreMerge` user hooks (#14), and optional `coderabbit review --plain` check.
pub fn run_pre_merge_gate_preview(
    repo_root: &Path,
    store: Option<&StateStore>,
    domain: &str,
    worktree_path: &Path,
    source_branch: &str,
    target_branch: &str,
    run_coderabbit: bool,
) -> Result<PreMergeGateReport> {
    let wt_mgr = WorktreeManager::new(repo_root);
    let merge_check = wt_mgr
        .merge_tree_dry_run(target_branch, source_branch)
        .unwrap_or(MergeCheckResult {
            clean: true,
            tree_oid: None,
            conflicting_files: Vec::new(),
        });

    let changed = wt_mgr.changed_files(worktree_path).unwrap_or_default();
    let hook_res = run_phase_hooks(
        repo_root,
        store,
        &HookContextPayload {
            phase: HookPhase::PreMerge,
            task_id: source_branch.to_string(),
            domain: domain.to_string(),
            worktree_path: worktree_path.to_path_buf(),
            files: changed,
            detail: Some(format!("preview:{source_branch}->{target_branch}")),
        },
    )?;

    let mut coderabbit_passed = true;
    let mut coderabbit_findings = Vec::new();
    if run_coderabbit {
        match Command::new("coderabbit")
            .current_dir(worktree_path)
            .args(["review", "--plain"])
            .output()
        {
            Ok(out) => {
                coderabbit_passed = out.status.success();
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .take(30)
                {
                    coderabbit_findings.push(line.to_string());
                }
                if !coderabbit_passed && coderabbit_findings.is_empty() {
                    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if !err.is_empty() {
                        coderabbit_findings.push(err);
                    }
                }
            }
            Err(e) => {
                coderabbit_findings.push(format!("coderabbit CLI unavailable: {e}"));
            }
        }
    }

    Ok(PreMergeGateReport {
        merge_clean: merge_check.clean,
        conflicting_files: merge_check.conflicting_files,
        hook_blocked: hook_report_blocked(&hook_res.blocked),
        hook_reason: hook_res.blocking_reason,
        coderabbit_passed,
        coderabbit_findings,
    })
}

#[inline]
fn hook_report_blocked(flag: &bool) -> bool {
    *flag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unified_and_side_by_side_hunks_and_discards_single_hunk() {
        let tmp = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let st = Command::new("git")
                .current_dir(tmp.path())
                .args(args)
                .output()
                .unwrap();
            assert!(st.status.success());
        };
        git(&["init"]);
        git(&["config", "user.email", "t@bellona.dev"]);
        git(&["config", "user.name", "Test"]);

        let initial: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        std::fs::write(tmp.path().join("app.rs"), &initial).unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        let mut modified: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
        modified[1] = "line 2 edited".into();
        modified[18] = "line 19 edited".into();
        std::fs::write(
            tmp.path().join("app.rs"),
            format!("{}\n", modified.join("\n")),
        )
        .unwrap();

        let diffs = inspect_worktree_diffs(tmp.path()).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].hunks.len(), 2);
        assert_eq!(diffs[0].additions, 2);
        assert_eq!(diffs[0].deletions, 2);

        let sbs = diffs[0].hunks[0].side_by_side_rows();
        assert!(sbs.iter().any(
            |r| r.left_kind == DiffLineKind::Deletion && r.right_kind == DiffLineKind::Addition
        ));

        // Discard only hunk 0; hunk 1 must remain!
        discard_worktree_hunk(tmp.path(), &diffs[0].hunks[0].raw_patch).unwrap();
        let after = inspect_worktree_diffs(tmp.path()).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].hunks.len(), 1);
        assert!(
            after[0].hunks[0]
                .lines
                .iter()
                .any(|l| l.content == "line 19 edited")
        );
    }
}
