//! The composer: the input with its controls, the slash-command menu and the ＋ menu.

use super::*;
use bellona_components::DesignButton as _;

impl ChatView {
    pub(super) fn render_composer(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.transcript.is_busy();
        let mode = self.current_mode();
        let mode_color = match mode.as_str() {
            "acceptEdits" => theme.info,
            "plan" => theme.success,
            "bypassPermissions" => theme.danger,
            _ => theme.muted_foreground,
        };
        let weak = cx.entity().downgrade();

        let mut attachments = h_flex().gap_2().flex_wrap();
        for (i, a) in self.attachments.iter().enumerate() {
            attachments = attachments.child(
                h_flex()
                    .id(("attachment", i))
                    .gap_1()
                    .p_1()
                    .pr_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(img(a.image.clone()).size_8().rounded_sm())
                    .child(div().max_w(px(140.)).truncate().child(a.name.clone()))
                    .child(
                        div()
                            .id(("remove-attachment", i))
                            .size_3()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .child(Lucide::X)
                            .pressable()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.attachments.len() {
                                    this.attachments.remove(i);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }

        for (i, dir) in self.add_dirs.iter().enumerate() {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.display().to_string());
            attachments = attachments.child(
                h_flex()
                    .id(("folder", i))
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .tooltip({
                        let path = env::tildify(dir);
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(format!(
                                "Claude can also work in {path}"
                            ))
                            .build(window, cx)
                        }
                    })
                    .child(
                        div()
                            .size_3p5()
                            .text_color(theme.muted_foreground)
                            .child(Lucide::Folder),
                    )
                    .child(div().max_w(px(160.)).truncate().child(name))
                    .child(
                        div()
                            .id(("remove-folder", i))
                            .size_3()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .child(Lucide::X)
                            .pressable()
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_folder(i, cx))),
                    ),
            );
        }

        // The + menu.
        let plus_button = self.render_plus_menu(cx);
        let caps = self.capabilities();

        // Mode picker.
        let mode_weak = weak.clone();
        let current = mode.clone();
        let mode_button = Popover::new("mode-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("mode")
                    .sm()
                    .quiet()
                    .ghost()
                    .label(mode_label(&mode))
                    .text_color(mode_color)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip("Permission mode (⇧Tab)"),
            )
            .content(bellona_components::motion::menu_content(
                "mode-popover-in",
                true,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    v_flex()
                        .min_w(px(280.0))
                        .max_h(px(320.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0))
                        .children(
                            MODES
                                .iter()
                                .copied()
                                .chain(["bypassPermissions"])
                                .enumerate()
                                .map(|(ix, m)| {
                                    let w = mode_weak.clone();
                                    let st = pop_state.clone();
                                    let checked = current == m;
                                    let description = match m {
                                        "default" => "Ask before edits and commands",
                                        "acceptEdits" => {
                                            "Edit files without asking; ask before commands"
                                        }
                                        "plan" => "Read and plan; no changes",
                                        _ => "Run everything without asking (careful)",
                                    };
                                    ListItem::new(("mode-opt", ix))
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(bellona_components::radius::CONTROL)
                                        .selected(checked)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            let _ = w.update(cx, |this, cx| this.set_mode(m, cx));
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .justify_between()
                                                .items_center()
                                                .gap(px(10.0))
                                                .child(
                                                    v_flex()
                                                        .gap(px(1.0))
                                                        .child(
                                                            div()
                                                                .text_size(px(13.))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(t.foreground)
                                                                .child(mode_label(m)),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(12.))
                                                                .text_color(t.muted_foreground)
                                                                .child(description),
                                                        ),
                                                )
                                                .when(checked, |row| {
                                                    row.child(
                                                        Icon::new(Lucide::Check)
                                                            .size_3()
                                                            .text_color(t.foreground),
                                                    )
                                                }),
                                        )
                                }),
                        )
                        .into_any_element()
                },
            ));

        // Provider -> Model picker:
        // Before the first message is sent (`can_switch_provider`), Step 1 (left column) lets the
        // user choose from all onboarded providers and Step 2 (right column) shows only the models
        // belonging to that provider. Once a conversation has started, provider switching is locked
        // and only models of the active provider are shown.
        let can_switch_provider = self.can_switch_provider();
        let show_model_picker =
            caps.models || (can_switch_provider && self.available_providers.len() > 1);
        let active_prov_name = self
            .active_provider_id
            .as_deref()
            .and_then(|id| self.available_providers.iter().find(|p| p.id == id))
            .map(|p| p.name.clone());
        let base_model_label = self
            .current_model()
            .map(|m| m.display_name.clone())
            .unwrap_or_else(|| short_model(&self.transcript.info().init.model));
        let model_label = if !caps.models {
            active_prov_name.unwrap_or_else(|| self.agent_name())
        } else if self.available_providers.len() > 1 {
            if let Some(prov_name) = active_prov_name {
                format!("{prov_name} · {base_model_label}")
            } else {
                base_model_label
            }
        } else {
            base_model_label
        };
        let multi_providers = self.available_providers.len() > 1;
        let model_weak = weak.clone();
        let model_button = Popover::new("model-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("model")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(Lucide::Cpu)
                    .label(model_label)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip(if can_switch_provider && multi_providers {
                        "Provider & Model"
                    } else {
                        "Model"
                    }),
            )
            .content(bellona_components::motion::menu_content(
                "model-popover-in",
                true,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    let Some(chat_entity) = model_weak.upgrade() else {
                        return div().into_any_element();
                    };
                    let (
                        can_switch_provider,
                        providers,
                        active_provider_id,
                        preview_provider_id,
                        models,
                        chosen,
                    ) = {
                        let view = chat_entity.read(cx);
                        (
                            view.can_switch_provider(),
                            view.available_providers.clone(),
                            view.active_provider_id.clone(),
                            view.preview_provider_id.clone(),
                            view.models.clone(),
                            view.current_model().map(|m| m.value.clone()),
                        )
                    };

                    if can_switch_provider && providers.len() > 1 {
                        let preview_id = preview_provider_id
                            .filter(|id| providers.iter().any(|p| &p.id == id))
                            .or_else(|| {
                                active_provider_id
                                    .clone()
                                    .filter(|id| providers.iter().any(|p| &p.id == id))
                            })
                            .or_else(|| providers.first().map(|p| p.id.clone()));

                        let mut left_col = v_flex()
                            .w(px(184.0))
                            .max_h(px(340.0))
                            .overflow_y_scrollbar()
                            .border_r_1()
                            .border_color(t.border)
                            .pr(px(6.0))
                            .gap(px(2.0))
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted_foreground)
                                    .child("Provider"),
                            );

                        for (ix, prov) in providers.iter().enumerate() {
                            let is_previewed = preview_id.as_deref() == Some(prov.id.as_str());
                            let is_active_prov =
                                active_provider_id.as_deref() == Some(prov.id.as_str());
                            let has_models =
                                (is_active_prov && !models.is_empty()) || !prov.models.is_empty();
                            let prov_id = prov.id.clone();
                            let w = model_weak.clone();
                            let st = pop_state.clone();
                            left_col = left_col.child(
                                ListItem::new(("provider-opt", ix))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(is_previewed)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        if !has_models && is_previewed {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            if !is_active_prov {
                                                let _ = w.update(cx, |this, cx| {
                                                    this.switch_provider(&prov_id, "", window, cx);
                                                });
                                            }
                                        } else {
                                            let _ = w.update(cx, |this, cx| {
                                                this.set_preview_provider(prov_id.clone(), cx);
                                            });
                                            st.update(cx, |_, cx| cx.notify());
                                        }
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        Icon::new(Lucide::Bot)
                                                            .size(px(13.0))
                                                            .text_color(if is_active_prov {
                                                                t.primary
                                                            } else {
                                                                t.muted_foreground
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.foreground)
                                                            .truncate()
                                                            .child(prov.name.clone()),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .when(is_active_prov, |row| {
                                                        row.child(
                                                            div()
                                                                .size(px(6.0))
                                                                .rounded_full()
                                                                .bg(t.primary),
                                                        )
                                                    })
                                                    .child(
                                                        Icon::new(Lucide::ChevronRight)
                                                            .size_3()
                                                            .text_color(t.muted_foreground),
                                                    ),
                                            ),
                                    ),
                            );
                        }

                        let selected_prov = preview_id
                            .as_deref()
                            .and_then(|id| providers.iter().find(|p| p.id == id))
                            .or_else(|| providers.first());

                        let mut right_col = v_flex()
                            .min_w(px(236.0))
                            .max_h(px(340.0))
                            .overflow_y_scrollbar()
                            .gap(px(2.0));

                        if let Some(prov) = selected_prov {
                            let is_active_prov =
                                active_provider_id.as_deref() == Some(prov.id.as_str());
                            let prov_models = if is_active_prov && models.len() > prov.models.len()
                            {
                                &models
                            } else {
                                &prov.models
                            };
                            right_col = right_col.child(
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted_foreground)
                                    .child(format!("{} · Models", prov.name)),
                            );

                            if prov_models.is_empty() {
                                let w = model_weak.clone();
                                let st = pop_state.clone();
                                let prov_id = prov.id.clone();
                                let prov_name = prov.name.clone();
                                right_col = right_col.child(
                                    ListItem::new("prov-no-model-opt")
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(bellona_components::radius::CONTROL)
                                        .selected(is_active_prov)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            if !is_active_prov {
                                                let _ = w.update(cx, |this, cx| {
                                                    this.switch_provider(&prov_id, "", window, cx);
                                                });
                                            }
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .justify_between()
                                                .items_center()
                                                .gap(px(10.0))
                                                .child(
                                                    v_flex()
                                                        .gap(px(1.0))
                                                        .min_w_0()
                                                        .flex_1()
                                                        .child(
                                                            div()
                                                                .text_size(px(13.))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(t.foreground)
                                                                .truncate()
                                                                .child(format!("Use {prov_name}")),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(12.))
                                                                .text_color(t.muted_foreground)
                                                                .truncate()
                                                                .child("No model selection needed"),
                                                        ),
                                                )
                                                .when(is_active_prov, |row| {
                                                    row.child(
                                                        Icon::new(Lucide::Check)
                                                            .size_3()
                                                            .text_color(t.foreground),
                                                    )
                                                }),
                                        ),
                                );
                            } else {
                                for (ix, m) in prov_models.iter().enumerate() {
                                    let w = model_weak.clone();
                                    let st = pop_state.clone();
                                    let prov_id = prov.id.clone();
                                    let value = m.value.clone();
                                    let checked = is_active_prov
                                        && chosen.as_deref() == Some(m.value.as_str());
                                    right_col = right_col.child(
                                        ListItem::new(("prov-model-opt", ix))
                                            .w_full()
                                            .px(px(10.0))
                                            .py(px(8.0))
                                            .rounded(bellona_components::radius::CONTROL)
                                            .selected(checked)
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                                let _ = w.update(cx, |this, cx| {
                                                    if is_active_prov {
                                                        this.set_model(&value, cx);
                                                    } else {
                                                        this.switch_provider(
                                                            &prov_id, &value, window, cx,
                                                        );
                                                    }
                                                });
                                            })
                                            .child(
                                                h_flex()
                                                    .w_full()
                                                    .justify_between()
                                                    .items_center()
                                                    .gap(px(10.0))
                                                    .child(
                                                        v_flex()
                                                            .gap(px(1.0))
                                                            .min_w_0()
                                                            .flex_1()
                                                            .child(
                                                                div()
                                                                    .text_size(px(13.))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(t.foreground)
                                                                    .truncate()
                                                                    .child(m.display_name.clone()),
                                                            )
                                                            .when(
                                                                !m.description.is_empty(),
                                                                |col| {
                                                                    col.child(
                                                                        div()
                                                                            .text_size(px(12.))
                                                                            .text_color(
                                                                                t.muted_foreground,
                                                                            )
                                                                            .truncate()
                                                                            .child(
                                                                                m.description
                                                                                    .clone(),
                                                                            ),
                                                                    )
                                                                },
                                                            ),
                                                    )
                                                    .when(checked, |row| {
                                                        row.child(
                                                            Icon::new(Lucide::Check)
                                                                .size_3()
                                                                .text_color(t.foreground),
                                                        )
                                                    }),
                                            ),
                                    );
                                }
                            }
                        }

                        return h_flex()
                            .items_start()
                            .gap(px(6.0))
                            .child(left_col)
                            .child(right_col)
                            .into_any_element();
                    }

                    let active_prov = active_provider_id
                        .as_deref()
                        .and_then(|id| providers.iter().find(|p| p.id == id));
                    let active_title = active_prov.map(|p| format!("{} · Models", p.name));
                    let active_models = active_prov
                        .filter(|p| p.models.len() > models.len())
                        .map(|p| p.models.clone())
                        .unwrap_or(models);
                    let mut list = v_flex()
                        .min_w(px(260.0))
                        .max_h(px(360.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0));
                    if let Some(title) = active_title {
                        list = list.child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child(title),
                        );
                    }
                    list = list.children(active_models.iter().enumerate().map(|(ix, m)| {
                        let w = model_weak.clone();
                        let st = pop_state.clone();
                        let value = m.value.clone();
                        let checked = chosen.as_deref() == Some(&m.value);
                        ListItem::new(("model-opt", ix))
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .selected(checked)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                let _ = w.update(cx, |this, cx| this.set_model(&value, cx));
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        v_flex()
                                            .gap(px(1.0))
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.foreground)
                                                    .truncate()
                                                    .child(m.display_name.clone()),
                                            )
                                            .when(!m.description.is_empty(), |col| {
                                                col.child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(t.muted_foreground)
                                                        .truncate()
                                                        .child(m.description.clone()),
                                                )
                                            }),
                                    )
                                    .when(checked, |row| {
                                        row.child(
                                            Icon::new(Lucide::Check)
                                                .size_3()
                                                .text_color(t.foreground),
                                        )
                                    }),
                            )
                    }));
                    if !can_switch_provider && providers.len() > 1 {
                        list = list.child(
                            div()
                                .px(px(8.0))
                                .pt(px(4.0))
                                .text_xs()
                                .text_color(t.muted_foreground)
                                .child("Provider is locked once a chat starts"),
                        );
                    }
                    list.into_any_element()
                },
            ));

        // Effort picker (when the model has levels, or standard levels when agent supports effort).
        let mut efforts = self
            .current_model()
            .map(|m| m.efforts.clone())
            .unwrap_or_default();
        if efforts.is_empty() && caps.effort {
            efforts = vec!["low".into(), "medium".into(), "high".into()];
        }
        let effort = self.effort.clone();
        let effort_weak = weak.clone();
        let effort_button = (!efforts.is_empty()).then(|| {
            Popover::new("effort-popover")
                .p(px(6.0))
                .anchor(Anchor::BottomLeft)
                .trigger(
                    Button::new("effort")
                        .sm()
                        .quiet()
                        .ghost()
                        .icon(Lucide::Gauge)
                        .label(
                            effort
                                .clone()
                                .map(|e| capitalize(&e))
                                .unwrap_or_else(|| "Auto".into()),
                        )
                        .dropdown_caret(true)
                        .cursor_pointer()
                        .tooltip("Effort: how hard the model thinks"),
                )
                .content(bellona_components::motion::menu_content(
                    "effort-popover-in",
                    true,
                    move |_, _window, cx| {
                        let t = cx.theme();
                        let pop_state = cx.entity().clone();
                        let mut opts: Vec<(Option<String>, String)> =
                            vec![(None, "Auto (model default)".into())];
                        for level in &efforts {
                            opts.push((Some(level.clone()), capitalize(level)));
                        }
                        v_flex()
                            .min_w(px(200.0))
                            .max_h(px(300.0))
                            .overflow_y_scrollbar()
                            .gap(px(2.0))
                            .children(opts.into_iter().enumerate().map(|(ix, (val, label))| {
                                let w = effort_weak.clone();
                                let st = pop_state.clone();
                                let checked = effort == val;
                                ListItem::new(("effort-opt", ix))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(checked)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| {
                                            this.set_effort(val.clone(), cx);
                                        });
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .text_color(t.foreground)
                                                    .child(label),
                                            )
                                            .when(checked, |row| {
                                                row.child(
                                                    Icon::new(Lucide::Check)
                                                        .size_3()
                                                        .text_color(t.foreground),
                                                )
                                            }),
                                    )
                            }))
                            .into_any_element()
                    },
                ))
        });

        let can_send =
            !self.composer.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        let send_button = if busy && !can_send {
            Button::new("stop")
                .icon_sm()
                .danger()
                .icon(Lucide::Square)
                .tooltip("Stop (Esc)")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.interrupt(cx)))
        } else {
            Button::new("send")
                .icon_sm()
                .strong()
                .primary()
                .icon(Lucide::ArrowUp)
                .disabled(!can_send)
                .tooltip(if busy {
                    "Send (Claude reads it after the current step)"
                } else {
                    "Send (Enter)"
                })
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };

        let paste_weak = weak.clone();
        // On the top border: drag to make the box taller, double-click to go back to
        // growing with what's typed.
        let resize_handle = div()
            .id("composer-resize")
            .test_support()
            .absolute()
            .top(px(-4.))
            .left_0()
            .right_0()
            .h(px(8.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .group("composer-resize")
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Drag to resize · double-click to reset")
                    .build(window, cx)
            })
            .on_drag(ComposerResize, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .pressable()
            .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    this.set_composer_rows(None, cx);
                }
            }))
            .child(
                div()
                    .mt(px(2.))
                    .w(px(36.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.border)
                    .opacity(if self.composer_rows.is_some() {
                        0.6
                    } else {
                        0.
                    })
                    .group_hover("composer-resize", |s| s.opacity(1.)),
            );
        v_flex()
            .id("composer")
            .test_support()
            .relative()
            .w_full()
            .p_2()
            .gap_1()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_sm()
            .drag_over::<ExternalPaths>(|s, _, _, cx| s.border_color(cx.theme().drag_border))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach_paths(paths.paths().to_vec(), window, cx)
            }))
            .when(
                !self.attachments.is_empty() || !self.add_dirs.is_empty(),
                |el| el.child(attachments),
            )
            .child(resize_handle)
            .child(
                div()
                    .key_context(COMPOSER_CONTEXT)
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        let cmds = this.matching_commands(cx);
                        let files = if cmds.is_empty() {
                            this.matching_files(cx)
                        } else {
                            Vec::new()
                        };
                        if cmds.is_empty() && files.is_empty() {
                            return;
                        }
                        let plain = !ev.keystroke.modifiers.shift
                            && !ev.keystroke.modifiers.control
                            && !ev.keystroke.modifiers.platform
                            && !ev.keystroke.modifiers.alt;
                        match ev.keystroke.key.as_str() {
                            "up" => {
                                if !cmds.is_empty() {
                                    this.command_ix = this.command_ix.saturating_sub(1);
                                } else {
                                    this.mention_ix = this.mention_ix.saturating_sub(1);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "down" => {
                                if !cmds.is_empty() {
                                    this.command_ix =
                                        (this.command_ix + 1).min(cmds.len().saturating_sub(1));
                                } else {
                                    this.mention_ix =
                                        (this.mention_ix + 1).min(files.len().saturating_sub(1));
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "tab" | "enter" if plain => {
                                if !cmds.is_empty() {
                                    if let Some(c) =
                                        cmds.get(this.command_ix.min(cmds.len().saturating_sub(1)))
                                    {
                                        this.complete_command(&c.name.clone(), window, cx);
                                        cx.stop_propagation();
                                    }
                                } else if let Some(f) =
                                    files.get(this.mention_ix.min(files.len().saturating_sub(1)))
                                {
                                    this.complete_mention(&f.clone(), window, cx);
                                    cx.stop_propagation();
                                }
                            }
                            _ => {}
                        }
                    }))
                    .on_drag_move(cx.listener(
                        |this, e: &DragMoveEvent<ComposerResize>, window, cx| {
                            this.drag_composer(e.bounds, e.event.position.y, window, cx)
                        },
                    ))
                    .child(Textarea::new(&self.composer).appearance(false).on_paste(
                        move |item: &ClipboardItem, _, cx| {
                            let images: Vec<Image> = item
                                .entries()
                                .iter()
                                .filter_map(|e| match e {
                                    ClipboardEntry::Image(image) => Some(image.clone()),
                                    _ => None,
                                })
                                .collect();
                            if images.is_empty() {
                                return false;
                            }
                            let _ = paste_weak.update(cx, |this, cx| {
                                for (i, image) in images.into_iter().enumerate() {
                                    this.attach_image(
                                        format!("Pasted image {}", this.attachments.len() + i + 1),
                                        image,
                                        cx,
                                    );
                                }
                            });
                            true
                        },
                    )),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(plus_button)
                    .when(caps.permission_modes, |el| el.child(mode_button))
                    .when(show_model_picker, |el| el.child(model_button))
                    .children(effort_button.filter(|_| caps.effort))
                    .child(div().flex_1())
                    .children(self.can_dictate().then(|| {
                        let listening = self.listening;
                        Button::new("dictate")
                            .sm()
                            .icon(if listening {
                                Lucide::Square
                            } else {
                                Lucide::Mic
                            })
                            .when(listening, |b| b.danger().label("Stop"))
                            .when(!listening, |b| b.ghost())
                            .tooltip(if listening {
                                format!("Stop dictating ({})", cmd("⇧D"))
                            } else {
                                format!("Dictate ({})", cmd("⇧D"))
                            })
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.toggle_dictation(window, cx)
                                }),
                            )
                    }))
                    .child(send_button),
            )
    }

    pub(super) fn render_commands(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let found = self.matching_commands(cx);
        if found.is_empty() {
            return div().into_any_element();
        }
        let theme = cx.theme().clone();
        let selected = self.command_ix.min(found.len() - 1);
        let mut items = v_flex()
            .w_full()
            .max_h(px(300.))
            .overflow_y_scrollbar()
            .gap(px(1.0));
        for (i, c) in found.into_iter().enumerate() {
            let name = c.name.clone();
            let icon = command_icon(&c);
            items = items.child(
                ListItem::new(("command", i))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(bellona_components::radius::PILL)
                    .selected(i == selected)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.complete_command(&name, window, cx)
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(13.))
                            .child(Icon::new(icon).size(px(13.0)).flex_none().text_color(
                                if i == selected {
                                    theme.foreground
                                } else {
                                    theme.muted_foreground
                                },
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(c.name.clone()),
                            )
                            .when(!c.argument_hint.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(12.))
                                        .text_color(theme.muted_foreground)
                                        .child(c.argument_hint.clone()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(theme.muted_foreground)
                                    .child(c.description.clone()),
                            )
                            .when(!c.kind.tag().is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(bellona_components::radius::BADGE)
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_size(px(12.))
                                        .text_color(theme.muted_foreground)
                                        .child(c.kind.tag()),
                                )
                            }),
                    ),
            );
        }
        v_flex()
            .p(px(4.0))
            .rounded(bellona_components::radius::CONTROL)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .child(items)
            .into_any_element()
    }

    /// Add files or photos, add folder, slash commands, plugins and permission mode.
    pub(super) fn render_plus_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let focus = self.focus_handle(cx);
        let local = self.environment.is_local();
        let can_dictate = self.can_dictate();
        let has_commands = !self.menu_commands().is_empty();
        let plugins = self.plugins.clone();
        let servers = self.mcp.clone();
        let mode = self.current_mode();
        let attention = servers.iter().filter(|m| m.needs_attention()).count();
        let caps = self.capabilities();
        let plugins_label = if attention > 0 {
            format!(
                "Plugins · {attention} need{} attention",
                if attention == 1 { "s" } else { "" }
            )
        } else {
            "Plugins".to_string()
        };
        let _ = (focus, mode, plugins_label);
        Popover::new("plus-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("plus")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .cursor_pointer()
                    .icon(Lucide::Plus)
                    .tooltip("Add files, folders and more"),
            )
            .content(bellona_components::motion::menu_content(
                "plus-popover-in",
                true,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    let w1 = weak.clone();
                    let s1 = pop_state.clone();
                    let mut col = v_flex()
                        .min_w(px(250.0))
                        .max_h(px(400.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0))
                        .child(
                            ListItem::new("plus-attach")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    s1.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w1.update(cx, |this, cx| this.pick_images(window, cx));
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::Paperclip)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .child("Add files or photos"),
                                        ),
                                ),
                        );
                    if caps.add_dirs {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        col = col.child(
                            ListItem::new("plus-add-folder")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .when(local, |item| {
                                    item.cursor_pointer().on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ =
                                            w.update(cx, |this, cx| this.add_folder(window, cx));
                                    })
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::FolderPlus)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(if local {
                                                    t.foreground
                                                } else {
                                                    t.muted_foreground
                                                })
                                                .child("Add folder"),
                                        ),
                                ),
                        );
                    }
                    if has_commands {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        col = col.child(
                            ListItem::new("plus-commands")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| this.show_commands(window, cx));
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::SquareSlash)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .child("Slash commands"),
                                        ),
                                ),
                        );
                    }
                    if can_dictate {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        col = col.child(
                            ListItem::new("plus-dictate")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ =
                                        w.update(cx, |this, cx| this.toggle_dictation(window, cx));
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::Mic)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .child("Dictate"),
                                        ),
                                ),
                        );
                    }
                    if caps.plugins && (!plugins.is_empty() || !servers.is_empty()) {
                        col = col
                            .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted_foreground)
                                    .child("Plugins & MCP"),
                            );
                        for (ix, p) in plugins.iter().enumerate() {
                            let w = weak.clone();
                            let st = pop_state.clone();
                            let (id, enabled, locked) = (p.id.clone(), p.enabled, p.locked);
                            col = col.child(
                                ListItem::new(("plus-plugin", ix))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(enabled)
                                    .when(!locked, |item| {
                                        item.cursor_pointer().on_click(move |_, window, cx| {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            let _ = w.update(cx, |this, cx| {
                                                this.set_plugin_enabled(id.clone(), !enabled, cx)
                                            });
                                        })
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .text_color(t.foreground)
                                                    .child(p.name.clone()),
                                            )
                                            .when(enabled, |row| {
                                                row.child(
                                                    Icon::new(Lucide::Check)
                                                        .size_3()
                                                        .text_color(t.foreground),
                                                )
                                            }),
                                    ),
                            );
                        }
                        for (ix, m) in servers.iter().enumerate() {
                            let w = weak.clone();
                            let st = pop_state.clone();
                            let (name, status) = (m.name.clone(), m.status.clone());
                            let connected = status == "connected";
                            col = col.child(
                                ListItem::new(("plus-mcp", ix))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(connected)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| match status.as_str() {
                                            "failed" => this.reconnect_mcp(name.clone(), cx),
                                            "disabled" => {
                                                this.set_mcp_enabled(name.clone(), true, cx)
                                            }
                                            "needs-auth" => {}
                                            _ => this.set_mcp_enabled(name.clone(), false, cx),
                                        });
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .text_color(t.foreground)
                                                    .child(format!(
                                                        "{} — {}",
                                                        m.name,
                                                        m.status_label()
                                                    )),
                                            )
                                            .when(connected, |row| {
                                                row.child(
                                                    Icon::new(Lucide::Check)
                                                        .size_3()
                                                        .text_color(t.foreground),
                                                )
                                            }),
                                    ),
                            );
                        }
                    }
                    col.into_any_element()
                },
            ))
            .into_any_element()
    }
}

pub(super) fn command_icon(c: &CommandInfo) -> Lucide {
    let lower = c.name.to_lowercase();
    if lower == "clear" || lower == "new" {
        return Lucide::Trash;
    }
    if lower.starts_with("model") {
        return Lucide::Cpu;
    }
    if lower.contains("browser") {
        return Lucide::Globe;
    }
    if lower.contains("plan") {
        return Lucide::ListTodo;
    }
    if lower.contains("review") {
        return Lucide::GitPullRequest;
    }
    if lower.contains("schedule") || lower.contains("timer") {
        return Lucide::Clock;
    }
    if lower.contains("compact") {
        return Lucide::Minimize2;
    }
    match c.kind {
        CommandKind::Skill => Lucide::Sparkles,
        CommandKind::Configured => Lucide::SlidersHorizontal,
        CommandKind::App => Lucide::Terminal,
        CommandKind::Agent => Lucide::Bot,
    }
}
