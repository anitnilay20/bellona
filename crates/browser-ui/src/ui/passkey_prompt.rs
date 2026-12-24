//! The passkey prompts: asking the user before a site creates or uses a passkey.
//!
//! Flow: page shim → `PageEvent::Passkey` → checks here → `browser_core` ceremony →
//! dialog → (Touch ID) → `browser_core` result → back to the page via `engine`.

use bellona_components::DesignButton as _;
use browser_core::passkeys::{
    CreateCeremony, GetCeremony, WebAuthnError,
    hybrid::{self, HybridCeremony, HybridEvent, QrMatrix},
    origin::same_origin,
    platform,
    wire::{CreationOptions, RequestOptions},
};
use futures::StreamExt as _;
use gpui_kit::component::{
    ActiveTheme as _, IconName, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{Dialog, DialogId},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_webview::WebView;

use super::browser::BrowserWindow;
use crate::{
    engine::{self, PasskeyMessage, PasskeyOp, TabId},
    state::{AppState, PasskeyMode},
};

#[derive(Clone)]
pub struct HybridPrompt {
    pub rp_id: String,
    pub is_create: bool,
    pub qr: QrMatrix,
    pub status: Entity<SharedString>,
}

#[derive(Clone)]
pub enum Ceremony {
    Create(CreateCeremony),
    Get(GetCeremony),
    Hybrid(HybridPrompt),
}

impl Ceremony {
    fn rp_id(&self) -> &str {
        match self {
            Ceremony::Create(c) => &c.rp_id,
            Ceremony::Get(g) => &g.rp_id,
            Ceremony::Hybrid(h) => &h.rp_id,
        }
    }

    fn requires_verification(&self) -> bool {
        match self {
            Ceremony::Create(c) => c.user_verification_required,
            Ceremony::Get(g) => g.user_verification_required,
            Ceremony::Hybrid(_) => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The dialog is open.
    AwaitingUser,
    /// The user confirmed; Touch ID / password is in progress.
    Verifying,
}

pub struct PendingPasskey {
    tab_id: TabId,
    request_id: u64,
    ceremony: Ceremony,
    hybrid_cancel: Option<HybridCeremony>,
    dialog: Option<DialogId>,
    stage: Stage,
}

impl BrowserWindow {
    fn webview_for(&self, tab_id: TabId) -> Option<Entity<WebView>> {
        self.tab_ix(tab_id)
            .and_then(|ix| self.tabs[ix].webview().cloned())
    }

    fn settle(
        &self,
        tab_id: TabId,
        request_id: u64,
        result: Result<serde_json::Value, WebAuthnError>,
        cx: &App,
    ) {
        if let Some(webview) = self.webview_for(tab_id) {
            engine::settle_passkey(webview.read(cx), request_id, result);
        }
    }

    pub(super) fn handle_passkey_message(
        &mut self,
        tab_id: TabId,
        message: PasskeyMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, op, options, frame_url, claimed_origin) = match message {
            PasskeyMessage::Cancel { id } => {
                // The page aborted (AbortSignal); its promise is already rejected.
                if self
                    .pending_passkey
                    .as_ref()
                    .is_some_and(|p| p.tab_id == tab_id && p.request_id == id)
                {
                    self.clear_pending(window, cx);
                }
                return;
            }
            PasskeyMessage::Request {
                id,
                op,
                options,
                frame_url,
                claimed_origin,
            } => (id, op, options, frame_url, claimed_origin),
        };
        let Some(ix) = self.tab_ix(tab_id) else {
            return;
        };
        let Some(webview) = self.webview_for(tab_id) else {
            return;
        };

        let result =
            self.begin_ceremony(ix, op, options, &frame_url, &claimed_origin, &webview, cx);
        match result {
            Ok((ceremony, hybrid_ceremony)) => {
                let status_entity = match &ceremony {
                    Ceremony::Hybrid(h) => Some(h.status.clone()),
                    _ => None,
                };
                self.pending_passkey = Some(PendingPasskey {
                    tab_id,
                    request_id: id,
                    ceremony: ceremony.clone(),
                    hybrid_cancel: hybrid_ceremony,
                    dialog: None,
                    stage: Stage::AwaitingUser,
                });
                let dialog = self.open_passkey_dialog(id, ceremony, window, cx);
                if let Some(p) = self.pending_passkey.as_mut() {
                    p.dialog = Some(dialog);
                }
                if let Some(status_ent) = status_entity
                    && let Some(mut events) = self
                        .pending_passkey
                        .as_mut()
                        .and_then(|p| p.hybrid_cancel.as_mut())
                        .map(|h| {
                            let (_dummy_tx, dummy_rx) = futures::channel::mpsc::unbounded();
                            std::mem::replace(&mut h.events, dummy_rx)
                        })
                {
                    cx.spawn_in(window, async move |this, cx| {
                        while let Some(ev) = events.next().await {
                            match ev {
                                HybridEvent::Status(msg) => {
                                    status_ent.update(cx, |s, cx| {
                                        *s = msg.into();
                                        cx.notify();
                                    });
                                }
                                HybridEvent::Completed(outcome) => {
                                    let _ = this.update_in(cx, |this, window, cx| {
                                        this.finish_hybrid_passkey(id, outcome, window, cx);
                                    });
                                    break;
                                }
                            }
                        }
                    })
                    .detach();
                }
            }
            Err(err) => engine::settle_passkey(webview.read(cx), id, Err(err)),
        }
        cx.notify();
    }

    /// The security checks that decide whether this page may ask at all.
    #[allow(clippy::too_many_arguments)]
    fn begin_ceremony(
        &mut self,
        tab_ix: usize,
        op: PasskeyOp,
        options: serde_json::Value,
        frame_url: &str,
        claimed_origin: &str,
        webview: &Entity<WebView>,
        cx: &mut Context<Self>,
    ) -> Result<(Ceremony, Option<HybridCeremony>), WebAuthnError> {
        let mode = AppState::get(cx).passkey_mode();
        if !matches!(mode, PasskeyMode::BuiltIn | PasskeyMode::Hybrid) {
            return Err(WebAuthnError::not_allowed());
        }
        // The browser's idea of the page, not the script's.
        let page_url = webview.read(cx).url().unwrap_or_default();
        if !same_origin(frame_url, &page_url) || !same_origin(claimed_origin, &page_url) {
            return Err(WebAuthnError::security(
                "Passkeys can only be requested by the page itself, not by embedded frames.",
            ));
        }
        // Background tabs can't pop up prompts over whatever the user is looking at.
        if tab_ix != self.active || self.pending_passkey.is_some() {
            return Err(WebAuthnError::not_allowed());
        }
        if mode == PasskeyMode::Hybrid {
            let req = hybrid::prepare_request(&page_url, op == PasskeyOp::Create, options)?;
            let ceremony = hybrid::start_ceremony(req)?;
            let status =
                cx.new(|_| SharedString::from("Scan the QR code with your phone's camera…"));
            let prompt = HybridPrompt {
                rp_id: ceremony.rp_id.clone(),
                is_create: ceremony.is_create,
                qr: ceremony.qr.clone(),
                status,
            };
            return Ok((Ceremony::Hybrid(prompt), Some(ceremony)));
        }
        let passkeys = &mut cx.global_mut::<AppState>().passkeys;
        Ok((
            match op {
                PasskeyOp::Create => {
                    let options: CreationOptions = serde_json::from_value(options)
                        .map_err(|e| WebAuthnError::type_error(format!("Invalid options: {e}")))?;
                    Ceremony::Create(passkeys.begin_create(&page_url, &options)?)
                }
                PasskeyOp::Get => {
                    let options: RequestOptions = serde_json::from_value(options)
                        .map_err(|e| WebAuthnError::type_error(format!("Invalid options: {e}")))?;
                    Ceremony::Get(passkeys.begin_get(&page_url, &options)?)
                }
            },
            None,
        ))
    }

    fn open_passkey_dialog(
        &mut self,
        request_id: u64,
        ceremony: Ceremony,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DialogId {
        let browser = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let on_close = {
                let browser = browser.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = browser.update(cx, |b, cx| b.dialog_dismissed(request_id, window, cx));
                }
            };
            let dialog = dialog.w(px(440.)).on_close(on_close);
            match &ceremony {
                Ceremony::Create(c) => create_dialog(dialog, c, browser.clone(), cx),
                Ceremony::Get(g) => get_dialog(dialog, g, browser.clone(), cx),
                Ceremony::Hybrid(h) => hybrid_dialog(dialog, h, browser.clone(), cx),
            }
        })
    }

    /// The dialog went away without a choice (Esc, overlay click, close button).
    fn dialog_dismissed(&mut self, request_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.pending_passkey else {
            return;
        };
        if p.request_id != request_id || p.stage != Stage::AwaitingUser {
            return;
        }
        let (tab_id, id) = (p.tab_id, p.request_id);
        self.pending_passkey = None;
        self.settle(tab_id, id, Err(WebAuthnError::not_allowed()), cx);
        let _ = window;
        cx.notify();
    }

    fn cancel_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.pending_passkey.take() {
            self.settle(
                p.tab_id,
                p.request_id,
                Err(WebAuthnError::not_allowed()),
                cx,
            );
            if let Some(d) = p.dialog {
                window.close_dialog_by_id(d, cx);
            }
        }
        cx.notify();
    }

    /// Drops the pending request without answering it (its page is gone or aborted).
    fn clear_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.pending_passkey.take()
            && let (Some(d), Stage::AwaitingUser) = (p.dialog, p.stage)
        {
            window.close_dialog_by_id(d, cx);
        }
        cx.notify();
    }

    pub(super) fn abandon_passkey_for_tab(
        &mut self,
        tab_id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .pending_passkey
            .as_ref()
            .is_some_and(|p| p.tab_id == tab_id)
        {
            self.clear_pending(window, cx);
        }
    }

    /// The user agreed. `credential_id` is the chosen account for sign-ins.
    fn confirm_passkey(
        &mut self,
        credential_id: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.pending_passkey.as_mut() else {
            return;
        };
        if p.stage != Stage::AwaitingUser {
            return;
        }
        p.stage = Stage::Verifying;
        let request_id = p.request_id;
        let rp_id = p.ceremony.rp_id().to_string();
        let is_create = matches!(p.ceremony, Ceremony::Create(_));
        let verify =
            p.ceremony.requires_verification() || AppState::settings(cx).passkey_always_verify;
        if let Some(d) = p.dialog.take() {
            window.close_dialog_by_id(d, cx);
        }
        cx.notify();

        if !verify {
            self.finish_passkey(request_id, credential_id, Ok(false), window, cx);
            return;
        }
        let reason = if is_create {
            format!("save a passkey for {rp_id}")
        } else {
            format!("sign in to {rp_id} with a passkey")
        };
        let verification = platform::verify_user(&reason);
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match verification.await {
                Ok(Ok(())) => Ok(true),
                Ok(Err(message)) => Err(message),
                Err(_) => Err("Verification was interrupted".to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_passkey(request_id, credential_id, outcome, window, cx)
            });
        })
        .detach();
    }

    fn finish_passkey(
        &mut self,
        request_id: u64,
        credential_id: Option<Vec<u8>>,
        verification: Result<bool, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The page may have navigated or aborted while Touch ID was up.
        let Some(p) = self.pending_passkey.take_if(|p| p.request_id == request_id) else {
            return;
        };
        let user_verified = match verification {
            Ok(v) => v,
            Err(message) => {
                self.settle(p.tab_id, request_id, Err(WebAuthnError::not_allowed()), cx);
                window.push_notification(
                    Notification::info(format!("Passkey cancelled: {message}")),
                    cx,
                );
                cx.notify();
                return;
            }
        };
        let rp_id = p.ceremony.rp_id().to_string();
        let passkeys = &mut cx.global_mut::<AppState>().passkeys;
        let (result, saved) = match p.ceremony {
            Ceremony::Create(c) => (passkeys.finish_create(c, user_verified), true),
            Ceremony::Get(g) => match credential_id {
                Some(id) => (passkeys.finish_get(g, &id, user_verified), false),
                None => (Err(WebAuthnError::not_allowed()), false),
            },
            Ceremony::Hybrid(_) => (Err(WebAuthnError::not_allowed()), false),
        };
        let result = result.map(|cred| serde_json::to_value(cred).unwrap_or_default());
        match (&result, saved) {
            (Ok(_), true) => window.push_notification(
                Notification::success(format!("Passkey saved for {rp_id}")),
                cx,
            ),
            (Err(e), _) if e.name == "UnknownError" => window.push_notification(
                Notification::error(format!("Passkey failed: {}", e.message)),
                cx,
            ),
            _ => {}
        }
        self.settle(p.tab_id, request_id, result, cx);
        cx.notify();
    }

    fn finish_hybrid_passkey(
        &mut self,
        request_id: u64,
        outcome: Result<serde_json::Value, WebAuthnError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut p) = self.pending_passkey.take_if(|p| p.request_id == request_id) else {
            return;
        };
        if let Some(d) = p.dialog.take() {
            window.close_dialog_by_id(d, cx);
        }
        let rp_id = p.ceremony.rp_id().to_string();
        let is_create = matches!(&p.ceremony, Ceremony::Hybrid(h) if h.is_create);
        match &outcome {
            Ok(_) if is_create => {
                window.push_notification(
                    Notification::success(format!("Passkey saved on phone for {rp_id}")),
                    cx,
                );
            }
            Err(e) if e.name == "UnknownError" => {
                window.push_notification(
                    Notification::error(format!("Mobile passkey failed: {}", e.message)),
                    cx,
                );
            }
            _ => {}
        }
        self.settle(p.tab_id, request_id, outcome, cx);
        cx.notify();
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn create_dialog(
    dialog: Dialog,
    c: &CreateCeremony,
    browser: WeakEntity<BrowserWindow>,
    cx: &App,
) -> Dialog {
    let account = match (c.user_display_name.trim(), c.user_name.trim()) {
        ("", name) => name.to_string(),
        (display, "") => display.to_string(),
        (display, name) if display == name => name.to_string(),
        (display, name) => format!("{display} · {name}"),
    };
    let (cancel, confirm) = (browser.clone(), browser);
    dialog
        .title(format!("Save a passkey for {}?", c.rp_id))
        .child(
            v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .p_3()
                        .rounded(px(8.))
                        .bg(cx.theme().secondary)
                        .child(IconName::User)
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::MEDIUM).truncate().child(account))
                                .child(muted(c.rp_name.clone(), cx)),
                        ),
                )
                .child(muted(
                    format!(
                        "{} is asking to create a passkey. It is stored in your login Keychain, and you \
                         confirm with Touch ID or your Mac password to use it.",
                        c.origin
                    ),
                    cx,
                ))
                .when(c.replaces_existing, |el| {
                    el.child(muted("This replaces the passkey already saved for this account.", cx))
                }),
        )
        .footer(
            h_flex()
                .w_full()
                .gap_2()
                .justify_end()
                .child(Button::new("passkey-cancel").md().label("Cancel").on_click(move |_, window, cx| {
                    let _ = cancel.update(cx, |b, cx| b.cancel_passkey(window, cx));
                }))
                .child(Button::new("passkey-save").md().strong().primary().label("Save passkey").on_click(move |_, window, cx| {
                    let _ = confirm.update(cx, |b, cx| b.confirm_passkey(None, window, cx));
                })),
        )
}

fn get_dialog(
    dialog: Dialog,
    g: &GetCeremony,
    browser: WeakEntity<BrowserWindow>,
    cx: &App,
) -> Dialog {
    let cancel = browser.clone();
    if g.candidates.is_empty() {
        return dialog
            .title("No passkey found")
            .child(muted(
                format!(
                    "There's no passkey for {} saved in GPUI Browser. Try another sign-in method, or \
                     create a passkey from the site's account settings.",
                    g.rp_id
                ),
                cx,
            ))
            .footer(h_flex().w_full().justify_end().child(
                Button::new("passkey-ok").md().strong().primary().label("OK").on_click(move |_, window, cx| {
                    let _ = cancel.update(cx, |b, cx| b.cancel_passkey(window, cx));
                }),
            ));
    }
    dialog
        .title(format!("Sign in to {}", g.rp_id))
        .child(
            v_flex()
                .gap_2()
                .child(muted(
                    format!("Choose a passkey to sign in to {}.", g.origin),
                    cx,
                ))
                .children(g.candidates.iter().enumerate().map(|(ix, c)| {
                    let id = c.credential_id.clone();
                    let browser = browser.clone();
                    Button::new(("passkey-account", ix))
                        .md()
                        .w_full()
                        .icon(IconName::User)
                        .label(c.account_label())
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            let _ = browser.update(cx, |b, cx| {
                                b.confirm_passkey(Some(id.clone()), window, cx)
                            });
                        })
                })),
        )
        .footer(
            h_flex().w_full().justify_end().child(
                Button::new("passkey-cancel")
                    .md()
                    .label("Cancel")
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        let _ = cancel.update(cx, |b, cx| b.cancel_passkey(window, cx));
                    }),
            ),
        )
}

struct HybridStatusView(Entity<SharedString>);

impl Render for HybridStatusView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.0.read(cx).clone();
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .text_center()
            .child(text)
    }
}

fn hybrid_dialog(
    dialog: Dialog,
    h: &HybridPrompt,
    browser: WeakEntity<BrowserWindow>,
    cx: &mut App,
) -> Dialog {
    let title = if h.is_create {
        format!("Save passkey on phone for {}", h.rp_id)
    } else {
        format!("Sign in to {} with your phone", h.rp_id)
    };
    let qr = h.qr.clone();
    let status_entity = cx.new(|cx| {
        cx.observe(&h.status, |_, _, cx| cx.notify()).detach();
        HybridStatusView(h.status.clone())
    });
    let cancel = browser;

    dialog
        .title(title)
        .child(
            v_flex()
                .items_center()
                .gap_3()
                .child(
                    div().p_3().rounded(px(12.)).bg(white()).child(
                        canvas(
                            move |_, _, _| {},
                            move |bounds, _, window, _| {
                                let n = qr.width.max(1) as f32;
                                let cell_w = bounds.size.width / n;
                                let cell_h = bounds.size.height / n;
                                for (idx, &dark) in qr.modules.iter().enumerate() {
                                    if !dark {
                                        continue;
                                    }
                                    let row = (idx / qr.width) as f32;
                                    let col = (idx % qr.width) as f32;
                                    let rect = Bounds::new(
                                        point(
                                            bounds.origin.x + cell_w * col,
                                            bounds.origin.y + cell_h * row,
                                        ),
                                        size(cell_w + px(0.4), cell_h + px(0.4)),
                                    );
                                    window.paint_quad(fill(rect, black()));
                                }
                            },
                        )
                        .w(px(200.))
                        .h(px(200.)),
                    ),
                )
                .child(status_entity)
                .child(muted(
                    "Point your iPhone or Android camera at the QR code (Bluetooth must be on).",
                    cx,
                )),
        )
        .footer(
            h_flex().w_full().justify_end().child(
                Button::new("passkey-cancel")
                    .md()
                    .label("Cancel")
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        let _ = cancel.update(cx, |b, cx| b.cancel_passkey(window, cx));
                    }),
            ),
        )
}
