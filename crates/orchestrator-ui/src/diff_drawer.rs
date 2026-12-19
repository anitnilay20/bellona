use std::path::PathBuf;

use bellona_components::{IconButton, radius};
use bellona_core::{DiffLineKind, FileDiff, PreMergeGateReport};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    discard_hunk_in_worktree, inspect_diffs_for_worktree, merge_domain_worktree,
    preview_worktree_merge_gate, stage_hunk_in_worktree,
};

use crate::OrchestratorView;

#[derive(Clone, Debug)]
pub struct DiffReviewState {
    pub domain: String,
    pub repo_cwd: PathBuf,
    pub worktree_path: PathBuf,
    pub branch: String,
    pub files: Vec<FileDiff>,
    pub side_by_side: bool,
    pub gate_report: Option<PreMergeGateReport>,
}

impl DiffReviewState {
    pub fn open(domain: String, repo_cwd: PathBuf, worktree_path: PathBuf, branch: String) -> Self {
        let files = inspect_diffs_for_worktree(&worktree_path);
        let gate_report =
            preview_worktree_merge_gate(&repo_cwd, &domain, &worktree_path, &branch, false).ok();
        Self {
            domain,
            repo_cwd,
            worktree_path,
            branch,
            files,
            side_by_side: false,
            gate_report,
        }
    }

    pub fn reload(&mut self, run_coderabbit: bool) {
        self.files = inspect_diffs_for_worktree(&self.worktree_path);
        self.gate_report = preview_worktree_merge_gate(
            &self.repo_cwd,
            &self.domain,
            &self.worktree_path,
            &self.branch,
            run_coderabbit,
        )
        .ok();
    }
}

pub(crate) fn render_diff_review_drawer(
    view: &OrchestratorView,
    cx: &mut Context<OrchestratorView>,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let Some(state) = view.diff_review.clone() else {
        return div().into_any_element();
    };

    let side_by_side = state.side_by_side;
    let total_add: usize = state.files.iter().map(|f| f.additions).sum();
    let total_del: usize = state.files.iter().map(|f| f.deletions).sum();

    let branch_for_merge = state.branch.clone();
    let cwd_for_merge = state.repo_cwd.clone();

    v_flex()
        .w(px(480.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.sidebar)
        .border_l_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .h(px(42.0))
                .px(px(12.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(format!("Diff Review · {}", state.domain)),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(radius::BADGE)
                                .bg(theme.muted)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("+{total_add} -{total_del}")),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .items_center()
                        .child(
                            Button::new("diff-mode-unified")
                                .xsmall()
                                .ghost()
                                .selected(!side_by_side)
                                .label("Unified")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut dr) = this.diff_review {
                                        dr.side_by_side = false;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("diff-mode-sbs")
                                .xsmall()
                                .ghost()
                                .selected(side_by_side)
                                .label("Split")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut dr) = this.diff_review {
                                        dr.side_by_side = true;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            IconButton::new("close-diff-drawer", IconName::Close, "Close Diff Review")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.diff_review = None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(
            // Pre-Merge Gate status & controls (#13)
            v_flex()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(6.0))
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .when_some(state.gate_report.clone(), |bar, report| {
                    let clean_all = report.merge_clean && !report.hook_blocked && report.coderabbit_passed;
                    let summary_text = if !report.merge_clean {
                        format!(
                            "git merge-tree conflict: {}",
                            report.conflicting_files.join(", ")
                        )
                    } else if report.hook_blocked {
                        report
                            .hook_reason
                            .unwrap_or_else(|| "Blocked by PreMerge hook".into())
                    } else if !report.coderabbit_passed {
                        "CodeRabbit gate flagged findings".into()
                    } else {
                        "Pre-Merge Gate clean (git merge-tree + hooks passed)".into()
                    };
                    bar.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if clean_all {
                                theme.success_foreground
                            } else {
                                theme.danger_foreground
                            })
                            .child(summary_text),
                    )
                    .when(!report.coderabbit_findings.is_empty(), |b| {
                        b.child(
                            v_flex().gap(px(2.0)).children(
                                report.coderabbit_findings.into_iter().take(4).map(|line| {
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(line)
                                }),
                            ),
                        )
                    })
                })
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            Button::new("diff-run-cr-gate")
                                .xsmall()
                                .outline()
                                .label("Run CodeRabbit Gate")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut dr) = this.diff_review {
                                        dr.reload(true);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("diff-refresh-btn")
                                .xsmall()
                                .ghost()
                                .label("Refresh")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut dr) = this.diff_review {
                                        dr.reload(false);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("diff-approve-merge")
                                .xsmall()
                                .primary()
                                .label("Approve & Merge")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match merge_domain_worktree(&cwd_for_merge, &branch_for_merge) {
                                        Ok(r) if r.clean => {
                                            this.status_banner = Some((
                                                true,
                                                format!("Merged `{branch_for_merge}` into base branch"),
                                            ));
                                            this.diff_review = None;
                                        }
                                        Ok(r) => {
                                            this.status_banner = Some((
                                                false,
                                                format!(
                                                    "Merge conflict: {}",
                                                    r.conflicting_files.join(", ")
                                                ),
                                            ));
                                        }
                                        Err(e) => {
                                            this.status_banner = Some((false, e));
                                        }
                                    }
                                    this.refresh_snapshot(cx);
                                })),
                        ),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(10.0))
                .gap(px(10.0))
                .when(state.files.is_empty(), |col| {
                    col.child(
                        div()
                            .p(px(16.0))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("No uncommitted changes in this worktree."),
                    )
                })
                .children(state.files.into_iter().enumerate().map(|(f_ix, file)| {
                    let wt_for_file = state.worktree_path.clone();
                    v_flex()
                        .w_full()
                        .rounded(radius::CONTROL)
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .child(
                            h_flex()
                                .px(px(10.0))
                                .py(px(6.0))
                                .justify_between()
                                .items_center()
                                .bg(theme.secondary)
                                .border_b_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(file.path.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("+{} -{}", file.additions, file.deletions)),
                                ),
                        )
                        .children(file.hunks.into_iter().enumerate().map(|(h_ix, hunk)| {
                            let patch_stage = hunk.raw_patch.clone();
                            let patch_discard = hunk.raw_patch.clone();
                            let wt_stage = wt_for_file.clone();
                            let wt_discard = wt_for_file.clone();

                            let body = if side_by_side {
                                let sbs_rows = hunk.side_by_side_rows();
                                v_flex()
                                    .w_full()
                                    .children(sbs_rows.into_iter().map(|r| {
                                        let l_fg = match r.left_kind {
                                            DiffLineKind::Deletion => theme.danger_foreground,
                                            _ => theme.muted_foreground,
                                        };
                                        let r_fg = match r.right_kind {
                                            DiffLineKind::Addition => theme.success_foreground,
                                            _ => theme.foreground,
                                        };
                                        h_flex()
                                            .w_full()
                                            .text_xs()
                                            .child(
                                                div()
                                                    .w_1_2()
                                                    .px(px(6.0))
                                                    .py(px(1.0))
                                                    .border_r_1()
                                                    .border_color(theme.border)
                                                    .text_color(l_fg)
                                                    .truncate()
                                                    .child(format!(
                                                        "{:>3} {}",
                                                        r.left_lineno
                                                            .map(|n| n.to_string())
                                                            .unwrap_or_default(),
                                                        r.left_text
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .w_1_2()
                                                    .px(px(6.0))
                                                    .py(px(1.0))
                                                    .text_color(r_fg)
                                                    .truncate()
                                                    .child(format!(
                                                        "{:>3} {}",
                                                        r.right_lineno
                                                            .map(|n| n.to_string())
                                                            .unwrap_or_default(),
                                                        r.right_text
                                                    )),
                                            )
                                    }))
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .w_full()
                                    .children(hunk.lines.into_iter().map(|line| {
                                        let (prefix, fg) = match line.kind {
                                            DiffLineKind::Addition => ('+', theme.success_foreground),
                                            DiffLineKind::Deletion => ('-', theme.danger_foreground),
                                            DiffLineKind::Context => (' ', theme.muted_foreground),
                                        };
                                        let ln = line
                                            .new_lineno
                                            .or(line.old_lineno)
                                            .map(|n| format!("{n:>3}"))
                                            .unwrap_or_else(|| "   ".into());
                                        div()
                                            .w_full()
                                            .px(px(8.0))
                                            .py(px(1.0))
                                            .text_xs()
                                            .text_color(fg)
                                            .truncate()
                                            .child(format!("{ln} {prefix} {}", line.content))
                                    }))
                                    .into_any_element()
                            };

                            v_flex()
                                .w_full()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(
                                    h_flex()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .justify_between()
                                        .items_center()
                                        .bg(theme.muted)
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(hunk.header),
                                        )
                                        .child(
                                            h_flex()
                                                .gap(px(4.0))
                                                .child(
                                                    Button::new(("stage-hunk", f_ix * 100 + h_ix))
                                                        .xsmall()
                                                        .outline()
                                                        .label("Stage")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            match stage_hunk_in_worktree(
                                                                &wt_stage,
                                                                &patch_stage,
                                                            ) {
                                                                Ok(()) => {
                                                                    this.status_banner = Some((
                                                                        true,
                                                                        "Staged hunk in index".into(),
                                                                    ));
                                                                }
                                                                Err(e) => {
                                                                    this.status_banner =
                                                                        Some((false, e));
                                                                }
                                                            }
                                                            if let Some(ref mut dr) = this.diff_review
                                                            {
                                                                dr.reload(false);
                                                            }
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new(("discard-hunk", f_ix * 100 + h_ix))
                                                        .xsmall()
                                                        .ghost()
                                                        .label("Discard")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            match discard_hunk_in_worktree(
                                                                &wt_discard,
                                                                &patch_discard,
                                                            ) {
                                                                Ok(()) => {
                                                                    this.status_banner = Some((
                                                                        true,
                                                                        "Discarded hunk".into(),
                                                                    ));
                                                                }
                                                                Err(e) => {
                                                                    this.status_banner =
                                                                        Some((false, e));
                                                                }
                                                            }
                                                            if let Some(ref mut dr) = this.diff_review
                                                            {
                                                                dr.reload(false);
                                                            }
                                                            this.refresh_snapshot(cx);
                                                        })),
                                                ),
                                        ),
                                )
                                .child(body)
                        }))
                })),
        )
        .into_any_element()
}
