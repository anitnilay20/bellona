//! The one PATH detection, connection tests and agent runs share: the login shell's PATH
//! (the host adopts it at launch), then Homebrew, npm global, Cargo and `~/.local/bin`.

use std::path::{Path, PathBuf};

/// The folders searched, in order, without duplicates.
pub fn search_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    search_dirs_from(std::env::var_os("PATH").as_deref(), &home)
}

/// [`search_dirs`] for a given PATH and home.
pub fn search_dirs_from(path: Option<&std::ffi::OsStr>, home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    let extra = [
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".npm-global/bin"),
        home.join(".local/share/npm/bin"),
        home.join(".cargo/bin"),
        home.join(".local/bin"),
        home.join("bin"),
        home.join(".bun/bin"),
        home.join(".volta/bin"),
    ];
    dirs.extend(extra);
    let mut seen = Vec::new();
    dirs.retain(|d| {
        let keep = d.is_absolute() && !seen.contains(d);
        seen.push(d.clone());
        keep
    });
    dirs
}

/// The PATH string agents get (the same folders, joined).
pub fn agent_path() -> std::ffi::OsString {
    std::env::join_paths(search_dirs()).unwrap_or_default()
}

/// Where `binary` is: itself if it's a path to an executable, else the first match in
/// the search folders.
pub fn which(binary: &str) -> Option<PathBuf> {
    which_in(binary, &search_dirs())
}

pub fn which_in(binary: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let binary = binary.trim();
    if binary.is_empty() {
        return None;
    }
    let expanded = expand_home(binary);
    if expanded.components().count() > 1 {
        return is_executable(&expanded).then_some(expanded);
    }
    dirs.iter()
        .map(|d| d.join(binary))
        .find(|p| is_executable(p))
}

/// `~/x` → `$HOME/x`.
pub fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// `$HOME/x` → `~/x`, for display.
pub fn tilde(p: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if p.starts_with(&home) => {
            format!("~/{}", p.strip_prefix(&home).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
}

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_folders_follow_path_without_duplicates() {
        let home = PathBuf::from("/Users/x");
        let path = std::ffi::OsString::from("/usr/bin:/opt/homebrew/bin:relative");
        let dirs = search_dirs_from(Some(&path), &home);
        assert_eq!(dirs[0], PathBuf::from("/usr/bin"));
        assert_eq!(dirs[1], PathBuf::from("/opt/homebrew/bin"));
        assert_eq!(
            dirs.iter().filter(|d| d.ends_with("homebrew/bin")).count(),
            1
        );
        assert!(dirs.contains(&home.join(".local/bin")));
        assert!(dirs.contains(&home.join(".cargo/bin")));
        assert!(!dirs.iter().any(|d| d.ends_with("relative")));
    }
}
