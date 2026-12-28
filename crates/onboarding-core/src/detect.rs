//! Finds the registry's CLIs on this Mac, found first, with their versions.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::model::{DetectedCli, SignIn};
use crate::path;
use crate::process;
use crate::providers::{self, ProviderInfo};

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// Every provider in the registry, found or not, found first (registry order otherwise).
/// Versions come from `--version` (or the provider's own args); sign-in is checked later,
/// when the user adds the agent.
pub fn scan() -> Vec<DetectedCli> {
    scan_in(&path::search_dirs(), providers::all(), true)
}

/// [`scan`] over given folders and providers; `versions` runs `--version` on what's found.
pub fn scan_in(dirs: &[PathBuf], registry: &[ProviderInfo], versions: bool) -> Vec<DetectedCli> {
    let mut out: Vec<DetectedCli> = registry
        .iter()
        .map(|p| {
            let found = p.binaries.iter().find_map(|b| path::which_in(b, dirs));
            let version = match (&found, versions) {
                (Some(bin), true) => version_of(bin, p),
                _ => None,
            };
            DetectedCli {
                provider: p.id.clone(),
                binary: found
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(&p.binaries[0])),
                version,
                sign_in: SignIn::Unknown,
                found: found.is_some(),
                install_url: p.install_url.clone(),
            }
        })
        .collect();
    out.sort_by_key(|d| !d.found);
    out
}

/// The version a binary prints, as `v1.2.3` when a version number is in it.
pub fn version_of(binary: &std::path::Path, provider: &ProviderInfo) -> Option<String> {
    let mut cmd = Command::new(binary);
    cmd.args(&provider.version_args)
        .env("PATH", path::agent_path());
    let out = process::output(cmd, VERSION_TIMEOUT).ok()?;
    let text = if out.stdout.trim().is_empty() {
        &out.stderr
    } else {
        &out.stdout
    };
    parse_version(text)
}

/// The first `x.y[.z]` in `text`, as `vx.y.z`.
pub fn parse_version(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',')
        .map(|w| w.trim_start_matches('v'))
        .find(|w| {
            let mut parts = w.split('.');
            let first = parts.next().unwrap_or("");
            !first.is_empty()
                && first.chars().all(|c| c.is_ascii_digit())
                && parts
                    .next()
                    .is_some_and(|p| p.chars().next().is_some_and(|c| c.is_ascii_digit()))
        })
        .map(|w| {
            format!(
                "v{}",
                w.trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_found_in_common_shapes() {
        assert_eq!(
            parse_version("codex-cli 0.48.0").as_deref(),
            Some("v0.48.0")
        );
        assert_eq!(
            parse_version("2.1.3 (Claude Code)").as_deref(),
            Some("v2.1.3")
        );
        assert_eq!(parse_version("aider v0.86.1\n").as_deref(), Some("v0.86.1"));
        assert_eq!(parse_version("no version here"), None);
    }

    #[cfg(unix)]
    #[test]
    fn found_cli_comes_first_with_its_version() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("fake-agent");
        std::fs::write(&bin, "#!/bin/sh\necho 'fake-agent 3.2.0'\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let registry = providers::parse(
            r#"
            [[provider]]
            id = "missing"
            name = "Missing"
            binaries = ["not-here-anywhere"]
            login_hint = "x"
            install_url = "https://example.com"
            [[provider]]
            id = "fake"
            name = "Fake Agent"
            binaries = ["fake-agent"]
            login_hint = "x"
            install_url = "https://example.com"
            "#,
        )
        .unwrap();
        let found = scan_in(&[dir.path().to_path_buf()], &registry, true);
        assert_eq!(found[0].provider, "fake");
        assert!(found[0].found);
        assert_eq!(found[0].version.as_deref(), Some("v3.2.0"));
        assert!(!found[1].found);
    }
}
