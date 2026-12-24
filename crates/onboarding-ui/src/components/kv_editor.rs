//! The key–value editor for an agent's environment (replaces `k=v` text). Values that
//! look like secrets are saved as `env:` / `keychain:` references, never as text.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use bellona_components::Pressable;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputState},
};
use gpui_kit::*;
use onboarding_core::EnvValue;

use super::tip;

struct Row {
    key: Entity<InputState>,
    value: Entity<InputState>,
}

pub struct KvEditor {
    rows: Vec<Row>,
    id: SharedString,
}

impl KvEditor {
    pub fn new(
        id: impl Into<SharedString>,
        initial: &[(String, EnvValue)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            rows: Vec::new(),
            id: id.into(),
        };
        for (k, v) in initial {
            this.push(k, &v.display(), window, cx);
        }
        this
    }

    fn push(&mut self, key: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = key.to_string();
        let value = value.to_string();
        let k = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("NAME")
                .default_value(key)
        });
        let v = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("value, env:NAME or keychain:item")
                .default_value(value)
        });
        self.rows.push(Row { key: k, value: v });
    }

    pub fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push("", "", window, cx);
        cx.notify();
    }

    /// The variables, with secret-looking plain values turned into `env:` references to
    /// a variable of the same name (the value itself is dropped).
    pub fn values(&self, cx: &App) -> Vec<(String, EnvValue)> {
        self.rows
            .iter()
            .filter_map(|r| {
                let key = r.key.read(cx).value().trim().to_string();
                if key.is_empty() {
                    return None;
                }
                let value = EnvValue::parse(&r.value.read(cx).value());
                let value = match value {
                    EnvValue::Plain(v) if looks_secret(&key, &v) => EnvValue::EnvVar(key.clone()),
                    other => other,
                };
                Some((key, value))
            })
            .collect()
    }
}

/// A plain value that shouldn't be stored as text.
pub fn looks_secret(key: &str, value: &str) -> bool {
    let k = key.to_ascii_uppercase();
    let named = ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"]
        .iter()
        .any(|w| k.contains(w));
    let shaped = value.len() >= 20
        && !value.contains(char::is_whitespace)
        && value.chars().any(|c| c.is_ascii_digit())
        && value.chars().any(|c| c.is_ascii_alphabetic());
    !value.is_empty() && (named || shaped)
}

impl Render for KvEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().child("Key"))
                    .child(div().flex_grow(1.4).flex_basis(relative(0.)).child("Value"))
                    .child(div().w(px(28.))),
            )
            .children(self.rows.iter().enumerate().map(|(i, row)| {
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .font_family(theme.mono_font_family.clone())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&row.key).field_sm().small()),
                    )
                    .child(
                        div()
                            .flex_grow(1.4)
                            .flex_basis(relative(0.))
                            .min_w_0()
                            .child(Input::new(&row.value).field_sm().small()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-rm-{i}")))
                            .w(px(28.))
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|s| s.text_color(theme.foreground))
                            .tooltip(tip("Remove this variable"))
                            .press()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.rows.len() {
                                    this.rows.remove(i);
                                }
                                cx.notify();
                            }))
                            .child("×"),
                    )
            }))
            .child(
                div().child(
                    Button::new(SharedString::from(format!("{id}-add")))
                        .sm()
                        .quiet()
                        .ghost()
                        .label("+ Add variable")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
                ),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Secrets are never stored as text: write env:NAME or keychain:item, and a value \
                 that looks like a key is saved as env:<its name>.",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::looks_secret;

    #[test]
    fn secrets_are_recognised_by_name_or_shape() {
        assert!(looks_secret("AGENT_API_KEY", "abc"));
        assert!(looks_secret("X", "sk1234567890abcdefghij"));
        assert!(!looks_secret("NO_COLOR", "1"));
        assert!(!looks_secret("TOKEN", ""));
    }
}
