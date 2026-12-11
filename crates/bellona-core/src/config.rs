use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};

use crate::discovery::DiscoveredDomain;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingRule {
    pub tag: String,
    pub instruction: String,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoleNames {
    pub orchestrator: String,
    pub coordinator: String,
    pub worker: String,
}

impl Default for RoleNames {
    fn default() -> Self {
        Self {
            orchestrator: "Orchestrator".into(),
            coordinator: "Coordinator".into(),
            worker: "Worker".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoleSvgPaths {
    pub orchestrator: Option<PathBuf>,
    pub coordinator: Option<PathBuf>,
    pub worker: Option<PathBuf>,
}

/// Per-project configuration created by the Project Onboarding flow
/// and persisted at `<repo_root>/.bellona/project.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectConfig {
    pub project_path: PathBuf,
    pub initial_provider: String,
    pub connected_providers: Vec<String>,
    pub domains: Vec<DiscoveredDomain>,
    pub routing_rules: Vec<RoutingRule>,
    pub compression_enabled: bool,
    pub seatbelt_enabled: bool,
    pub cow_worktrees_enabled: bool,
    pub roles: RoleNames,
    pub custom_svg_paths: RoleSvgPaths,
}

impl ProjectConfig {
    pub fn config_path(repo_root: impl AsRef<Path>) -> PathBuf {
        repo_root.as_ref().join(".bellona").join("project.json")
    }

    pub fn exists(repo_root: impl AsRef<Path>) -> bool {
        Self::config_path(repo_root).is_file()
    }

    pub fn load(repo_root: impl AsRef<Path>) -> Result<Self> {
        let path = Self::config_path(repo_root);
        let raw = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, repo_root: impl AsRef<Path>) -> Result<()> {
        let path = Self::config_path(repo_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        std::fs::write(path, raw)?;
        Ok(())
    }
}

/// Stores a provider API key in the OS Keychain (`bellona` service).
pub fn store_provider_api_key(provider: &str, api_key: &str) -> Result<()> {
    let account = match provider {
        "anthropic" => "anthropic_api_key",
        "openai" => "openai_api_key",
        "gemini" => "gemini_api_key",
        "coderabbit" => "coderabbit_api_key",
        other => other,
    };
    let entry = keyring::Entry::new("bellona", account)?;
    entry.set_password(api_key)?;
    Ok(())
}

/// Sends an uploaded `.svg` icon to the user's connected AI provider to restyle
/// into a clean 64x64 2.5D command-map token, saving the result under `out_dir`.
pub fn restyle_svg_with_ai_sync(
    svg_path: &Path,
    role_key: &str,
    role_name: &str,
    provider: &str,
    out_dir: &Path,
) -> Result<PathBuf> {
    let raw_svg = std::fs::read_to_string(svg_path)?;
    let prompt = format!(
        "Analyze the parts and silhouette of this SVG icon for '{role_name}' and transform it into a \
         2.5D isometric tactical game figure (like Age of Empires unit art) while PRESERVING its actual colors:\n\
         1. Analyze each part of the figure (head/helm/crown, torso/cloak, shield/weapon, base) and assume a top-left 3/4 light source.\n\
         2. Add explicit 2.5D extruded depth: draw darker shaded side/bottom-right bevel faces on armor, shields, crowns, and weapons so they have real 3D thickness instead of flat 2D shapes.\n\
         3. Add cast & ambient occlusion shadows: add dark semi-transparent <path> shadow layers (fill=\"#000000\" fill-opacity=\"0.28\"..\"0.45\") where parts overlap (e.g. under crown rims, under helmet visors, behind shields/weapons, and on the right/bottom side of every form).\n\
         4. Add directional <linearGradient>/<radialGradient> fills in <defs> plus crisp bright top-left specular rim highlights (stroke-opacity=\"0.7\").\n\
         5. Add a grounded 2.5D contact shadow <ellipse> beneath the figure's feet.\n\
         6. Do NOT use <filter> or feDropShadow (use explicit vector shadow paths and gradients instead).\n\
         Keep viewBox=\"0 0 64 64\". Return ONLY valid raw <svg>...</svg> markup with no markdown fences or prose.\n\n{raw_svg}"
    );

    let path_env = format!(
        "{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("HOME").unwrap_or_default(),
        std::env::var("PATH").unwrap_or_default()
    );

    let (bin, args): (&str, Vec<&str>) = match provider {
        "anthropic" => ("claude", vec!["-p", &prompt, "--output-format", "text"]),
        "openai" => ("codex", vec!["exec", &prompt]),
        "gemini" => ("gemini", vec!["-p", &prompt]),
        "ollama" => ("ollama", vec!["run", "qwen2.5-coder", &prompt]),
        _ => return Err(anyhow!("Unsupported provider for SVG restyling: {provider}")),
    };

    let out = StdCommand::new(bin)
        .args(&args)
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let detail = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err
        };
        return Err(anyhow!("{bin} exited with {}: {detail}", out.status));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let start = stdout
        .find("<svg")
        .ok_or_else(|| anyhow!("AI response did not contain <svg>"))?;
    let end = stdout
        .rfind("</svg>")
        .ok_or_else(|| anyhow!("AI response did not contain </svg>"))?;
    let cleaned = &stdout[start..end + "</svg>".len()];

    std::fs::create_dir_all(out_dir)?;
    let dest = out_dir.join(format!("{role_key}_restyled.svg"));
    std::fs::write(&dest, cleaned)?;
    Ok(dest)
}

/// Streaming variant of `restyle_svg_with_ai_sync` emitting live CLI output lines.
pub fn restyle_svg_with_ai_streaming(
    svg_path: &Path,
    role_key: &str,
    role_name: &str,
    provider: &str,
    out_dir: &Path,
    mut on_line: impl FnMut(&str),
) -> Result<PathBuf> {
    let raw_svg = std::fs::read_to_string(svg_path)?;
    let prompt = format!(
        "Analyze the parts and silhouette of this SVG icon for '{role_name}' and transform it into a \
         2.5D isometric tactical game figure (like Age of Empires unit art) while PRESERVING its actual colors:\n\
         1. Analyze each part of the figure (head/helm/crown, torso/cloak, shield/weapon, base) and assume a top-left 3/4 light source.\n\
         2. Add explicit 2.5D extruded depth: draw darker shaded side/bottom-right bevel faces on armor, shields, crowns, and weapons so they have real 3D thickness instead of flat 2D shapes.\n\
         3. Add cast & ambient occlusion shadows: add dark semi-transparent <path> shadow layers (fill=\"#000000\" fill-opacity=\"0.28\"..\"0.45\") where parts overlap (e.g. under crown rims, under helmet visors, behind shields/weapons, and on the right/bottom side of every form).\n\
         4. Add directional <linearGradient>/<radialGradient> fills in <defs> plus crisp bright top-left specular rim highlights (stroke-opacity=\"0.7\").\n\
         5. Add a grounded 2.5D contact shadow <ellipse> beneath the figure's feet.\n\
         6. Do NOT use <filter> or feDropShadow (use explicit vector shadow paths and gradients instead).\n\
         Keep viewBox=\"0 0 64 64\". Return ONLY valid raw <svg>...</svg> markup with no markdown fences or prose.\n\n{raw_svg}"
    );
    on_line(&format!("[restyle:{role_name}] Launching {provider}..."));
    let stdout = run_provider_cli_streaming(provider, &prompt, &mut on_line)?;
    let start = stdout
        .find("<svg")
        .ok_or_else(|| anyhow!("AI response did not contain <svg>"))?;
    let end = stdout
        .rfind("</svg>")
        .ok_or_else(|| anyhow!("AI response did not contain </svg>"))?;
    let cleaned = &stdout[start..end + "</svg>".len()];
    std::fs::create_dir_all(out_dir)?;
    let dest = out_dir.join(format!("{role_key}_restyled.svg"));
    std::fs::write(&dest, cleaned)?;
    on_line(&format!("[restyle:{role_name}] Saved {}", dest.display()));
    Ok(dest)
}

/// Uses the connected AI provider to propose tailored `RoutingRule` suggestions
/// for the scanned repository domains and connected providers.
pub fn generate_rule_suggestions_sync(
    provider: &str,
    connected: &[String],
    domains: &[String],
) -> Result<Vec<RoutingRule>> {
    let valid_ids = connected.join(", ");
    let prompt = format!(
        "Given these connected AI provider IDs: [{valid_ids}]\nAnd these repository domains: {:?}\n\
         Propose 4 concise, practical routing rules assigning different kinds of tasks \
         (e.g. UI, deep architecture, backend, tests/review) across the connected providers.\n\
         Return ONLY a raw JSON array (no markdown fences, no prose) with exact keys:\n\
         [{{\"tag\":\"Short Tag\",\"instruction\":\"Clear routing rule\",\"provider\":\"<one of: {valid_ids}>\"}}]",
        domains
    );

    let path_env = format!(
        "{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("HOME").unwrap_or_default(),
        std::env::var("PATH").unwrap_or_default()
    );

    let (bin, args): (&str, Vec<&str>) = match provider {
        "anthropic" => ("claude", vec!["-p", &prompt, "--output-format", "text"]),
        "openai" => ("codex", vec!["exec", &prompt]),
        "gemini" => ("gemini", vec!["-p", &prompt]),
        "ollama" => ("ollama", vec!["run", "qwen2.5-coder", &prompt]),
        _ => return Err(anyhow!("Unsupported provider for suggestions: {provider}")),
    };

    let out = StdCommand::new(bin).args(&args).env("PATH", path_env).output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let detail = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err
        };
        return Err(anyhow!("{bin} exited with {}: {detail}", out.status));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let s = raw.find('[').ok_or_else(|| anyhow!("No JSON array in AI output"))?;
    let e = raw.rfind(']').ok_or_else(|| anyhow!("Unclosed JSON array in AI output"))?;
    let parsed: Vec<RoutingRule> = serde_json::from_str(&raw[s..=e])?;

    let normalized: Vec<RoutingRule> = parsed
        .into_iter()
        .filter_map(|mut r| {
            let norm = normalize_provider_id(&r.provider);
            if connected.iter().any(|c| c == norm) {
                r.provider = norm.to_string();
                Some(r)
            } else if let Some(first) = connected.first() {
                r.provider = first.clone();
                Some(r)
            } else {
                None
            }
        })
        .collect();

    Ok(normalized)
}

/// Streaming variant of `generate_rule_suggestions_sync` emitting live CLI output lines.
pub fn generate_rule_suggestions_streaming(
    provider: &str,
    connected: &[String],
    domains: &[String],
    mut on_line: impl FnMut(&str),
) -> Result<Vec<RoutingRule>> {
    let valid_ids = connected.join(", ");
    let prompt = format!(
        "Given these connected AI provider IDs: [{valid_ids}]\nAnd these repository domains: {:?}\n\
         Propose 4 concise, practical routing rules assigning different kinds of tasks \
         (e.g. UI, deep architecture, backend, tests/review) across the connected providers.\n\
         Return ONLY a raw JSON array (no markdown fences, no prose) with exact keys:\n\
         [{{\"tag\":\"Short Tag\",\"instruction\":\"Clear routing rule\",\"provider\":\"<one of: {valid_ids}>\"}}]",
        domains
    );
    on_line(&format!("[rules] Launching {provider} for routing suggestions..."));
    let raw = run_provider_cli_streaming(provider, &prompt, &mut on_line)?;
    let s = raw.find('[').ok_or_else(|| anyhow!("No JSON array in AI output"))?;
    let e = raw.rfind(']').ok_or_else(|| anyhow!("Unclosed JSON array in AI output"))?;
    let parsed: Vec<RoutingRule> = serde_json::from_str(&raw[s..=e])?;
    let normalized: Vec<RoutingRule> = parsed
        .into_iter()
        .filter_map(|mut r| {
            let norm = normalize_provider_id(&r.provider);
            if connected.iter().any(|c| c == norm) {
                r.provider = norm.to_string();
                Some(r)
            } else {
                connected.first().map(|first| {
                    r.provider = first.clone();
                    r
                })
            }
        })
        .collect();
    on_line(&format!("[rules] Generated {} suggestions ✓", normalized.len()));
    Ok(normalized)
}

fn run_provider_cli_streaming(
    provider: &str,
    prompt: &str,
    on_line: &mut impl FnMut(&str),
) -> Result<String> {
    let path_env = format!(
        "{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("HOME").unwrap_or_default(),
        std::env::var("PATH").unwrap_or_default()
    );
    let (bin, args): (&str, Vec<&str>) = match provider {
        "anthropic" => ("claude", vec!["-p", prompt, "--output-format", "text"]),
        "openai" => ("codex", vec!["exec", prompt]),
        "gemini" => ("gemini", vec!["-p", prompt]),
        "ollama" => ("ollama", vec!["run", "qwen2.5-coder", prompt]),
        _ => return Err(anyhow!("Unsupported provider: {provider}")),
    };
    let mut child = StdCommand::new(bin)
        .args(&args)
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let err_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(err) = stderr {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                if !buf.is_empty() {
                    buf.push('\n');
                }
                buf.push_str(&l);
            }
        }
        buf
    });

    let mut raw_out = String::new();
    if let Some(out) = stdout {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            on_line(&l);
            raw_out.push_str(&l);
            raw_out.push('\n');
        }
    }
    let status = child.wait()?;
    let err_text = err_handle.join().unwrap_or_default();
    if !err_text.trim().is_empty() {
        for l in err_text.lines().take(6) {
            on_line(&format!("[stderr] {l}"));
        }
    }
    if !status.success() {
        let detail = if !err_text.trim().is_empty() {
            err_text
        } else {
            raw_out.trim().to_string()
        };
        return Err(anyhow!("{bin} exited with {status}: {detail}"));
    }
    Ok(raw_out)
}

fn normalize_provider_id(raw: &str) -> &str {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("claude") || lower.contains("anthropic") {
        "anthropic"
    } else if lower.contains("codex") || lower.contains("openai") || lower.contains("gpt") {
        "openai"
    } else if lower.contains("coderabbit") {
        "coderabbit"
    } else if lower.contains("gemini") {
        "gemini"
    } else if lower.contains("ollama") {
        "ollama"
    } else {
        "anthropic"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn project_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("bellona-cfg-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!ProjectConfig::exists(&dir));

        let cfg = ProjectConfig {
            project_path: dir.clone(),
            initial_provider: "anthropic".into(),
            connected_providers: vec!["anthropic".into(), "openai".into()],
            domains: vec![DiscoveredDomain {
                id: "core".into(),
                name: "Core".into(),
                glob_scope: "crates/core/**".into(),
                source: "ai-scan".into(),
            }],
            routing_rules: vec![RoutingRule {
                tag: "UI".into(),
                instruction: "All UI tasks -> Claude".into(),
                provider: "anthropic".into(),
            }],
            compression_enabled: true,
            seatbelt_enabled: true,
            cow_worktrees_enabled: true,
            roles: RoleNames::default(),
            custom_svg_paths: RoleSvgPaths::default(),
        };

        cfg.save(&dir).unwrap();
        assert!(ProjectConfig::exists(&dir));
        let loaded = ProjectConfig::load(&dir).unwrap();
        assert_eq!(loaded, cfg);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
