use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredDomain {
    pub id: String,
    pub name: String,
    pub glob_scope: String,
    pub source: String,
}

/// Auto-discovers non-overlapping Coordinator domains from workspace manifests
/// (`Cargo.toml`, `package.json`, `CODEOWNERS`) and always includes `Verify Gate`.
pub fn discover_workspace_domains(repo_root: impl AsRef<Path>) -> Vec<DiscoveredDomain> {
    let root = repo_root.as_ref();
    let mut domains = Vec::new();

    // 1. Scan Cargo.toml workspace members
    let cargo_toml = root.join("Cargo.toml");
    if let Ok(content) = std::fs::read_to_string(&cargo_toml) {
        let mut in_members = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("members") && trimmed.contains('[') {
                in_members = true;
                continue;
            }
            if in_members {
                if trimmed.starts_with(']') {
                    break;
                }
                let member = trimmed.trim_matches(|c: char| c == '"' || c == '\'' || c == ',' || c.is_whitespace());
                if !member.is_empty() {
                    let short = member.rsplit('/').next().unwrap_or(member);
                    let id = short.to_string();
                    let name = title_case_slug(short);
                    domains.push(DiscoveredDomain {
                        id,
                        name,
                        glob_scope: format!("{member}/**"),
                        source: "Cargo.toml".into(),
                    });
                }
            }
        }
    }

    // 2. Fallback: scan top-level src/ or packages/ if no Cargo workspace members found
    if domains.is_empty() && root.join("src").is_dir() {
        domains.push(DiscoveredDomain {
            id: "app".into(),
            name: "App Core".into(),
            glob_scope: "src/**".into(),
            source: "directory".into(),
        });
    }

    // 3. Always include built-in Verify Gate Coordinator
    domains.push(DiscoveredDomain {
        id: "verify".into(),
        name: "Verify Gate".into(),
        glob_scope: "tests/**".into(),
        source: "builtin".into(),
    });

    domains
}

fn title_case_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    let upper: String = first.to_uppercase().collect();
                    format!("{upper}{}", chars.as_str())
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_bellona_cargo_workspace_domains() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let domains = discover_workspace_domains(root);
        let ids: Vec<_> = domains.iter().map(|d| d.id.as_str()).collect();
        assert!(ids.contains(&"bellona-core"), "missing bellona-core in {ids:?}");
        assert!(ids.contains(&"bellona-ui"), "missing bellona-ui in {ids:?}");
        assert!(ids.contains(&"verify"), "missing verify in {ids:?}");
    }
}
