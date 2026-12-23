//! A host over the design's sample data, for the `setup` example and UI tests. Nothing
//! real runs: detection returns the fixtures, tests pass after a short pause (claude is
//! signed out), and the "agent" behind the AI scan and Restyle is a shell script that
//! prints a canned answer.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::App;
use onboarding_core::verify::{self, HttpError, SshTarget, VerifyEvent};
use onboarding_core::{
    AgentSpec, DetectedCli, EnvId, ProjectDraft, SecretRef, SignIn, Verification, WarnReason,
    fixtures,
};

use crate::host::{EnvChoice, ProjectSummary, RemoveChoice, SetupHost, Tester};

pub struct FixtureHost {
    agents: RefCell<Vec<AgentSpec>>,
    projects: RefCell<Vec<ProjectSummary>>,
    dir: PathBuf,
}

impl FixtureHost {
    /// Starts empty (fresh Welcome) unless `with_agents`. Drafts live under `dir`.
    pub fn new(dir: PathBuf, with_agents: bool) -> Self {
        let agents = if with_agents {
            fixtures::agents()
        } else {
            Vec::new()
        };
        Self {
            agents: RefCell::new(agents),
            projects: RefCell::new(Vec::new()),
            dir,
        }
    }

    pub fn with_project(self, p: ProjectSummary) -> Self {
        self.projects.borrow_mut().push(p);
        self
    }
}

fn detect() -> Vec<DetectedCli> {
    std::thread::sleep(Duration::from_millis(600));
    fixtures::detected()
}

fn test(spec: &AgentSpec, _: &dyn verify::Host, on: &mut dyn FnMut(VerifyEvent)) -> Verification {
    let bin = spec
        .cli
        .as_ref()
        .map(|c| c.binary.clone())
        .unwrap_or_else(|| spec.display_name.clone());
    on(VerifyEvent::Running(format!(
        "{bin} --version with the agent's PATH…"
    )));
    std::thread::sleep(Duration::from_millis(700));
    let version = fixtures::detected()
        .into_iter()
        .find(|d| Some(&d.provider) == spec.provider.as_ref())
        .and_then(|d| d.version)
        .unwrap_or_else(|| "v1.0.0".into());
    if spec.provider.as_deref() == Some("claude") {
        return Verification::Warn {
            reason: WarnReason::NotSignedIn {
                version,
                login_cmd: "claude /login".into(),
            },
        };
    }
    Verification::Ok {
        version,
        sign_in: SignIn::SignedIn,
        detail: String::new(),
    }
}

struct NoNet;

impl verify::Host for NoNet {
    fn secret(&self, _: &SecretRef) -> Option<String> {
        None
    }
    fn http_get(
        &self,
        _: &str,
        _: &[(String, String)],
        _: Duration,
    ) -> Result<(u16, String), HttpError> {
        Err(HttpError::Offline)
    }
    fn ssh_target(&self, _: &EnvId) -> Option<SshTarget> {
        None
    }
    fn online(&self) -> bool {
        true
    }
}

const SCAN_ANSWER: &str = r#"{"domains":[{"name":"api","globs":["crates/api/**","api/**"]},{"name":"web","globs":["apps/web/**","web/**"]},{"name":"billing","globs":["crates/billing/**","packages/invoicing/**"]},{"name":"db","globs":["migrations/**","crates/db/**"]},{"name":"infra","globs":["infra/**",".github/**"]}],"rules":[{"when":"UI and styling work in web","agent":"claude","why":"strong at component work"},{"when":"Migrations and schema changes","agent":"codex","why":"careful with SQL"}]}"#;

const PIECE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><path d="M32 6 56 20v24L32 58 8 44V20z" fill="#8a84f6"/><path d="M32 6 56 20 32 34 8 20z" fill="#b9b5fa"/><path d="M32 34v24L8 44V20z" fill="#5d57c9"/></svg>"##;

impl SetupHost for FixtureHost {
    fn detector(&self) -> fn() -> Vec<DetectedCli> {
        detect
    }

    fn tester(&self) -> Tester {
        test
    }

    fn agents(&self, _: &App) -> Vec<AgentSpec> {
        self.agents.borrow().clone()
    }

    fn save_agent(&self, spec: &AgentSpec, _: &mut App) -> Result<(), String> {
        let mut list = self.agents.borrow_mut();
        match list.iter_mut().find(|a| a.id == spec.id) {
            Some(a) => *a = spec.clone(),
            None => list.push(spec.clone()),
        }
        Ok(())
    }

    fn remove_agent(&self, id: &str, choice: RemoveChoice, _: &mut App) -> Result<(), String> {
        self.agents.borrow_mut().retain(|a| a.id != id);
        if let RemoveChoice::Replace(new) = choice {
            for p in self.projects.borrow_mut().iter_mut() {
                if p.default_agent.as_deref() == Some(id) {
                    p.default_agent = Some(new.clone());
                }
                p.rules.retain(|(_, a)| a != id);
                p.allowed.retain(|a| a != id);
            }
        }
        Ok(())
    }

    fn projects(&self, _: &App) -> Vec<ProjectSummary> {
        self.projects.borrow().clone()
    }

    fn remove_project(&self, id: &str, _: bool, _: &mut App) -> Result<(), String> {
        self.projects.borrow_mut().retain(|p| p.id != id);
        Ok(())
    }

    fn environments(&self, _: &App) -> Vec<EnvChoice> {
        vec![EnvChoice {
            id: "devbox".into(),
            label: "devbox (ssh)".into(),
            ssh: Some(SshTarget {
                host: "devbox.example".into(),
                user: "demo".into(),
                port: 22,
            }),
        }]
    }

    fn config_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn project_json(&self, draft: &ProjectDraft, _: &[AgentSpec]) -> String {
        serde_json::to_string_pretty(&serde_json::json!({
            "name": draft.name,
            "domains": draft.domains.iter().map(|d| serde_json::json!({"name": d.name, "globs": d.globs})).collect::<Vec<_>>(),
        }))
        .unwrap_or_default()
    }

    fn register_project(&self, draft: &ProjectDraft, _: &mut App) -> Result<String, String> {
        let id = format!("p{}", self.projects.borrow().len() + 1);
        self.projects.borrow_mut().push(ProjectSummary {
            id: id.clone(),
            name: draft.name.clone(),
            path: draft.key.path.clone(),
            domains: draft.domains.len(),
            default_agent: draft.default_agent.clone(),
            allowed: draft.allowed_agents.clone(),
            rules: draft
                .rules
                .iter()
                .map(|r| (r.when.clone(), r.agent.clone()))
                .collect(),
            sandbox: draft.safety.sandbox.unwrap_or(false),
            domain_names: draft.domains.iter().map(|d| d.name.clone()).collect(),
            safety_line: format!(
                "{} · {} Workers per Coordinator",
                draft.safety.autonomy.label(),
                draft.safety.max_workers
            ),
            worktrees: 0,
        });
        Ok(id)
    }

    fn agent_command(&self, _: &AgentSpec, prompt: &str, cwd: &Path) -> Option<Command> {
        let answer = if prompt.contains("<svg") {
            PIECE
        } else {
            SCAN_ANSWER
        };
        let script = format!(
            "echo 'reading manifests'; sleep 0.6; echo 'listing top-level folders'; sleep 0.6; \
             echo 'proposing domains'; sleep 0.8; echo 'checking globs'; sleep 0.4; printf '%s\\n' '{answer}'"
        );
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(script).current_dir(cwd);
        Some(cmd)
    }

    fn verify_host(&self, _: &App) -> Arc<dyn verify::Host + Send + Sync> {
        Arc::new(NoNet)
    }

    fn now(&self) -> i64 {
        1_766_000_000
    }
}
