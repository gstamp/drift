//! Server accounts: which servers Drift shows, and how to reach them.
//!
//! The list lives in `servers.json` next to `settings.json`. It holds no
//! secrets; app passwords are in Windows Credential Manager (`secrets.rs`).
//! [`AccountStore`] is a shared handle: the WebDAV backend reads it on each
//! discovery, and the settings UI adds or removes accounts through it, so a
//! change shows up on the next discovery without a restart.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use super::path::encode_segment;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    /// Nextcloud: browser sign-in, chunked uploads and quota.
    Nextcloud,
    /// Any other WebDAV server, set up by hand.
    Webdav,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DavAccount {
    /// Stable, random. The device ID is `dav:<id>` and the credential target
    /// `Drift/WebDAV/<id>`.
    pub id: String,
    pub kind: AccountKind,
    pub display_name: String,
    /// The server's base URL without a trailing slash, such as
    /// `https://cloud.example.com` or `https://example.com/nextcloud`.
    pub server_url: String,
    /// The URL of the account's files, ending with `/`.
    pub dav_url: String,
    /// The name used to sign in. Basic auth sends this.
    pub login_name: String,
    /// The user ID in DAV paths. On Nextcloud it can differ from the login
    /// name (an email login, or LDAP).
    pub user_id: String,
}

impl DavAccount {
    /// A Nextcloud account. Its files are at
    /// `<server>/remote.php/dav/files/<user id>/`.
    pub fn nextcloud(
        id: String,
        display_name: String,
        server_url: &str,
        login_name: String,
        user_id: String,
    ) -> Self {
        let server_url = server_url.trim_end_matches('/').to_string();
        let dav_url = format!(
            "{server_url}/remote.php/dav/files/{}/",
            encode_segment(&user_id)
        );
        Self {
            id,
            kind: AccountKind::Nextcloud,
            display_name,
            server_url,
            dav_url,
            login_name,
            user_id,
        }
    }

    /// A plain WebDAV account whose files are at `dav_url`.
    pub fn webdav(id: String, display_name: String, dav_url: &str, login_name: String) -> Self {
        let mut dav_url = dav_url.trim().to_string();
        if !dav_url.ends_with('/') {
            dav_url.push('/');
        }
        let server_url = server_origin(&dav_url);
        Self {
            id,
            kind: AccountKind::Webdav,
            display_name,
            server_url,
            dav_url,
            user_id: login_name.clone(),
            login_name,
        }
    }

    pub fn device_id(&self) -> String {
        format!("{}{}", super::DEVICE_PREFIX, self.id)
    }

    /// Where chunked uploads are staged: Nextcloud only.
    pub fn uploads_url(&self) -> Option<String> {
        (self.kind == AccountKind::Nextcloud).then(|| {
            format!(
                "{}/remote.php/dav/uploads/{}",
                self.server_url,
                encode_segment(&self.user_id)
            )
        })
    }
}

/// `https://host:port` of a URL.
fn server_origin(url: &str) -> String {
    match url.find("://") {
        Some(index) => {
            let rest = &url[index + 3..];
            let end = rest.find('/').unwrap_or(rest.len());
            url[..index + 3 + end].to_string()
        }
        None => url.trim_end_matches('/').to_string(),
    }
}

#[derive(Default, Serialize, Deserialize)]
struct AccountFile {
    #[serde(default)]
    accounts: Vec<DavAccount>,
}

/// The account list, read from disk on first use and written on each change.
pub struct AccountStore {
    path: Option<PathBuf>,
    accounts: RwLock<Option<Vec<DavAccount>>>,
}

impl AccountStore {
    /// Accounts persisted at `path`. Nothing is read until the list is first
    /// asked for, which is on the device worker, not at startup.
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path: Some(path),
            accounts: RwLock::new(None),
        })
    }

    /// Accounts that are never written to disk.
    #[cfg(test)]
    pub fn in_memory(accounts: Vec<DavAccount>) -> Arc<Self> {
        Arc::new(Self {
            path: None,
            accounts: RwLock::new(Some(accounts)),
        })
    }

    fn with_loaded<T>(&self, read: impl FnOnce(&[DavAccount]) -> T) -> T {
        {
            let guard = self
                .accounts
                .read()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(accounts) = guard.as_ref() {
                return read(accounts);
            }
        }
        let mut guard = self
            .accounts
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let accounts =
            guard.get_or_insert_with(|| self.path.as_deref().map(load).unwrap_or_default());
        read(accounts)
    }

    pub fn list(&self) -> Vec<DavAccount> {
        self.with_loaded(<[DavAccount]>::to_vec)
    }

    pub fn get(&self, id: &str) -> Option<DavAccount> {
        self.with_loaded(|accounts| accounts.iter().find(|account| account.id == id).cloned())
    }

    /// Add `account`, or replace the one with its ID, and save the list.
    pub fn upsert(&self, account: DavAccount) -> io::Result<()> {
        self.change(|accounts| {
            match accounts
                .iter_mut()
                .find(|existing| existing.id == account.id)
            {
                Some(existing) => *existing = account,
                None => accounts.push(account),
            }
        })
    }

    /// Remove the account with `id` and save the list.
    pub fn remove(&self, id: &str) -> io::Result<Option<DavAccount>> {
        let mut removed = None;
        self.change(|accounts| {
            if let Some(index) = accounts.iter().position(|account| account.id == id) {
                removed = Some(accounts.remove(index));
            }
        })?;
        Ok(removed)
    }

    fn change(&self, edit: impl FnOnce(&mut Vec<DavAccount>)) -> io::Result<()> {
        let mut guard = self
            .accounts
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let accounts =
            guard.get_or_insert_with(|| self.path.as_deref().map(load).unwrap_or_default());
        let mut edited = accounts.clone();
        edit(&mut edited);
        if let Some(path) = &self.path {
            save(path, &edited)?;
        }
        *accounts = edited;
        Ok(())
    }
}

/// Load the accounts at `path`. A missing or unreadable file gives none.
pub fn load(path: &Path) -> Vec<DavAccount> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<AccountFile>(&bytes).ok())
        .map(|file| file.accounts)
        .unwrap_or_default()
}

/// Save the accounts to `path`, replacing it only once the new file is
/// complete.
pub fn save(path: &Path, accounts: &[DavAccount]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_vec_pretty(&AccountFile {
        accounts: accounts.to_vec(),
    })
    .map_err(io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> crate::test_support::TestPath {
        crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-accounts-{name}-{}-{}",
            std::process::id(),
            super::super::random_id()
        )))
    }

    #[test]
    fn nextcloud_account_urls_use_the_encoded_user_id() {
        let account = DavAccount::nextcloud(
            "a1".into(),
            "Home cloud".into(),
            "https://cloud.example.com/",
            "jane@example.com".into(),
            "jane doe".into(),
        );
        assert_eq!(account.server_url, "https://cloud.example.com");
        assert_eq!(
            account.dav_url,
            "https://cloud.example.com/remote.php/dav/files/jane%20doe/"
        );
        assert_eq!(
            account.uploads_url().as_deref(),
            Some("https://cloud.example.com/remote.php/dav/uploads/jane%20doe")
        );
        assert_eq!(account.device_id(), "dav:a1");
    }

    #[test]
    fn webdav_accounts_have_no_upload_staging() {
        let account = DavAccount::webdav(
            "b2".into(),
            "NAS".into(),
            "https://nas.local:5006/dav",
            "me".into(),
        );
        assert_eq!(account.dav_url, "https://nas.local:5006/dav/");
        assert_eq!(account.server_url, "https://nas.local:5006");
        assert_eq!(account.uploads_url(), None);
    }

    #[test]
    fn accounts_persist_and_reload_without_secrets() {
        let dir = temp_path("persist");
        let path = dir.join("servers.json");
        let store = AccountStore::new(path.clone());
        assert!(store.list().is_empty());
        let cloud = DavAccount::nextcloud(
            "a1".into(),
            "Home cloud".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        );
        let nas = DavAccount::webdav("b2".into(), "NAS".into(), "https://nas/dav/", "me".into());
        store.upsert(cloud.clone()).unwrap();
        store.upsert(nas.clone()).unwrap();
        let renamed = DavAccount {
            display_name: "Cloud".into(),
            ..cloud.clone()
        };
        store.upsert(renamed.clone()).unwrap();

        let reloaded = AccountStore::new(path.clone());
        assert_eq!(reloaded.list(), vec![renamed.clone(), nas.clone()]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.to_lowercase().contains("password"), "{text}");
        assert!(text.contains("\"kind\": \"nextcloud\""), "{text}");

        assert_eq!(reloaded.remove("a1").unwrap(), Some(renamed));
        assert_eq!(reloaded.remove("zz").unwrap(), None);
        assert_eq!(AccountStore::new(path).list(), vec![nas]);
    }

    #[test]
    fn a_broken_file_gives_no_accounts() {
        let dir = temp_path("broken");
        std::fs::create_dir_all(&*dir).unwrap();
        let path = dir.join("servers.json");
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(AccountStore::new(path).list().is_empty());
    }
}
