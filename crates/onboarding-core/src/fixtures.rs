//! The prototype's sample data: four CLIs found (one signed out), three not installed, an
//! acme-shop repo with five Domains, and a 38-package monorepo grouped into six.

use std::path::PathBuf;

use crate::model::*;

fn domain(name: &str, globs: &[&str], files: usize, slot: u8) -> Domain {
    Domain {
        name: name.into(),
        globs: globs.iter().map(|g| g.to_string()).collect(),
        file_count: files,
        colour_slot: slot,
        ..Default::default()
    }
}

/// acme-shop's Domains.
pub fn domains() -> Vec<Domain> {
    vec![
        domain("api", &["crates/api/**", "api/**"], 412, 0),
        domain("web", &["apps/web/**"], 388, 1),
        domain(
            "billing",
            &["crates/billing/**", "packages/invoicing/**"],
            201,
            2,
        ),
        domain("db", &["migrations/**", "crates/db/**"], 96, 3),
        domain("infra", &["infra/**", ".github/**"], 74, 4),
    ]
}

/// infra-mono's grouped Domains.
pub fn huge_domains() -> Vec<Domain> {
    vec![
        domain("platform-core", &["packages/core-*/**"], 9120, 0),
        domain("services", &["services/**"], 12400, 1),
        domain("web-apps", &["apps/*/**"], 8800, 2),
        domain("infra", &["infra/**", "terraform/**"], 2100, 3),
        domain("tooling", &["tools/**", "scripts/**"], 1600, 4),
        domain("docs", &["docs/**"], 740, 5),
    ]
}

/// A draft for acme-shop on the Domains step.
pub fn draft() -> ProjectDraft {
    let mut d = ProjectDraft::new(PathBuf::from("/Users/demo/code/acme-shop"));
    d.step = ProjectStep::Domains;
    d.folder = Some(FolderInfo {
        is_git: true,
        branch: Some("main".into()),
        remote: Some("origin".into()),
        file_count: 1284,
        stack_hints: vec!["Rust + TS".into(), "Cargo workspace".into(), "pnpm".into()],
        existing: ExistingState::None,
    });
    d.scan = ScanState::Done {
        source: ScanSource::Ai,
    };
    d.domains = domains();
    d
}

/// What detection finds: codex (signed in), claude (signed out), gemini (unknown),
/// coderabbit (signed in), then three not installed.
pub fn detected() -> Vec<DetectedCli> {
    let found = |p: &str, bin: &str, v: &str, s: SignIn| DetectedCli {
        provider: p.into(),
        binary: PathBuf::from(bin),
        version: Some(v.into()),
        sign_in: s,
        found: true,
        install_url: crate::providers::get(p)
            .map(|x| x.install_url.clone())
            .unwrap_or_default(),
    };
    let missing = |p: &str, bin: &str| DetectedCli {
        provider: p.into(),
        binary: PathBuf::from(bin),
        version: None,
        sign_in: SignIn::Unknown,
        found: false,
        install_url: crate::providers::get(p)
            .map(|x| x.install_url.clone())
            .unwrap_or_default(),
    };
    vec![
        found(
            "codex",
            "/opt/homebrew/bin/codex",
            "v0.48.0",
            SignIn::SignedIn,
        ),
        found(
            "claude",
            "~/.local/bin/claude",
            "v2.1.3",
            SignIn::NeedsSignIn,
        ),
        found(
            "gemini",
            "/opt/homebrew/bin/gemini",
            "v0.9.2",
            SignIn::Unknown,
        ),
        found(
            "coderabbit",
            "/usr/local/bin/coderabbit",
            "v1.4.0",
            SignIn::SignedIn,
        ),
        missing("antigravity", "agy"),
        missing("aider", "aider"),
        missing("cursor", "cursor-agent"),
    ]
}

/// The four found agents, after "Add all found".
pub fn agents() -> Vec<AgentSpec> {
    let mut taken = Vec::new();
    detected()
        .into_iter()
        .filter(|d| d.found)
        .map(|d| {
            let p = crate::providers::get(&d.provider).unwrap();
            let mut a = AgentSpec::new(d.provider.clone(), p.name.clone(), AgentKind::Cli);
            a.provider = Some(d.provider.clone());
            let slot = crate::identity::color_slot(Some(&d.provider), &a.id, &taken);
            taken.push(slot);
            a.color_slot = Some(slot);
            a.cli = Some(CliCfg {
                binary: d.binary.display().to_string(),
                args: p.default_args.clone(),
                ..Default::default()
            });
            a.verification = match d.sign_in {
                SignIn::NeedsSignIn => Verification::Warn {
                    reason: WarnReason::NotSignedIn {
                        version: d.version.clone().unwrap_or_default(),
                        login_cmd: p.login_hint.clone(),
                    },
                },
                s => Verification::Ok {
                    version: d.version.clone().unwrap_or_default(),
                    sign_in: s,
                    detail: String::new(),
                },
            };
            a
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_all_found_gives_three_verified_and_one_needing_sign_in() {
        let agents = agents();
        assert_eq!(agents.len(), 4);
        assert_eq!(agents.iter().filter(|a| a.verification.is_ok()).count(), 3);
        assert_eq!(
            agents.iter().filter(|a| a.verification.is_added()).count(),
            4
        );
        assert_eq!(detected().iter().filter(|d| !d.found).count(), 3);
    }
}
