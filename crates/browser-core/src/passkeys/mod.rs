//! A built-in WebAuthn passkey authenticator.
//!
//! The page's `navigator.credentials` calls arrive as [`wire`] JSON. A ceremony runs in
//! two steps so the UI can ask the user in between:
//!
//! 1. `begin_create` / `begin_get` validate the request against the page's real origin
//!    and return a ceremony describing what the user is agreeing to.
//! 2. After the user confirms (and, if needed, verifies with Touch ID), `finish_create`
//!    / `finish_get` produce the credential JSON the page receives.

pub mod authenticator;
pub mod hybrid;
pub mod origin;
pub mod platform;
pub mod store;
pub mod wire;

use std::{
    cell::RefCell,
    time::{SystemTime, UNIX_EPOCH},
};

use rand_core::{OsRng, RngCore as _};
use serde_json::json;

use authenticator::ES256;
use origin::PageOrigin;
use store::{CredentialStore, StoreError, StoredPasskey};
use wire::{
    AssertionResponse, AttestationResponse, CreationOptions, CredentialResponse,
    PublicKeyCredentialJson, RequestOptions, b64, unb64,
};

/// A WebAuthn failure, reported to the page as a `DOMException` with this name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebAuthnError {
    pub name: &'static str,
    pub message: String,
}

impl WebAuthnError {
    fn new(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            name,
            message: message.into(),
        }
    }

    /// The user declined, timed out, or no credential was available. Deliberately vague,
    /// so pages can't probe which passkeys exist.
    pub fn not_allowed() -> Self {
        Self::new(
            "NotAllowedError",
            "The operation either timed out or was not allowed.",
        )
    }

    pub fn security(message: impl Into<String>) -> Self {
        Self::new("SecurityError", message)
    }

    pub fn type_error(message: impl Into<String>) -> Self {
        Self::new("TypeError", message)
    }

    pub fn aborted() -> Self {
        Self::new("AbortError", "The operation was aborted.")
    }

    fn unknown(message: impl Into<String>) -> Self {
        Self::new("UnknownError", message)
    }
}

impl From<StoreError> for WebAuthnError {
    fn from(err: StoreError) -> Self {
        Self::unknown(err.to_string())
    }
}

/// A saved passkey without its private key, for lists in the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct PasskeySummary {
    pub credential_id: Vec<u8>,
    pub rp_id: String,
    pub user_name: String,
    pub user_display_name: String,
    pub created_at: u64,
    pub last_used_at: Option<u64>,
}

impl PasskeySummary {
    /// The best name to show for the account.
    pub fn account_label(&self) -> String {
        match (self.user_display_name.trim(), self.user_name.trim()) {
            ("", "") => "Unnamed account".into(),
            (display, "") => display.into(),
            ("", name) => name.into(),
            (display, name) if display == name => name.into(),
            (display, name) => format!("{display} ({name})"),
        }
    }
}

impl From<&StoredPasskey> for PasskeySummary {
    fn from(p: &StoredPasskey) -> Self {
        Self {
            credential_id: p.credential_id.clone(),
            rp_id: p.rp_id.clone(),
            user_name: p.user_name.clone(),
            user_display_name: p.user_display_name.clone(),
            created_at: p.created_at,
            last_used_at: p.last_used_at,
        }
    }
}

/// A validated registration request, waiting for the user's consent.
#[derive(Clone, Debug)]
pub struct CreateCeremony {
    pub origin: String,
    pub rp_id: String,
    pub rp_name: String,
    pub user_handle: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
    /// The site requires user verification (Touch ID / password).
    pub user_verification_required: bool,
    /// A passkey for this account on this site already exists and will be replaced.
    pub replaces_existing: bool,
    challenge: Vec<u8>,
    cred_props: bool,
}

/// A validated sign-in request, waiting for the user to pick an account.
#[derive(Clone, Debug)]
pub struct GetCeremony {
    pub origin: String,
    pub rp_id: String,
    pub user_verification_required: bool,
    /// Passkeys the user may choose from; empty when none match.
    pub candidates: Vec<PasskeySummary>,
    challenge: Vec<u8>,
}

pub struct PasskeyService {
    store: Box<dyn CredentialStore>,
    /// Loaded lazily, so the Keychain is only read once passkeys are needed.
    cache: RefCell<Option<Vec<StoredPasskey>>>,
}

impl PasskeyService {
    pub fn new(store: Box<dyn CredentialStore>) -> Self {
        Self {
            store,
            cache: RefCell::new(None),
        }
    }

    /// The Keychain on macOS, a private file elsewhere.
    pub fn platform() -> Self {
        Self::new(store::platform_store())
    }

    pub fn storage_location(&self) -> String {
        self.store.location()
    }

    fn ensure_loaded(&self) -> Result<(), StoreError> {
        if self.cache.borrow().is_none() {
            let loaded = self.store.load()?;
            *self.cache.borrow_mut() = Some(loaded);
        }
        Ok(())
    }

    fn passkeys(&mut self) -> Result<&mut Vec<StoredPasskey>, StoreError> {
        self.ensure_loaded()?;
        Ok(self.cache.get_mut().as_mut().unwrap())
    }

    fn persist(&mut self) -> Result<(), StoreError> {
        let passkeys = self.cache.get_mut().clone().unwrap_or_default();
        self.store.save(&passkeys)
    }

    /// Saved passkeys, sorted by site. Reads the store on first use only.
    pub fn list(&self) -> Result<Vec<PasskeySummary>, StoreError> {
        self.ensure_loaded()?;
        let cache = self.cache.borrow();
        let mut list: Vec<PasskeySummary> = cache
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(Into::into)
            .collect();
        list.sort_by(|a, b| a.rp_id.cmp(&b.rp_id).then(a.user_name.cmp(&b.user_name)));
        Ok(list)
    }

    pub fn delete(&mut self, credential_id: &[u8]) -> Result<(), StoreError> {
        self.passkeys()?
            .retain(|p| p.credential_id != credential_id);
        self.persist()
    }

    /// Drops the in-memory copy so the next access re-reads the store.
    pub fn reload(&mut self) {
        *self.cache.get_mut() = None;
    }

    pub fn begin_create(
        &mut self,
        page_url: &str,
        options: &CreationOptions,
    ) -> Result<CreateCeremony, WebAuthnError> {
        let page = PageOrigin::from_url(page_url)?;
        let rp_id = page.rp_id(options.rp.id.as_deref())?;

        let challenge = unb64(&options.challenge)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| WebAuthnError::type_error("challenge must be base64url data"))?;
        let user_handle = unb64(&options.user.id)
            .filter(|id| (1..=64).contains(&id.len()))
            .ok_or_else(|| WebAuthnError::type_error("user.id must be 1 to 64 bytes"))?;

        // An empty list means "ES256 or RS256" (§5.1.3 step 10).
        let supports_es256 = options.pub_key_cred_params.is_empty()
            || options
                .pub_key_cred_params
                .iter()
                .any(|p| p.kind == "public-key" && p.alg == ES256);
        if !supports_es256 {
            return Err(WebAuthnError::new(
                "NotSupportedError",
                "None of the requested algorithms are supported (ES256 is).",
            ));
        }

        let selection = &options.authenticator_selection;
        if selection.authenticator_attachment.as_deref() == Some("cross-platform") {
            // We are a platform authenticator; a security key was asked for.
            return Err(WebAuthnError::not_allowed());
        }

        let passkeys = self.passkeys()?;
        let excluded = options
            .exclude_credentials
            .iter()
            .filter_map(|d| unb64(&d.id));
        for id in excluded {
            if passkeys
                .iter()
                .any(|p| p.rp_id == rp_id && p.credential_id == id)
            {
                return Err(WebAuthnError::new(
                    "InvalidStateError",
                    "A passkey for this account is already saved in this browser.",
                ));
            }
        }
        let replaces_existing = passkeys
            .iter()
            .any(|p| p.rp_id == rp_id && p.user_handle == user_handle);

        Ok(CreateCeremony {
            origin: page.origin,
            rp_name: if options.rp.name.trim().is_empty() {
                rp_id.clone()
            } else {
                options.rp.name.clone()
            },
            rp_id,
            user_handle,
            user_name: options.user.name.clone(),
            user_display_name: options.user.display_name.clone(),
            user_verification_required: selection.user_verification.as_deref() == Some("required"),
            replaces_existing,
            challenge,
            cred_props: options.extensions.cred_props,
        })
    }

    /// Creates and stores the passkey. Call only after the user consented, and pass
    /// `user_verified` only if they actually passed Touch ID / password just now.
    pub fn finish_create(
        &mut self,
        ceremony: CreateCeremony,
        user_verified: bool,
    ) -> Result<PublicKeyCredentialJson, WebAuthnError> {
        if ceremony.user_verification_required && !user_verified {
            return Err(WebAuthnError::not_allowed());
        }
        let key = authenticator::generate_key();
        let public = authenticator::public_key(&key.secret).map_err(WebAuthnError::unknown)?;
        let cose = authenticator::cose_key(&public);
        let spki = authenticator::public_key_spki(&key.secret).map_err(WebAuthnError::unknown)?;

        let client_data = authenticator::client_data_json(
            "webauthn.create",
            &ceremony.challenge,
            &ceremony.origin,
        );
        let auth_data = authenticator::authenticator_data(
            &ceremony.rp_id,
            user_verified,
            Some((&key.credential_id, &cose)),
        );
        let attestation = authenticator::attestation_object(&auth_data);

        // A discoverable credential replaces any other for the same account (§6.1.2).
        let passkeys = self.passkeys()?;
        passkeys.retain(|p| !(p.rp_id == ceremony.rp_id && p.user_handle == ceremony.user_handle));
        passkeys.push(StoredPasskey {
            credential_id: key.credential_id.clone(),
            rp_id: ceremony.rp_id.clone(),
            rp_name: ceremony.rp_name.clone(),
            user_handle: ceremony.user_handle.clone(),
            user_name: ceremony.user_name.clone(),
            user_display_name: ceremony.user_display_name.clone(),
            secret: key.secret,
            created_at: now(),
            last_used_at: None,
        });
        self.persist()?;

        let extensions = if ceremony.cred_props {
            json!({ "credProps": { "rk": true } })
        } else {
            json!({})
        };
        Ok(PublicKeyCredentialJson {
            id: b64(&key.credential_id),
            raw_id: b64(&key.credential_id),
            kind: "public-key",
            authenticator_attachment: "platform",
            response: CredentialResponse::Attestation(AttestationResponse {
                client_data_json: b64(&client_data),
                attestation_object: b64(&attestation),
                authenticator_data: b64(&auth_data),
                transports: vec!["internal".into()],
                public_key: b64(&spki),
                public_key_algorithm: ES256,
            }),
            client_extension_results: extensions,
        })
    }

    pub fn begin_get(
        &mut self,
        page_url: &str,
        options: &RequestOptions,
    ) -> Result<GetCeremony, WebAuthnError> {
        let page = PageOrigin::from_url(page_url)?;
        let rp_id = page.rp_id(options.rp_id.as_deref())?;
        let challenge = unb64(&options.challenge)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| WebAuthnError::type_error("challenge must be base64url data"))?;

        let allowed: Vec<Vec<u8>> = options
            .allow_credentials
            .iter()
            .filter_map(|d| unb64(&d.id))
            .collect();
        let candidates = self
            .passkeys()?
            .iter()
            .filter(|p| p.rp_id == rp_id)
            .filter(|p| allowed.is_empty() || allowed.contains(&p.credential_id))
            .map(PasskeySummary::from)
            .collect();

        Ok(GetCeremony {
            origin: page.origin,
            rp_id,
            user_verification_required: options.user_verification.as_deref() == Some("required"),
            candidates,
            challenge,
        })
    }

    /// Signs in with the chosen passkey. Call only after the user picked it.
    pub fn finish_get(
        &mut self,
        ceremony: GetCeremony,
        credential_id: &[u8],
        user_verified: bool,
    ) -> Result<PublicKeyCredentialJson, WebAuthnError> {
        if ceremony.user_verification_required && !user_verified {
            return Err(WebAuthnError::not_allowed());
        }
        if !ceremony
            .candidates
            .iter()
            .any(|c| c.credential_id == credential_id)
        {
            return Err(WebAuthnError::not_allowed());
        }
        let passkeys = self.passkeys()?;
        let passkey = passkeys
            .iter_mut()
            .find(|p| p.rp_id == ceremony.rp_id && p.credential_id == credential_id)
            .ok_or_else(WebAuthnError::not_allowed)?;

        let client_data =
            authenticator::client_data_json("webauthn.get", &ceremony.challenge, &ceremony.origin);
        let auth_data = authenticator::authenticator_data(&ceremony.rp_id, user_verified, None);
        let signature = authenticator::sign_assertion(&passkey.secret, &auth_data, &client_data)
            .map_err(WebAuthnError::unknown)?;
        passkey.last_used_at = Some(now());
        let user_handle = passkey.user_handle.clone();
        self.persist()?;

        Ok(PublicKeyCredentialJson {
            id: b64(credential_id),
            raw_id: b64(credential_id),
            kind: "public-key",
            authenticator_attachment: "platform",
            response: CredentialResponse::Assertion(AssertionResponse {
                client_data_json: b64(&client_data),
                authenticator_data: b64(&auth_data),
                signature: b64(&signature),
                user_handle: Some(b64(&user_handle)),
            }),
            client_extension_results: json!({}),
        })
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A random hex token, used to tell the browser's own injected script apart from
/// messages posted by other frames.
pub fn random_token() -> String {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
