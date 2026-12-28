//! Settings rows whose helper sentence is a tooltip on the title (Bellona 2, global
//! rule 5). The stock `SettingItem` prints its description under the title and has no
//! tooltip, so these rows draw the same layout themselves: the title with an info mark,
//! and the same controls the stock fields use. The sentence stays searchable.

use std::rc::Rc;

use bellona_components::{DesignButton as _, DesignInput as _};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{NumberFieldOptions, RenderOptions, SettingItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit::*;

type Get<T> = fn(&App) -> T;
type Set<T> = fn(T, &mut App);

/// A row: the title (with `hint` as its tooltip) and `control` on the right.
fn row(
    id: &'static str,
    title: &'static str,
    hint: SharedString,
    control: AnyElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .max_w_3_5()
                .child(bellona_components::hint_label(
                    SharedString::from(format!("{id}-title")),
                    Label::new(title).text_sm(),
                    hint,
                    cx,
                )),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A custom row, findable by its title and its hint.
fn item(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    control: impl Fn(&RenderOptions, &mut Window, &mut App) -> AnyElement + 'static,
) -> SettingItem {
    SettingItem::render(move |options, window, cx| {
        let control = control(options, window, cx);
        row(id, title, hint.into(), control, cx)
    })
    .id(id)
    .keywords([title, hint])
}

/// Any element on the right (a button that opens another page).
pub fn element<E: IntoElement>(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    render: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> SettingItem {
    item(id, title, hint, move |_, window, cx| {
        render(window, cx).into_any_element()
    })
}

pub fn switch(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    get: Get<bool>,
    set: Set<bool>,
) -> SettingItem {
    item(id, title, hint, move |options, _, cx| {
        Switch::new(SharedString::from(format!("{id}-switch")))
            .accessibility_label(title)
            .checked(get(cx))
            .disabled(options.is_disabled())
            .with_size(options.size())
            .on_click(move |on: &bool, _, cx: &mut App| set(*on, cx))
            .into_any_element()
    })
}

pub fn dropdown(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    choices: Vec<(SharedString, SharedString)>,
    get: Get<SharedString>,
    set: Set<SharedString>,
) -> SettingItem {
    let choices = Rc::new(choices);
    item(id, title, hint, move |options, _, cx| {
        let current = get(cx);
        let label = choices
            .iter()
            .find(|(value, _)| *value == current)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| current.clone());
        let choices = choices.clone();
        Button::new(SharedString::from(format!("{id}-button")))
            .accessibility_label(format!("{title}: {label}"))
            .label(label)
            .dropdown_caret(true)
            .cursor_pointer()
            .disabled(options.is_disabled())
            .with_size(options.size())
            .md()
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                choices.iter().fold(menu, |menu, (value, label)| {
                    let value = value.clone();
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == current)
                            .on_click(move |_, _, cx| set(value.clone(), cx)),
                    )
                })
            })
            .into_any_element()
    })
}

struct TextState {
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub fn text(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    get: Get<SharedString>,
    set: Set<SharedString>,
) -> SettingItem {
    item(id, title, hint, move |options, window, cx| {
        let value = get(cx);
        let state = window.use_keyed_state(SharedString::from(format!("{id}-text-state")), cx, {
            let value = value.clone();
            move |window, cx| {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
                let _subscription =
                    cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
                        if let InputEvent::Change = event {
                            set(input.read(cx).value(), cx);
                        }
                    });
                TextState {
                    input,
                    _subscription,
                }
            }
        });
        // Show a value that changed somewhere else.
        state.update(cx, |state, cx| {
            if state.input.read(cx).value() != value {
                state
                    .input
                    .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            }
        });
        Input::new(&state.read(cx).input)
            .aria_label(title)
            .disabled(options.is_disabled())
            .with_size(options.size())
            .field()
            .w_64()
            .into_any_element()
    })
}

struct NumberState {
    input: Entity<InputState>,
    value: f64,
    _subscription: Subscription,
}

pub fn number(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    limits: NumberFieldOptions,
    get: Get<f64>,
    set: Set<f64>,
) -> SettingItem {
    item(id, title, hint, move |options, window, cx| {
        let value = get(cx);
        let NumberFieldOptions { min, max, step } = limits.clone();
        let state = window.use_keyed_state(
            SharedString::from(format!("{id}-number-state")),
            cx,
            move |window, cx| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(value.to_string())
                        .step(step)
                        .min(min)
                        .max(max)
                });
                let _subscription = cx.subscribe_in(
                    &input,
                    window,
                    move |state: &mut NumberState, input, event: &InputEvent, _, cx| {
                        if let InputEvent::Change = event {
                            let text = input.read(cx).value();
                            if text == state.value.to_string() {
                                return;
                            }
                            // Half-typed text ("", "1.") waits for the next key; the
                            // setting only ever gets a value inside min..=max.
                            if let Ok(parsed) = text.parse::<f64>() {
                                let clamped = parsed.clamp(min, max);
                                set(clamped, cx);
                                state.value = clamped;
                            }
                        }
                    },
                );
                NumberState {
                    input,
                    value,
                    _subscription,
                }
            },
        );
        state.update(cx, |state, cx| {
            if state.value != value {
                state.value = value;
                state.input.update(cx, |input, cx| {
                    input.set_value(SharedString::from(value.to_string()), window, cx)
                });
            }
        });
        NumberInput::new(&state.read(cx).input)
            .accessibility_label(title)
            .disabled(options.is_disabled())
            .with_size(options.size())
            .field()
            .w_32()
            .into_any_element()
    })
}
