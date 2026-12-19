use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::io::Read as _;
use std::path::Path;
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredDomain {
    pub id: String,
    pub name: String,
    pub glob_scope: String,
    pub source: String,
}

/// Default editable prompt shown to the user in Project Onboarding Step 2.
pub const AI_DOMAIN_SCAN_PROMPT: &str = "\
# Task: Map every project and sub-project in this repository

Build a complete, evidence-backed map of what this codebase contains. Work only
from the files in the repository. Do not guess from names alone, and do not
change anything.

## What counts as a \"project\"

Classify everything you find into these layers. One area can appear in more
than one layer.

1. **Deployables**: things that run on their own: apps, services, workers,
   CLIs, desktop or mobile apps, browser extensions, cron jobs, serverless
   functions, Docker images.
2. **Libraries and shared packages**: code that other parts import but that
   never runs by itself.
3. **Infrastructure and delivery**: IaC (Terraform, Pulumi, CDK, Helm,
   k8s manifests), CI/CD pipelines, release tooling, deploy scripts, DB
   schemas and migrations.
4. **Product features and domains**: user-facing capabilities, or business
   domains that span several folders (e.g. auth/SSO, billing, a named product
   feature). Many of these have no single folder. Find them through repeated
   names in code, routes, feature flags, docs, config keys, and module names.
5. **Internal tooling**: devtools, scripts, eval harnesses, admin dashboards,
   codegen, test infrastructure.

## How to find them (use every source, not just the folder tree)

- Workspace and build manifests: package.json workspaces, pnpm-workspace.yaml,
  turbo.json, nx.json, lerna.json, Cargo.toml workspaces, go.work, go.mod,
  pyproject.toml, settings.gradle, pom.xml, *.sln, BUILD/WORKSPACE (Bazel),
  Makefile targets.
- Deploy signals: Dockerfiles, docker-compose, Procfiles, Helm charts,
  k8s/Cloud Run/ECS/Lambda configs, serverless.yml, vercel.json, fly.toml,
  CI workflow files (.github/workflows, .circleci, .gitlab-ci.yml), and
  anything that tells you what gets built and shipped.
- Docs and ownership: README*, AGENTS.md / CLAUDE.md, CODEOWNERS,
  architecture/ or docs/ folders, ADRs.
- Cross-cutting domains: grep for recurring domain words in directory names,
  route paths, DB table/model names, feature-flag keys, env var prefixes,
  and import paths.
- Git history: `git log --format='%s' -n 200` and churn by directory, to find
  active areas and named initiatives.

## Rules
- Every claim needs a file path.
- Prefer the codebase's own names over names you make up.
- Do not stop at the first level. If a sub-project has meaningful parts of its
  own, list them.
- Skip vendored code, generated output, node_modules, build artifacts, and
  fixtures, except to note that they exist.";

/// Appended automatically after the user's editable prompt so the output parses
/// cleanly into Coordinator domains.
pub const OUTPUT_SCHEMA_INSTRUCTION: &str = "\
\n\n## Progress & Required Output Format
Print brief progress lines as you inspect the repository, then end with ONLY a valid JSON array (no markdown fences) of every project, sub-project, and domain you found, each with:
[{\"id\":\"short-kebab-id\",\"name\":\"Codebase Name (Layer)\",\"glob_scope\":\"relative/path/**\",\"evidence\":\"exact/file/path\"}]
Do not collapse multiple sub-projects into one entry.";

/// Auto-discovers non-overlapping Coordinator domains from workspace manifests
/// (`Cargo.toml`, `package.json`, `pnpm-workspace.yaml`, monorepo dirs) and includes `Verify Gate`.
pub fn discover_workspace_domains(repo_root: impl AsRef<Path>) -> Vec<DiscoveredDomain> {
    let root = repo_root.as_ref();
    let mut domains = Vec::new();

    // 1. Scan Cargo.toml workspace members
    let cargo_toml = root.join("Cargo.toml");
    if let Ok(content) = std::fs::read_to_string(&cargo_toml)
        && let Ok(manifest) = content.parse::<toml::Table>()
        && let Some(members) = manifest
            .get("workspace")
            .and_then(|workspace| workspace.get("members"))
            .and_then(toml::Value::as_array)
    {
        for member in members.iter().filter_map(toml::Value::as_str) {
            push_glob_pattern(root, member, "Cargo.toml", &mut domains);
        }
    }

    // 2. Scan package.json workspaces
    let pkg_json = root.join("package.json");
    if let Ok(content) = std::fs::read_to_string(&pkg_json)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
    {
        let patterns: Vec<String> = if let Some(arr) = val["workspaces"].as_array() {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        } else if let Some(arr) = val["workspaces"]["packages"].as_array() {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        } else {
            Vec::new()
        };
        for pat in patterns {
            push_glob_pattern(root, &pat, "package.json", &mut domains);
        }
    }

    // 3. Scan common monorepo parent folders (apps/, packages/, services/, libs/, crates/)
    if domains.is_empty() {
        for container in ["apps", "packages", "services", "libs", "crates", "modules"] {
            let dir = root.join(container);
            if dir.is_dir() {
                push_glob_pattern(
                    root,
                    &format!("{container}/*"),
                    "monorepo-dir",
                    &mut domains,
                );
            }
        }
    }

    // 4. Fallback: scan top-level src/ if still empty
    if domains.is_empty() && root.join("src").is_dir() {
        domains.push(DiscoveredDomain {
            id: "app".into(),
            name: "App Core".into(),
            glob_scope: "src/**".into(),
            source: "directory".into(),
        });
    }

    // 5. Always include built-in Verify Gate Coordinator
    if !domains.iter().any(|d| d.id == "verify") {
        domains.push(DiscoveredDomain {
            id: "verify".into(),
            name: "Verify Gate".into(),
            glob_scope: "tests/**".into(),
            source: "builtin".into(),
        });
    }

    domains
}

/// Blocking AI domain scan for UI background threads. Uses `custom_prompt` if provided
/// (defaulting to `AI_DOMAIN_SCAN_PROMPT`), always appending `OUTPUT_SCHEMA_INSTRUCTION`.
pub fn ai_discover_workspace_domains_sync(
    repo_root: impl AsRef<Path>,
    provider: &str,
    custom_prompt: Option<&str>,
) -> (Vec<DiscoveredDomain>, String) {
    let root = repo_root.as_ref();
    let base_prompt = custom_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(AI_DOMAIN_SCAN_PROMPT);
    let full_prompt = scan_prompt(root, provider, base_prompt);
    if let Ok(parsed) = invoke_provider_scan(root, provider, &full_prompt)
        && !parsed.is_empty()
    {
        return (parsed, format!("ai:{provider}"));
    }
    (discover_workspace_domains(root), "manifest-fallback".into())
}

/// Streaming AI domain scan for UI background threads: emits live progress/output lines
/// via `on_line` while the CLI agent inspects the repository.
pub fn ai_discover_workspace_domains_streaming(
    repo_root: impl AsRef<Path>,
    provider: &str,
    custom_prompt: Option<&str>,
    on_line: impl FnMut(&str),
) -> (Vec<DiscoveredDomain>, String) {
    ai_discover_workspace_domains_streaming_with_binary(
        repo_root,
        provider,
        None,
        custom_prompt,
        on_line,
    )
}

/// Streaming AI domain scan with an optional configured CLI binary override.
pub fn ai_discover_workspace_domains_streaming_with_binary(
    repo_root: impl AsRef<Path>,
    provider: &str,
    binary_override: Option<&str>,
    custom_prompt: Option<&str>,
    mut on_line: impl FnMut(&str),
) -> (Vec<DiscoveredDomain>, String) {
    let root = repo_root.as_ref();
    let base_prompt = custom_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(AI_DOMAIN_SCAN_PROMPT);
    on_line(&format!(
        "Building repository snapshot for {}...",
        root.display()
    ));
    let full_prompt = scan_prompt(root, provider, base_prompt);
    let agent_label = binary_override
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(provider);
    on_line(&format!(
        "Launching {agent_label} agent in {}...",
        root.display()
    ));

    match invoke_provider_scan_streaming(
        root,
        provider,
        binary_override,
        &full_prompt,
        &mut on_line,
    ) {
        Ok(parsed) if !parsed.is_empty() => {
            on_line(&format!("AI scan parsed {} ✓", domain_count(parsed.len())));
            return (parsed, format!("ai:{provider}"));
        }
        Ok(_) => {
            on_line("AI returned 0 domains; falling back to manifest scan...");
        }
        Err(e) => {
            on_line(&format!(
                "AI scan failed ({e}); falling back to manifest scan..."
            ));
        }
    }

    let fallback = discover_workspace_domains(root);
    on_line(&format!(
        "Manifest scan discovered {} ✓",
        domain_count(fallback.len())
    ));
    (fallback, "manifest-fallback".into())
}

fn domain_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "domain" } else { "domains" })
}

fn scan_prompt(root: &Path, provider: &str, base: &str) -> String {
    let output = if provider == "rovo" {
        "\n\nReturn the discovered domains in the domains field of the output schema."
    } else {
        OUTPUT_SCHEMA_INSTRUCTION
    };
    format!(
        "{base}{output}\n\nRepository Snapshot:\n{}",
        build_repo_snapshot(root)
    )
}

#[derive(Deserialize)]
struct RawDomain {
    id: String,
    name: String,
    glob_scope: String,
}

impl RawDomain {
    fn discovered(self, provider: &str) -> DiscoveredDomain {
        DiscoveredDomain {
            id: self.id,
            name: self.name,
            glob_scope: self.glob_scope,
            source: format!("ai:{provider}"),
        }
    }
}

const ROVO_SCAN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

fn run_rovo_scan(
    root: &Path,
    binary: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> Result<Vec<DiscoveredDomain>> {
    #[derive(Deserialize)]
    struct Scan {
        domains: Vec<RovoDomain>,
    }
    #[derive(Deserialize)]
    struct RovoDomain {
        #[serde(flatten)]
        domain: RawDomain,
        evidence: String,
    }
    let schema = serde_json::json!({
        "type": "object",
        "properties": { "domains": { "type": "array", "items": {
            "type": "object",
            "properties": {
                "id": {"type": "string"}, "name": {"type": "string"},
                "glob_scope": {"type": "string"}, "evidence": {"type": "string"}
            },
            "required": ["id", "name", "glob_scope", "evidence"]
        }}},
        "required": ["domains"]
    })
    .to_string();
    let dir = tempfile::tempdir()?;
    let output = dir.path().join("domains.json");
    let path = output
        .to_str()
        .ok_or_else(|| anyhow!("Rovo output path must be valid UTF-8"))?;
    let bin = binary
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or("rovo");
    let stderr_path = dir.path().join("stderr");
    let mut command = cli_command(root, bin);
    command
        .args([
            "run",
            "--output-file",
            path,
            "--output-schema",
            &schema,
            "--",
            prompt,
        ])
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&stderr_path)?);
    let status = run_rovo_command(command, timeout)?;
    if !status.success() {
        let mut detail = Vec::new();
        std::fs::File::open(stderr_path)?
            .take(4096)
            .read_to_end(&mut detail)?;
        anyhow::bail!(
            "{bin} exited with {status}: {}",
            String::from_utf8_lossy(&detail).trim()
        );
    }
    let scan: Scan = serde_json::from_reader(std::fs::File::open(output)?)?;
    let mut domains = scan
        .domains
        .into_iter()
        .map(|item| {
            let domain = item.domain;
            for (field, value) in [
                ("id", &domain.id),
                ("name", &domain.name),
                ("glob_scope", &domain.glob_scope),
                ("evidence", &item.evidence),
            ] {
                anyhow::ensure!(!value.trim().is_empty(), "Rovo domain has blank {field}");
            }
            globset::Glob::new(&domain.glob_scope)?;
            Ok(domain.discovered("rovo"))
        })
        .collect::<Result<Vec<_>>>()?;
    // Rovo can inspect the working directory beyond the supplied snapshot.
    // Bellona's own state directory is not a project.
    domains.retain(|domain| {
        let scope = Path::new(&domain.glob_scope);
        !scope
            .strip_prefix(".")
            .unwrap_or(scope)
            .starts_with(".bellona")
    });
    Ok(domains)
}

fn run_rovo_command(
    mut command: StdCommand,
    timeout: Duration,
) -> Result<std::process::ExitStatus> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            // Stop helpers launched by Rovo along with their parent on Unix.
            #[cfg(unix)]
            {
                use nix::{
                    sys::signal::{Signal, killpg},
                    unistd::Pid,
                };
                let _ = killpg(Pid::from_raw(child.id() as i32), Signal::SIGKILL);
            }
            child.kill()?;
            child.wait()?;
            anyhow::bail!("Rovo scan timed out after {timeout:?}");
        }
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

fn invoke_provider_scan_streaming(
    repo_root: &Path,
    provider: &str,
    binary_override: Option<&str>,
    prompt: &str,
    on_line: &mut impl FnMut(&str),
) -> Result<Vec<DiscoveredDomain>> {
    if provider == "rovo" {
        return run_rovo_scan(repo_root, binary_override, prompt, ROVO_SCAN_TIMEOUT);
    }
    let raw_output = crate::project_config::run_provider_cli_in_dir_streaming_with_binary(
        Some(repo_root),
        provider,
        binary_override,
        prompt,
        on_line,
    )?;
    parse_domains_json(&raw_output, provider)
}

fn invoke_provider_scan(
    repo_root: &Path,
    provider: &str,
    prompt: &str,
) -> Result<Vec<DiscoveredDomain>> {
    let raw_output = match provider {
        "rovo" => return run_rovo_scan(repo_root, None, prompt, ROVO_SCAN_TIMEOUT),
        "anthropic" => run_cli_prompt(
            repo_root,
            "claude",
            &["-p", prompt, "--output-format", "text"],
        )?,
        "openai" => run_cli_prompt(repo_root, "codex", &["exec", prompt])?,
        "antigravity" => {
            run_cli_prompt(repo_root, "agy", &["-p", prompt, "--output-format", "text"])?
        }
        "gemini" => run_cli_prompt(repo_root, "gemini", &["-p", prompt])?,
        "ollama" => run_cli_prompt(repo_root, "ollama", &["run", "qwen2.5-coder", prompt])?,
        _ => return Err(anyhow!("Unsupported scan provider: {provider}")),
    };

    parse_domains_json(&raw_output, provider)
}

fn cli_command(repo_root: &Path, bin: &str) -> StdCommand {
    let home = std::env::var("HOME").unwrap_or_default();
    let path_env = format!(
        "{home}/bin:{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );
    let mut command = StdCommand::new(bin);
    command
        .current_dir(repo_root)
        .env("PATH", path_env)
        .stdin(Stdio::null());
    command
}

fn run_cli_prompt(repo_root: &Path, bin: &str, args: &[&str]) -> Result<String> {
    let out = cli_command(repo_root, bin).args(args).output()?;
    if !out.status.success() {
        return Err(anyhow!(
            "{bin} exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Builds a shell command that runs the configured AI CLI scan in an interactive terminal tab.
pub fn build_ai_scan_command(
    repo_root: impl AsRef<Path>,
    provider: &str,
    binary_override: Option<&str>,
    custom_prompt: Option<&str>,
) -> String {
    let root = repo_root.as_ref();
    let base_prompt = custom_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(AI_DOMAIN_SCAN_PROMPT);
    let snapshot = build_repo_snapshot(root);
    let full_prompt =
        format!("{base_prompt}{OUTPUT_SCHEMA_INSTRUCTION}\n\nRepository Snapshot:\n{snapshot}");
    let default_bin = match provider {
        "anthropic" => "claude",
        "openai" => "codex",
        "antigravity" => "agy",
        "gemini" => "gemini",
        "ollama" => "ollama",
        _ => "claude",
    };
    let bin = binary_override
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(default_bin);
    let escaped_prompt = shell_escape(&full_prompt);
    match provider {
        "anthropic" => format!("{bin} -p {escaped_prompt} --output-format text"),
        "openai" => format!("{bin} exec {escaped_prompt}"),
        "antigravity" => format!("{bin} -p {escaped_prompt} --output-format text"),
        "gemini" => format!("{bin} -p {escaped_prompt}"),
        "ollama" => format!("{bin} run qwen2.5-coder {escaped_prompt}"),
        _ => format!("{bin} -p {escaped_prompt}"),
    }
}

/// Parses the JSON domain array from an interactive terminal scan's output.
pub fn parse_ai_scan_output(raw: &str, provider: &str) -> Result<Vec<DiscoveredDomain>> {
    parse_domains_json(raw, provider)
}

fn parse_domains_json(raw: &str, provider: &str) -> Result<Vec<DiscoveredDomain>> {
    let start = raw
        .find('[')
        .ok_or_else(|| anyhow!("No JSON array in AI output"))?;
    let end = raw
        .rfind(']')
        .ok_or_else(|| anyhow!("Unclosed JSON array in AI output"))?;
    let slice = &raw[start..=end];

    let items: Vec<RawDomain> = serde_json::from_str(slice)?;
    Ok(items.into_iter().map(|d| d.discovered(provider)).collect())
}

fn build_repo_snapshot(root: &Path) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Root: {}\nTop-level & sub-project directories:\n",
        root.display()
    ));

    if let Ok(entries) = std::fs::read_dir(root) {
        let mut names: Vec<_> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                if matches!(
                    name.as_str(),
                    ".git" | "node_modules" | "target" | ".bellona" | "dist" | "build"
                ) {
                    return None;
                }
                Some((name, e.path()))
            })
            .collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));

        for (name, path) in names {
            if path.is_dir() {
                out.push_str(&format!("- {name}/\n"));
                if let Ok(sub) = std::fs::read_dir(&path) {
                    let mut sub_names: Vec<String> = sub
                        .filter_map(|e| e.ok())
                        .filter(|e| e.path().is_dir())
                        .map(|e| e.file_name().to_string_lossy().to_string())
                        .filter(|n| !n.starts_with('.') && n != "node_modules" && n != "target")
                        .collect();
                    sub_names.sort();
                    for sn in sub_names.into_iter().take(40) {
                        out.push_str(&format!("  - {name}/{sn}/\n"));
                    }
                }
            } else {
                out.push_str(&format!("- {name}\n"));
            }
        }
    }

    for manifest in [
        "package.json",
        "pnpm-workspace.yaml",
        "Cargo.toml",
        "turbo.json",
        "nx.json",
        "go.work",
        "pyproject.toml",
    ] {
        let p = root.join(manifest);
        if let Ok(text) = std::fs::read_to_string(&p) {
            let truncated: String = text.chars().take(2500).collect();
            out.push_str(&format!("\n--- {manifest} ---\n{truncated}\n"));
        }
    }

    out
}

fn push_glob_pattern(
    root: &Path,
    pattern: &str,
    source: &str,
    domains: &mut Vec<DiscoveredDomain>,
) {
    let clean = pattern.trim().trim_end_matches('/');
    if clean.is_empty() || clean.starts_with('!') {
        return;
    }

    if let Some(prefix) = clean.strip_suffix("/*") {
        let parent = root.join(prefix);
        if let Ok(entries) = std::fs::read_dir(&parent) {
            let mut dirs: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| !n.starts_with('.'))
                .collect();
            dirs.sort();
            for d in dirs {
                let id = d.clone();
                if !domains.iter().any(|x| x.id == id) {
                    domains.push(DiscoveredDomain {
                        id,
                        name: title_case_slug(&d),
                        glob_scope: format!("{prefix}/{d}/**"),
                        source: source.into(),
                    });
                }
            }
        }
    } else if !clean.contains('*') {
        let short = clean.rsplit('/').next().unwrap_or(clean);
        let id = short.to_string();
        if !domains.iter().any(|x| x.id == id) {
            domains.push(DiscoveredDomain {
                id,
                name: title_case_slug(short),
                glob_scope: format!("{clean}/**"),
                source: source.into(),
            });
        }
    }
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
    fn manifest_fallback_reads_inline_and_multiline_cargo_members() {
        let root = tempfile::tempdir().unwrap();
        for members in [
            "['tools/weather', 'tools/other']",
            "[\n 'tools/weather', # CLI\n 'tools/other',\n]",
        ] {
            std::fs::write(
                root.path().join("Cargo.toml"),
                format!(
                    "[workspace]\nmembers = {members}\n[workspace.metadata]\nmembers = ['ignored']"
                ),
            )
            .unwrap();
            let domains = discover_workspace_domains(root.path());
            let ids: Vec<_> = domains.iter().map(|d| d.id.as_str()).collect();
            assert_eq!(ids, ["weather", "other", "verify"]);
        }
    }

    #[test]
    fn discovers_bellona_cargo_workspace_domains() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let domains = discover_workspace_domains(root);
        let ids: Vec<_> = domains.iter().map(|d| d.id.as_str()).collect();
        assert!(
            ids.contains(&"bellona-core"),
            "missing bellona-core in {ids:?}"
        );
        assert!(ids.contains(&"bellona-ui"), "missing bellona-ui in {ids:?}");
        assert!(ids.contains(&"verify"), "missing verify in {ids:?}");
    }

    #[cfg(unix)]
    #[test]
    fn rovo_scan_uses_the_final_answer_in_the_selected_directory() {
        use std::os::unix::fs::PermissionsExt as _;

        let project = tempfile::tempdir().unwrap();
        let cli = project.path().join("test rovo");
        std::fs::write(&cli, r#"#!/bin/sh
set -eu
test "$#" -eq 7 && test "$1" = run && test "$2" = --output-file && test "$4" = --output-schema && test "$6" = -- || exit 2
test -f 'test rovo' || exit 3
case "$7" in *"Domain scan fixture"*) ;; *) exit 4 ;; esac
printf '%s' "$3" > output-path
echo '[progress] scanning workspace'
if test -f fail; then echo 'test scan failed' >&2; exit 5; fi
if test -f result; then cp result "$3"; exit 0; fi
if test -f missing; then exit 0; fi
if test -f malformed; then echo junk > "$3"; exit 0; fi
if test -f empty; then echo '{"domains":[]}' > "$3"; exit 0; fi
printf '%s' '{"domains":[{"id":"web","name":"Web","glob_scope":"web/**","evidence":"web/Cargo.toml"}]}' > "$3"
"#).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let scan = || {
            ai_discover_workspace_domains_streaming_with_binary(
                project.path(),
                "rovo",
                cli.to_str(),
                Some("Domain scan fixture"),
                |_| {},
            )
        };
        let (domains, source) = scan();
        assert_eq!(source, "ai:rovo");
        assert_eq!(domains.len(), 1);
        assert_eq!(domains[0].id, "web");
        assert_eq!(domains[0].source, "ai:rovo");
        let output = std::fs::read_to_string(project.path().join("output-path")).unwrap();
        assert!(!Path::new(&output).exists());
        let valid = serde_json::json!({
            "id": "web", "name": "Web", "glob_scope": "web/**", "evidence": "web/Cargo.toml"
        });
        let state = serde_json::json!({
            "id": "state", "name": "Local state", "glob_scope": ".bellona/**", "evidence": ".bellona/"
        });
        let mut relative_state = state.clone();
        relative_state["glob_scope"] = "./.bellona/**".into();
        for (result, expected) in [
            (serde_json::json!({"domains": [state, valid]}), "ai:rovo"),
            (
                serde_json::json!({"domains": [relative_state]}),
                "manifest-fallback",
            ),
        ] {
            std::fs::write(project.path().join("result"), result.to_string()).unwrap();
            let (domains, source) = scan();
            assert_eq!(source, expected);
            assert!(domains.iter().all(|d| d.id != "state"));
        }
        for key in ["id", "name", "glob_scope", "evidence"] {
            for value in ["", "  "] {
                let mut invalid = valid.clone();
                invalid[key] = value.into();
                let result = serde_json::json!({"domains": [valid, invalid]});
                std::fs::write(project.path().join("result"), result.to_string()).unwrap();
                assert_eq!(scan().1, "manifest-fallback", "blank {key}");
            }
        }
        std::fs::write(
            project.path().join("result"),
            r#"{"domains":[{"id":"web","name":"Web","glob_scope":"web/**"}]}"#,
        )
        .unwrap();
        assert_eq!(scan().1, "manifest-fallback", "missing evidence");
        let mut invalid_glob = valid.clone();
        invalid_glob["glob_scope"] = "[".into();
        std::fs::write(
            project.path().join("result"),
            serde_json::json!({"domains":[invalid_glob]}).to_string(),
        )
        .unwrap();
        assert_eq!(scan().1, "manifest-fallback", "invalid glob pattern");
        std::fs::remove_file(project.path().join("result")).unwrap();
        for flag in ["missing", "malformed", "empty", "fail"] {
            std::fs::write(project.path().join(flag), "").unwrap();
            assert_eq!(scan().1, "manifest-fallback");
            std::fs::remove_file(project.path().join(flag)).unwrap();
            let output = std::fs::read_to_string(project.path().join("output-path")).unwrap();
            assert!(!Path::new(&output).exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn rovo_timeout_stops_the_scan_and_its_helper() {
        use std::os::unix::fs::PermissionsExt as _;
        let project = tempfile::tempdir().unwrap();
        let cli = project.path().join("slow rovo");
        std::fs::write(
            &cli,
            r#"#!/bin/sh
printf '%s' "$3" > output-path
(sleep 4; touch helper-survived) &
sleep 12
"#,
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let start = Instant::now();
        let result = run_rovo_scan(
            project.path(),
            cli.to_str(),
            "fixture",
            Duration::from_secs(2),
        );
        assert!(result.unwrap_err().to_string().contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(10));
        let output = std::fs::read_to_string(project.path().join("output-path")).unwrap();
        assert!(!Path::new(&output).parent().unwrap().exists());
        std::thread::sleep(Duration::from_millis(4200));
        assert!(!project.path().join("helper-survived").exists());
    }

    #[test]
    fn parses_ai_json_array_even_with_fences() {
        let raw = "Here are the domains:\n```json\n[{\"id\":\"web\",\"name\":\"Web App\",\"glob_scope\":\"apps/web/**\"}]\n```";
        let parsed = parse_domains_json(raw, "anthropic").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "web");
        assert_eq!(parsed[0].source, "ai:anthropic");
    }
}
