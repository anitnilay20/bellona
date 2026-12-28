//! The app's side of setup: `onboarding_ui`'s [`SetupHost`] over `BellonaSettings` (the
//! [`SettingsStore`] global), the agent sidecar file and `.bellona/project.json`.

mod convert;
pub(crate) mod project;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use bellona_core::settings::EnvironmentKind;
use bellona_core::{ApprovalMode, ProjectConfig, ProjectRegistry};
use gpui_kit::{App, BorrowAppContext};
use onboarding_core::verify::{self, HttpError, SshTarget};
use onboarding_core::{AgentKind, AgentSpec, EnvId, ProjectDraft, RunsOn, SecretRef};
use onboarding_ui::host::{EnvChoice, ProjectSummary, RemoveChoice, SetupHost};

pub use convert::Sidecar;
pub use project::agent_uuid;

use crate::settings::SettingsStore;

pub struct BellonaHost {
    config_dir: PathBuf,
}

impl BellonaHost {
    pub fn new() -> Self {
        Self {
            config_dir: bellona_core::config_dir::config_root()
                .unwrap_or_else(|| std::env::temp_dir().join("bellona")),
        }
    }
}

impl Default for BellonaHost {
    fn default() -> Self {
        Self::new()
    }
}

fn store(cx: &App) -> &bellona_core::settings::BellonaSettings {
    &cx.global::<SettingsStore>().settings
}

fn root_of(p: &bellona_core::settings::ProjectSettings) -> Option<PathBuf> {
    p.project_locations.first().cloned()
}

/// A one-line summary of the project's guards, from its config and personal settings.
fn safety_line(p: &bellona_core::settings::ProjectSettings, c: Option<&ProjectConfig>) -> String {
    let mut parts = Vec::new();
    if let Some(c) = c {
        parts.push(
            match c.approval_policy.project_mode {
                ApprovalMode::ReadOnlyPlan => "Read-only plan",
                ApprovalMode::AskOnWriteShell => "Ask on write",
                ApprovalMode::ScopedAutoApprove => "Scoped auto-approve",
                ApprovalMode::FullAccess => "Full access",
            }
            .to_string(),
        );
    }
    if let Some(b) = p.orchestrator.rules.iter().find(|r| r.section == "budgets") {
        parts.push(b.when.replace("spend ≥ ", "").replace(" a day", "/day"));
    }
    if let Some(n) = p.orchestrator.max_parallel_workers {
        parts.push(format!("{n} Workers per Coordinator"));
    }
    parts.push(format!(
        "sandbox {}",
        if p.seatbelt_enabled { "on" } else { "off" }
    ));
    if let Some(c) = c {
        let paths = c.rules.iter().filter(|r| r.section == "paths").count();
        if paths > 0 {
            parts.push(format!("{paths} protected paths"));
        }
        if let Some(r) = c.rules.iter().find(|r| r.section == "review") {
            parts.push(r.then.replace("reviewer: ", "review by "));
        }
    }
    parts.join(" · ")
}

impl SetupHost for BellonaHost {
    fn agents(&self, cx: &App) -> Vec<AgentSpec> {
        let s = store(cx);
        convert::merged(&s.agents, &Sidecar::load(&self.config_dir), &s.environments)
    }

    fn save_agent(&self, spec: &AgentSpec, cx: &mut App) -> Result<(), String> {
        let envs = store(cx).environments.clone();
        let conn = convert::to_connection(spec, &envs);
        let mut sidecar = Sidecar::load(&self.config_dir);
        let mut saved = spec.clone();
        saved.id = conn.id.to_string();
        sidecar.agents.insert(saved.id.clone(), saved);
        sidecar.save(&self.config_dir).map_err(|e| e.to_string())?;
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.update(|s| {
                s.agents.insert(conn.id, conn);
            })
        });
        Ok(())
    }

    fn remove_agent(&self, id: &str, choice: RemoveChoice, cx: &mut App) -> Result<(), String> {
        let uuid = agent_uuid(id);
        let program = self
            .agents(cx)
            .iter()
            .find(|a| agent_uuid(&a.id) == uuid)
            .map(project::program_of);
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.update(|s| {
                s.agents.remove(&uuid);
                for p in s.projects.iter_mut() {
                    p.available_agents.retain(|a| *a != uuid);
                    if let RemoveChoice::Replace(new) = &choice {
                        let new = agent_uuid(new);
                        if p.default_agent == Some(uuid) {
                            p.default_agent = Some(new);
                        }
                        if let Some(prog) = &program {
                            p.routing_rules.retain(|r| &r.provider != prog);
                        }
                    }
                }
            })
        });
        let mut sidecar = Sidecar::load(&self.config_dir);
        sidecar.agents.remove(&uuid.to_string());
        sidecar.save(&self.config_dir).map_err(|e| e.to_string())
    }

    fn projects(&self, cx: &App) -> Vec<ProjectSummary> {
        let s = store(cx);
        s.projects
            .iter()
            .map(|p| {
                let root = root_of(p).unwrap_or_default();
                let config = ProjectConfig::load_if_present(&root).ok().flatten();
                let domain_names: Vec<String> = match &config {
                    Some(c) => c.domains.iter().map(|d| d.name.clone()).collect(),
                    None => bellona_core::settings::load_project_domains(p.id)
                        .unwrap_or_default()
                        .iter()
                        .map(|d| d.name.clone())
                        .collect(),
                };
                let worktrees = std::fs::read_dir(root.join(".bellona").join("worktrees"))
                    .map(|d| d.flatten().filter(|e| e.path().is_dir()).count())
                    .unwrap_or(0);
                // Routing rules name agents by program; map them back to ids.
                let agents = self.agents(cx);
                let id_of = |prog: &str| {
                    agents
                        .iter()
                        .find(|a| project::program_of(a) == prog)
                        .map(|a| a.id.clone())
                        .unwrap_or_else(|| prog.to_string())
                };
                ProjectSummary {
                    id: p.id.to_string(),
                    name: p.name.clone(),
                    path: root,
                    domains: domain_names.len(),
                    default_agent: p.default_agent.map(|u| u.to_string()),
                    allowed: p.available_agents.iter().map(|u| u.to_string()).collect(),
                    rules: p
                        .routing_rules
                        .iter()
                        .map(|r| (r.instruction.clone(), id_of(&r.provider)))
                        .collect(),
                    sandbox: p.seatbelt_enabled,
                    domain_names,
                    safety_line: safety_line(p, config.as_ref()),
                    worktrees,
                }
            })
            .collect()
    }

    fn remove_project(&self, id: &str, delete_worktrees: bool, cx: &mut App) -> Result<(), String> {
        let uuid = uuid::Uuid::parse_str(id).map_err(|e| e.to_string())?;
        let root = store(cx)
            .projects
            .iter()
            .find(|p| p.id == uuid)
            .and_then(root_of);
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.update(|s| {
                s.projects.retain(|p| p.id != uuid);
                if s.active_project == Some(uuid) {
                    s.active_project = s.projects.first().map(|p| p.id);
                }
            })
        });
        let _ = std::fs::remove_dir_all(bellona_core::settings::project_data_dir(uuid));
        let Some(root) = root else {
            return Ok(());
        };
        let _ = ProjectRegistry::unregister(&root);
        for path in project::owned_paths(&root) {
            let r = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if let Err(e) = r
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("Couldn't remove {}: {e}", path.display()));
            }
        }
        if delete_worktrees {
            let wt = root.join(".bellona").join("worktrees");
            if let Ok(entries) = std::fs::read_dir(&wt) {
                for e in entries.flatten() {
                    let _ = Command::new("git")
                        .arg("-C")
                        .arg(&root)
                        .args(["worktree", "remove", "--force"])
                        .arg(e.path())
                        .output();
                }
            }
            let _ = std::fs::remove_dir_all(&wt);
            let _ = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["worktree", "prune"])
                .output();
        }
        // An empty .bellona/ goes too.
        let _ = std::fs::remove_dir(root.join(".bellona"));
        Ok(())
    }

    fn environments(&self, cx: &App) -> Vec<EnvChoice> {
        store(cx)
            .environments
            .iter()
            .filter_map(|e| match &e.kind {
                EnvironmentKind::Ssh {
                    host, user, port, ..
                } => Some(EnvChoice {
                    id: e.id.to_string(),
                    label: e.name.clone(),
                    ssh: Some(SshTarget {
                        host: host.clone(),
                        user: user.clone(),
                        port: *port,
                    }),
                }),
                EnvironmentKind::Cloud { .. } => Some(EnvChoice {
                    id: e.id.to_string(),
                    label: e.name.clone(),
                    ssh: None,
                }),
                EnvironmentKind::Local => None,
            })
            .collect()
    }

    fn config_dir(&self) -> PathBuf {
        self.config_dir.clone()
    }

    fn project_json(&self, draft: &ProjectDraft, agents: &[AgentSpec]) -> String {
        serde_json::to_string_pretty(&project::config(draft, agents)).unwrap_or_default()
    }

    fn register_project(&self, draft: &ProjectDraft, cx: &mut App) -> Result<String, String> {
        let root = draft.key.path.clone();
        let config = ProjectConfig::load(&root).map_err(|e| e.to_string())?;
        let existing = store(cx)
            .projects
            .iter()
            .find(|p| root_of(p).as_deref() == Some(root.as_path()))
            .map(|p| p.id);
        let mut settings = project::settings(draft, &config);
        if let Some(id) = existing {
            settings.id = id;
        }
        let id = settings.id;
        let _ = bellona_core::settings::save_project_domains(id, &config.domains);
        let _ = ProjectRegistry::register(&root);
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.update(|s| {
                s.projects.retain(|p| p.id != id);
                s.projects.push(settings);
                s.active_project = Some(id);
            })
        });
        Ok(id.to_string())
    }

    fn agent_command(&self, spec: &AgentSpec, prompt: &str, cwd: &Path) -> Option<Command> {
        if spec.kind != AgentKind::Cli || spec.runs_on != RunsOn::LocalMac {
            return None;
        }
        let cli = spec.cli.as_ref()?;
        let bin = onboarding_core::path::which(&cli.binary)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| cli.binary.clone());
        let argv: Vec<String> = if let Some(t) = cli
            .command_template
            .as_deref()
            .filter(|t| t.contains("{prompt}"))
        {
            // A template is one shell line; the prompt goes in as an argument, never
            // spliced into the line.
            vec![
                "/bin/sh".into(),
                "-c".into(),
                t.replace("{prompt}", "\"$1\"").replace("{binary}", &bin),
                "sh".into(),
                prompt.into(),
            ]
        } else {
            match bellona_core::agent_command(&bin, prompt, ApprovalMode::ReadOnlyPlan) {
                Ok(argv) => argv,
                Err(_) => {
                    // Others: the provider's (or the agent's) non-interactive args, then
                    // the prompt.
                    let mut v = vec![bin];
                    v.extend(cli.args.iter().cloned());
                    v.push(prompt.into());
                    v
                }
            }
        };
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .current_dir(cwd)
            .env("PATH", onboarding_core::path::agent_path())
            .stdin(Stdio::null());
        for (k, v) in &cli.env {
            match v {
                onboarding_core::EnvValue::Plain(val) => {
                    cmd.env(k, val);
                }
                onboarding_core::EnvValue::EnvVar(name) => {
                    if let Ok(val) = std::env::var(name) {
                        cmd.env(k, val);
                    }
                }
                onboarding_core::EnvValue::Keychain(item) => {
                    if let Some(val) = keychain(item) {
                        cmd.env(k, val);
                    }
                }
            }
        }
        Some(cmd)
    }

    fn verify_host(&self, cx: &App) -> Arc<dyn verify::Host + Send + Sync> {
        Arc::new(NetHost {
            envs: self.environments(cx),
        })
    }

    fn active_project(&self, cx: &App) -> Option<String> {
        store(cx).active_project.map(|u| u.to_string())
    }

    fn draft_for_project(&self, id: &str, cx: &App) -> Option<onboarding_core::ProjectDraft> {
        let uuid = uuid::Uuid::parse_str(id).ok()?;
        let p = store(cx).projects.iter().find(|p| p.id == uuid)?;
        let root = root_of(p)?;
        let cfg = ProjectConfig::load_if_present(&root).ok().flatten()?;
        let step = onboarding_core::ProjectStep::default();
        Some(project::draft_from(
            &root,
            &cfg,
            Some(p),
            &self.agents(cx),
            step,
        ))
    }
}

fn keychain(item: &str) -> Option<String> {
    let out = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", item, "-w"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Secrets, HTTP and SSH for connection tests, on a background thread.
struct NetHost {
    envs: Vec<EnvChoice>,
}

impl verify::Host for NetHost {
    fn secret(&self, secret: &SecretRef) -> Option<String> {
        match secret {
            SecretRef::EnvVar(n) => std::env::var(n).ok().filter(|v| !v.is_empty()),
            SecretRef::Keychain(i) => keychain(i),
        }
    }

    fn http_get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Duration,
    ) -> Result<(u16, String), HttpError> {
        if !self.online() {
            return Err(HttpError::Offline);
        }
        // Headers (which can hold a key) go through stdin, never the command line.
        let mut child = Command::new("/usr/bin/curl")
            .args(["-sS", "-H", "@-", "-w", "\n%{http_code}", "--max-time"])
            .arg(timeout.as_secs().max(1).to_string())
            .arg(url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| HttpError::Other(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            for (k, v) in headers {
                let _ = writeln!(stdin, "{k}: {v}");
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|e| HttpError::Other(e.to_string()))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let (body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
        match code.trim().parse::<u16>() {
            Ok(c) if c > 0 => Ok((c, body.to_string())),
            _ if out.status.code() == Some(28) => Err(HttpError::Other(format!(
                "No answer within {} s.",
                timeout.as_secs()
            ))),
            _ => Err(HttpError::Other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            )),
        }
    }

    fn ssh_target(&self, env: &EnvId) -> Option<SshTarget> {
        self.envs.iter().find(|e| &e.id == env)?.ssh.clone()
    }

    fn online(&self) -> bool {
        use std::net::{TcpStream, ToSocketAddrs};
        ["1.1.1.1:443", "8.8.8.8:443"].iter().any(|a| {
            a.to_socket_addrs()
                .ok()
                .and_then(|mut it| it.next())
                .is_some_and(|addr| {
                    TcpStream::connect_timeout(&addr, Duration::from_millis(800)).is_ok()
                })
        })
    }
}
