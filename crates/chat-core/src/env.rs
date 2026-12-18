//! Finding `claude` the way the user's shell would.
//!
//! An app started from the Dock or Finder gets a bare `PATH` (`/usr/bin:/bin:…`), without
//! what the user's shell profile adds (`~/.local/bin`, Homebrew, nvm's node). So the login
//! shell is asked for its `PATH` once; the agent runs with it too, since its tools (git,
//! cargo, node) need it as much as finding `claude` does.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const MARK_START: &str = "__GPUI_CHAT_PATH_START__";
const MARK_END: &str = "__GPUI_CHAT_PATH_END__";

/// The login shell's `PATH` (asked once; the process's own `PATH` when that fails). Slow
/// the first time (it runs the user's shell profile): call it off the main thread.
pub fn login_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let own = std::env::var("PATH").unwrap_or_default();
        if cfg!(windows) {
            return own;
        }
        query_login_path()
            .map(|login| merge_paths(&login, &own))
            .unwrap_or(own)
    })
}

/// Runs `$SHELL -l -i -c` to print `PATH` between markers (an interactive profile may
/// print other things), giving up after 5 seconds.
fn query_login_path() -> Option<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".into());
    let script = format!("printf '%s%s%s' '{MARK_START}' \"$PATH\" '{MARK_END}'");
    let mut child = Command::new(&shell)
        .args(["-l", "-i", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        out
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = reader.join().ok()?;
    let start = output.rfind(MARK_START)? + MARK_START.len();
    let end = start + output[start..].find(MARK_END)?;
    Some(output[start..end].to_string()).filter(|p| !p.is_empty())
}

/// `first`'s entries, then `second`'s that `first` doesn't have.
fn merge_paths(first: &str, second: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for entry in first.split(':').chain(second.split(':')) {
        if !entry.is_empty() && !seen.contains(&entry) {
            seen.push(entry);
        }
    }
    seen.join(":")
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The folders searched for programs: the login `PATH`, then where `claude` is usually
/// installed in case the profile misses it.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(login_path()).collect();
    if let Some(home) = home() {
        for extra in [".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin"] {
            dirs.push(home.join(extra));
        }
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin"] {
        dirs.push(PathBuf::from(extra));
    }
    let mut unique = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique
}

/// The `PATH` the agent runs with.
pub fn path_var() -> String {
    std::env::join_paths(search_dirs())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `~/x` → the home folder's `x`.
pub fn expand_tilde(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if path == "~" => home().unwrap_or_else(|| PathBuf::from(path)),
        _ => PathBuf::from(path),
    }
}

/// A program by name (searched for) or path (`/x/y`, `~/y`).
pub fn find_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.contains(std::path::MAIN_SEPARATOR) {
        let path = expand_tilde(name);
        return is_executable(&path).then_some(path);
    }
    search_dirs()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

/// `/Users/me/x` → `~/x`, for display.
pub fn tildify(path: &Path) -> String {
    if let Some(home) = home()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_paths_without_repeats() {
        assert_eq!(merge_paths("/a:/b", "/b:/c:"), "/a:/b:/c");
    }
}
