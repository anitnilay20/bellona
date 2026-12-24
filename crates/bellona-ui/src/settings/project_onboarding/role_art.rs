//! Picking and restyling the SVG picture for each role.

use super::*;

impl OnboardingView {
    pub(super) fn pick_svg_for_role(&mut self, role_idx: usize, cx: &mut Context<Self>) {
        let icons_dir = project_icons_dir(self.project_id);
        let role_key = match role_idx {
            0 => "orchestrator",
            1 => "coordinator",
            _ => "worker",
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let out = std::process::Command::new("osascript")
                        .args([
                            "-e",
                            "POSIX path of (choose file of type {\"public.svg-image\"} with prompt \"Select unit SVG icon\")",
                        ])
                        .output()
                        .ok()?;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !s.is_empty() {
                            return Some(copy_svg_to_dir(&icons_dir, role_key, &PathBuf::from(s)));
                        }
                    }
                    None
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    match role_idx {
                        0 => view.svg_paths.orchestrator = Some(path),
                        1 => view.svg_paths.coordinator = Some(path),
                        _ => view.svg_paths.worker = Some(path),
                    }
                    view.svg_restyled[role_idx] = false;
                    view.svg_restyle_note = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn restyle_svg_for_role(&mut self, role_idx: usize, cx: &mut Context<Self>) {
        let prov = self.suggest_provider(cx);
        if prov == "rovo" || self.svg_restyling[role_idx] {
            return;
        }
        let src_path = match role_idx {
            0 => self.svg_paths.orchestrator.clone(),
            1 => self.svg_paths.coordinator.clone(),
            _ => self.svg_paths.worker.clone(),
        };
        let Some(src) = src_path else { return };
        let (role_key, role_name) = match role_idx {
            0 => ("orchestrator", self.role_orch_name.clone()),
            1 => ("coordinator", self.role_coord_name.clone()),
            _ => ("worker", self.role_worker_name.clone()),
        };
        // Restyle the upload again, not the last restyle: redrawing a redraw drifts.
        let src = match src.with_file_name(format!("{role_key}.svg")) {
            original if src.ends_with(format!("{role_key}_restyled.svg")) && original.is_file() => {
                original
            }
            _ => src,
        };
        let bin_override = self.suggest_agent_binary(cx);
        let agent_label = self.suggest_agent_label(cx);
        let out_dir = project_icons_dir(self.project_id);

        self.svg_restyling[role_idx] = true;
        self.open_output_terminal(cx);
        self.push_terminal_line(format!("── Restyle {role_name} SVG ({agent_label}) ──"), cx);
        self.svg_restyle_note =
            Some(format!("Restyling the {role_name} piece with {agent_label}...").into());

        enum RestyleMsg {
            Line(String),
            Done(Result<PathBuf, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<RestyleMsg>();
        let role_name_for_task = role_name.clone();
        std::thread::spawn(move || {
            let res = restyle_svg_with_ai_streaming_with_binary(
                &src,
                role_key,
                &role_name_for_task,
                prov,
                bin_override.as_deref(),
                &out_dir,
                |line| {
                    let _ = tx.send(RestyleMsg::Line(line.to_string()));
                },
            )
            .map_err(|e| e.to_string());
            let _ = tx.send(RestyleMsg::Done(res));
        });

        cx.spawn(async move |this, cx| {
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let mut finished = false;
                let tick_elapsed = last_tick.elapsed() >= Duration::from_secs(1);
                if tick_elapsed {
                    last_tick = Instant::now();
                }
                let alive = this
                    .update(cx, |view, cx| {
                        let mut changed = tick_elapsed;
                        while let Ok(msg) = rx.try_recv() {
                            changed = true;
                            match msg {
                                RestyleMsg::Line(l) => view.push_terminal_line(l, cx),
                                RestyleMsg::Done(res) => {
                                    view.svg_restyling[role_idx] = false;
                                    match res {
                                        Ok(dest) => {
                                            match role_idx {
                                                0 => view.svg_paths.orchestrator = Some(dest),
                                                1 => view.svg_paths.coordinator = Some(dest),
                                                _ => view.svg_paths.worker = Some(dest),
                                            }
                                            view.svg_restyled[role_idx] = true;
                                            view.svg_restyle_note = Some(
                                                format!(
                                                    "Restyled the {role_name} piece with {agent_label} ✓"
                                                )
                                                .into(),
                                            );
                                        }
                                        Err(e) => {
                                            view.push_terminal_line(format!("error: {e}"), cx);
                                            view.svg_restyle_note =
                                                Some(format!("Restyle failed: {e}").into());
                                        }
                                    }
                                    finished = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive || finished {
                    break;
                }
            }
        })
        .detach();
    }
}

pub(super) fn copy_svg_to_dir(
    icons_dir: &std::path::Path,
    role_key: &str,
    src: &std::path::Path,
) -> PathBuf {
    if src.starts_with(icons_dir) && src.is_file() {
        return src.to_path_buf();
    }
    if std::fs::create_dir_all(icons_dir).is_ok() {
        let file_name = if src
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains("_restyled"))
        {
            format!("{role_key}_restyled.svg")
        } else {
            format!("{role_key}.svg")
        };
        let dest = icons_dir.join(file_name);
        if std::fs::copy(src, &dest).is_ok() {
            return dest;
        }
    }
    src.to_path_buf()
}
