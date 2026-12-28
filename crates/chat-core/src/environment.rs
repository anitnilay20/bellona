//! Where Claude Code runs: on this computer, on another one over SSH, or in a Claude Code
//! cloud session.
//!
//! Every environment speaks the same stream-json over stdin and stdout, so the chat works
//! the same in each:
//! - **Local** runs `claude` here, in the project folder.
//! - **SSH** runs `ssh -T <host>` with a command that changes to the folder on that
//!   computer and runs its `claude` (from its login shell's `PATH`). It needs key sign-in
//!   (`BatchMode=yes`: nothing can type a password) and Claude Code installed there.
//! - **Cloud** runs `claude --cloud`, which makes a session on claude.ai/code and passes
//!   its stream through. The folder must be a Git repository the cloud can clone.

use std::path::Path;

use super::env;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Environment {
    #[default]
    Local,
    /// A host as `ssh` knows it (a `Host` entry in `~/.ssh/config`, or `user@host`).
    Ssh {
        host: String,
    },
    Cloud,
}

impl Environment {
    pub fn label(&self) -> String {
        match self {
            Environment::Local => "Local".into(),
            Environment::Ssh { host } => host.clone(),
            Environment::Cloud => "Cloud".into(),
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Environment::Local)
    }

    /// Past sessions live in this computer's `~/.claude` (local and cloud-started ones
    /// share the folder), not for SSH.
    pub fn has_local_history(&self) -> bool {
        !matches!(self, Environment::Ssh { .. })
    }
}

/// The hosts in `~/.ssh/config` (and the files it includes), without patterns.
pub fn ssh_hosts() -> Vec<String> {
    let Some(home) = env::home() else {
        return Vec::new();
    };
    let mut hosts = Vec::new();
    read_ssh_config(&home.join(".ssh/config"), &home, &mut hosts, 0);
    hosts
}

fn read_ssh_config(path: &Path, home: &Path, hosts: &mut Vec<String>, depth: usize) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for entry in parse_ssh_config(&text) {
        match entry {
            SshLine::Host(h) => {
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            SshLine::Include(pattern) if depth < 4 => {
                let pattern = if let Some(rest) = pattern.strip_prefix("~/") {
                    home.join(rest)
                } else if Path::new(&pattern).is_absolute() {
                    pattern.into()
                } else {
                    home.join(".ssh").join(pattern)
                };
                for file in expand_glob(&pattern) {
                    read_ssh_config(&file, home, hosts, depth + 1);
                }
            }
            SshLine::Include(_) => {}
        }
    }
}

#[derive(Debug, PartialEq)]
enum SshLine {
    Host(String),
    Include(String),
}

fn parse_ssh_config(text: &str) -> Vec<SshLine> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let (key, rest) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or((line, ""));
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                for name in rest.split_whitespace() {
                    if !name.contains(['*', '?', '!']) {
                        out.push(SshLine::Host(name.to_string()));
                    }
                }
            }
            "include" => out.extend(
                rest.split_whitespace()
                    .map(|p| SshLine::Include(p.to_string())),
            ),
            _ => {}
        }
    }
    out
}

/// `dir/*.conf`-style patterns (a `*` in the file name only), else the path itself.
fn expand_glob(pattern: &Path) -> Vec<std::path::PathBuf> {
    let name = pattern
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.contains('*') {
        return vec![pattern.to_path_buf()];
    }
    let (prefix, suffix) = name.split_once('*').unwrap_or((&name, ""));
    let Some(dir) = pattern.parent() else {
        return Vec::new();
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy())
                .is_some_and(|n| n.starts_with(prefix) && n.ends_with(suffix))
        })
        .collect();
    files.sort();
    files
}

/// Quotes a word for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@,+%".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A folder for the remote shell: `~` and `~/…` expand to the home folder there.
pub fn quote_dir(dir: &str) -> String {
    if dir == "~" || dir.is_empty() {
        "\"$HOME\"".into()
    } else if let Some(rest) = dir.strip_prefix("~/") {
        format!("\"$HOME\"/{}", shell_quote(rest))
    } else {
        shell_quote(dir)
    }
}

/// The command `ssh` runs on the host: the login shell (so `claude` is on its `PATH`)
/// changes to `dir` and runs `program` with `args`.
pub fn remote_command(dir: &str, program: &str, args: &[String]) -> String {
    let mut inner = format!(
        "cd {} && {}=1 exec {}",
        quote_dir(dir),
        super::process::CHECKPOINTS,
        shell_quote(program)
    );
    for a in args {
        inner.push(' ');
        inner.push_str(&shell_quote(a));
    }
    format!("exec \"${{SHELL:-/bin/sh}}\" -lc {}", shell_quote(&inner))
}

/// The arguments for `ssh` itself.
pub fn ssh_args(host: &str, remote: String) -> Vec<String> {
    [
        "-T",
        // Nothing can answer a password or host-key prompt: fail instead of hanging.
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=30",
        host,
        "--",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([remote])
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ssh_config() {
        let text = "# comment\nHost devbox  build-*\n  HostName 10.0.0.2\nhost=gpu\nInclude config.d/*\nHost *\n  User me\nMatch all\n";
        assert_eq!(
            parse_ssh_config(text),
            vec![
                SshLine::Host("devbox".into()),
                SshLine::Host("gpu".into()),
                SshLine::Include("config.d/*".into())
            ]
        );
    }

    #[test]
    fn quotes_for_the_remote_shell() {
        assert_eq!(shell_quote("plain-word"), "plain-word");
        assert_eq!(shell_quote("it's here"), r"'it'\''s here'");
        assert_eq!(shell_quote(""), "''");
        let cmd = remote_command(
            "~/code/my app",
            "claude",
            &["-p".into(), "--model".into(), "opus".into()],
        );
        assert_eq!(
            cmd,
            r#"exec "${SHELL:-/bin/sh}" -lc 'cd "$HOME"/'\''code/my app'\'' && CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING=1 exec claude -p --model opus'"#
        );
        // Run one through a real shell, as sshd would: the arguments arrive intact.
        if cfg!(unix) {
            let cmd = remote_command(
                "/",
                "printf",
                &["%s|".into(), "a b".into(), "it's".into(), "$HOME".into()],
            );
            let out = std::process::Command::new("/bin/sh")
                .args(["-c", &cmd])
                .env("SHELL", "/bin/sh")
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), "a b|it's|$HOME|");
        }
    }
}
