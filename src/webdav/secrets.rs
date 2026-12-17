//! Where account passwords live. Never in the config files.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::portable_devices::{PortableError, PortableErrorKind};

/// A password store keyed by account ID.
pub trait SecretStore: Send + Sync {
    fn read(&self, account_id: &str) -> Result<Option<String>, PortableError>;
    /// Save `secret` for `account_id`; `user` is shown beside it where the
    /// store has a UI (Credential Manager).
    fn write(&self, account_id: &str, user: &str, secret: &str) -> Result<(), PortableError>;
    fn delete(&self, account_id: &str) -> Result<(), PortableError>;
}

/// The credential name for an account, as Credential Manager lists it.
pub fn credential_target(account_id: &str) -> String {
    format!("Drift/WebDAV/{account_id}")
}

/// Windows Credential Manager, one generic credential per account.
#[cfg(windows)]
pub struct CredentialManagerStore;

#[cfg(windows)]
impl SecretStore for CredentialManagerStore {
    fn read(&self, account_id: &str) -> Result<Option<String>, PortableError> {
        crate::platform::win32::credentials::read_generic(&credential_target(account_id))
            .map(|secret| secret.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
            .map_err(|error| store_error("read", error))
    }

    fn write(&self, account_id: &str, user: &str, secret: &str) -> Result<(), PortableError> {
        crate::platform::win32::credentials::write_generic(
            &credential_target(account_id),
            user,
            secret.as_bytes(),
        )
        .map_err(|error| store_error("save", error))
    }

    fn delete(&self, account_id: &str) -> Result<(), PortableError> {
        crate::platform::win32::credentials::delete_generic(&credential_target(account_id))
            .map(|_| ())
            .map_err(|error| store_error("remove", error))
    }
}

#[cfg(windows)]
fn store_error(action: &str, error: std::io::Error) -> PortableError {
    PortableError::new(
        PortableErrorKind::Other,
        format!("Could not {action} the password in Windows Credential Manager: {error}"),
    )
}

/// Passwords kept in memory only: tests, and builds without Credential Manager.
#[derive(Default)]
#[cfg_attr(
    all(windows, not(test)),
    allow(dead_code, reason = "Windows keeps passwords in Credential Manager")
)]
pub struct MemorySecretStore(Mutex<HashMap<String, String>>);

#[cfg_attr(
    all(windows, not(test)),
    allow(dead_code, reason = "Windows keeps passwords in Credential Manager")
)]
impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn read(&self, account_id: &str) -> Result<Option<String>, PortableError> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(account_id)
            .cloned())
    }

    fn write(&self, account_id: &str, _user: &str, secret: &str) -> Result<(), PortableError> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(account_id.to_string(), secret.to_string());
        Ok(())
    }

    fn delete(&self, account_id: &str) -> Result<(), PortableError> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        Ok(())
    }
}

/// The store this build uses: Credential Manager on Windows.
pub fn default_store() -> std::sync::Arc<dyn SecretStore> {
    #[cfg(windows)]
    {
        std::sync::Arc::new(CredentialManagerStore)
    }
    #[cfg(not(windows))]
    {
        std::sync::Arc::new(MemorySecretStore::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(store: &dyn SecretStore, id: &str) {
        assert_eq!(store.read(id).unwrap(), None);
        store.write(id, "jane", "app-password-1").unwrap();
        assert_eq!(store.read(id).unwrap().as_deref(), Some("app-password-1"));
        store.write(id, "jane", "app-password-2").unwrap();
        assert_eq!(store.read(id).unwrap().as_deref(), Some("app-password-2"));
        store.delete(id).unwrap();
        assert_eq!(store.read(id).unwrap(), None);
        // Deleting what is not there is not an error.
        store.delete(id).unwrap();
    }

    #[test]
    fn memory_store_round_trips() {
        round_trip(&MemorySecretStore::new(), "acct");
    }

    #[cfg(windows)]
    #[test]
    fn credential_manager_store_round_trips() {
        let id = format!("test-{}-{}", std::process::id(), super::super::random_id());
        round_trip(&CredentialManagerStore, &id);
    }

    #[test]
    fn targets_name_the_account() {
        assert_eq!(credential_target("abc"), "Drift/WebDAV/abc");
    }
}
