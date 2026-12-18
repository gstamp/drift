//! Adding, signing in to and removing server accounts.
//!
//! [`ServerManager`] ties the account list, the password store and the
//! sign-in requests together, so the window only says what the user chose.
//! Every method that talks to a server blocks; call those on a background
//! thread. The account list and the password store are fast and local.

use std::sync::Arc;

use super::accounts::{AccountKind, AccountStore, DavAccount};
use super::login_flow::{self, LoginFlow, LoginGrant, ServerProbe};
use super::path;
use super::secrets::SecretStore;
use super::transport::{DavTransport, UreqTransport};
use super::WebDavBackend;
use crate::portable_devices::{PortableError, PortableErrorKind};

/// What removing an account did.
#[derive(Debug)]
pub struct Removed {
    pub account: DavAccount,
    /// Set when the server could not be told to forget the app password. The
    /// account is removed from Drift anyway.
    pub warning: Option<String>,
}

pub struct ServerManager {
    accounts: Arc<AccountStore>,
    secrets: Arc<dyn SecretStore>,
    /// The backend whose cached connections must be dropped when an
    /// account's password changes or it is removed.
    backend: Option<Arc<WebDavBackend>>,
    transport: Arc<dyn DavTransport>,
}

impl ServerManager {
    pub fn new(
        accounts: Arc<AccountStore>,
        secrets: Arc<dyn SecretStore>,
        backend: Option<Arc<WebDavBackend>>,
    ) -> Self {
        Self::with_transport(
            accounts,
            secrets,
            backend,
            Arc::new(UreqTransport::interactive()),
        )
    }

    pub fn with_transport(
        accounts: Arc<AccountStore>,
        secrets: Arc<dyn SecretStore>,
        backend: Option<Arc<WebDavBackend>>,
        transport: Arc<dyn DavTransport>,
    ) -> Self {
        Self {
            accounts,
            secrets,
            backend,
            transport,
        }
    }

    pub fn accounts(&self) -> Vec<DavAccount> {
        self.accounts.list()
    }

    pub fn account(&self, id: &str) -> Option<DavAccount> {
        self.accounts.get(id)
    }

    /// The account behind a `dav:` device ID.
    pub fn account_for_device(&self, device_id: &str) -> Option<DavAccount> {
        device_id
            .strip_prefix(super::DEVICE_PREFIX)
            .and_then(|id| self.account(id))
    }

    /// Find out whether `address` is a Nextcloud server or plain WebDAV.
    pub fn probe(&self, address: &str) -> Result<ServerProbe, PortableError> {
        login_flow::probe(self.transport.as_ref(), address)
    }

    /// Start a browser sign-in. Open the flow's `login_url`, then [`Self::poll`].
    pub fn start_browser_sign_in(&self, server_url: &str) -> Result<LoginFlow, PortableError> {
        login_flow::start(self.transport.as_ref(), server_url)
    }

    /// `None` until the user approves the sign-in in the browser.
    pub fn poll(&self, flow: &LoginFlow) -> Result<Option<LoginGrant>, PortableError> {
        login_flow::poll(self.transport.as_ref(), flow)
    }

    /// Save the account an approved browser sign-in grants. `replace` is the
    /// ID of an account being signed in again, which keeps its ID so open
    /// tabs still work.
    pub fn finish_browser_sign_in(
        &self,
        grant: &LoginGrant,
        replace: Option<&str>,
    ) -> Result<DavAccount, PortableError> {
        let account = login_flow::account_for(self.transport.as_ref(), grant)?;
        self.save(account, &grant.app_password, replace)
    }

    /// Check a user name and password (or Nextcloud app password) and save
    /// the account.
    pub fn sign_in_with_password(
        &self,
        server_url: &str,
        kind: AccountKind,
        login_name: &str,
        password: &str,
        replace: Option<&str>,
    ) -> Result<DavAccount, PortableError> {
        let login_name = login_name.trim();
        let host = path::url_host(server_url).to_string();
        let rejected = |error: PortableError| {
            if error.kind == PortableErrorKind::SignInRequired {
                PortableError::new(
                    PortableErrorKind::SignInRequired,
                    format!("That user name and password did not work on {host}"),
                )
            } else {
                error
            }
        };
        let account = match kind {
            AccountKind::Nextcloud => {
                let (user_id, display) = login_flow::user_info(
                    self.transport.as_ref(),
                    server_url,
                    login_name,
                    password,
                )
                .map_err(rejected)?;
                let display_name = match display.filter(|name| !name.trim().is_empty()) {
                    Some(name) => format!("{name} on {host}"),
                    None => host.clone(),
                };
                DavAccount::nextcloud(
                    super::random_id(),
                    display_name,
                    server_url,
                    login_name.to_string(),
                    user_id,
                )
            }
            AccountKind::Webdav => DavAccount::webdav(
                super::random_id(),
                format!("{login_name} on {host}"),
                server_url,
                login_name.to_string(),
            ),
        };
        login_flow::check_access(
            self.transport.as_ref(),
            &account.dav_url,
            login_name,
            password,
        )?;
        self.save(account, password, replace)
    }

    /// Store the password, then the account. An account for the same files
    /// and user is updated rather than added twice.
    fn save(
        &self,
        mut account: DavAccount,
        password: &str,
        replace: Option<&str>,
    ) -> Result<DavAccount, PortableError> {
        let existing = replace.and_then(|id| self.accounts.get(id)).or_else(|| {
            self.accounts.list().into_iter().find(|existing| {
                existing.dav_url == account.dav_url && existing.login_name == account.login_name
            })
        });
        let is_new = existing.is_none();
        // The password being replaced, so a Nextcloud app password Drift no
        // longer holds can be revoked once the new one is saved.
        let replaced = existing.as_ref().and_then(|existing| {
            if existing.kind != AccountKind::Nextcloud {
                return None;
            }
            let old = self.secrets.read(&existing.id).ok().flatten()?;
            (old != password).then(|| (existing.clone(), old))
        });
        if let Some(existing) = existing {
            account.id = existing.id;
        }
        self.secrets
            .write(&account.id, &account.login_name, password)?;
        if let Err(error) = self.accounts.upsert(account.clone()) {
            if is_new {
                let _ = self.secrets.delete(&account.id);
            }
            return Err(PortableError::other(format!(
                "Could not save the server list: {error}"
            )));
        }
        if let Some(backend) = &self.backend {
            backend.forget(&account.id);
        }
        if let Some((old_account, old_password)) = replaced {
            // Best effort. Nextcloud refuses this for a login password, which
            // is not an app password and must not be revoked anyway.
            let _ = login_flow::revoke(self.transport.as_ref(), &old_account, &old_password);
        }
        Ok(account)
    }

    /// Sign out and remove an account: revoke a Nextcloud app password on
    /// the server (best effort), delete the saved password and drop the
    /// account. Blocks on the revoke request.
    pub fn remove(&self, id: &str) -> Result<Removed, PortableError> {
        let account = self.accounts.get(id).ok_or_else(|| {
            PortableError::new(
                PortableErrorKind::NotFound,
                "That server is already removed",
            )
        })?;
        let mut warning = None;
        if account.kind == AccountKind::Nextcloud {
            if let Ok(Some(password)) = self.secrets.read(id) {
                if let Err(error) = login_flow::revoke(self.transport.as_ref(), &account, &password)
                {
                    // A rejected password is already useless; anything else
                    // leaves an app password the user may want to revoke.
                    if error.kind != PortableErrorKind::SignInRequired {
                        warning = Some(format!(
                            "{} could not be told to forget Drift's app password ({}). You can \
                             revoke it under Settings > Security in Nextcloud.",
                            path::url_host(&account.server_url),
                            error.message
                        ));
                    }
                }
            }
        }
        if let Err(error) = self.secrets.delete(id) {
            warning.get_or_insert(error.message);
        }
        self.accounts.remove(id).map_err(|error| {
            PortableError::other(format!("Could not save the server list: {error}"))
        })?;
        if let Some(backend) = &self.backend {
            backend.forget(id);
        }
        Ok(Removed { account, warning })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webdav::secrets::MemorySecretStore;
    use crate::webdav::transport::fake::FakeTransport;
    use crate::webdav::transport::TransportError;

    const USER_JSON: &str = r#"{"ocs":{"meta":{"status":"ok","statuscode":100},"data":{"id":"jane","display-name":"Jane Doe"}}}"#;
    const MULTISTATUS: &str = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;

    fn manager(
        fake: &FakeTransport,
        accounts: Vec<DavAccount>,
    ) -> (ServerManager, Arc<MemorySecretStore>, Arc<AccountStore>) {
        let secrets = Arc::new(MemorySecretStore::new());
        let store = AccountStore::in_memory(accounts);
        let manager = ServerManager::with_transport(
            store.clone(),
            secrets.clone(),
            None,
            Arc::new(fake.clone()),
        );
        (manager, secrets, store)
    }

    fn cloud(id: &str) -> DavAccount {
        DavAccount::nextcloud(
            id.into(),
            "Jane Doe on cloud.example.com".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        )
    }

    #[test]
    fn an_app_password_sign_in_saves_the_account_and_its_password() {
        let fake = FakeTransport::new();
        fake.respond(200, USER_JSON).respond(207, MULTISTATUS);
        let (manager, secrets, store) = manager(&fake, Vec::new());
        let account = manager
            .sign_in_with_password(
                "https://cloud.example.com",
                AccountKind::Nextcloud,
                " jane ",
                "app-pw",
                None,
            )
            .unwrap();
        assert_eq!(account.display_name, "Jane Doe on cloud.example.com");
        assert_eq!(account.login_name, "jane");
        assert_eq!(store.list(), vec![account.clone()]);
        assert_eq!(
            secrets.read(&account.id).unwrap().as_deref(),
            Some("app-pw")
        );
        let requests = fake.requests();
        assert_eq!(requests[1].method, "PROPFIND");
        assert_eq!(
            requests[1].url,
            "https://cloud.example.com/remote.php/dav/files/jane/"
        );
        assert_eq!(requests[1].header("Depth"), Some("0"));
    }

    #[test]
    fn a_wrong_password_saves_nothing_and_says_so() {
        let fake = FakeTransport::new();
        fake.respond(401, "");
        let (manager, _, store) = manager(&fake, Vec::new());
        let error = manager
            .sign_in_with_password(
                "https://nas.example.com/dav",
                AccountKind::Webdav,
                "me",
                "wrong",
                None,
            )
            .unwrap_err();
        assert_eq!(error.kind, PortableErrorKind::SignInRequired);
        assert_eq!(
            error.message,
            "That user name and password did not work on nas.example.com"
        );
        assert!(store.list().is_empty());
    }

    #[test]
    fn a_web_page_is_not_a_webdav_folder() {
        let fake = FakeTransport::new();
        fake.respond(200, "<html></html>").respond(405, "");
        let (manager, _, store) = manager(&fake, Vec::new());
        for _ in 0..2 {
            let error = manager
                .sign_in_with_password("https://example.com", AccountKind::Webdav, "me", "pw", None)
                .unwrap_err();
            assert_eq!(error.kind, PortableErrorKind::NotSupported);
            assert!(
                error.message.contains("no WebDAV folder"),
                "{}",
                error.message
            );
        }
        assert!(store.list().is_empty());
    }

    #[test]
    fn signing_in_again_keeps_the_account_id() {
        let fake = FakeTransport::new();
        fake.respond(207, MULTISTATUS).respond(207, MULTISTATUS);
        let nas = DavAccount::webdav(
            "old".into(),
            "me on nas".into(),
            "https://nas/dav",
            "me".into(),
        );
        let (manager, secrets, store) = manager(&fake, vec![nas]);
        let again = manager
            .sign_in_with_password(
                "https://nas/dav",
                AccountKind::Webdav,
                "me",
                "pw2",
                Some("old"),
            )
            .unwrap();
        assert_eq!(again.id, "old");
        assert_eq!(secrets.read("old").unwrap().as_deref(), Some("pw2"));
        // Adding the same files and user again updates the account too.
        let same = manager
            .sign_in_with_password("https://nas/dav/", AccountKind::Webdav, "me", "pw3", None)
            .unwrap();
        assert_eq!(same.id, "old");
        assert_eq!(store.list().len(), 1);
        assert_eq!(secrets.read("old").unwrap().as_deref(), Some("pw3"));
    }

    #[test]
    fn signing_in_again_to_nextcloud_revokes_the_replaced_app_password() {
        let fake = FakeTransport::new();
        fake.respond(200, USER_JSON)
            .respond(207, MULTISTATUS)
            .respond(200, r#"{"ocs":{"data":[]}}"#);
        let (manager, secrets, _) = manager(&fake, vec![cloud("a1")]);
        secrets.write("a1", "jane", "old-pw").unwrap();
        let again = manager
            .sign_in_with_password(
                "https://cloud.example.com",
                AccountKind::Nextcloud,
                "jane",
                "new-pw",
                Some("a1"),
            )
            .unwrap();
        assert_eq!(again.id, "a1");
        assert_eq!(secrets.read("a1").unwrap().as_deref(), Some("new-pw"));
        let requests = fake.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[2].method, "DELETE");
        assert_eq!(
            requests[2].url,
            "https://cloud.example.com/ocs/v2.php/core/apppassword"
        );
        // The revoke signs in with the old password, never the new one.
        assert_eq!(
            requests[2].header("Authorization"),
            Some("Basic amFuZTpvbGQtcHc=")
        );
    }

    #[test]
    fn removing_revokes_the_app_password_and_forgets_everything() {
        let fake = FakeTransport::new();
        fake.respond(200, r#"{"ocs":{"data":[]}}"#);
        let (manager, secrets, store) = manager(&fake, vec![cloud("a1")]);
        secrets.write("a1", "jane", "app-pw").unwrap();
        let removed = manager.remove("a1").unwrap();
        assert_eq!(removed.account.id, "a1");
        assert!(removed.warning.is_none());
        assert!(store.list().is_empty());
        assert_eq!(secrets.read("a1").unwrap(), None);
        assert_eq!(fake.requests()[0].method, "DELETE");
        assert_eq!(
            manager.remove("a1").unwrap_err().kind,
            PortableErrorKind::NotFound
        );
    }

    #[test]
    fn an_unreachable_server_is_still_removed_with_a_warning() {
        let fake = FakeTransport::new();
        fake.fail(TransportError::Unreachable("refused".into()));
        let (manager, secrets, store) = manager(&fake, vec![cloud("a1")]);
        secrets.write("a1", "jane", "app-pw").unwrap();
        let removed = manager.remove("a1").unwrap();
        let warning = removed.warning.unwrap();
        assert!(warning.contains("cloud.example.com"), "{warning}");
        assert!(store.list().is_empty());
        assert_eq!(secrets.read("a1").unwrap(), None);
    }

    #[test]
    fn plain_webdav_accounts_are_removed_without_a_request() {
        let fake = FakeTransport::new();
        let nas = DavAccount::webdav(
            "n1".into(),
            "me on nas".into(),
            "https://nas/dav",
            "me".into(),
        );
        let (manager, secrets, _) = manager(&fake, vec![nas]);
        secrets.write("n1", "me", "pw").unwrap();
        assert!(manager.remove("n1").unwrap().warning.is_none());
        assert!(fake.requests().is_empty());
    }
}
