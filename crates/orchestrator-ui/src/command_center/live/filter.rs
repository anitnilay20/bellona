//! The Live feed's Filter menu (agents, from, status, narrow to), its button with
//! the count badge, and the removable chips of the filters that are set.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    /// How many filters are set (the search has its own field).
    pub(super) fn live_filter_count(&self) -> usize {
        let f = &self.live.filter;
        [
            f.source.is_some(),
            f.status.is_some(),
            f.coordinator.is_some(),
            f.quest.is_some(),
            f.agent.is_some(),
            f.worker.is_some(),
            f.orchestrator,
        ]
        .into_iter()
        .filter(|on| *on)
        .count()
    }

    /// Filter: one menu for the agents and every filter, with a small accent count
    /// badge while any is set.
    pub(super) fn live_filter_button(&self, theme: &Theme, cx: &mut Context<Self>) -> Popover {
        let n = self.live_filter_count();
        let this = cx.entity().downgrade();
        let accent = theme.primary;
        let on_accent = theme.primary_foreground;
        Popover::new("live-filter")
            .p(px(12.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("live-filter-button")
                    .sm()
                    .quiet()
                    .ghost()
                    .label("Filter")
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip("Agents, source, status and more")
                    .when(n > 0, |b| {
                        b.child(
                            div()
                                .min_w(px(16.))
                                .h(px(16.))
                                .px_1()
                                .rounded_full()
                                .bg(accent)
                                .text_color(on_accent)
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(n.to_string()),
                        )
                    }),
            )
            .content(bellona_components::motion::menu_content(
                "live-filter-in",
                false,
                move |_, _, cx| {
                    let popover = cx.entity();
                    let Some(center) = this.upgrade() else {
                        return v_flex();
                    };
                    let Some(store) = Self::store(cx) else {
                        return v_flex();
                    };
                    let theme = crate::components::theme(cx);
                    let s = store.read();
                    center
                        .read(cx)
                        .live_filter_menu(&s, this.clone(), popover, &theme)
                },
            ))
    }

    /// The Filter menu (400 px): Agents (a ringed avatar per agent that posted, plus
    /// everyone), From, Status, Narrow to (coordinator, task, agent). Footer: how many
    /// posts show, and Clear all.
    pub(super) fn live_filter_menu(
        &self,
        s: &Snapshot,
        this: WeakEntity<Self>,
        popover: Entity<PopoverState>,
        theme: &Theme,
    ) -> Div {
        let (base, shown, _) = self.live_shown(s);
        let f = self.live.filter.clone();
        let set = |change: Rc<dyn Fn(&mut PostFilter)>| {
            let this = this.clone();
            let popover = popover.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    change(&mut this.live.filter);
                    cx.notify();
                });
                popover.update(cx, |_, cx| cx.notify());
            }
        };
        let heading = |label: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(label)
        };
        let chip = |id: SharedString, label: String, on: bool| {
            Button::new(id)
                .sm()
                .selected(on)
                .label(label)
                .cursor_pointer()
        };

        // Agents.
        let everyone = f.worker.is_none() && f.coordinator.is_none() && !f.orchestrator;
        let mut agents: Vec<AnyElement> = vec![
            story(
                "live-story-all",
                avatar_text("all", theme),
                "everyone",
                None,
                everyone,
                theme,
            )
            .on_click(set(Rc::new(|f| {
                f.worker = None;
                f.coordinator = None;
                f.orchestrator = false;
            })))
            .into_any_element(),
        ];
        if base.iter().any(|p| p.source == Source::Orchestrator) {
            agents.push(
                story(
                    "live-story-orch",
                    glyph(IconName::Sparkles, theme.foreground, theme),
                    "orchestrator",
                    None,
                    f.orchestrator,
                    theme,
                )
                .on_click(set(Rc::new(|f| {
                    f.orchestrator = !f.orchestrator;
                    f.worker = None;
                    f.coordinator = None;
                })))
                .into_any_element(),
            );
        }
        let mut coords: Vec<String> = Vec::new();
        for p in base.iter().filter(|p| p.source == Source::Coordinator) {
            if let Some(c) = &p.coordinator
                && !coords.contains(c)
            {
                coords.push(c.clone());
            }
        }
        for (ix, c) in coords.into_iter().enumerate() {
            let selected = f.coordinator.as_deref() == Some(c.as_str()) && f.worker.is_none();
            let id = c.clone();
            agents.push(
                story(
                    SharedString::from(format!("live-story-c{ix}")),
                    glyph(IconName::ShieldCheck, identity(&c, theme), theme),
                    &c,
                    None,
                    selected,
                    theme,
                )
                .on_click(set(Rc::new(move |f| {
                    f.orchestrator = false;
                    f.coordinator =
                        (f.coordinator.as_deref() != Some(id.as_str())).then(|| id.clone());
                    f.worker = None;
                })))
                .into_any_element(),
            );
        }
        let mut workers: Vec<(String, String, PostStatus)> = Vec::new();
        for p in base.iter().filter(|p| p.source == Source::Worker) {
            if let (Some(c), Some(w)) = (&p.coordinator, &p.worker)
                && !workers.iter().any(|(wc, ww, _)| wc == c && ww == w)
            {
                workers.push((c.clone(), w.clone(), p.status));
            }
        }
        for (ix, (c, w, status)) in workers.into_iter().enumerate() {
            let label = worker_label(&c, &w);
            let selected = f.worker.as_ref() == Some(&(c.clone(), w.clone()));
            let ring = match status {
                PostStatus::Failed | PostStatus::Conflict => color(Token::Bad, theme),
                PostStatus::NeedsYou | PostStatus::Paused | PostStatus::Blocked => {
                    color(Token::Warn, theme)
                }
                PostStatus::Done => color(Token::Ok, theme),
                _ => theme.sidebar_foreground,
            };
            let key = (c.clone(), w.clone());
            agents.push(
                story(
                    SharedString::from(format!("live-story-w{ix}")),
                    CoordinatorAvatar::new(c.clone(), px(34.)).into_any_element(),
                    &label,
                    Some(ring),
                    selected,
                    theme,
                )
                .on_click(set(Rc::new(move |f| {
                    f.worker = (f.worker.as_ref() != Some(&key)).then(|| key.clone());
                    f.coordinator = None;
                    f.orchestrator = false;
                })))
                .into_any_element(),
            );
        }

        // From and Status, counted over everything.
        let (status_counts, source_counts) = posts::counts(&base);
        let sources = [
            (None, "Everything"),
            (Some(Source::Orchestrator), "Orchestrator"),
            (Some(Source::Coordinator), "Coordinators"),
            (Some(Source::Worker), "Workers"),
        ];
        let from = h_flex()
            .gap_1p5()
            .flex_wrap()
            .children(
                sources
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (source, label))| {
                        let label = match source {
                            Some(src) => format!(
                                "{label}  {}",
                                source_counts.get(&src).copied().unwrap_or(0)
                            ),
                            None => label.to_string(),
                        };
                        chip(
                            SharedString::from(format!("live-src-{ix}")),
                            label,
                            f.source == source,
                        )
                        .on_click(set(Rc::new(move |f| f.source = source)))
                    }),
            );
        let status = h_flex()
            .gap_1p5()
            .flex_wrap()
            .child(
                chip(
                    "live-st-all".into(),
                    format!("All  {}", base.len()),
                    f.status.is_none(),
                )
                .on_click(set(Rc::new(|f| f.status = None))),
            )
            .children(StatusFilter::ALL.into_iter().enumerate().map(|(ix, st)| {
                chip(
                    SharedString::from(format!("live-st-{ix}")),
                    format!(
                        "{}  {}",
                        st.label(),
                        status_counts.get(&st).copied().unwrap_or(0)
                    ),
                    f.status == Some(st),
                )
                .on_click(set(Rc::new(move |f| {
                    f.status = (f.status != Some(st)).then_some(st);
                })))
            }));

        // Narrow to: what the posts have.
        let mut coordinators: Vec<(String, String)> = Vec::new();
        let mut quests: Vec<(String, String)> = Vec::new();
        let mut agent_kinds: Vec<(String, String)> = Vec::new();
        for p in &base {
            if let Some(c) = &p.coordinator
                && !coordinators.iter().any(|(id, _)| id == c)
            {
                coordinators.push((c.clone(), c.clone()));
            }
            if let Some(q) = &p.quest
                && !quests.iter().any(|(id, _)| id == q)
                && let Some(quest) = s.quest(q)
            {
                quests.push((q.clone(), quest.title.clone()));
            }
            if let Some(a) = &p.agent
                && !agent_kinds.iter().any(|(id, _)| id == a)
            {
                agent_kinds.push((a.clone(), text::agent_name(a).to_string()));
            }
        }
        let narrow_row = |key: &'static str,
                          label: &'static str,
                          current: Option<String>,
                          options: Vec<(String, String)>,
                          put: fn(&mut PostFilter, Option<String>)| {
            h_flex()
                .gap_2()
                .items_start()
                .child(
                    div()
                        .w(px(76.))
                        .flex_none()
                        .pt(px(3.))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(h_flex().flex_1().min_w_0().gap_1p5().flex_wrap().children(
                    options.into_iter().enumerate().map(|(ix, (id, name))| {
                        let on = current.as_deref() == Some(id.as_str());
                        chip(SharedString::from(format!("live-{key}-{ix}")), name, on)
                            .on_click(set(Rc::new(move |f| put(f, (!on).then(|| id.clone())))))
                    }),
                ))
        };
        let narrow = v_flex()
            .gap_2()
            .when(!coordinators.is_empty(), |el| {
                el.child(narrow_row(
                    "coordinator",
                    "Coordinator",
                    f.coordinator.clone(),
                    coordinators,
                    |f, v| {
                        f.coordinator = v;
                        f.worker = None;
                    },
                ))
            })
            .when(!quests.is_empty(), |el| {
                el.child(narrow_row(
                    "task",
                    "Task",
                    f.quest.clone(),
                    quests,
                    |f, v| f.quest = v,
                ))
            })
            .when(!agent_kinds.is_empty(), |el| {
                el.child(narrow_row(
                    "agent",
                    "Agent",
                    f.agent.clone(),
                    agent_kinds,
                    |f, v| f.agent = v,
                ))
            });

        let any = self.live_filter_count() > 0;
        v_flex()
            .w(px(400.))
            .gap_3()
            .child(
                v_flex()
                    .id("live-filter-body")
                    .max_h(px(520.))
                    .overflow_y_scroll()
                    .gap_3()
                    .child(heading("Agents"))
                    .child(h_flex().gap(px(6.)).flex_wrap().children(agents))
                    .child(heading("From"))
                    .child(from)
                    .child(heading("Status"))
                    .child(status)
                    .child(heading("Narrow to"))
                    .child(narrow),
            )
            .child(
                h_flex()
                    .pt_2()
                    .items_center()
                    .border_t_1()
                    .border_color(theme.input)
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} of {} posts", shown.len(), base.len())),
                    )
                    .child(
                        Button::new("live-filter-clear")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Clear all")
                            .disabled(!any)
                            .cursor_pointer()
                            .on_click(set(Rc::new(|f| {
                                let search = std::mem::take(&mut f.search);
                                *f = PostFilter {
                                    search,
                                    ..PostFilter::default()
                                };
                            }))),
                    ),
            )
    }

    /// The filters that are set, as removable chips in one row above the posts; no row
    /// when nothing is filtered.
    pub(super) fn live_chips(
        &self,
        s: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let f = &self.live.filter;
        let mut chips: Vec<(String, ClearFilter)> = Vec::new();
        if f.orchestrator {
            chips.push(("Orchestrator".into(), |f| f.orchestrator = false));
        }
        if let Some((c, w)) = &f.worker {
            chips.push((format!("Agent: {}", worker_label(c, w)), |f| {
                f.worker = None
            }));
        }
        if let Some(src) = f.source {
            let label = match src {
                Source::Orchestrator => "Orchestrator",
                Source::Coordinator => "Coordinators",
                Source::Worker => "Workers",
            };
            chips.push((format!("From: {label}"), |f| f.source = None));
        }
        if let Some(st) = f.status {
            chips.push((format!("Status: {}", st.label()), |f| f.status = None));
        }
        if let Some(c) = &f.coordinator {
            chips.push((format!("Coordinator: {c}"), |f| f.coordinator = None));
        }
        if let Some(q) = &f.quest {
            let title = s.quest(q).map_or(q.clone(), |q| q.title.clone());
            chips.push((format!("Task: {title}"), |f| f.quest = None));
        }
        if let Some(a) = &f.agent {
            chips.push((format!("Agent: {}", text::agent_name(a)), |f| {
                f.agent = None
            }));
        }
        if chips.is_empty() {
            return None;
        }
        let several = chips.len() > 1;
        Some(
            h_flex()
                .px(px(16.))
                .pt(px(10.))
                .gap_1p5()
                .flex_wrap()
                .items_center()
                .children(chips.into_iter().enumerate().map(|(ix, (label, clear))| {
                    h_flex()
                        .id(SharedString::from(format!("live-chip-{ix}")))
                        .h(px(24.))
                        .pl_2()
                        .pr_1()
                        .gap_1()
                        .items_center()
                        .rounded(px(8.))
                        .bg(theme.secondary)
                        .text_xs()
                        .text_color(theme.foreground)
                        .pressable()
                        .tooltip(tip("Remove this filter"))
                        .child(div().max_w(px(220.)).truncate().child(label))
                        .child(
                            Icon::new(IconName::Close)
                                .xsmall()
                                .text_color(theme.muted_foreground),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            clear(&mut this.live.filter);
                            cx.notify();
                        }))
                }))
                .when(several, |el| {
                    el.child(
                        Button::new("live-chips-clear")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Clear all")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let search = std::mem::take(&mut this.live.filter.search);
                                this.live.filter = PostFilter {
                                    search,
                                    ..PostFilter::default()
                                };
                                cx.notify();
                            })),
                    )
                }),
        )
    }
}

/// Clears one filter (a chip's ×).
pub(super) type ClearFilter = fn(&mut PostFilter);

/// A story: a ring (its status) around an avatar, and a short label.
pub(super) fn story(
    id: impl Into<ElementId>,
    avatar: AnyElement,
    label: &str,
    ring: Option<Hsla>,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_none()
        .w(px(56.))
        .gap_1()
        .items_center()
        .press()
        .child(
            div()
                .size(px(48.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                // Hover: the ring scales to 1.06 about its centre (it is a plain ring, so
                // growing it 6 % is a true scale).
                .hover(|s| s.size(px(48. * 1.06)).m(px(-48. * 0.03)))
                .border_2()
                .border_color(if selected {
                    theme.ring
                } else {
                    theme.ring.opacity(0.)
                })
                .child(
                    div()
                        .size(px(42.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_2()
                        .border_color(ring.unwrap_or(theme.border))
                        .child(avatar),
                ),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(px(10.))
                .truncate()
                .text_color(if selected {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(label.to_string()),
        )
}

pub(super) fn avatar_text(text: &str, theme: &Theme) -> AnyElement {
    div()
        .size(px(34.))
        .rounded_full()
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(theme.foreground)
        .child(text.to_string())
        .into_any_element()
}

/// An agent's pill: its identity dot and name.
pub(super) fn agent_pill(agent: &str, theme: &Theme) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .px_1p5()
        .py(px(1.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .bg(agent_color(agent, theme)),
        )
        .child(text::agent_name(agent).to_string())
}
