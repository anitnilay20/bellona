//! Toasts, notices, level-ups and the morning recap: what the Command Center tells
//! the user without being asked.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    /// Shows the digest for what happened after `since`.
    pub fn show_digest(&mut self, since: UnixSecs, cx: &mut Context<Self>) {
        self.digest_since = Some(since);
        cx.notify();
    }

    /// Shows `text` at the bottom left of the content area for a few seconds.
    pub fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast_for(text, false, TOAST_SECS, cx);
    }

    /// The toast after an answer, snooze or delegation: 5 s with Undo.
    pub(super) fn show_undo_toast(
        &mut self,
        text: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.toast_for(text, true, UNDO_SECS, cx);
    }

    pub(super) fn toast_for(
        &mut self,
        text: impl Into<SharedString>,
        undo: bool,
        secs: u64,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some(text.into());
        self.toast_leaving = false;
        self.toast_undo = undo;
        self.toast_action = None;
        self.toast_epoch += 1;
        let epoch = self.toast_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(secs))
                .await;
            // It leaves the way it came: sinks 14 px and fades over `t-base`.
            let leave = this
                .update(cx, |this, cx| {
                    let leave =
                        this.toast_epoch == epoch && bellona_components::motion::allowed(cx);
                    if leave {
                        this.toast_leaving = true;
                        cx.notify();
                    }
                    leave
                })
                .unwrap_or(false);
            if leave {
                cx.background_executor()
                    .timer(bellona_components::motion::T_BASE)
                    .await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.toast_epoch == epoch {
                    this.toast_leaving = false;
                    this.toast = None;
                    this.toast_undo = false;
                    this.toast_action = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A notification toast with one action.
    pub(super) fn show_notice_toast(
        &mut self,
        text: impl Into<SharedString>,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        self.toast_for(text, false, TOAST_SECS + 2, cx);
        self.toast_action = Some(action);
    }

    /// Tells the user what's new since the last check: one toast, one grouped system
    /// notification, and a single reminder for items waiting past the threshold. The first
    /// check only records what's there.
    pub(super) fn check_notices(&mut self, s: &Snapshot, now: UnixSecs, cx: &mut Context<Self>) {
        let settings = OrchestratorSettings::get(cx).clone();
        let Some(seen) = self.seen.as_mut() else {
            self.seen = Some(Seen::new(s, now));
            self.morning_recap(s, now, &settings, cx);
            return;
        };
        let remind = Some(settings.reminder_threshold_min.max(1) as i64 * 60);
        let notices = seen.update(s, now, remind);
        let (xp, level_up) = self.check_levels(s, now, &settings, cx);
        if notices.is_empty() {
            return;
        }
        // Sound: off at Off; otherwise the user's choice. One cue per batch.
        if settings.sound && settings.gamification != Gamification::Off {
            if !notices.needs.is_empty() {
                crate::sound::play(crate::sound::Cue::Chime);
            } else if !notices.merged.is_empty() {
                crate::sound::play(crate::sound::Cue::Merged);
            }
        }
        if !notices.reminders.is_empty() {
            let events: Vec<_> = notices
                .reminders
                .iter()
                .map(|id| orchestrator_core::runtime::Event::NeedReminded {
                    need: id.clone(),
                    at: now,
                })
                .collect();
            // The snapshot is borrowed while drawing.
            cx.defer(move |cx| crate::store::apply(events, cx));
        }
        if settings.system_notifications
            && let Some((title, body)) = notices.banner(s)
        {
            cx.emit(CommandCenterEvent::Notify { title, body });
        }
        if let Some(toast) = notices.toast(s) {
            let only_merged = notices.needs.is_empty()
                && notices.reminders.is_empty()
                && notices.failed.is_empty();
            let mut text = toast.text;
            if let Some(xp) = xp.filter(|_| only_merged) {
                text = format!("{text} · {xp}");
            }
            if let Some(up) = level_up.filter(|_| only_merged) {
                text = format!("{text} · {up}");
            }
            if only_merged && settings.sound && settings.gamification != Gamification::Off {
                text = format!("{text} · ♪ merged chime");
            }
            self.show_notice_toast(text, toast.action, cx);
        }
    }

    /// Credits merged quests, shows coordinators' levels, and raises at most one level-up
    /// item a day (spec §8, R16). Returns, when levels are shown, the XP just earned
    /// (`billing +40 XP`) and who just levelled up (`docs reached Lv 2`).
    pub(super) fn check_levels(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        settings: &OrchestratorSettings,
        cx: &mut Context<Self>,
    ) -> (Option<String>, Option<String>) {
        use orchestrator_core::levels;
        use orchestrator_core::runtime::Event;
        const DAY: i64 = 86_400;
        let show = Gates::get(cx).levels;
        let mut progress = settings.levels.clone();
        // The first run starts the count: history earns nothing.
        if progress.credited.is_empty() && progress.xp.is_empty() {
            progress.skip_merged(s);
        }
        let credits = progress.credit(s);
        let earned = match credits.as_slice() {
            [] => None,
            [c] => Some(format!("{} +{} XP", c.coordinator, c.xp)),
            [first, ..] if credits.iter().all(|c| c.xp == first.xp) => Some(format!(
                "+{} XP to {}",
                first.xp,
                credits
                    .iter()
                    .map(|c| c.coordinator.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            _ => Some(format!("+{} XP", credits.iter().map(|c| c.xp).sum::<u32>())),
        };
        let ups = progress.level_ups(s, now);
        progress.prune_held(now - DAY);
        let reached = ups
            .iter()
            .map(|u| format!("{} reached Lv {}", u.coordinator, u.level))
            .collect::<Vec<_>>();
        let mut events = Vec::new();
        // Off and Light hide levels: their level-ups pass without an item or a recap line.
        if show {
            if !ups.is_empty() {
                let today = (now + recap::utc_offset()).div_euclid(DAY);
                progress.route(s, ups, today);
            }
            // Today's offer, raised now or again after a restart, until it's answered.
            if let Some(need) = progress.pending_need(s) {
                events.push(Event::NeedRaised(Box::new(need)));
            }
        }
        for c in &s.coordinators {
            let Some(xp) = progress.xp.get(&c.id) else {
                continue;
            };
            let (level, pct) = levels::level_for(*xp);
            if (level, pct) != (c.level, c.xp_pct) {
                let mut c = c.clone();
                (c.level, c.xp_pct) = (level, pct);
                events.push(Event::CoordinatorUpdated(Box::new(c)));
            }
        }
        if !events.is_empty() {
            // The snapshot is borrowed while drawing.
            cx.defer(move |cx| crate::store::apply(events, cx));
        }
        if progress != settings.levels {
            cx.defer(move |cx| update_settings(cx, |s| s.levels = progress));
        }
        if show {
            (earned, (!reached.is_empty()).then(|| reached.join(", ")))
        } else {
            (None, None)
        }
    }

    /// Once a day, from 6 am, a notification with yesterday's recap.
    pub(super) fn morning_recap(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        settings: &OrchestratorSettings,
        cx: &mut Context<Self>,
    ) {
        const DAY: i64 = 86_400;
        let local = now + recap::utc_offset();
        let today = local.div_euclid(DAY);
        if settings.last_recap_day >= today || local.rem_euclid(DAY) < 6 * 3600 {
            return;
        }
        // The first day only starts the count.
        if settings.last_recap_day > 0 && settings.system_notifications {
            let r = orchestrator_core::recap::recap(s, now - DAY, recap::utc_offset());
            let open = r.still_open.len();
            cx.emit(CommandCenterEvent::Notify {
                title: format!("Yesterday: {}", r.headline(false).to_lowercase()),
                body: format!(
                    "{} · {open} still open · open the Daily recap for more",
                    r.stats
                        .last()
                        .map_or(String::new(), |(label, value)| format!("{label} {value}"))
                ),
            });
        }
        cx.defer(move |cx| update_settings(cx, |s| s.last_recap_day = today));
    }

    pub(super) fn toast_element(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let text = self.toast.clone()?;
        let undo = self.toast_undo && self.last_handled.is_some();
        let key = SharedString::from(format!("toast-{text}"));
        let motion = bellona_components::motion::allowed(cx);
        let toast = Some(
            h_flex()
                .absolute()
                .left(px(144.))
                .bottom(px(12.))
                .gap_2()
                .items_center()
                .px_3()
                .py_1p5()
                .rounded(px(10.))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_sm()
                .child(text)
                .when_some(self.toast_action.clone(), |el, action| {
                    el.child(
                        Button::new("toast-action")
                            .sm()
                            .quiet()
                            .ghost()
                            .label(action.label())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toast = None;
                                this.toast_action = None;
                                match &action {
                                    ToastAction::Need(id) => this.open_inbox_at(Some(id), cx),
                                    ToastAction::Quest(id) => this.open_quest(id.clone(), cx),
                                }
                            })),
                    )
                })
                .when(undo, |el| {
                    el.child(
                        Button::new("toast-undo")
                            .sm()
                            .quiet()
                            .ghost()
                            .icon(IconName::Undo2)
                            .label("Undo")
                            .tooltip("Undo (⌘Z)")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, w, cx| this.undo(&Undo, w, cx))),
                    )
                }),
        );
        // Rises 14 px and fades in over `t-base`; leaves the same way.
        let leaving = self.toast_leaving;
        toast.map(|el| {
            if !motion {
                return el.into_any_element();
            }
            if leaving {
                return el
                    .with_animation(
                        SharedString::from(format!("{key}-out")),
                        Animation::new(bellona_components::motion::T_BASE),
                        |el, d| {
                            let e = bellona_components::motion::e_out(d);
                            el.bottom(px(12. - 14. * e)).opacity(1. - e)
                        },
                    )
                    .into_any_element();
            }
            el.with_animation(
                key,
                Animation::new(bellona_components::motion::T_BASE),
                |el, d| {
                    let e = bellona_components::motion::e_out(d);
                    el.bottom(px(12. - 14. * (1. - e))).opacity(e)
                },
            )
            .into_any_element()
        })
    }
}
