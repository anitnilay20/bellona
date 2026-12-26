//! Answering what waits on the user: picking, replying, snoozing, delegating,
//! "Always do this", undo and reopen, and moving between waiting items.

use super::*;

impl CommandCenter {
    /// The open items the keys move through: the Inbox's group when it lists open items,
    /// else every open item.
    pub(super) fn nav_needs<'a>(&self, s: &'a Snapshot, now: UnixSecs) -> Vec<&'a Need> {
        match self.screen() {
            Screen::Inbox if self.inbox_filter.is_open() => {
                orchestrator_core::screens::inbox_needs(s, now, self.inbox_filter)
            }
            _ => derive::open_needs(s, now),
        }
    }

    /// The id, option count and recommendation of the selected open item.
    pub(super) fn selected_need(&self, cx: &App) -> Option<(String, usize, usize)> {
        let store = Self::store(cx)?;
        let s = store.read();
        let needs = self.nav_needs(&s, store.now());
        let need = needs.get(self.selected.min(needs.len().saturating_sub(1)))?;
        Some((need.id.clone(), need.options.len(), need.recommended))
    }

    /// Remembers `id` for Undo, shows its receipt in the Inbox and the Undo toast.
    pub(super) fn after_handling(&mut self, id: String, cx: &mut Context<Self>) {
        let receipt = Self::store(cx).and_then(|store| {
            let s = store.read();
            s.needs
                .iter()
                .find(|n| n.id == id)
                .map(orchestrator_core::screens::receipt)
        });
        if self.screen() == Screen::Inbox && !self.receipts.contains(&id) {
            self.receipts.push(id.clone());
        }
        self.last_handled = Some(id);
        self.picked = None;
        self.always = false;
        if let Some(receipt) = receipt {
            self.show_undo_toast(receipt, cx);
        }
    }

    pub(super) fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.selected != ix {
            self.selected = ix;
            self.picked = None;
            self.always = false;
        }
        cx.notify();
    }

    pub(super) fn next_need(&mut self, _: &NextNeed, _: &mut Window, cx: &mut Context<Self>) {
        let count = Self::store(cx).map_or(0, |s| self.nav_needs(&s.read(), s.now()).len());
        if self.selected + 1 < count {
            self.select(self.selected + 1, cx);
        }
    }

    pub(super) fn prev_need(&mut self, _: &PrevNeed, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected > 0 {
            self.select(self.selected - 1, cx);
        }
    }

    pub(super) fn pick(&mut self, option: usize, cx: &mut Context<Self>) {
        if let Some((_, count, _)) = self.selected_need(cx)
            && option < count
        {
            self.picked = Some(option);
            cx.notify();
        }
    }

    /// When the item `id`'s choice `option` copies text (a sign-in code), copies it and
    /// says so instead of answering; the item stays open.
    pub(super) fn copy_instead(&mut self, id: &str, option: usize, cx: &mut Context<Self>) -> bool {
        let text = Self::store(cx).and_then(|store| {
            let s = store.read();
            let need = s.needs.iter().find(|n| n.id == id)?;
            let option = need.options.get(option)?;
            orchestrator_core::talk::copied(option).map(str::to_string)
        });
        let Some(text) = text else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.show_toast(format!("Copied {text}"), cx);
        true
    }

    pub(super) fn answer(&mut self, option: Option<usize>, cx: &mut Context<Self>) {
        let Some((id, _, recommended)) = self.selected_need(cx) else {
            return;
        };
        let pick = option.or(self.picked).unwrap_or(recommended);
        if self.copy_instead(&id, pick, cx) {
            return;
        }
        let now = Self::store(cx).map_or(0, |s| s.now());
        let answer = NeedAnswer {
            option: Some(option.or(self.picked).unwrap_or(recommended)),
            text: None,
            by: Actor::user(),
            at: now,
        };
        let always = self.always;
        if self.run(cx, |rt| rt.answer(&id, answer, always)) {
            self.after_handling(id, cx);
        }
    }

    /// Sends the option just picked as the answer to the selected item.
    pub(super) fn answer_picked(&mut self, cx: &mut Context<Self>) {
        self.answer(None, cx);
    }

    /// Sends the reply field's text as the answer to the selected item.
    pub(super) fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some((id, ..)) = self.selected_need(cx) else {
            return;
        };
        let now = Self::store(cx).map_or(0, |s| s.now());
        let answer = NeedAnswer {
            option: None,
            text: Some(text),
            by: Actor::user(),
            at: now,
        };
        let always = self.always;
        if self.run(cx, |rt| rt.answer(&id, answer, always)) {
            self.reply
                .update(cx, |input, cx| input.set_value("", window, cx));
            window.focus(&self.needs_focus, cx);
            self.after_handling(id, cx);
        }
    }

    /// `r`: write an answer. Opens the Inbox on the item first when it isn't showing.
    /// Whether the selected item is an offer (a level-up), which takes no reply, no
    /// "Always do this" and no delegation.
    pub(super) fn selected_is_offer(&self, cx: &App) -> bool {
        let Some((id, ..)) = self.selected_need(cx) else {
            return false;
        };
        Self::store(cx).is_some_and(|store| {
            store
                .read()
                .needs
                .iter()
                .any(|n| n.id == id && n.kind.is_offer())
        })
    }

    pub(super) fn reply_action(&mut self, _: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_is_offer(cx) {
            return;
        }
        if self.screen() != Screen::Inbox {
            let need = self.selected_need(cx).map(|(id, ..)| id);
            self.open_inbox_at(need.as_deref(), cx);
        }
        // Drop the list's single-key shortcuts now: the field's Focus event only arrives
        // after the next frame, and the first keystrokes mustn't act on the card.
        self.replying = true;
        self.reply.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        if self.replying {
            window.focus(&self.needs_focus, cx);
            return;
        }
        if self.screen() == Screen::Live && self.live_escape(window, cx) {
            return;
        }
        // On the map, Esc closes the drawer first, then the newest bubble.
        if self.screen() == Screen::Home {
            if self.drawer.is_some() {
                self.close_drawer(window, cx);
                return;
            }
            if self.dismiss_newest_bubble(cx) {
                return;
            }
        }
        if !self.screens.is_empty() {
            self.back(cx);
        }
    }

    pub(super) fn send_answer(&mut self, _: &SendAnswer, _: &mut Window, cx: &mut Context<Self>) {
        self.answer(None, cx);
    }

    pub(super) fn snooze(&mut self, _: &Snooze, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, ..)) = self.selected_need(cx) else {
            return;
        };
        let until = Self::store(cx).map_or(0, |s| s.now()) + SNOOZE_SECS;
        if self.run(cx, |rt| rt.snooze(&id, until)) {
            self.after_handling(id, cx);
        }
    }

    pub(super) fn delegate(
        &mut self,
        _: &DelegateToOrchestrator,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, ..)) = self.selected_need(cx) else {
            return;
        };
        if self.selected_is_offer(cx) {
            return;
        }
        if self.run(cx, |rt| rt.delegate(&id)) {
            self.after_handling(id, cx);
        }
    }

    pub(super) fn toggle_always(
        &mut self,
        _: &ToggleAlways,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_is_offer(cx) {
            return;
        }
        self.always = !self.always;
        cx.notify();
    }

    /// Opens or closes the explanation under a waiting item.
    pub(super) fn toggle_explain(&mut self, id: &str, cx: &mut Context<Self>) {
        self.explaining = if self.explaining.as_deref() == Some(id) {
            None
        } else {
            Some(id.to_string())
        };
        // Brings the item, now with its explanation, back into view.
        self.inbox_scrolled.set(None);
        cx.notify();
    }

    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.last_handled.take() {
            self.reopen(id, cx);
        }
    }

    /// Puts a handled item back in the list (Undo, or a receipt's Reopen).
    pub(super) fn reopen(&mut self, id: String, cx: &mut Context<Self>) {
        if self.run(cx, |rt| rt.reopen(&id)) {
            self.receipts.retain(|r| *r != id);
            if self.last_handled.as_ref() == Some(&id) {
                self.last_handled = None;
            }
            self.toast = None;
            self.toast_undo = false;
        }
    }
}
