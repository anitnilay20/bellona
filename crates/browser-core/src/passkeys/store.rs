//! Where passkey private keys live.
//!
//! On macOS the whole credential list is one generic-password item in the login
//! Keychain, so keys are encrypted at rest and never written to a plain file. Other
//! platforms fall back to a 0600 JSON file. Tests use [`MemoryStore`].

use serde::{Deserialize, Serialize};

use super::wire::{b64, unb64};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredPasskey {
    #[serde(with = "b64_bytes")]
    pub credential_id: Vec<u8>,
    pub rp_id: String,
    #[serde(default)]
    pub rp_name: String,
    #[serde(with = "b64_bytes")]
    pub user_handle: Vec<u8>,
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub user_display_name: String,
    /// The P-256 private scalar.
    #[serde(with = "b64_bytes")]
    pub secret: Vec<u8>,
    /// Unix seconds.
    pub created_at: u64,
    #[serde(default)]
    pub last_used_at: Option<u64>,
}

mod b64_bytes {
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::b64(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        super::unb64(&s).ok_or_else(|| serde::de::Error::custom("invalid base64url"))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("passkey storage: {0}")]
pub struct StoreError(pub String);

pub trait CredentialStore: Send {
    fn load(&self) -> Result<Vec<StoredPasskey>, StoreError>;
    fn save(&self, passkeys: &[StoredPasskey]) -> Result<(), StoreError>;
    /// A human-readable name for where keys are kept, for the settings page.
    fn location(&self) -> String;
}

/// Keeps passkeys in memory only.
#[derive(Default)]
pub struct MemoryStore(std::sync::Mutex<Vec<StoredPasskey>>);

impl CredentialStore for MemoryStore {
    fn load(&self) -> Result<Vec<StoredPasskey>, StoreError> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, passkeys: &[StoredPasskey]) -> Result<(), StoreError> {
        *self.0.lock().unwrap() = passkeys.to_vec();
        Ok(())
    }

    fn location(&self) -> String {
        "memory".into()
    }
}

#[cfg(target_os = "macos")]
pub use keychain::KeychainStore;

#[cfg(target_os = "macos")]
mod keychain {
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    use super::*;

    const SERVICE: &str = "GPUI Browser Passkeys";
    const ACCOUNT: &str = "credentials";
    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25300;

    pub struct KeychainStore;

    impl CredentialStore for KeychainStore {
        fn load(&self) -> Result<Vec<StoredPasskey>, StoreError> {
            match get_generic_password(SERVICE, ACCOUNT) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map_err(|e| StoreError(format!("Keychain item is corrupt: {e}"))),
                Err(err) if err.code() == NOT_FOUND => Ok(Vec::new()),
                Err(err) => Err(StoreError(format!("Keychain read failed: {err}"))),
            }
        }

        fn save(&self, passkeys: &[StoredPasskey]) -> Result<(), StoreError> {
            if passkeys.is_empty() {
                return match delete_generic_password(SERVICE, ACCOUNT) {
                    Err(err) if err.code() != NOT_FOUND => {
                        Err(StoreError(format!("Keychain delete failed: {err}")))
                    }
                    _ => Ok(()),
                };
            }
            let bytes = serde_json::to_vec(passkeys).map_err(|e| StoreError(e.to_string()))?;
            set_generic_password(SERVICE, ACCOUNT, &bytes)
                .map_err(|err| StoreError(format!("Keychain write failed: {err}")))
        }

        fn location(&self) -> String {
            format!("login Keychain (\"{SERVICE}\")")
        }
    }
}

/// A 0600 JSON file in the data directory, for platforms without a Keychain backend.
pub struct FileStore(pub std::path::PathBuf);

impl CredentialStore for FileStore {
    fn load(&self) -> Result<Vec<StoredPasskey>, StoreError> {
        match std::fs::read(&self.0) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| StoreError(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(StoreError(e.to_string())),
        }
    }

    fn save(&self, passkeys: &[StoredPasskey]) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec(passkeys).map_err(|e| StoreError(e.to_string()))?;
        if let Some(dir) = self.0.parent() {
            std::fs::create_dir_all(dir).map_err(|e| StoreError(e.to_string()))?;
        }
        std::fs::write(&self.0, bytes).map_err(|e| StoreError(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    fn location(&self) -> String {
        self.0.display().to_string()
    }
}

/// The store this platform should use.
pub fn platform_store() -> Box<dyn CredentialStore> {
    #[cfg(target_os = "macos")]
    {
        Box::new(KeychainStore)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(FileStore(crate::paths::data_file("passkeys.json")))
    }
}
