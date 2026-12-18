//! Worktrees: the folders terminal tabs are grouped by. For a git repository, its
//! worktrees (`git worktree list`); otherwise just the folder.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The checked-out branch, `None` when detached or not a git repository.
    pub branch: Option<String>,
}

impl Worktree {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            branch: None,
        }
    }

    /// The folder's name.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// The worktrees of the repository `path` is in, main worktree first; just `path` when
/// it isn't in a git repository (or git isn't installed).
pub fn discover(path: &Path) -> Vec<Worktree> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["worktree", "list", "--porcelain"])
        .output();
    let worktrees = match output {
        Ok(out) if out.status.success() => parse_porcelain(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    };
    if worktrees.is_empty() {
        vec![Worktree::new(path)]
    } else {
        worktrees
    }
}

/// Parses `git worktree list --porcelain`, skipping bare repositories (no files to work in).
pub fn parse_porcelain(text: &str) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    for block in text.split("\n\n") {
        let mut path = None;
        let mut branch = None;
        let mut bare = false;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if line == "bare" {
                bare = true;
            }
        }
        if let (Some(path), false) = (path, bare) {
            worktrees.push(Worktree { path, branch });
        }
    }
    worktrees
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_worktree_lists() {
        let text = "worktree /src/app\nHEAD abc\nbranch refs/heads/main\n\n\
                    worktree /src/app-fix\nHEAD def\nbranch refs/heads/fix/login\n\n\
                    worktree /src/app-old\nHEAD 123\ndetached\n\n\
                    worktree /src/bare.git\nbare\n";
        let list = parse_porcelain(text);
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            Worktree {
                path: "/src/app".into(),
                branch: Some("main".into())
            }
        );
        assert_eq!(list[1].branch.as_deref(), Some("fix/login"));
        assert_eq!(list[1].name(), "app-fix");
        assert_eq!(list[2].branch, None);
    }

    #[test]
    fn falls_back_to_the_folder() {
        let dir = std::env::temp_dir();
        let list = discover(&dir);
        assert!(!list.is_empty());
    }
}
