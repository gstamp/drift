//! Tests against a real Nextcloud server. Each one returns early, passing,
//! unless these are set:
//!
//! - `DRIFT_NEXTCLOUD_TEST_URL`: the server's base URL
//! - `DRIFT_NEXTCLOUD_TEST_USER`: the login name
//! - `DRIFT_NEXTCLOUD_TEST_APP_PASSWORD`: an app password for it
//!
//! The server is expected to hold `Small/` (with files), `Empty/`,
//! `Many-1k/`, `Many-10k/` and `Big/big.bin`. Tests work in a uniquely named
//! scratch folder that is deleted afterwards, even when a test fails.
//!
//! Any other WebDAV server can run the file round trip as a plain account
//! with `DRIFT_WEBDAV_TEST_URL` (the files URL), `DRIFT_WEBDAV_TEST_USER`
//! and `DRIFT_WEBDAV_TEST_PASSWORD`.

use std::sync::Arc;
use std::time::Instant;

use super::accounts::{AccountStore, DavAccount};
use super::login_flow;
use super::secrets::{MemorySecretStore, SecretStore};
use super::transport::{DavTransport, UreqTransport};
use super::WebDavBackend;
use crate::portable_devices::{PortableBackend, PortableEntry, PortableSession};

struct Live {
    backend: WebDavBackend,
    device_id: String,
}

fn live(kind: super::accounts::AccountKind) -> Option<Live> {
    let url = std::env::var("DRIFT_NEXTCLOUD_TEST_URL").ok()?;
    let user = std::env::var("DRIFT_NEXTCLOUD_TEST_USER").ok()?;
    let password = std::env::var("DRIFT_NEXTCLOUD_TEST_APP_PASSWORD").ok()?;
    let transport = UreqTransport::new();
    let (user_id, _) = login_flow::user_info(&transport, &url, &user, &password)
        .unwrap_or_else(|error| panic!("could not look up the test user: {error}"));
    let nextcloud = DavAccount::nextcloud(
        super::random_id(),
        "Live test".into(),
        &login_flow::normalize_server_url(&url),
        user.clone(),
        user_id,
    );
    let account = match kind {
        super::accounts::AccountKind::Nextcloud => nextcloud,
        // The same server seen as plain WebDAV: no chunked uploads.
        super::accounts::AccountKind::Webdav => DavAccount::webdav(
            nextcloud.id.clone(),
            "Live test (plain)".into(),
            &nextcloud.dav_url,
            user,
        ),
    };
    Some(backend_for(account, &password, transport))
}

fn plain_live() -> Option<Live> {
    let url = std::env::var("DRIFT_WEBDAV_TEST_URL").ok()?;
    let user = std::env::var("DRIFT_WEBDAV_TEST_USER").ok()?;
    let password = std::env::var("DRIFT_WEBDAV_TEST_PASSWORD").ok()?;
    let account = DavAccount::webdav(super::random_id(), "Plain".into(), &url, user);
    Some(backend_for(account, &password, UreqTransport::new()))
}

fn backend_for(account: DavAccount, password: &str, transport: UreqTransport) -> Live {
    let secrets = Arc::new(MemorySecretStore::new());
    secrets
        .write(&account.id, &account.login_name, password)
        .unwrap();
    let device_id = account.device_id();
    let transport: Arc<dyn DavTransport> = Arc::new(transport);
    let backend = WebDavBackend::with_transport(
        AccountStore::in_memory(vec![account]),
        secrets,
        Box::new(move |_| transport.clone()),
    );
    Live { backend, device_id }
}

fn session(live: &Live) -> Box<dyn PortableSession> {
    live.backend.open(&live.device_id).unwrap()
}

fn list(session: &mut dyn PortableSession, folder: &str) -> Vec<PortableEntry> {
    let mut rows = Vec::new();
    session
        .list(folder, &mut |chunk| rows.extend(chunk))
        .unwrap();
    rows
}

fn names(rows: &[PortableEntry]) -> Vec<&str> {
    rows.iter().map(|row| row.name.as_str()).collect()
}

/// A scratch folder deleted on drop.
struct Scratch<'a> {
    live: &'a Live,
    path: String,
}

impl<'a> Scratch<'a> {
    fn new(live: &'a Live, label: &str) -> Self {
        let name = format!("drift-live-{label}-{}", &super::random_id()[..12]);
        let path = session(live).create_folder("/", &name).unwrap();
        Self { live, path }
    }
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        if let Ok(mut session) = self.live.backend.open(&self.live.device_id) {
            let _ = session.delete(&self.path, true);
        }
    }
}

fn pattern(size: usize, seed: u8) -> Vec<u8> {
    (0..size)
        .map(|index| (index as u32).wrapping_mul(2_654_435_761).to_le_bytes()[0] ^ seed)
        .collect()
}

fn upload(session: &mut dyn PortableSession, folder: &str, name: &str, data: &[u8]) -> String {
    let mut writer = session
        .create_file(folder, name, data.len() as u64)
        .unwrap();
    for piece in data.chunks(writer.chunk_size()) {
        writer.write_chunk(piece).unwrap();
    }
    writer.commit().unwrap()
}

fn download(session: &mut dyn PortableSession, id: &str) -> Vec<u8> {
    let mut reader = session.read(id).unwrap();
    let mut buffer = vec![0u8; reader.chunk_size()];
    let mut data = Vec::new();
    loop {
        let count = reader.read_chunk(&mut buffer).unwrap();
        if count == 0 {
            return data;
        }
        data.extend_from_slice(&buffer[..count]);
    }
}

#[test]
fn live_lists_the_fixture_folders() {
    let Some(live) = live(super::accounts::AccountKind::Nextcloud) else {
        return;
    };
    let mut session = session(&live);
    let root = list(session.as_mut(), "DEVICE");
    assert_eq!(names(&root), ["Files"]);
    let top = list(session.as_mut(), "/");
    for folder in ["Small", "Empty", "Big"] {
        assert!(
            top.iter().any(|row| row.name == folder && row.is_folder),
            "{folder} missing from {:?}",
            names(&top)
        );
    }
    let small = list(session.as_mut(), "/Small");
    assert!(!small.is_empty());
    assert!(small.iter().all(|row| row.object_id.starts_with("/Small/")));
    assert!(list(session.as_mut(), "/Empty").is_empty());
    let info = session.storage_info("/").unwrap();
    eprintln!(
        "live: quota free {:?} capacity {:?}",
        info.free_bytes, info.capacity
    );
    for folder in ["/Many-1k", "/Many-10k"] {
        let started = Instant::now();
        let mut chunks = 0;
        let mut rows = 0;
        if session
            .list(folder, &mut |chunk| {
                chunks += 1;
                rows += chunk.len();
            })
            .is_ok()
        {
            eprintln!(
                "live: {folder}: {rows} rows in {chunks} chunks, {:?}",
                started.elapsed()
            );
        }
    }
}

#[test]
fn live_round_trips_files_and_folders() {
    if let Some(live) = live(super::accounts::AccountKind::Nextcloud) {
        round_trip(&live);
    }
}

#[test]
fn live_plain_webdav_round_trips_files_and_folders() {
    if let Some(live) = plain_live() {
        round_trip(&live);
    }
}

/// Folders, a small file and a file above the chunk size: create, read back,
/// refuse to overwrite, rename, move, list, delete.
fn round_trip(live: &Live) {
    let scratch = Scratch::new(live, "ops");
    let mut session = session(live);
    let folder = session
        .create_folder(&scratch.path, "sub folder #1")
        .unwrap();
    assert!(session
        .create_folder(&scratch.path, "sub folder #1")
        .is_err());

    let small = pattern(4096, 1);
    let small_id = upload(
        session.as_mut(),
        &scratch.path,
        "small & odd + #name %.bin",
        &small,
    );
    assert!(upload_fails(
        session.as_mut(),
        &scratch.path,
        "small & odd + #name %.bin"
    ));
    assert_eq!(download(session.as_mut(), &small_id), small);

    let big = pattern(25 * 1024 * 1024 + 17, 2);
    let started = Instant::now();
    let big_id = upload(session.as_mut(), &scratch.path, "big 相片.bin", &big);
    eprintln!("live: upload of 25 MiB took {:?}", started.elapsed());
    let started = Instant::now();
    assert_eq!(download(session.as_mut(), &big_id), big);
    eprintln!("live: download of 25 MiB took {:?}", started.elapsed());

    let renamed = session.rename(&small_id, "renamed.bin").unwrap();
    assert_eq!(renamed, format!("{}/renamed.bin", scratch.path));
    let moved = session.move_object(&renamed, &folder).unwrap();
    assert_eq!(moved, format!("{folder}/renamed.bin"));
    assert_eq!(download(session.as_mut(), &moved), small);

    let rows = list(session.as_mut(), &scratch.path);
    let mut listed = names(&rows);
    listed.sort();
    assert_eq!(listed, ["big 相片.bin", "sub folder #1"]);
    let big_row = rows.iter().find(|row| row.name == "big 相片.bin").unwrap();
    assert_eq!(big_row.size, Some(big.len() as u64));

    session.delete(&big_id, false).unwrap();
    session.delete(&folder, true).unwrap();
    assert!(list(session.as_mut(), &scratch.path).is_empty());
}

fn upload_fails(session: &mut dyn PortableSession, folder: &str, name: &str) -> bool {
    let Ok(mut writer) = session.create_file(folder, name, 1) else {
        return true;
    };
    if writer.write_chunk(b"x").is_err() {
        writer.revert();
        return true;
    }
    writer.commit().is_err()
}

#[test]
fn live_reverted_chunked_upload_leaves_nothing() {
    let Some(live) = live(super::accounts::AccountKind::Nextcloud) else {
        return;
    };
    let scratch = Scratch::new(&live, "revert");
    let mut session = session(&live);
    let data = pattern(12 * 1024 * 1024, 3);
    let mut writer = session
        .create_file(&scratch.path, "partial.bin", 30 * 1024 * 1024)
        .unwrap();
    for piece in data.chunks(writer.chunk_size()) {
        writer.write_chunk(piece).unwrap();
    }
    writer.revert();
    assert!(list(session.as_mut(), &scratch.path).is_empty());
}

#[test]
fn live_plain_webdav_spooled_upload() {
    let Some(live) = live(super::accounts::AccountKind::Webdav) else {
        return;
    };
    let scratch = Scratch::new(&live, "plain");
    let mut session = session(&live);
    let data = pattern(12 * 1024 * 1024 + 5, 4);
    let id = upload(session.as_mut(), &scratch.path, "spooled.bin", &data);
    assert_eq!(download(session.as_mut(), &id), data);
}
