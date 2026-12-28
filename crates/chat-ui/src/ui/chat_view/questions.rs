//! The agent's questions and permission requests: answering, plan approval, and the
//! multi-question form.

use super::*;

impl ChatView {
    // Permission requests.

    /// Answers the first waiting request.
    pub fn answer_request(
        &mut self,
        allow: bool,
        always: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer_pending_request(allow, always, window, cx);
    }

    pub(super) fn answer_pending_request(
        &mut self,
        allow: bool,
        always: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<agent::PermissionOutcome> {
        let pending = self.transcript.pending().first()?.clone();
        let process = self.process.clone()?;
        let answer = if allow {
            PermissionAnswer::Allow {
                input: pending.request.input.clone(),
                remember: if always {
                    pending.request.suggestions.clone()
                } else {
                    Vec::new()
                },
            }
        } else {
            // What's typed in the composer tells Claude what to do instead.
            let typed = self.composer.read(cx).value().trim().to_string();
            if !typed.is_empty() {
                self.composer.update(cx, |c, cx| c.clean(window, cx));
            }
            let message = if typed.is_empty() {
                "The user declined this. Don't retry it unchanged; ask what to do instead if unsure.".to_string()
            } else {
                format!("The user declined this and said: {typed}")
            };
            PermissionAnswer::Deny {
                message,
                interrupt: false,
            }
        };
        let outcome = self.send_permission_answer(process.as_ref(), &pending.request_id, &answer);
        self.sync_scroller(cx);
        cx.notify();
        outcome
    }

    pub(super) fn send_permission_answer(
        &mut self,
        process: &dyn Agent,
        request_id: &str,
        answer: &PermissionAnswer,
    ) -> Option<agent::PermissionOutcome> {
        match process.answer_with_outcome(request_id, answer) {
            Ok(outcome) => {
                self.transcript
                    .record_permission_outcome(request_id, outcome);
                if outcome == agent::PermissionOutcome::Cancelled {
                    self.transcript.push_notice(NoticeKind::Warning, "The agent did not offer the selected permission scope. The request was cancelled.");
                }
                self.forget_question(request_id);
                Some(outcome)
            }
            Err(e) => {
                self.transcript
                    .push_notice(NoticeKind::Error, format!("Couldn't answer: {e}"));
                None
            }
        }
    }

    /// Approves a plan (ExitPlanMode), then switches the mode.
    pub fn approve_plan(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.answer_pending_request(true, false, window, cx)
            == Some(agent::PermissionOutcome::Allowed)
        {
            self.set_mode(mode, cx);
        }
    }

    /// Forgets the state of every question card.
    pub(crate) fn forget_questions(&mut self) {
        self.answers.clear();
        self.question_step.clear();
        self.other_boxes.clear();
    }

    pub(super) fn forget_going_back(&mut self) {
        self.editing = None;
        self.rewind_prompt = None;
        self.rewinding = false;
        self.confirm_revert = None;
    }

    pub(super) fn forget_question(&mut self, request_id: &str) {
        self.answers.remove(request_id);
        self.question_step.remove(request_id);
        self.other_boxes.remove(request_id);
    }

    /// The questions of an AskUserQuestion request.
    pub(crate) fn questions(input: &Value) -> Vec<Value> {
        input
            .get("questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The "Other" boxes of a question card, made on first use: Enter goes to the next
    /// question, and typing replaces a single-choice pick.
    pub(crate) fn other_boxes(
        &mut self,
        request_id: &str,
        questions: &[Value],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Entity<InputState>> {
        if let Some(boxes) = self
            .other_boxes
            .get(request_id)
            .filter(|b| b.len() == questions.len())
        {
            return boxes.clone();
        }
        let mut boxes = Vec::new();
        for (qi, q) in questions.iter().enumerate() {
            let multi = q
                .get("multiSelect")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let placeholder = if multi {
                "Something else? Type it here"
            } else {
                "Or type your own answer"
            };
            let other = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let id = request_id.to_string();
            cx.subscribe_in(
                &other,
                window,
                move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.question_next(window, cx),
                    InputEvent::Change => {
                        if !multi {
                            this.other_typed(&id, qi, cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
            boxes.push(other);
        }
        self.other_boxes
            .insert(request_id.to_string(), boxes.clone());
        boxes
    }

    /// Typing an answer to a single-choice question drops its picked option.
    pub(super) fn other_typed(
        &mut self,
        request_id: &str,
        question: usize,
        cx: &mut Context<Self>,
    ) {
        let multi = self
            .transcript
            .pending()
            .iter()
            .find(|p| p.request_id == request_id)
            .and_then(|p| {
                Self::questions(&p.request.input)
                    .get(question)?
                    .get("multiSelect")?
                    .as_bool()
            })
            .unwrap_or(false);
        let typed = self
            .other_boxes
            .get(request_id)
            .and_then(|b| b.get(question))
            .is_some_and(|o| !o.read(cx).value().trim().is_empty());
        if !multi
            && typed
            && let Some(p) = self
                .answers
                .get_mut(request_id)
                .and_then(|a| a.get_mut(question))
        {
            p.clear();
        }
    }

    /// Picks an option of an AskUserQuestion request. A single-choice pick clears the
    /// typed answer and moves on to the next question.
    pub(crate) fn pick_option(
        &mut self,
        request_id: &str,
        question: usize,
        option: usize,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picks = self.answers.entry(request_id.to_string()).or_default();
        if picks.len() <= question {
            picks.resize(question + 1, Vec::new());
        }
        let chosen = &mut picks[question];
        if multi {
            if let Some(i) = chosen.iter().position(|&o| o == option) {
                chosen.remove(i);
            } else {
                chosen.push(option);
            }
        } else {
            *chosen = vec![option];
            if let Some(other) = self
                .other_boxes
                .get(request_id)
                .and_then(|b| b.get(question))
                .cloned()
            {
                other.update(cx, |o, cx| o.set_value("", window, cx));
            }
            let count = self
                .transcript
                .pending()
                .iter()
                .find(|p| p.request_id == request_id)
                .map(|p| Self::questions(&p.request.input).len())
                .unwrap_or(0);
            if question + 1 < count {
                self.question_step
                    .insert(request_id.to_string(), question + 1);
            }
        }
        cx.notify();
    }

    /// Shows another question of the waiting question card.
    pub(crate) fn question_go(&mut self, step: usize, cx: &mut Context<Self>) {
        let Some(pending) = self.transcript.pending().first() else {
            return;
        };
        let count = Self::questions(&pending.request.input).len();
        if step < count {
            self.question_step.insert(pending.request_id.clone(), step);
            cx.notify();
        }
    }

    /// The next question, or, on the last one, sends the answers.
    pub(crate) fn question_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.transcript.pending().first().cloned() else {
            return;
        };
        let count = Self::questions(&pending.request.input).len();
        let step = self
            .question_step
            .get(&pending.request_id)
            .copied()
            .unwrap_or(0);
        if step + 1 < count {
            self.question_go(step + 1, cx);
        } else {
            self.submit_answers(window, cx);
        }
    }

    /// The answers given so far to a question card: question text → answer, for the
    /// questions that have one (picked options and the typed answer, joined).
    pub(crate) fn collect_answers(
        &self,
        request_id: &str,
        input: &Value,
        cx: &App,
    ) -> serde_json::Map<String, Value> {
        let picks = self.answers.get(request_id).cloned().unwrap_or_default();
        let boxes = self.other_boxes.get(request_id);
        let mut answers = serde_json::Map::new();
        for (qi, q) in Self::questions(input).iter().enumerate() {
            let question = q
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let options = q
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut labels: Vec<String> = picks
                .get(qi)
                .into_iter()
                .flatten()
                .filter_map(|&o| options.get(o)?.get("label")?.as_str().map(str::to_string))
                .collect();
            if let Some(typed) = boxes
                .and_then(|b| b.get(qi))
                .map(|o| o.read(cx).value().trim().to_string())
                .filter(|t| !t.is_empty())
            {
                labels.push(typed);
            }
            if !labels.is_empty() {
                answers.insert(question, Value::String(labels.join(", ")));
            }
        }
        answers
    }

    /// Sends the answers to the waiting AskUserQuestion request.
    pub fn submit_answers(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.transcript.pending().first().cloned() else {
            return;
        };
        let Some(process) = self.process.clone() else {
            return;
        };
        let answers = self.collect_answers(&pending.request_id, &pending.request.input, cx);
        if answers.is_empty() {
            return;
        }
        let mut input = pending.request.input.clone();
        input["answers"] = Value::Object(answers);
        let answer = PermissionAnswer::Allow {
            input,
            remember: Vec::new(),
        };
        self.send_permission_answer(process.as_ref(), &pending.request_id, &answer);
        self.sync_scroller(cx);
        cx.notify();
    }
}
