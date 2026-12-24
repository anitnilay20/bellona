//! Where the chat works: projects, environments, remote folders, extra folders, and
//! continuing in the cloud.

use super::*;

impl ChatView {
    /// Recent projects and SSH hosts, read off the main thread.
    pub(super) fn refresh_places(&mut self, cx: &mut Context<Self>) {
        let claude = history::claude_dir_for(&self.template.env);
        let load_ssh = self.configured_environments.is_none();
        cx.spawn(async move |this, cx| {
            let (projects, hosts) = cx
                .background_spawn(async move {
                    (
                        history::recent_projects(claude, 12),
                        if load_ssh {
                            crate::chat_core::environment::ssh_hosts()
                        } else {
                            Vec::new()
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.recent_projects = projects;
                if load_ssh {
                    this.ssh_hosts = hosts;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens a project on this computer (a new conversation).
    pub fn open_project(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.environment.is_local() && self.environment != Environment::Cloud {
            self.environment = Environment::Local;
        }
        self.set_cwd(path, window, cx);
        self.refresh_places(cx);
        self.refresh_plugins(cx);
    }

    /// Runs Claude Code somewhere else (a new conversation). SSH starts in the host's home
    /// folder, or the last folder used there.
    pub fn set_environment(
        &mut self,
        environment: Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.environment == environment {
            return;
        }
        let cwd = match &environment {
            Environment::Ssh { host } => PathBuf::from(
                self.remote_folders
                    .iter()
                    .find(|(h, _)| h == host)
                    .map(|(_, f)| f.clone())
                    .unwrap_or_else(|| "~".into()),
            ),
            Environment::Local | Environment::Cloud => self.local_cwd.clone(),
        };
        self.environment = environment;
        self.remote_folder = None;
        self.set_cwd(cwd, window, cx);
    }

    /// Opens a folder on the SSH host.
    pub fn open_remote_folder(
        &mut self,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Environment::Ssh { host } = self.environment.clone() else {
            return;
        };
        let folder = folder.trim().trim_end_matches('/').to_string();
        let folder = if folder.is_empty() {
            "~".to_string()
        } else {
            folder
        };
        self.remote_folders
            .retain(|(h, f)| !(h == &host && f == &folder));
        self.remote_folders.insert(0, (host, folder.clone()));
        self.remote_folder = None;
        self.set_cwd(PathBuf::from(folder), window, cx);
    }

    /// Shows the box for typing a folder on the SSH host.
    pub(crate) fn ask_remote_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.cwd.to_string_lossy().into_owned();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("~/code/project")
                .default_value(current)
        });
        cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let folder = input.read(cx).value().to_string();
                    this.open_remote_folder(folder, window, cx);
                }
            },
        )
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.remote_folder = Some(input);
        cx.notify();
    }

    /// Gives Claude more folders (on this computer) to read and edit.
    pub fn add_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.capabilities().add_dirs {
            return;
        }
        if !self.environment.is_local() {
            self.transcript.push_notice(
                NoticeKind::Warning,
                "Extra folders work for local sessions only.",
            );
            self.sync_scroller(cx);
            cx.notify();
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| {
                    let before = this.add_dirs.len();
                    for p in paths {
                        if p != this.cwd && !this.add_dirs.contains(&p) {
                            this.add_dirs.push(p);
                        }
                    }
                    if this.add_dirs.len() != before {
                        this.restart_when_idle(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn remove_folder(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.add_dirs.len() {
            self.add_dirs.remove(ix);
            self.restart_when_idle(cx);
            cx.notify();
        }
    }

    /// Moves the conversation to a new Claude Code cloud session: it starts from a summary
    /// of what was said here (the cloud can't read this computer's transcript), working on
    /// the project's Git repository.
    pub fn continue_in_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.environment == Environment::Cloud {
            return;
        }
        let mut lines = Vec::new();
        for e in self.transcript.entries() {
            match e {
                Entry::User { text, .. } if !text.trim().is_empty() => {
                    lines.push(format!("Me: {}", text.trim()))
                }
                Entry::Text { text, .. } if !text.trim().is_empty() => {
                    lines.push(format!("Claude: {}", text.trim()))
                }
                _ => {}
            }
        }
        // The latest part matters most; keep the message a reasonable size.
        let mut history = String::new();
        for line in lines.iter().rev() {
            if history.len() + line.len() > 12_000 {
                history.insert_str(0, "…\n\n");
                break;
            }
            history.insert_str(0, &format!("{line}\n\n"));
        }
        let title = self.title();
        let folder = self
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let message = if history.is_empty() {
            None
        } else {
            Some(format!(
                "This continues a conversation I started on my computer in {folder}. Here is what we said:\n\n{}\n\nPick up where we left off.",
                history.trim_end()
            ))
        };
        self.environment = Environment::Cloud;
        self.cloud_description = Some(title);
        self.new_chat(window, cx);
        if let Some(message) = message {
            self.send_text(message, Vec::new(), cx);
        }
    }
}
