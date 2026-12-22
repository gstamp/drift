//! WebDAV and Nextcloud servers, shown as portable devices.
//!
//! Each configured account is one "device" with the ID `dav:<account id>`.
//! Its root lists one storage, `Files`, and below that object IDs are server
//! paths (`session.rs`). Panels, transfers, previews and the device worker
//! use it through [`PortableBackend`] exactly as they use a phone.
//!
//! Nothing here touches the network until a panel opens a server: discovery
//! only reads the account list, and the HTTP agent with its TLS connector is
//! built on the first request.
//!
//! Adding, signing in to and removing accounts goes through
//! [`manager::ServerManager`], which the add-server dialog, the sidebar and
//! the options page call.
//!
//! Uploads use `If-None-Match: *` and replacements conditionally delete the
//! old item with `If-Match` using the ETag from the preceding listing, so
//! concurrent server edits are not silently overwritten. WebDAV locking and
//! Nextcloud trash, versions and sharing are intentionally not used; the
//! scope and limitations are documented in `docs/webdav.md`.

pub mod accounts;
mod client;
pub mod login_flow;
pub mod manager;
pub(crate) mod path;
mod propfind;
pub mod secrets;
mod session;
pub mod transport;
mod upload;

#[cfg(test)]
mod live_tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use self::accounts::{AccountKind, AccountStore, DavAccount};
use self::client::DavClient;
use self::secrets::SecretStore;
use self::session::DavSession;
use self::transport::{DavTransport, UreqTransport};
use crate::portable_devices::{
    DeviceKind, PortableBackend, PortableDevice, PortableError, PortableErrorKind, PortableSession,
};

/// Device IDs of server accounts start with this.
pub const DEVICE_PREFIX: &str = "dav:";

pub fn is_server_device(device_id: &str) -> bool {
    device_id.starts_with(DEVICE_PREFIX)
}

/// Makes the HTTP transport for an account. Tests swap in a fake.
pub type TransportFactory = dyn Fn(&DavAccount) -> Arc<dyn DavTransport> + Send + Sync;

/// The backend for every configured server account.
pub struct WebDavBackend {
    accounts: Arc<AccountStore>,
    secrets: Arc<dyn SecretStore>,
    factory: Box<TransportFactory>,
    /// One signed-in client per account, so its connections stay alive
    /// across sessions. Rebuilt when the account's settings change.
    clients: Mutex<HashMap<String, Arc<DavClient>>>,
    /// Server folders whose contents changed, so the window reads them again.
    changed: Mutex<Vec<String>>,
}

impl WebDavBackend {
    pub fn new(accounts: Arc<AccountStore>, secrets: Arc<dyn SecretStore>) -> Self {
        Self::with_transport(
            accounts,
            secrets,
            Box::new(|_| Arc::new(UreqTransport::new()) as Arc<dyn DavTransport>),
        )
    }

    pub fn with_transport(
        accounts: Arc<AccountStore>,
        secrets: Arc<dyn SecretStore>,
        factory: Box<TransportFactory>,
    ) -> Self {
        Self {
            accounts,
            secrets,
            factory,
            clients: Mutex::new(HashMap::new()),
            changed: Mutex::new(Vec::new()),
        }
    }

    /// Drop the cached connection for an account, so the next session reads
    /// its password again. Call after signing in again or removing it.
    pub fn forget(&self, account_id: &str) {
        self.clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
    }

    fn client(&self, account: DavAccount) -> Result<Arc<DavClient>, PortableError> {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(client) = clients.get(&account.id) {
            if client.account == account {
                return Ok(client.clone());
            }
        }
        let password = self.secrets.read(&account.id)?.ok_or_else(|| {
            PortableError::new(
                PortableErrorKind::SignInRequired,
                format!(
                    "Drift has no saved sign-in for {}. Sign in again.",
                    account.display_name
                ),
            )
        })?;
        let transport = (self.factory)(&account);
        let id = account.id.clone();
        let client = Arc::new(DavClient::new(account, &password, transport));
        clients.insert(id, client.clone());
        Ok(client)
    }
}

/// The account's files: the one storage below a server device's root. The
/// sidebar opens this rather than the device root.
pub fn files_location(device: &PortableDevice) -> crate::portable_devices::PortableItemRef {
    device
        .root()
        .child(session::STORAGE_ID, session::STORAGE_NAME)
}

/// The location of `server_path` on a server device. Server object IDs are
/// paths, so the whole ancestor chain follows from the path alone.
pub fn item_at(
    device_id: &str,
    device_name: &str,
    server_path: &str,
) -> crate::portable_devices::PortableItemRef {
    let mut item = crate::portable_devices::PortableItemRef::device_root(device_id, device_name)
        .child(session::STORAGE_ID, session::STORAGE_NAME);
    let mut current = String::new();
    for segment in path::normalize(server_path)
        .split('/')
        .filter(|segment| !segment.is_empty())
    {
        current = path::join(&current, segment);
        item = item.child(current.clone(), segment);
    }
    item
}

/// A server folder or file that was renamed or moved: `from` and `to` are
/// server paths on `device_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPathMove {
    pub device_id: String,
    pub device_name: String,
    pub from: String,
    pub to: String,
}

impl ServerPathMove {
    /// The location key for `key` after this move, or `None` when `key` is
    /// not at or below the moved item.
    pub fn remap_key(&self, key: &str) -> Option<String> {
        let item = crate::portable_devices::parse_location_key(key)?;
        self.remap(&item).map(|item| item.key())
    }

    pub fn remap(
        &self,
        item: &crate::portable_devices::PortableItemRef,
    ) -> Option<crate::portable_devices::PortableItemRef> {
        if item.device_id != self.device_id || item.ancestors.len() < 2 {
            return None;
        }
        let from = path::normalize(&self.from);
        if from == session::STORAGE_ID {
            return None;
        }
        let rest = if item.object_id == from {
            ""
        } else {
            item.object_id
                .strip_prefix(&from)
                .filter(|rest| rest.starts_with('/'))?
        };
        let to = format!("{}{rest}", path::normalize(&self.to));
        Some(item_at(&self.device_id, &item.device_name, &to))
    }
}

pub fn device_for(account: &DavAccount) -> PortableDevice {
    PortableDevice {
        id: account.device_id(),
        name: account.display_name.clone(),
        manufacturer: None,
        kind: match account.kind {
            AccountKind::Nextcloud => DeviceKind::Nextcloud,
            AccountKind::Webdav => DeviceKind::WebDav,
        },
    }
}

impl PortableBackend for WebDavBackend {
    fn note_changed(&self, folder: &crate::portable_devices::PortableItemRef) {
        let key = folder.key();
        let mut changed = self
            .changed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !changed.contains(&key) {
            changed.push(key);
        }
    }

    fn take_changed(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .changed
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        )
    }

    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
        Ok(self.accounts.list().iter().map(device_for).collect())
    }

    fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
        let account = device_id
            .strip_prefix(DEVICE_PREFIX)
            .and_then(|id| self.accounts.get(id))
            .ok_or_else(|| {
                PortableError::new(
                    PortableErrorKind::Disconnected,
                    "This server account was removed",
                )
            })?;
        Ok(Box::new(DavSession::new(self.client(account)?)))
    }
}

/// A random hex ID for accounts and upload folders. Not for secrets.
pub fn random_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut id = String::with_capacity(32);
    for _ in 0..2 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        hasher.write_u32(std::process::id());
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        id.push_str(&format!("{:016x}", hasher.finish()));
    }
    id
}

#[cfg(test)]
mod tests {
    use super::secrets::MemorySecretStore;
    use super::transport::fake::FakeTransport;
    use super::*;
    use crate::portable_devices::mock::MockBackend;
    use crate::portable_devices::routed::RoutedBackend;

    #[test]
    fn server_locations_follow_a_renamed_or_moved_folder() {
        let photos_2024 = item_at("dav:a1", "Home cloud", "/Photos/2024/a b.jpg");
        assert_eq!(photos_2024.object_id, "/Photos/2024/a b.jpg");
        assert_eq!(
            photos_2024.display_path(),
            "Home cloud/Files/Photos/2024/a b.jpg"
        );
        assert_eq!(photos_2024.parent().unwrap().object_id, "/Photos/2024");

        let rename = ServerPathMove {
            device_id: "dav:a1".into(),
            device_name: "Home cloud".into(),
            from: "/Photos".into(),
            to: "/Pics".into(),
        };
        let moved = rename.remap(&photos_2024).unwrap();
        assert_eq!(moved.object_id, "/Pics/2024/a b.jpg");
        assert_eq!(moved.display_path(), "Home cloud/Files/Pics/2024/a b.jpg");
        assert_eq!(
            rename.remap_key(&item_at("dav:a1", "Home cloud", "/Photos").key()),
            Some(item_at("dav:a1", "Home cloud", "/Pics").key())
        );
        // A sibling that only shares a prefix, another server, the storage
        // and a plain filesystem path are left alone.
        for untouched in [
            item_at("dav:a1", "Home cloud", "/Photos old/x").key(),
            item_at("dav:b2", "Other", "/Photos/x").key(),
            item_at("dav:a1", "Home cloud", "/").key(),
            r"C:\Photos".to_string(),
        ] {
            assert_eq!(rename.remap_key(&untouched), None, "{untouched}");
        }

        let into_folder = ServerPathMove {
            to: "/Archive/Photos".into(),
            ..rename
        };
        assert_eq!(
            into_folder.remap(&photos_2024).unwrap().object_id,
            "/Archive/Photos/2024/a b.jpg"
        );
    }

    fn cloud() -> DavAccount {
        DavAccount::nextcloud(
            "a1".into(),
            "Home cloud".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        )
    }

    fn backend(
        fake: &FakeTransport,
        accounts: Arc<AccountStore>,
    ) -> (WebDavBackend, Arc<MemorySecretStore>) {
        let secrets = Arc::new(MemorySecretStore::new());
        let transport = fake.clone();
        let backend = WebDavBackend::with_transport(
            accounts,
            secrets.clone(),
            Box::new(move |_| Arc::new(transport.clone()) as Arc<dyn DavTransport>),
        );
        (backend, secrets)
    }

    #[test]
    fn discovery_lists_accounts_without_any_request() {
        let fake = FakeTransport::new();
        let nas = DavAccount::webdav("b2".into(), "NAS".into(), "https://nas/dav", "me".into());
        let (backend, _) = backend(&fake, AccountStore::in_memory(vec![cloud(), nas]));
        let devices = backend.discover().unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "dav:a1");
        assert_eq!(devices[0].kind, DeviceKind::Nextcloud);
        assert_eq!(devices[0].file_entry().view.kind.as_ref(), "Nextcloud");
        assert_eq!(devices[1].kind, DeviceKind::WebDav);
        assert_eq!(devices[1].file_entry().view.kind.as_ref(), "WebDAV server");
        assert!(fake.requests().is_empty());
    }

    fn replace_server_file(fake: &FakeTransport) -> crate::portable_transfer::TransferResult {
        let (backend, secrets) = backend(fake, AccountStore::in_memory(vec![cloud()]));
        secrets.write("a1", "jane", "pw").unwrap();
        let dir = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-webdav-conflict-{}-{}",
            std::process::id(),
            random_id()
        )));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("a.txt");
        std::fs::write(&source, b"new content").unwrap();
        let never = || false;
        let ignore = |_, _| {};
        let answers = HashMap::from([(source.clone(), crate::fs::ConflictChoice::Replace)]);
        let outcome = crate::portable_transfer::pc_to_device(
            &backend,
            std::slice::from_ref(&source),
            &item_at("dav:a1", "Home cloud", "/Docs"),
            crate::fs::TransferMode::Copy,
            Some(&answers),
            &crate::portable_transfer::Control {
                cancelled: &never,
                progress: &ignore,
            },
        );
        match outcome {
            crate::portable_transfer::Outcome::Done(result) => result,
            crate::portable_transfer::Outcome::Ask(_) => panic!("unexpected name-clash question"),
        }
    }

    fn respond_to_server_replacement(fake: &FakeTransport, cleanup: u16) {
        fake.respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        )
        .respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Docs/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/Docs/a.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"v1"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        )
        .respond(201, "")
        .respond(412, "")
        .respond(cleanup, "");
    }

    #[test]
    fn replacing_a_server_file_reports_a_conflict_when_its_etag_changed() {
        let fake = FakeTransport::new();
        respond_to_server_replacement(&fake, 204);
        let result = replace_server_file(&fake);
        assert_eq!(result.report.completed, 0);
        assert!(
            result.report.failures[0].contains("changed on the server"),
            "{:?}",
            result.report.failures
        );
        let requests = fake.requests();
        assert_eq!(requests.len(), 5);
        assert_eq!(requests[2].method, "PUT");
        assert_eq!(requests[2].header("If-None-Match"), Some("*"));
        assert_eq!(requests[3].method, "DELETE");
        assert_eq!(requests[3].header("If-Match"), Some("\"v1\""));
        assert_eq!(requests[4].method, "DELETE");
        assert_eq!(requests[4].url, requests[2].url);
        assert_eq!(requests[4].header("If-Match"), None);
    }

    #[test]
    fn a_failed_cleanup_after_a_replacement_conflict_is_reported() {
        let fake = FakeTransport::new();
        respond_to_server_replacement(&fake, 500);
        let result = replace_server_file(&fake);
        let failure = &result.report.failures[0];
        assert!(failure.contains("changed on the server"), "{failure}");
        assert!(
            failure.contains("could not remove temporary copy a.txt.drift-partial"),
            "{failure}"
        );
    }

    #[test]
    fn accounts_added_at_runtime_show_on_the_next_discovery() {
        let fake = FakeTransport::new();
        let accounts = AccountStore::in_memory(Vec::new());
        let (backend, _) = backend(&fake, accounts.clone());
        assert!(backend.discover().unwrap().is_empty());
        accounts.upsert(cloud()).unwrap();
        assert_eq!(backend.discover().unwrap()[0].id, "dav:a1");
        accounts.remove("a1").unwrap();
        assert!(backend.discover().unwrap().is_empty());
        assert_eq!(
            backend.open("dav:a1").err().map(|error| error.kind),
            Some(PortableErrorKind::Disconnected)
        );
    }

    #[test]
    fn opening_needs_a_saved_password_and_reuses_the_client() {
        let fake = FakeTransport::new();
        let (backend, secrets) = backend(&fake, AccountStore::in_memory(vec![cloud()]));
        let missing = backend.open("dav:a1").err().unwrap();
        assert_eq!(missing.kind, PortableErrorKind::SignInRequired);
        assert!(missing.message.contains("Sign in again"));

        secrets.write("a1", "jane", "pw").unwrap();
        fake.respond(201, "").respond(201, "");
        backend
            .open("dav:a1")
            .unwrap()
            .create_folder("/", "x")
            .unwrap();
        // A changed password is only read after `forget`.
        secrets.write("a1", "jane", "pw2").unwrap();
        backend
            .open("dav:a1")
            .unwrap()
            .create_folder("/", "y")
            .unwrap();
        let requests = fake.requests();
        assert_eq!(
            requests[0].header("Authorization"),
            requests[1].header("Authorization")
        );
        backend.forget("a1");
        fake.respond(201, "");
        backend
            .open("dav:a1")
            .unwrap()
            .create_folder("/", "z")
            .unwrap();
        assert_ne!(
            fake.requests()[2].header("Authorization"),
            requests[0].header("Authorization")
        );
    }

    #[test]
    fn the_router_merges_phones_and_servers_and_routes_by_prefix() {
        let fake = FakeTransport::new();
        let (servers, secrets) = backend(&fake, AccountStore::in_memory(vec![cloud()]));
        secrets.write("a1", "jane", "pw").unwrap();
        let phone = MockBackend::phone();
        let routed = RoutedBackend::new(Arc::new(phone.clone()), Arc::new(servers));
        let devices = routed.discover().unwrap();
        let ids: Vec<&str> = devices.iter().map(|device| device.id.as_str()).collect();
        assert_eq!(ids, [crate::portable_devices::mock::DEVICE_ID, "dav:a1"]);
        assert_eq!(devices[0].kind, DeviceKind::Portable);

        // A phone ID goes to the phone backend, without a request.
        let mut rows = Vec::new();
        routed
            .open(crate::portable_devices::mock::DEVICE_ID)
            .unwrap()
            .list("DEVICE", &mut |chunk| rows.extend(chunk))
            .unwrap();
        assert_eq!(rows[0].name, "Internal shared storage");
        assert!(fake.requests().is_empty());

        // A server ID goes to the server backend.
        fake.respond(201, "");
        routed
            .open("dav:a1")
            .unwrap()
            .create_folder("/", "x")
            .unwrap();
        assert_eq!(fake.requests().len(), 1);

        // Change notices reach the backend that owns the folder.
        let folder = phone.storage_root();
        let server_folder =
            crate::portable_devices::PortableItemRef::device_root("dav:a1", "Home cloud")
                .child("/", "Files");
        routed.note_changed(&folder);
        routed.note_changed(&server_folder);
        assert_eq!(phone.take_changed(), vec![folder.key()]);
        assert_eq!(routed.take_changed(), vec![server_folder.key()]);
    }

    #[test]
    fn with_no_accounts_the_router_is_the_phone_backend() {
        let fake = FakeTransport::new();
        let (servers, _) = backend(&fake, AccountStore::in_memory(Vec::new()));
        let phone = MockBackend::phone();
        let routed = RoutedBackend::new(Arc::new(phone.clone()), Arc::new(servers));
        assert_eq!(routed.discover().unwrap(), phone.discover().unwrap());
        phone.unplug();
        assert!(routed.discover().unwrap().is_empty());
    }

    #[test]
    fn random_ids_differ() {
        let first = random_id();
        assert_eq!(first.len(), 32);
        assert_ne!(first, random_id());
    }
}
