//! Where Bellona keeps app-level state on disk.
//!
//! Every path Bellona persists hangs off one root, which can be overridden via
//! [`CONFIG_DIR_ENV`] (useful for tests and isolated environments) or a
//! sibling `portable` directory next to the executable.

use std::path::{Path, PathBuf};

/// Directory name next to the executable that opts into portable mode.
pub const PORTABLE_DIR_NAME: &str = "portable";

/// Environment variable that overrides Bellona's config root directory.
pub const CONFIG_DIR_ENV: &str = "BELLONA_CONFIG_DIR";

/// Bellona's config root directory.
///
/// Precedence: [`CONFIG_DIR_ENV`] (when non-empty) -> `<exe_dir>/portable`
/// (when it exists as a directory) -> `~/.bellona` (`dirs::home_dir()?.join(".bellona")`).
pub fn config_root() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_root(std::env::var_os(CONFIG_DIR_ENV), exe_dir.as_deref())
}

fn resolve_root(
    override_dir: Option<std::ffi::OsString>,
    exe_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir.filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = exe_dir {
        let portable = dir.join(PORTABLE_DIR_NAME);
        if portable.is_dir() {
            return Some(portable);
        }
    }
    Some(dirs::home_dir()?.join(".bellona"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_replaces_platform_directory() {
        assert_eq!(
            resolve_root(Some("/tmp/bellona-root-test".into()), None),
            Some(PathBuf::from("/tmp/bellona-root-test"))
        );
    }

    #[test]
    fn empty_override_falls_back_to_home_directory() {
        assert_eq!(
            resolve_root(Some("".into()), None),
            dirs::home_dir().map(|d| d.join(".bellona"))
        );
    }
}
