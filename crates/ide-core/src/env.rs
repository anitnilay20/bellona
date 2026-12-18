//! Finding programs the way the user's shell would.
//!
//! An app started from the Dock or Finder gets a bare `PATH` (`/usr/bin:/bin:…`), without
//! what the user's shell profile adds: nvm's node, `~/.cargo/bin`, Homebrew. Language
//! servers live there, and need it themselves (typescript-language-server runs on node),
//! so the IDE asks the login shell for its `PATH` once, and uses it to find and start
//! servers.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::config::ServerSettings;
use super::language::ServerSpec;

const MARK_START: &str = "__GPUI_IDE_PATH_START__";
const MARK_END: &str = "__GPUI_IDE_PATH_END__";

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
    parse_marked_path(&reader.join().ok()?)
}

fn parse_marked_path(output: &str) -> Option<String> {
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

/// The folders searched for programs: the login `PATH`, then the usual install places of
/// language servers (`~/.cargo/bin`, `~/go/bin`, …) in case the profile misses them.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(login_path()).collect();
    if let Some(home) = home() {
        for extra in [
            ".cargo/bin",
            "go/bin",
            ".local/bin",
            ".bun/bin",
            ".deno/bin",
        ] {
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

/// The `PATH` to give language servers (the search folders, joined).
pub fn server_path_var() -> String {
    std::env::join_paths(search_dirs())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `~/x` → the home folder's `x`.
pub fn expand_tilde(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if path == "~" => home().unwrap_or_else(|| PathBuf::from(path)),
        _ => PathBuf::from(path),
    }
}

/// A program by name (searched for) or path (`/x/y`, `~/y`, `./y`).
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

/// Whether a server can run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerCheck {
    /// Turned off in settings.
    Disabled,
    /// Not found (`program` is what was looked for).
    Missing { program: String },
    /// Found, but it doesn't run (a rustup proxy without the component, a broken
    /// install): the first line it printed.
    Broken { path: PathBuf, message: String },
    Ready {
        path: PathBuf,
        version: Option<String>,
    },
}

impl ServerCheck {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Broken { path, .. } | Self::Ready { path, .. } => Some(path),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// Finds a server and, when it has version arguments, runs them (10 s at most) to see
/// that it works. Blocks: call it off the main thread.
pub fn check_server(spec: &ServerSpec, settings: &ServerSettings) -> ServerCheck {
    if !settings.enabled {
        return ServerCheck::Disabled;
    }
    let program = settings
        .path
        .clone()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| spec.command.to_string());
    let Some(path) = find_program(program.trim()) else {
        return ServerCheck::Missing { program };
    };
    let Some(args) = spec.version_args else {
        return ServerCheck::Ready {
            path,
            version: None,
        };
    };
    match run_with_timeout(&path, args, Duration::from_secs(10)) {
        Ok((true, stdout, stderr)) => {
            let version = first_line(&stdout).or_else(|| first_line(&stderr));
            ServerCheck::Ready { path, version }
        }
        Ok((false, stdout, stderr)) => {
            let message = first_line(&stderr)
                .or_else(|| first_line(&stdout))
                .unwrap_or_else(|| "It exited with an error.".into());
            ServerCheck::Broken { path, message }
        }
        Err(err) => ServerCheck::Broken { path, message: err },
    }
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(200).collect())
}

/// Runs a program with the server `PATH`: (succeeded, stdout, stderr).
fn run_with_timeout(
    path: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String, String), String> {
    let mut child = Command::new(path)
        .args(args)
        .env("PATH", server_path_var())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Couldn't start it: {err}"))?;
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut out = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut out);
            }
            out
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as _));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("It didn't answer within 10 seconds.".into());
            }
            Err(err) => return Err(err.to_string()),
        }
    };
    Ok((
        status.success(),
        stdout.join().unwrap_or_default(),
        stderr.join().unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_path_between_markers() {
        let noisy = format!("Welcome!\n{MARK_START}/a/bin:/b{MARK_END}\n");
        assert_eq!(parse_marked_path(&noisy).as_deref(), Some("/a/bin:/b"));
        assert_eq!(parse_marked_path("no markers"), None);
        assert_eq!(merge_paths("/a:/b", "/b:/c:"), "/a:/b:/c");
    }

    #[test]
    fn finds_programs_and_checks_servers() {
        assert!(find_program("sh").is_some());
        assert_eq!(find_program("/bin/sh"), Some(PathBuf::from("/bin/sh")));
        assert_eq!(find_program("surely-not-a-program-gpui-ide"), None);
        assert_eq!(expand_tilde("~/x"), home().unwrap().join("x"));

        let spec = ServerSpec {
            command: "sh",
            version_args: Some(&["-c", "echo v1.2"]),
            ..super::super::language::GOPLS
        };
        let settings = ServerSettings::default();
        assert!(
            matches!(check_server(&spec, &settings), ServerCheck::Ready { version: Some(v), .. } if v == "v1.2")
        );
        let broken = ServerSpec {
            version_args: Some(&["-c", "echo 'error: no component' >&2; exit 1"]),
            ..spec
        };
        assert!(
            matches!(check_server(&broken, &settings), ServerCheck::Broken { message, .. } if message == "error: no component")
        );
        let missing = ServerSpec {
            command: "surely-not-a-program-gpui-ide",
            ..spec
        };
        assert!(matches!(
            check_server(&missing, &settings),
            ServerCheck::Missing { .. }
        ));
        let off = ServerSettings {
            enabled: false,
            ..Default::default()
        };
        assert_eq!(check_server(&spec, &off), ServerCheck::Disabled);
    }
}
