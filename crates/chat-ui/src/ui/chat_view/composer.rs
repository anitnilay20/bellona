//! The composer's extras: dictation and the highlight that draws the eye to it.

use super::*;

impl ChatView {
    // Voice input.

    pub fn can_dictate(&self) -> bool {
        self.dictation_program.is_some()
    }

    /// Starts listening, or stops and keeps the words in the composer.
    pub fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &self.dictation {
            d.stop();
            return;
        }
        let Some(program) = self.dictation_program.clone() else {
            return;
        };
        let (d, mut events) = match Dictation::start(&program, &[]) {
            Ok(started) => started,
            Err(e) => {
                self.transcript.push_notice(
                    NoticeKind::Error,
                    format!("Couldn't start voice input: {e:#}"),
                );
                self.sync_scroller(cx);
                cx.notify();
                return;
            }
        };
        self.dictation = Some(Arc::new(d));
        self.dictation_prefix = self.composer.read(cx).value().to_string();
        self.listening = true;
        self.focus_composer(window, cx);
        cx.notify();
        self._dictation_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let done = this
                    .update_in(cx, |this, window, cx| {
                        match event {
                            DictationEvent::Listening => {}
                            DictationEvent::Partial(words) | DictationEvent::Final(words) => {
                                let text = dictation::join(&this.dictation_prefix, &words);
                                this.composer
                                    .update(cx, |c, cx| c.set_value(text, window, cx));
                                this.highlight_composer(cx);
                            }
                            DictationEvent::Error(e) => {
                                this.transcript
                                    .push_notice(NoticeKind::Warning, format!("Voice input: {e}"));
                                this.sync_scroller(cx);
                            }
                            DictationEvent::Ended => {
                                this.dictation = None;
                                this.listening = false;
                                cx.notify();
                                return true;
                            }
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    /// Styles the markdown in the message box (bold, code, headings…) as it's typed.
    pub(crate) fn highlight_composer(&mut self, cx: &mut Context<Self>) {
        use crate::chat_core::markdown_marks::{Mark, marks};
        use gpui_kit::component::ActiveTheme as _;
        let theme = cx.theme().clone();
        let tint = hsla(0., 0., 0.5, 0.12);
        let text = self.composer.read(cx).value().to_string();
        let styled: Vec<(std::ops::Range<usize>, HighlightStyle)> = marks(&text)
            .into_iter()
            .map(|(range, mark)| {
                let style = match mark {
                    Mark::Heading | Mark::Bold => HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                    Mark::Italic => HighlightStyle {
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    },
                    Mark::Strike => HighlightStyle {
                        strikethrough: Some(StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(theme.muted_foreground),
                        }),
                        ..Default::default()
                    },
                    Mark::Code | Mark::CodeBlock => HighlightStyle {
                        background_color: Some(tint),
                        ..Default::default()
                    },
                    Mark::Link => HighlightStyle {
                        color: Some(theme.link),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.),
                            color: Some(theme.link),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                    Mark::Quote => HighlightStyle {
                        color: Some(theme.muted_foreground),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    },
                    Mark::Syntax => HighlightStyle {
                        color: Some(theme.muted_foreground.opacity(0.7)),
                        ..Default::default()
                    },
                };
                (range, style)
            })
            .collect();
        // The input draws one style per range: split overlapping marks (`**` inside a
        // heading, code in a quote) into pieces with the styles merged, inner on top.
        let decorations = flatten(&styled)
            .into_iter()
            .map(|(range, style)| TextDecoration::new(range, style))
            .collect();
        self.composer
            .update(cx, |c, cx| c.set_decorations(decorations, cx));
    }
}
