//! Scanning the project: manifests, the scan itself and its result.

use super::*;

impl OnboardingView {
    // Replacing the task cancels a pending refresh when typing or starting an AI scan.
    pub(super) fn refresh_manifests(&mut self, cx: &mut Context<Self>) {
        self.domains.clear();
        self.scan_state = ScanState::Pending;
        self.scan_status = "Checking project folder...".into();
        let path = self.project_path(cx);
        self.manifest_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let (path, domains) = cx
                .background_executor()
                .spawn(async move {
                    let domains = path.is_dir().then(|| discover_workspace_domains(&path));
                    (path, domains)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(domains) = domains {
                    view.complete_scan(path, domains, "Manifest scan", cx);
                } else {
                    view.scan_state = ScanState::InvalidFolder;
                    view.scan_status = "Choose an existing project folder.".into();
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn complete_scan(
        &mut self,
        path: PathBuf,
        domains: Vec<DiscoveredDomain>,
        via: &str,
        cx: &mut Context<Self>,
    ) {
        if self.project_path(cx) != path {
            self.refresh_manifests(cx);
            return;
        }
        self.scan_state = ScanState::Ready(path);
        self.scan_status = format!(
            "Scan complete ({via}) · {} discovered",
            counted_label(domains.len(), "domain")
        )
        .into();
        self.domains = domains;
        cx.notify();
    }

    pub(super) fn scan_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scan_state == ScanState::Running {
            return;
        }
        let path = self.project_path(cx);
        if !path.is_dir() {
            self.refresh_manifests(cx);
            return;
        }
        let custom_prompt = self.scan_prompt_input.read(cx).value().to_string();
        let label = self.scan_agent_label(cx);
        if let Some(scan) = self
            .selected_agent(self.scan_agent_id, cx)
            .and_then(RovoScan::for_agent)
        {
            self.manifest_task = None;
            self.scan_state = ScanState::Running;
            self.scan_status = format!("Scanning {} with {label}...", path.display()).into();
            self.push_terminal_line(format!("Scanning with {}", scan.binary), cx);
            cx.notify();
            let task = cx.background_executor().spawn(async move {
                let mut lines = Vec::new();
                let (domains, source) =
                    scan.run(&path, &custom_prompt, |line| lines.push(line.to_owned()));
                (path, domains, source, lines)
            });
            cx.spawn(async move |this, cx| {
                let (path, domains, source, lines) = task.await;
                let _ = this.update(cx, |view, cx| {
                    for line in lines {
                        view.push_terminal_line(line, cx);
                    }
                    let via = if source == "ai:rovo" {
                        &label
                    } else {
                        "Manifest fallback"
                    };
                    view.complete_scan(path, domains, via, cx);
                });
            })
            .detach();
            return;
        }
        let prov = self.scan_provider(cx);
        if prov == "rovo" {
            self.scan_status = "Rovo connection unavailable. Choose a scan agent.".into();
            cx.notify();
            return;
        }
        let bin_override = self.scan_agent_binary(cx);
        let cmd = build_ai_scan_command(&path, prov, bin_override.as_deref(), Some(&custom_prompt));

        let Some(term_view) = cx
            .try_global::<TerminalTaskSink>()
            .map(|s| s.0.clone())
            .and_then(|cb| {
                cx.update_global::<TerminalTaskSink, _>(|_, cx| cb(path.clone(), window, cx))
            })
        else {
            self.refresh_manifests(cx);
            return;
        };

        self.manifest_task = None;
        self.scan_state = ScanState::Running;
        self.scan_status = format!("Scanning {} with {label}...", path.display()).into();

        cx.spawn(async move |this, cx| {
            // Wait for the newly spawned shell prompt to become ready (max ~10s).
            let mut receiver = None;
            for _ in 0..200 {
                let attempt = term_view.update(cx, |v, cx| v.run(&cmd, cx));
                match attempt {
                    Ok(rx) => {
                        receiver = Some(rx);
                        break;
                    }
                    Err(RunError::Starting) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                    }
                    Err(_) => break,
                }
            }

            let parsed_domains = if let Some(rx) = receiver {
                match rx.await {
                    Ok(res) => parse_ai_scan_output(&res.output, prov)
                        .ok()
                        .filter(|d| !d.is_empty()),
                    Err(_) => None,
                }
            } else {
                None
            };

            let (domains, via) = match parsed_domains {
                Some(d) => (d, label.as_str()),
                None => {
                    let scan_path = path.clone();
                    let fallback = cx
                        .background_executor()
                        .spawn(async move { discover_workspace_domains(&scan_path) })
                        .await;
                    (fallback, "Manifest scan")
                }
            };

            let _ = this.update(cx, |view, cx| {
                view.complete_scan(path, domains, via, cx);
            });
        })
        .detach();
    }
}
