//! Units & icons (optional): name the three levels and give each a board piece, uploaded
//! or redrawn by an agent. Then Review & launch: a summary, the optional extras, and the
//! only moment anything is written to the repo.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::launch::{self, RealFs};
use onboarding_core::path::tilde;
use onboarding_core::process::{self, RunEnd};
use onboarding_core::{
    Capability, ProjectStep, ScanSource, ScanState, UnitIcon, UnitTier, identity, svg,
};

use super::routing::caps_of;
use super::{Msg, RestyleEvent, Screen, SetupView, scroll_body};
use crate::components::{
    Activity, ActivityPanel, ActivityState, BoardPiece, BoardPreview, Monogram, Piece,
    agent_identity, piece_image,
};
use crate::host::SetupEvent;
use crate::style::{R_CARD, bad, mono, note, ok};

const RESTYLE_TIMEOUT: Duration = Duration::from_secs(60);

fn role(tier: UnitTier) -> &'static str {
    match tier {
        UnitTier::Orchestrator => "Root unit · one per project · talks to you",
        UnitTier::Coordinator => "Domain unit · one per Domain · plans and dispatches",
        UnitTier::Worker => "Task unit · one per task · writes code in a worktree",
    }
}

impl SetupView {
    /// Agents that can redraw an icon: allowed, verified, able to run Workers.
    fn restyle_agents(&self) -> Vec<(String, String)> {
        self.allowed_specs()
            .into_iter()
            .filter(|a| a.verification.is_ok() && caps_of(a).has(Capability::RunWorkers))
            .map(|a| (a.id.clone(), a.display_name.clone()))
            .collect()
    }

    /// Where restyled icons wait until Launch (never in the repo before then).
    fn icon_scratch(&self) -> PathBuf {
        let key = self
            .draft
            .as_ref()
            .map(|d| {
                d.key
                    .path
                    .to_string_lossy()
                    .bytes()
                    .fold(0xcbf29ce484222325u64, |h, b| {
                        (h ^ b as u64).wrapping_mul(0x100000001b3)
                    })
            })
            .unwrap_or_default();
        self.host
            .config_dir()
            .join("onboarding")
            .join("icons")
            .join(format!("{key:016x}"))
    }

    fn upload_icon(&mut self, tier: UnitTier, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use this SVG".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else {
                return;
            };
            let Some(path) = picked.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.set_icon(tier, path, cx));
        })
        .detach();
    }

    fn set_icon(&mut self, tier: UnitTier, path: PathBuf, cx: &mut Context<Self>) {
        match svg::read_checked(&path) {
            Ok(_) => {
                self.unit_errors.remove(&tier);
                self.restyle_errors.remove(&tier);
                self.edit_draft(cx, |d| {
                    if let Some(u) = d.units.iter_mut().find(|u| u.tier == tier) {
                        u.icon = UnitIcon::Uploaded { path: path.clone() };
                    }
                });
            }
            Err(e) => {
                self.unit_errors.insert(tier, e);
                cx.notify();
            }
        }
    }

    fn original_of(&self, tier: UnitTier) -> Option<PathBuf> {
        let u = self.draft.as_ref()?.units.iter().find(|u| u.tier == tier)?;
        match &u.icon {
            UnitIcon::Default => None,
            UnitIcon::Uploaded { path } => Some(path.clone()),
            UnitIcon::Restyled { original, .. } => Some(original.clone()),
        }
    }

    fn restyle(&mut self, tier: UnitTier, cx: &mut Context<Self>) {
        let agents = self.restyle_agents();
        let agent_id = self
            .restyle_agent
            .clone()
            .filter(|id| agents.iter().any(|(a, _)| a == id))
            .or_else(|| agents.first().map(|(a, _)| a.clone()));
        let (Some(spec), Some(original), Some(d)) = (
            agent_id.and_then(|id| self.agent(&id).cloned()),
            self.original_of(tier),
            self.draft.clone(),
        ) else {
            return;
        };
        let Ok(svg_text) = svg::read_checked(&original) else {
            return;
        };
        let name = d
            .units
            .iter()
            .find(|u| u.tier == tier)
            .map(|u| u.name.clone())
            .unwrap_or_default();
        let prompt = svg::restyle_prompt(&name, &svg_text);
        let scratch = self.icon_scratch();
        let Some(cmd) =
            self.host
                .agent_command(&spec, &prompt, &scratch_or_root(&scratch, &d.key.path))
        else {
            self.restyle_errors.insert(
                tier,
                format!("{} can't be run from here.", spec.display_name),
            );
            cx.notify();
            return;
        };
        self.restyle_errors.remove(&tier);
        self.restyle_agent = Some(spec.id.clone());
        let file = original
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        self.restyle.insert(
            tier,
            Activity::new(
                spec.display_name.clone(),
                agent_identity(&spec),
                format!("restyling {file}"),
            )
            .phases(["read SVG", "redraw", "validate"]),
        );
        let by = spec.id.clone();
        self.restyle_by.insert(tier, by);
        let out_path = scratch.join(format!("{}.restyled.svg", tier.file_stem()));
        let cancel = self.start_job(
            move |emit, cancel| {
                let result = (|| {
                    let out = process::run(cmd, RESTYLE_TIMEOUT, cancel, |line| {
                        emit(Msg::Restyle {
                            tier,
                            event: RestyleEvent::Line(line.to_string()),
                        });
                    })
                    .map_err(|e| format!("Couldn't start the agent: {e}"))?;
                    match out.end {
                        RunEnd::Cancelled => return Err("Cancelled.".to_string()),
                        RunEnd::TimedOut => {
                            return Err(format!("No SVG within {} s.", RESTYLE_TIMEOUT.as_secs()));
                        }
                        _ => {}
                    }
                    let svg = svg::extract(&out.stdout).ok_or("the agent returned no SVG")?;
                    svg::validate(&svg)?;
                    std::fs::create_dir_all(out_path.parent().unwrap_or(Path::new(".")))
                        .map_err(|e| e.to_string())?;
                    std::fs::write(&out_path, svg).map_err(|e| e.to_string())?;
                    Ok(out_path.to_string_lossy().to_string())
                })();
                emit(Msg::Restyle {
                    tier,
                    event: RestyleEvent::Done(result),
                });
            },
            cx,
        );
        self.restyle_cancel.insert(tier, cancel);
        cx.notify();
    }

    pub(super) fn on_restyle(&mut self, tier: UnitTier, e: RestyleEvent, cx: &mut Context<Self>) {
        match e {
            RestyleEvent::Line(l) => {
                if let Some(a) = self.restyle.get_mut(&tier) {
                    a.push_line(l);
                    a.set_phase(1);
                }
            }
            RestyleEvent::Done(Ok(path)) => {
                self.restyle.remove(&tier);
                self.restyle_cancel.remove(&tier);
                let by = self.restyle_by.remove(&tier).unwrap_or_default();
                let restyled = PathBuf::from(path);
                self.edit_draft(cx, |d| {
                    if let Some(u) = d.units.iter_mut().find(|u| u.tier == tier) {
                        let original = match &u.icon {
                            UnitIcon::Uploaded { path } => path.clone(),
                            UnitIcon::Restyled { original, .. } => original.clone(),
                            UnitIcon::Default => return,
                        };
                        u.icon = UnitIcon::Restyled {
                            original,
                            restyled: restyled.clone(),
                            by: by.clone(),
                            use_original: false,
                        };
                    }
                });
            }
            RestyleEvent::Done(Err(e)) => {
                if let Some(a) = self.restyle.get_mut(&tier) {
                    a.state = ActivityState::Failed(e.clone());
                }
                self.restyle.remove(&tier);
                self.restyle_cancel.remove(&tier);
                let agent = self
                    .restyle_agent
                    .as_deref()
                    .and_then(|id| self.agent(id))
                    .map(|a| a.display_name.clone())
                    .unwrap_or_else(|| "The agent".into());
                self.restyle_errors.insert(
                    tier,
                    format!("Restyle didn't finish ({agent}: {e}). Your original is still in use."),
                );
            }
        }
        cx.notify();
    }

    /// A ready-made set of names for the three levels, one click each. Captain · Mate ·
    /// Bot comes first: the names Bellona uses for them itself.
    fn name_sets(&self, d: &onboarding_core::ProjectDraft, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let current: Vec<&str> = UnitTier::ALL
            .iter()
            .map(|t| {
                d.units
                    .iter()
                    .find(|u| u.tier == *t)
                    .map_or("", |u| u.name.as_str())
            })
            .collect();
        let chips = orchestrator_core::agent::NAME_SETS
            .iter()
            .enumerate()
            .map(|(i, set)| {
                let names = set.names;
                let picked = current == names;
                Button::new(("name-set", i))
                    .sm()
                    .when(picked, |b| b.strong())
                    .label(names.join(" · "))
                    .tooltip(set.theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_names(names, window, cx);
                    }))
            });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_sm()
            .child("Names")
            .children(chips)
            .child(note("· or type your own below", &theme))
            .into_any_element()
    }

    /// Names the three levels from a set, in the draft and in their fields.
    fn use_names(&mut self, names: [&'static str; 3], window: &mut Window, cx: &mut Context<Self>) {
        let name_of = |tier: UnitTier| {
            let i = UnitTier::ALL.iter().position(|t| *t == tier).unwrap_or(0);
            names[i]
        };
        self.edit_draft(cx, |d| {
            for u in d.units.iter_mut() {
                u.name = name_of(u.tier).to_string();
            }
        });
        let tiers: Vec<UnitTier> = self
            .draft
            .as_ref()
            .map(|d| d.units.iter().map(|u| u.tier).collect())
            .unwrap_or_default();
        for (input, tier) in self.unit_inputs.clone().into_iter().zip(tiers) {
            input.update(cx, |st, cx| st.set_value(name_of(tier), window, cx));
        }
        cx.notify();
    }

    fn piece_for(&self, tier: UnitTier, fallback: u32) -> BoardPiece {
        let Some(u) = self
            .draft
            .as_ref()
            .and_then(|d| d.units.iter().find(|u| u.tier == tier))
        else {
            return BoardPiece::Builtin(fallback);
        };
        match &u.icon {
            UnitIcon::Default => BoardPiece::Builtin(fallback),
            UnitIcon::Uploaded { path } => BoardPiece::File(path.clone()),
            UnitIcon::Restyled {
                original,
                restyled,
                use_original,
                ..
            } => BoardPiece::File(if *use_original {
                original.clone()
            } else {
                restyled.clone()
            }),
        }
    }

    pub(super) fn render_units(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(d) = self.draft.clone() else {
            return div().into_any_element();
        };
        let names_row = self.name_sets(&d, cx);
        let agents = self.restyle_agents();
        let agent_name = self
            .restyle_agent
            .clone()
            .filter(|id| agents.iter().any(|(a, _)| a == id))
            .or_else(|| agents.first().map(|(a, _)| a.clone()))
            .and_then(|id| self.agent(&id).map(|a| a.display_name.clone()));
        let view = cx.entity().downgrade();
        let picker = match agent_name.clone() {
            Some(name) => Button::new("restyle-agent")
                .sm()
                .label(format!("{name} ▾"))
                .cursor_pointer()
                .dropdown_menu(move |mut menu, _, _| {
                    for (id, n) in &agents {
                        let id = id.clone();
                        let view = view.clone();
                        menu =
                            menu.item(PopupMenuItem::new(n.clone()).on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.restyle_agent = Some(id.clone());
                                    cx.notify();
                                });
                            }));
                    }
                    menu
                })
                .into_any_element(),
            None => note("no allowed agent can restyle", &theme).into_any_element(),
        };
        let cards =
            d.units.iter().enumerate().map(|(i, u)| {
                let tier = u.tier;
                let (file, uploaded, restyled, use_original) = match &u.icon {
                    UnitIcon::Default => ("default piece".to_string(), false, false, false),
                    UnitIcon::Uploaded { path } => (tilde(path), true, false, false),
                    UnitIcon::Restyled {
                        restyled,
                        use_original,
                        ..
                    } => (tilde(restyled), true, true, *use_original),
                };
                let activity = self.restyle.get(&tier).cloned();
                let probing = activity.is_some();
                let input = self.unit_inputs.get(i).cloned();
                let piece = self.piece_for(
                    tier,
                    if tier == UnitTier::Coordinator {
                        identity::domain_color(0)
                    } else {
                        identity::color(0)
                    },
                );
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded(px(R_CARD))
                    .bg(theme.muted)
                    .border_1()
                    .border_color(if restyled && !use_original {
                        theme.foreground
                    } else {
                        theme.border
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(56.))
                                    .flex_none()
                                    .rounded(px(12.))
                                    .bg(theme.background)
                                    .border_1()
                                    .when(!uploaded, |el| el.border_dashed())
                                    .border_color(theme.border)
                                    .p_1()
                                    .child(piece_image(
                                        match tier {
                                            UnitTier::Orchestrator => Piece::Orchestrator,
                                            UnitTier::Coordinator => Piece::Coordinator,
                                            UnitTier::Worker => Piece::Worker,
                                        },
                                        &piece,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(note(role(tier), &theme))
                                    .when_some(input, |el, input| {
                                        el.child(Input::new(&input).field_sm().small())
                                    })
                                    .child(
                                        mono(file, &theme)
                                            .text_color(theme.muted_foreground)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        Button::new(SharedString::from(format!("unit-upload-{i}")))
                                            .sm()
                                            .label(if uploaded {
                                                "Replace .svg"
                                            } else {
                                                "Upload .svg"
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.upload_icon(tier, window, cx)
                                            })),
                                    )
                                    .when(
                                        uploaded && !probing && !restyled && agent_name.is_some(),
                                        |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "unit-restyle-{i}"
                                                )))
                                                .sm()
                                                .quiet()
                                                .ghost()
                                                .label("Restyle")
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.restyle(tier, cx)
                                                })),
                                            )
                                        },
                                    )
                                    .when(restyled, |el| {
                                        el.child(
                                            Button::new(SharedString::from(format!(
                                                "unit-original-{i}"
                                            )))
                                            .sm()
                                            .quiet()
                                            .ghost()
                                            .label(if use_original {
                                                "Use restyled"
                                            } else {
                                                "Use original"
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.edit_draft(cx, |d| {
                                                    if let Some(UnitIcon::Restyled {
                                                        use_original,
                                                        ..
                                                    }) = d
                                                        .units
                                                        .iter_mut()
                                                        .find(|u| u.tier == tier)
                                                        .map(|u| &mut u.icon)
                                                    {
                                                        *use_original = !*use_original;
                                                    }
                                                })
                                            })),
                                        )
                                    }),
                            ),
                    )
                    .when(restyled && !use_original, |el| {
                        el.child(div().text_xs().text_color(ok(&theme)).child("Restyled ✓"))
                    })
                    .when_some(activity, |el, a| {
                        let view = cx.entity().downgrade();
                        el.child(
                            ActivityPanel::new(SharedString::from(format!("restyle-{i}")), a)
                                .on_cancel(move |_, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if let Some(c) = this.restyle_cancel.get(&tier) {
                                            c.cancel();
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                    .when_some(self.restyle_errors.get(&tier).cloned(), |el, e| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().text_xs().text_color(bad(&theme)).child(e))
                                .child(
                                    Button::new(SharedString::from(format!("unit-retry-{i}")))
                                        .sm()
                                        .label("Try again")
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.restyle(tier, cx)
                                        })),
                                ),
                        )
                    })
                    .when_some(self.unit_errors.get(&tier).cloned(), |el, e| {
                        el.child(div().text_xs().text_color(bad(&theme)).child(e))
                    })
            });
        let restyled_n = d
            .units
            .iter()
            .filter(|u| matches!(u.icon, UnitIcon::Restyled { .. }))
            .count();
        let any_uploaded = d.units.iter().any(|u| !matches!(u.icon, UnitIcon::Default));
        let status = if restyled_n > 0 {
            format!("Restyled {restyled_n} of 3 pieces ✓")
        } else if any_uploaded {
            "Your SVGs are in use as uploaded.".into()
        } else {
            "Using the default pieces. Upload an SVG per level to change them.".into()
        };
        let orch = d.units[0].name.clone();
        let coord = d.units[1].name.clone();
        let worker = d.units[2].name.clone();
        let coordinators: Vec<(String, BoardPiece)> = d
            .domains
            .iter()
            .map(|dom| {
                let piece = match self.piece_for(UnitTier::Coordinator, 0) {
                    BoardPiece::Builtin(_) => {
                        BoardPiece::Builtin(identity::domain_color(dom.colour_slot))
                    }
                    other => other,
                };
                (dom.name.clone(), piece)
            })
            .collect();
        let uploaded_tiers: Vec<UnitTier> = d
            .units
            .iter()
            .filter(|u| matches!(u.icon, UnitIcon::Uploaded { .. }))
            .map(|u| u.tier)
            .collect();
        let left = scroll_body("units-body")
            .child(crate::style::heading(
                "Units & icons",
                "Name the three levels and give each a piece for the board. Drop an SVG, or let an agent redraw yours as a flat 2.5D piece in Bellona's style. Optional; skip to keep the defaults.",
                &theme,
            ))
            .child(names_row)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child("Restyle with")
                    .child(picker)
                    .child(note("· any allowed agent that can run workers · your original SVG is kept", &theme))
                    .child(div().flex_1())
                    .when(!uploaded_tiers.is_empty() && agent_name.is_some(), |el| {
                        el.child(
                            Button::new("restyle-all").sm()
                                .label("Restyle all")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    for t in &uploaded_tiers {
                                        this.restyle(*t, cx);
                                    }
                                })),
                        )
                    }),
            )
            .child(div().flex().flex_col().gap_3().children(cards))
            .child(note(
                "What Restyle does: sends only the SVG and a short style brief to the agent you picked; it returns a new SVG that Bellona checks (no scripts, no external images) and shows here. Originals and restyled files are both saved under .bellona/icons/ at launch, so you can switch back any time.",
                &theme,
            ))
            .child(note(status, &theme));
        let right = div()
            .w(px(340.))
            .flex_none()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .border_l_1()
            .border_color(theme.border)
            .child(note(
                format!(
                    "Live preview · {orch} · {} {coord}s · Workers shown as they would run",
                    d.domains.len()
                ),
                &theme,
            ))
            .child(
                BoardPreview::new(
                    "units-board",
                    (
                        orch.clone(),
                        self.piece_for(UnitTier::Orchestrator, identity::color(0)),
                    ),
                )
                .coordinators(coordinators)
                .workers(self.piece_for(UnitTier::Worker, 0xa8a29e), 3)
                .height(300.)
                .caption(format!("{orch} / {coord} / {worker}")),
            );
        let note_text = if restyled_n == 3 {
            "All three pieces restyled · originals kept".to_string()
        } else {
            "Optional · the defaults already match the Command Center".into()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(left).child(right))
            .child(self.footer(
                note_text,
                Some((
                    "Skip · keep defaults".into(),
                    std::rc::Rc::new(
                        |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.show(Screen::Project(ProjectStep::Review), window, cx)
                        },
                    ),
                )),
                ("Continue to Review".into(), true),
                true,
                cx,
            ))
            .into_any_element()
    }

    // ---------------------------------------------------------------- review

    fn summary_card(
        &self,
        title: &str,
        step: ProjectStep,
        lines: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        crate::style::card(&theme)
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.to_string()),
                    )
                    .child(
                        Button::new(SharedString::from(format!("edit-{}", step.index())))
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Edit")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show(Screen::Project(step), window, cx)
                            })),
                    ),
            )
            .children(lines)
    }

    pub(super) fn render_review(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(d) = self.draft.clone() else {
            return div().into_any_element();
        };
        let line = |t: String| note(t, &theme).into_any_element();
        let folder = d.folder.clone().unwrap_or_default();
        let folder_line = format!(
            "{}{}{}",
            tilde(&d.key.path),
            folder
                .branch
                .as_ref()
                .map(|b| format!(" · {b}"))
                .unwrap_or_default(),
            if folder.stack_hints.is_empty() {
                String::new()
            } else {
                format!(" · {}", folder.stack_hints.join(", "))
            }
        );
        let scan_line = match &d.scan {
            ScanState::Done {
                source: ScanSource::Ai,
            } => {
                let by = self
                    .scan_agent
                    .as_deref()
                    .and_then(|id| self.agent(id))
                    .map(|a| a.display_name.clone())
                    .unwrap_or_default();
                format!(
                    "AI scan by {by}{}",
                    if d.domains_edited {
                        " · edited by you"
                    } else {
                        ""
                    }
                )
            }
            ScanState::FellBack { .. } => "Manifest scan (the AI scan failed)".into(),
            _ => format!(
                "Manifest scan{}",
                if d.domains_edited {
                    " · edited by you"
                } else {
                    ""
                }
            ),
        };
        let domains = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(d.domains.iter().map(|dom| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .rounded(px(6.))
                    .bg(theme.popover)
                    .text_xs()
                    .child(
                        div()
                            .size(px(8.))
                            .rounded(px(2.))
                            .bg(crate::style::hex(identity::domain_color(dom.colour_slot))),
                    )
                    .child(dom.name.clone())
            }));
        let default = d
            .default_agent
            .as_deref()
            .and_then(|id| self.agent(id))
            .cloned();
        let skipped: Vec<String> = self
            .allowed_specs()
            .iter()
            .filter(|a| !a.verification.is_ok())
            .map(|a| a.display_name.clone())
            .collect();
        let s = &d.safety;
        let overrides: Vec<String> = d
            .domains
            .iter()
            .filter_map(|dom| {
                dom.autonomy_override
                    .map(|a| format!("{} {}", dom.name, a.label().to_lowercase()))
            })
            .collect();
        let restyled = d
            .units
            .iter()
            .filter(|u| matches!(u.icon, UnitIcon::Restyled { .. }))
            .count();
        let uploaded = d
            .units
            .iter()
            .filter(|u| !matches!(u.icon, UnitIcon::Default))
            .count();
        let ticked = d.import.files.iter().filter(|f| f.ticked).count();
        let imports = d
            .import
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let on = f.ticked;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(
                        Checkbox::new(SharedString::from(format!("import-{i}")))
                            .checked(on)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                let v = *v;
                                this.edit_draft(cx, |d| {
                                    if let Some(f) = d.import.files.get_mut(i) {
                                        f.ticked = v;
                                    }
                                })
                            })),
                    )
                    .child(mono(f.path.display().to_string(), &theme))
                    .child(note(format!("→ {}", f.what), &theme))
            })
            .collect::<Vec<_>>();
        let body = scroll_body("review-body")
            .child(crate::style::heading(
                "Review & launch",
                format!("Everything below can be changed later in Settings › Projects › {}. The extras are optional and never block launch.", d.name),
                &theme,
            ))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_3()
                    .child(self.summary_card("Folder", ProjectStep::Folder, vec![
                        div().text_sm().font_weight(FontWeight::SEMIBOLD).child(d.name.clone()).into_any_element(),
                        line(folder_line),
                    ], cx))
                    .child(self.summary_card(&format!("Domains · {} Coordinators", d.domains.len()), ProjectStep::Domains, vec![
                        domains.into_any_element(),
                        line(scan_line),
                    ], cx))
                    .child(self.summary_card("Agents & routing", ProjectStep::Routing, vec![
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_sm()
                            .when_some(default.clone(), |el, a| el.child(Monogram::agent(&a).size(18.)).child(format!("{} default", a.display_name)))
                            .when(default.is_none(), |el| el.child("No default agent"))
                            .child(note(format!("· {} allowed", d.allowed_agents.len()), &theme))
                            .into_any_element(),
                        line(format!(
                            "{} rules{}",
                            d.rules.len(),
                            if skipped.is_empty() { String::new() } else { format!(" · {} allowed, skipped until verified", skipped.join(", ")) }
                        )),
                    ], cx))
                    .child(self.summary_card("Safety & budget", ProjectStep::Safety, vec![
                        div().text_sm().child(format!(
                            "{} · {} · {} Workers each",
                            s.autonomy.label(),
                            s.daily_cap_usd.map(|c| format!("${c}/day")).unwrap_or_else(|| "no cap".into()),
                            s.max_workers
                        )).into_any_element(),
                        line(format!(
                            "{} · {} protected paths{}{}",
                            match s.sandbox { Some(true) => "Sandbox on", Some(false) => "Sandbox off", None => "No sandbox on this OS" },
                            s.protected_paths.len(),
                            s.review_agent.as_deref().and_then(|id| self.agent(id)).map(|a| format!(" · review by {}", a.display_name)).unwrap_or_default(),
                            if overrides.is_empty() { String::new() } else { format!(" · {}", overrides.join(", ")) }
                        )),
                    ], cx))
                    .child(self.summary_card("Units & icons", ProjectStep::Units, vec![
                        div().text_sm().child(format!("{} / {} / {}", d.units[0].name, d.units[1].name, d.units[2].name)).into_any_element(),
                        line(if restyled > 0 {
                            format!("{restyled} pieces restyled · originals kept in .bellona/icons/")
                        } else if uploaded > 0 {
                            format!("{uploaded} custom pieces · saved in .bellona/icons/")
                        } else {
                            "Default pieces".into()
                        }),
                    ], cx)),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .text_sm()
                    .child(bellona_components::hint_label(
                        "units-extras-hint",
                        div().font_weight(FontWeight::SEMIBOLD).child("Optional extras"),
                        "step 3, folded in here; each one can be done later from Settings",
                        cx,
                    )),
            )
            .child(
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded(px(R_CARD))
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child("Import existing agent config"))
                            .child(note(
                                if d.import.files.is_empty() { "nothing found".to_string() } else { format!("{} files found · {ticked} ticked", d.import.files.len()) },
                                &theme,
                            )),
                    )
                    .child(note(
                        "Copied into .bellona/ as the project brief and rules; the originals are left alone. MCP config is copied for review in Settings › Tools, never turned on by itself.",
                        &theme,
                    ))
                    .children(imports),
            )
            .child(
                div()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(R_CARD))
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("MCP servers & skills per level"))
                            .child(note("Attach MCP servers and skill folders to the Orchestrator, Coordinators or Workers. Easier once the project exists: Settings › Tools.", &theme)),
                    )
                    .child(note("Set up later in Tools", &theme)),
            )
            .child(
                div()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(R_CARD))
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Token compression"))
                            .child(note("Compresses tool output before it goes back to the agent. On by default; turn it off if an agent misreads logs.", &theme)),
                    )
                    .child(
                        Switch::new("review-compression")
                            .checked(d.compression)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                let on = *on;
                                this.edit_draft(cx, |d| d.compression = on)
                            })),
                    ),
            )
            .child(note(
                format!("Then the Command Center opens with {} selected and the composer focused. Try \u{201c}Explain how this repo is organized\u{201d}, or paste a ticket.", d.name),
                &theme,
            ))
            .when_some(self.launch_error.clone(), |el, e| el.child(div().text_sm().text_color(bad(&theme)).child(e)));
        let ready = !d.domains.is_empty();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(self.footer(
                "Launch writes .bellona/project.json and your personal settings. Nothing has been written so far.",
                Some((
                    "Save and finish later".into(),
                    std::rc::Rc::new(|this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        if let Some(d) = this.draft.as_ref() {
                            let now = this.host.now();
                            let _ = this.drafts.save(d, now);
                        }
                        cx.emit(SetupEvent::Quit);
                    }),
                )),
                ("Launch project".into(), ready),
                true,
                cx,
            ))
            .into_any_element()
    }

    /// Writes the project (the only write to the repo), registers it, and opens the
    /// Command Center for the first task.
    pub(crate) fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.draft.clone() else {
            return;
        };
        let json = self.host.project_json(&d, &self.agents);
        let files = match launch::files(&d, json) {
            Ok(f) => f,
            Err(e) => {
                self.launch_error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let report = launch::write(&d.key.path, &files, &RealFs);
        if let Some((path, e)) = report.failed {
            self.launch_error = Some(format!(
                "Couldn't write {}: {e}. Nothing after it was written.",
                path.display()
            ));
            cx.notify();
            return;
        }
        if let Err(e) = self.host.register_project(&d, cx) {
            self.launch_error = Some(format!(
                "The files are written, but saving the project failed: {e}"
            ));
            cx.notify();
            return;
        }
        let _ = self.drafts.remove(&d);
        let _ = std::fs::remove_dir_all(self.icon_scratch());
        self.draft = None;
        self.launch_error = None;
        self.domain_inputs.clear();
        self.unit_inputs.clear();
        self.safety_prepared = false;
        self.activity = None;
        self.manifest_note = None;
        cx.emit(SetupEvent::ProjectsChanged);
        cx.emit(SetupEvent::OpenCommandCenter {
            path: d.key.path.clone(),
            first_task: true,
        });
        self.screen = Screen::Welcome;
        let _ = window;
        cx.notify();
    }
}

fn scratch_or_root(scratch: &Path, root: &Path) -> PathBuf {
    if std::fs::create_dir_all(scratch).is_ok() {
        scratch.to_path_buf()
    } else {
        root.to_path_buf()
    }
}

#[cfg(test)]
mod name_tests {
    use onboarding_core::UnitTier;

    #[test]
    fn new_projects_start_with_bellonas_own_names() {
        let defaults = UnitTier::ALL.map(|t| t.default_name());
        assert_eq!(defaults, orchestrator_core::agent::NAME_SETS[0].names);
    }
}
