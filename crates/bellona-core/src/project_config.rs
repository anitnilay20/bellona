use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};

use crate::discovery::DiscoveredDomain;
use crate::gates::RoleApprovalPolicy;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleCapabilityBindings {
    #[serde(default)]
    pub orchestrator_skills: Vec<String>,
    #[serde(default)]
    pub orchestrator_mcp: Vec<String>,
    #[serde(default)]
    pub coordinator_skills: Vec<String>,
    #[serde(default)]
    pub coordinator_mcp: Vec<String>,
    #[serde(default)]
    pub worker_skills: Vec<String>,
    #[serde(default)]
    pub worker_mcp: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingRule {
    pub tag: String,
    pub instruction: String,
    pub provider: String,
}

/// A project rule from the Command Center's Rules editor: the sentence the user wrote and
/// its structured form (`when` → `then`). Team rules live in [`ProjectConfig::rules`];
/// personal ones in the user's settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectRule {
    pub id: String,
    /// `routing`, `review`, `autonomy`, `merge`, `approval`, `budgets`, `limits`, `paths`
    /// or `accounts`.
    pub section: String,
    pub sentence: String,
    #[serde(default)]
    pub when: String,
    #[serde(default)]
    pub then: String,
    #[serde(default = "rule_enabled")]
    pub enabled: bool,
}

fn rule_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoleNames {
    pub orchestrator: String,
    pub coordinator: String,
    pub worker: String,
}

impl Default for RoleNames {
    /// Captain, Mate, Bot.
    fn default() -> Self {
        Self::preset(orchestrator_core::agent::NAME_SETS[0].names)
    }
}

impl RoleNames {
    pub fn preset(names: [&str; 3]) -> Self {
        let [orchestrator, coordinator, worker] = names;
        Self {
            orchestrator: orchestrator.into(),
            coordinator: coordinator.into(),
            worker: worker.into(),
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
    #[serde(default)]
    pub approval_policy: RoleApprovalPolicy,
    #[serde(default)]
    pub role_capabilities: RoleCapabilityBindings,
    /// Team-shareable rules from the Rules editor (routing, review, merge, protected
    /// paths). Enabled routing rules are mirrored into [`Self::routing_rules`].
    #[serde(default)]
    pub rules: Vec<ProjectRule>,
    /// The guards set on coordinators the user or the orchestrator created, by domain id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coordinators: Vec<CoordinatorSpec>,
}

/// A coordinator's boundaries and rules, beyond its domain's scope. Matched to a domain in
/// [`ProjectConfig::domains`] by id.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoordinatorSpec {
    pub id: String,
    /// More folders it owns, beyond the domain's `glob_scope`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    /// Globs inside its scope it doesn't own: writing there asks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Globs its workers may never write: refused, and flagged again at merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected: Vec<String>,
    /// The agent its workers run (`claude`, `codex`, …); else the project's routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The most its workers may do without asking, whatever the project allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy_cap: Option<crate::gates::ApprovalMode>,
    /// What its workers may spend a day (from local midnight), in whole USD; new work
    /// waits past it until the next day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<u32>,
    /// How many of its workers run at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_workers: Option<u8>,
    /// Ask before any of its PRs merges.
    #[serde(default)]
    pub ask_before_merge: bool,
    /// Standing instructions, given to every worker it starts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
    /// Words that send a task here (`checkout`, `stripe`, …), beyond its name and folders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// `user` or `orchestrator`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub created_by: String,
    /// The environment its workers run on (its name in Bellona's settings), unless a task
    /// says where; else this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
}

impl CoordinatorSpec {
    /// Its scope as `GlobGate` globs: the domain's and its own, then `!` exclusions and
    /// protected paths.
    pub fn globs(&self, domain_scope: &str) -> Vec<String> {
        let mut out: Vec<String> = std::iter::once(domain_scope.trim())
            .chain(self.include.iter().map(|g| g.trim()))
            .filter(|g| !g.is_empty())
            .map(str::to_string)
            .collect();
        out.dedup();
        out.extend(
            self.exclude
                .iter()
                .chain(&self.protected)
                .map(|g| g.trim())
                .filter(|g| !g.is_empty())
                .map(|g| format!("!{g}")),
        );
        out
    }
}

impl ProjectConfig {
    /// The spec for the domain `id`, if one was saved.
    pub fn coordinator(&self, id: &str) -> Option<&CoordinatorSpec> {
        self.coordinators.iter().find(|c| c.id == id)
    }

    pub fn config_path(repo_root: impl AsRef<Path>) -> PathBuf {
        repo_root.as_ref().join(".bellona").join("project.json")
    }

    pub fn icons_dir(repo_root: impl AsRef<Path>) -> PathBuf {
        repo_root.as_ref().join(".bellona").join("icons")
    }

    pub fn exists(repo_root: impl AsRef<Path>) -> bool {
        Self::config_path(repo_root).is_file()
    }

    pub fn load(repo_root: impl AsRef<Path>) -> Result<Self> {
        let path = Self::config_path(repo_root);
        let raw = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    /// The repository's config; `None` only when it has none. A file that can't be read
    /// or parsed is an error, so callers that save never write a new config over it.
    pub fn load_if_present(repo_root: impl AsRef<Path>) -> Result<Option<Self>> {
        let path = Self::config_path(repo_root);
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(anyhow!(e).context(format!("Couldn't read {}", path.display())));
            }
        };
        serde_json::from_str(&raw).map(Some).map_err(|e| {
            anyhow!(
                "{} isn't valid ({e}). Fix it, or move it aside to start over: Bellona won't \
                 save over it.",
                path.display()
            )
        })
    }

    pub fn save(&self, repo_root: impl AsRef<Path>) -> Result<()> {
        let path = Self::config_path(&repo_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        std::fs::write(path, raw)?;
        // Not throwaway folders (tests save configs in the temp folder).
        if !repo_root.as_ref().starts_with(std::env::temp_dir())
            && !repo_root.as_ref().starts_with("/private/var/folders")
        {
            let _ = ProjectRegistry::register(repo_root.as_ref());
        }
        Ok(())
    }
}

/// Global list of onboarded project root paths stored in `<config root>/projects.json`
/// (`~/.bellona` unless `BELLONA_CONFIG_DIR` or a portable install says otherwise).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectRegistry {
    pub projects: Vec<PathBuf>,
}

impl ProjectRegistry {
    pub fn registry_path() -> PathBuf {
        crate::config_dir::config_root()
            .unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                PathBuf::from(home).join(".bellona")
            })
            .join("projects.json")
    }

    /// Takes `repo_root` off the list (the project was removed from Bellona).
    pub fn unregister(repo_root: &Path) -> Result<()> {
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let want = canon(repo_root);
        let mut reg = Self::load();
        let before = reg.projects.len();
        reg.projects.retain(|p| canon(p) != want);
        if reg.projects.len() != before {
            std::fs::write(Self::registry_path(), serde_json::to_string_pretty(&reg)?)?;
        }
        Ok(())
    }

    pub fn load() -> Self {
        let path = Self::registry_path();
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(reg) = serde_json::from_str::<Self>(&raw)
        {
            return reg;
        }
        Self::default()
    }

    pub fn register(repo_root: &Path) -> Result<()> {
        let mut reg = Self::load();
        let canonical =
            std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
        if !reg
            .projects
            .iter()
            .any(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == canonical)
        {
            reg.projects.push(canonical);
            let path = Self::registry_path();
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, serde_json::to_string_pretty(&reg)?)?;
        }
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

/// What each role's piece is on the tabletop map, for [`restyle_svg_prompt`].
fn piece_brief(role_key: &str) -> &'static str {
    match role_key {
        "orchestrator" => {
            "the tallest piece on the board, the one all work flows from: stately and upright, \
             it may carry a glowing core or crest; about 56 of the 64 units tall"
        }
        "coordinator" => {
            "a mid-sized piece that leads one area of the code, like a standard-bearer or a \
             tower; about 48 of the 64 units tall"
        }
        _ => {
            "the smallest piece: many stand together and it's often only 30 px tall, so chunky \
             shapes, a clear silhouette and one accent; about 38 of the 64 units tall"
        }
    }
}

/// The prompt that asks an agent to redraw `raw_svg` as the `role_key` piece of Bellona's
/// tabletop map, named `role_name` in this project.
pub fn restyle_svg_prompt(role_key: &str, role_name: &str, raw_svg: &str) -> String {
    format!(
        "You are redrawing an SVG icon as a game piece for Bellona, a desktop app whose Command \
         Center map is a 2.5D tabletop: a dark board seen from above at an isometric angle, \
         where pieces stand on round bases that the app draws itself.\n\n\
         This piece is the \"{role_name}\": {brief}.\n\n\
         Redraw the icon below as that piece:\n\
         - Keep what makes it recognizable: its silhouette, its parts and its colors. Don't add \
         text, letters or logos. If it's a one-color line icon (strokes or currentColor), turn \
         the strokes into solid shapes: grey for the body and one fitting accent.\n\
         - Make it 3D, like a small painted miniature lit from the top left: each form gets a lit \
         top face, a mid-tone left face and a dark right face. Shade with <linearGradient> and \
         <radialGradient> in <defs>, put a thin light rim (stroke=\"#ffffff\", \
         stroke-opacity 0.5 to 0.7, stroke-width 0.6) on edges facing the light, and dark \
         see-through shapes (fill=\"#000000\", fill-opacity 0.2 to 0.4) where parts overlap.\n\
         - Match the app: neutral parts in cool greys from #f4f4f5 (lit) to #3f3f46 (shadow), \
         and at most two accent colors taken from the original. It stands on a dark board, so \
         keep the lit faces light enough to stand out.\n\
         - Frame: viewBox=\"0 0 64 64\" width=\"192\" height=\"192\". Center it on x = 32 with \
         its feet on y = 60, and leave the 4 units below empty. Draw no base, plinth, ground or \
         shadow under it: the app draws the base.\n\
         - Keep it readable at 30 px: bold shapes, no hairlines or tiny details.\n\
         - Plain SVG only: no <script>, <foreignObject>, <image>, <text>, <filter>, <mask> or \
         <style>, no CSS, no links to files or URLs, and at most 80 elements.\n\n\
         Reply with only the SVG, from <svg to </svg>, with no Markdown fences and no \
         explanation.\n\nThe icon:\n{raw_svg}",
        brief = piece_brief(role_key),
    )
}

/// The SVG in an agent's reply to [`restyle_svg_prompt`], or why it can't be used.
pub fn restyled_svg(reply: &str) -> Result<String> {
    let end = reply
        .rfind("</svg>")
        .ok_or_else(|| anyhow!("the reply has no </svg>"))?
        + "</svg>".len();
    let start = reply[..end]
        .rfind("<svg")
        .ok_or_else(|| anyhow!("the reply has no <svg>"))?;
    let svg = reply[start..end].trim();
    if svg.len() > 200_000 {
        return Err(anyhow!(
            "the SVG is {} KB, over the 200 KB limit",
            svg.len() / 1000
        ));
    }
    let lower = svg.to_ascii_lowercase();
    for banned in [
        "<script",
        "<foreignobject",
        "<image",
        "<iframe",
        "javascript:",
        "@import",
        "href=\"http",
        "href='http",
        "url(http",
        "<!entity",
        "<!doctype",
    ] {
        if lower.contains(banned) {
            return Err(anyhow!("the SVG contains {banned}, which isn't allowed"));
        }
    }
    let tag_end = svg.find('>').unwrap_or(svg.len());
    if !svg[..tag_end].contains("viewBox") {
        return Err(anyhow!("the SVG has no viewBox"));
    }
    Ok(svg.to_string())
}

/// Sends an uploaded `.svg` icon to the user's connected AI provider to redraw as the
/// `role_key` piece of the tabletop map, saving it under `out_dir`.
pub fn restyle_svg_with_ai_sync(
    svg_path: &Path,
    role_key: &str,
    role_name: &str,
    provider: &str,
    out_dir: &Path,
) -> Result<PathBuf> {
    restyle_svg_with_ai_streaming(svg_path, role_key, role_name, provider, out_dir, |_| {})
}

/// Streaming variant of `restyle_svg_with_ai_sync` emitting live CLI output lines.
pub fn restyle_svg_with_ai_streaming(
    svg_path: &Path,
    role_key: &str,
    role_name: &str,
    provider: &str,
    out_dir: &Path,
    on_line: impl FnMut(&str),
) -> Result<PathBuf> {
    restyle_svg_with_ai_streaming_with_binary(
        svg_path, role_key, role_name, provider, None, out_dir, on_line,
    )
}

/// [`restyle_svg_with_ai_streaming`] with the agent's own CLI binary, when it has one. A
/// reply that can't be used is sent back once, with the reason.
pub fn restyle_svg_with_ai_streaming_with_binary(
    svg_path: &Path,
    role_key: &str,
    role_name: &str,
    provider: &str,
    binary_override: Option<&str>,
    out_dir: &Path,
    mut on_line: impl FnMut(&str),
) -> Result<PathBuf> {
    let raw_svg = std::fs::read_to_string(svg_path)?;
    let prompt = restyle_svg_prompt(role_key, role_name, &raw_svg);
    let label = binary_override
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(provider);
    on_line(&format!("[restyle:{role_name}] Launching {label}..."));
    let reply = run_provider_cli_in_dir_streaming_with_binary(
        None,
        provider,
        binary_override,
        &prompt,
        &mut on_line,
    )?;
    let svg = match restyled_svg(&reply) {
        Ok(svg) => svg,
        Err(why) => {
            on_line(&format!(
                "[restyle:{role_name}] Can't use that reply ({why}); asking once more..."
            ));
            let retry = format!(
                "{prompt}\n\nYour last reply couldn't be used: {why}. Reply again with only the SVG."
            );
            let reply = run_provider_cli_in_dir_streaming_with_binary(
                None,
                provider,
                binary_override,
                &retry,
                &mut on_line,
            )?;
            restyled_svg(&reply)?
        }
    };
    std::fs::create_dir_all(out_dir)?;
    let dest = out_dir.join(format!("{role_key}_restyled.svg"));
    std::fs::write(&dest, svg)?;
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

    let home = std::env::var("HOME").unwrap_or_default();
    let path_env = format!(
        "{home}/bin:{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );

    let (bin, args): (&str, Vec<&str>) = match provider {
        "anthropic" => ("claude", vec!["-p", &prompt, "--output-format", "text"]),
        "openai" => ("codex", vec!["exec", &prompt]),
        "antigravity" => ("agy", vec!["-p", &prompt, "--output-format", "text"]),
        "gemini" => ("gemini", vec!["-p", &prompt]),
        "ollama" => ("ollama", vec!["run", "qwen2.5-coder", &prompt]),
        _ => return Err(anyhow!("Unsupported provider for suggestions: {provider}")),
    };

    let out = StdCommand::new(bin)
        .args(&args)
        .env("PATH", path_env)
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

    let raw = String::from_utf8_lossy(&out.stdout);
    let s = raw
        .find('[')
        .ok_or_else(|| anyhow!("No JSON array in AI output"))?;
    let e = raw
        .rfind(']')
        .ok_or_else(|| anyhow!("Unclosed JSON array in AI output"))?;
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
    on_line: impl FnMut(&str),
) -> Result<Vec<RoutingRule>> {
    generate_rule_suggestions_streaming_with_binary(provider, None, connected, domains, on_line)
}

/// Streaming variant of `generate_rule_suggestions_sync` with an optional CLI binary override.
pub fn generate_rule_suggestions_streaming_with_binary(
    provider: &str,
    binary_override: Option<&str>,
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
    let label = binary_override
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(provider);
    on_line(&format!(
        "[rules] Launching {label} for routing suggestions..."
    ));
    let raw = run_provider_cli_in_dir_streaming_with_binary(
        None,
        provider,
        binary_override,
        &prompt,
        &mut on_line,
    )?;
    let s = raw
        .find('[')
        .ok_or_else(|| anyhow!("No JSON array in AI output"))?;
    let e = raw
        .rfind(']')
        .ok_or_else(|| anyhow!("Unclosed JSON array in AI output"))?;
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
    on_line(&format!(
        "[rules] Generated {} suggestions ✓",
        normalized.len()
    ));
    Ok(normalized)
}

pub fn run_provider_cli_in_dir_streaming(
    repo_root: Option<&Path>,
    provider: &str,
    prompt: &str,
    on_line: &mut impl FnMut(&str),
) -> Result<String> {
    run_provider_cli_in_dir_streaming_with_binary(repo_root, provider, None, prompt, on_line)
}

pub fn run_provider_cli_in_dir_streaming_with_binary(
    repo_root: Option<&Path>,
    provider: &str,
    binary_override: Option<&str>,
    prompt: &str,
    on_line: &mut impl FnMut(&str),
) -> Result<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let path_env = format!(
        "{home}/bin:{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let is_claude_stream = provider == "anthropic";
    let (default_bin, args): (&str, Vec<&str>) = match provider {
        "anthropic" => (
            "claude",
            vec!["-p", prompt, "--output-format", "stream-json", "--verbose"],
        ),
        "openai" => ("codex", vec!["exec", prompt]),
        "antigravity" => ("agy", vec!["-p", prompt, "--output-format", "text"]),
        "gemini" => ("gemini", vec!["-p", prompt]),
        "ollama" => ("ollama", vec!["run", "qwen2.5-coder", prompt]),
        _ => return Err(anyhow!("Unsupported provider: {provider}")),
    };
    let bin = binary_override
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(default_bin);
    let mut cmd = StdCommand::new(bin);
    if let Some(dir) = repo_root {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .args(&args)
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    on_line(&format!("Spawned {bin} (waiting for stream)..."));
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

    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        if let Some(out) = stdout {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(Some(l)).is_err() {
                    return;
                }
            }
        }
        let _ = tx.send(None);
    });

    let started = std::time::Instant::now();
    let mut raw_out = String::new();
    let mut claude_result: Option<String> = None;
    let mut claude_text_acc = String::new();

    loop {
        match rx.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(Some(l)) => {
                if is_claude_stream {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&l) {
                        match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                            "system" => {
                                let sub = val.get("subtype").and_then(|v| v.as_str()).unwrap_or("");
                                if sub == "init" {
                                    let model = val
                                        .get("model")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("claude");
                                    on_line(&format!("[claude] session ready (model: {model})"));
                                } else if sub == "hook_started" {
                                    on_line("[claude] initializing session...");
                                }
                            }
                            "assistant" => {
                                if let Some(items) =
                                    val.pointer("/message/content").and_then(|v| v.as_array())
                                {
                                    for item in items {
                                        let kind =
                                            item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                        match kind {
                                            "tool_use" => {
                                                let name = item
                                                    .get("name")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("tool");
                                                on_line(&format!("[claude] calling tool: {name}"));
                                            }
                                            "thinking" => {
                                                on_line("[claude] thinking...");
                                            }
                                            "text" => {
                                                if let Some(txt) =
                                                    item.get("text").and_then(|v| v.as_str())
                                                {
                                                    if !claude_text_acc.is_empty() {
                                                        claude_text_acc.push('\n');
                                                    }
                                                    claude_text_acc.push_str(txt);
                                                    let preview = txt
                                                        .lines()
                                                        .next()
                                                        .unwrap_or("")
                                                        .chars()
                                                        .take(120)
                                                        .collect::<String>();
                                                    if !preview.is_empty() {
                                                        on_line(&format!("[claude] {preview}"));
                                                    }
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            "result" => {
                                if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
                                    claude_result = Some(res.to_string());
                                }
                                let ms =
                                    val.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                                on_line(&format!(
                                    "[claude] completed in {:.1}s",
                                    ms as f64 / 1000.0
                                ));
                            }
                            _ => {}
                        }
                    } else {
                        on_line(&l);
                        raw_out.push_str(&l);
                        raw_out.push('\n');
                    }
                } else {
                    on_line(&l);
                    raw_out.push_str(&l);
                    raw_out.push('\n');
                }
            }
            Ok(None) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                on_line(&format!(
                    "⏳ waiting on {bin}... ({}s elapsed)",
                    started.elapsed().as_secs()
                ));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let status = child.wait()?;
    let err_text = err_handle.join().unwrap_or_default();
    if !err_text.trim().is_empty() {
        for l in err_text.lines().take(6) {
            on_line(&format!("[stderr] {l}"));
        }
    }
    let final_out = if is_claude_stream {
        claude_result.unwrap_or(if !claude_text_acc.is_empty() {
            claude_text_acc
        } else {
            raw_out
        })
    } else {
        raw_out
    };
    if !status.success() {
        let detail = if !err_text.trim().is_empty() {
            err_text
        } else {
            final_out.trim().to_string()
        };
        return Err(anyhow!("{bin} exited with {status}: {detail}"));
    }
    Ok(final_out)
}

fn normalize_provider_id(raw: &str) -> &str {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "rovo" {
        "rovo"
    } else if lower.contains("claude") || lower.contains("anthropic") {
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
    fn the_restyle_prompt_describes_the_role_and_the_frame() {
        let p = restyle_svg_prompt("worker", "Scout", "<svg viewBox=\"0 0 24 24\"/>");
        assert!(p.contains("\"Scout\""));
        assert!(p.contains("smallest piece"));
        assert!(p.contains("viewBox=\"0 0 64 64\" width=\"192\""));
        assert!(p.ends_with("<svg viewBox=\"0 0 24 24\"/>"));
        assert!(!p.contains("Age of"));
    }

    #[test]
    fn a_restyled_svg_is_taken_from_the_reply_and_checked() {
        let svg = "<svg viewBox=\"0 0 64 64\"><path d=\"M0 0\"/></svg>";
        let reply = format!("Here you go:\n```svg\n{svg}\n```");
        assert_eq!(restyled_svg(&reply).unwrap(), svg);
        assert!(restyled_svg("no svg here").is_err());
        let script = "<svg viewBox=\"0 0 64 64\"><script>x()</script></svg>";
        assert!(
            restyled_svg(script)
                .unwrap_err()
                .to_string()
                .contains("<script")
        );
        let remote = "<svg viewBox=\"0 0 64 64\"><use href=\"https://x/y.svg#a\"/></svg>";
        assert!(restyled_svg(remote).is_err());
        assert!(restyled_svg("<svg width=\"64\"></svg>").is_err());
    }

    #[test]
    fn rovo_can_be_a_routing_target_without_running_suggestion_commands() {
        assert_eq!(normalize_provider_id(" Rovo "), "rovo");
        let result = generate_rule_suggestions_streaming_with_binary(
            "rovo",
            None,
            &["rovo".into()],
            &[],
            |_| {},
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Unsupported provider")
        );
    }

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
            approval_policy: RoleApprovalPolicy::default(),
            role_capabilities: RoleCapabilityBindings::default(),
            rules: Vec::new(),
            coordinators: vec![CoordinatorSpec {
                id: "core".into(),
                exclude: vec!["crates/core/migrations/**".into()],
                protected: vec!["crates/core/schema.sql".into()],
                budget_usd: Some(20),
                ask_before_merge: true,
                brief: "Keep the public API stable.".into(),
                ..Default::default()
            }],
        };

        cfg.save(&dir).unwrap();
        assert!(ProjectConfig::exists(&dir));
        let loaded = ProjectConfig::load(&dir).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(ProjectConfig::load_if_present(&dir).unwrap(), Some(cfg));

        // A broken file is an error, never "no config" that a save would replace.
        std::fs::write(ProjectConfig::config_path(&dir), "{ \"domains\": [").unwrap();
        let err = ProjectConfig::load_if_present(&dir)
            .unwrap_err()
            .to_string();
        assert!(err.contains("won't save over it"), "{err}");
        let missing = dir.join("no-such-project");
        assert_eq!(ProjectConfig::load_if_present(&missing).unwrap(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_coordinators_globs_are_its_scope_then_what_it_must_not_touch() {
        let spec = CoordinatorSpec {
            id: "payments".into(),
            include: vec!["libs/billing/**".into(), " ".into()],
            exclude: vec!["services/payments/migrations/**".into()],
            protected: vec!["services/payments/keys/**".into()],
            ..Default::default()
        };
        assert_eq!(
            spec.globs("services/payments/**"),
            vec![
                "services/payments/**",
                "libs/billing/**",
                "!services/payments/migrations/**",
                "!services/payments/keys/**",
            ]
        );
    }
}
