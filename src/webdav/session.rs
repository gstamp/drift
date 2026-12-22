//! A WebDAV account seen through the portable-device port.
//!
//! The device root lists one storage, `Files`, whose object ID is `/`. Below
//! it, object IDs are decoded server paths. Because an ID is a path, rename
//! and move change it; both return the new ID.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::client::{body_error, DavClient};
use super::path;
use super::propfind::{self, DavItem, PROPFIND_BODY};
use super::transport::DavBody;
use super::upload::DavUpload;
use crate::portable_devices::{
    DeviceCaps, PortableEntry, PortableError, PortableErrorKind, PortableRead, PortableSession,
    PortableWrite, StorageAccess, StorageInfo, LISTING_CHUNK,
};

/// The object ID of the device root, as the portable layer spells it.
pub const DEVICE_ROOT: &str = "DEVICE";
/// The one storage below the device root: the account's files.
pub const STORAGE_ID: &str = "/";
pub const STORAGE_NAME: &str = "Files";
/// Quota read with a listing is reused this long, so the storage check the
/// device worker makes after each listing costs no extra round trip.
const QUOTA_REUSE: Duration = Duration::from_secs(30);
const READ_CHUNK: usize = 256 * 1024;

pub struct DavSession {
    client: Arc<DavClient>,
    quota: Option<(Instant, StorageInfo)>,
    /// Strong ETags from the latest listing in this session, keyed by path.
    /// A replacement lists the destination folder before deleting the old
    /// item, so `DELETE` can send `If-Match` and refuse to overwrite a file
    /// that changed on the server since it was seen.
    etags: HashMap<String, String>,
    /// Whether a listing showed the server treating paths case-insensitively
    /// (IIS answers in the stored case). Case-sensitive servers keep distinct
    /// items at `/A` and `/a`, so only enable folded matching after seeing it.
    case_insensitive: bool,
}

impl DavSession {
    pub fn new(client: Arc<DavClient>) -> Self {
        Self {
            client,
            quota: None,
            etags: HashMap::new(),
            case_insensitive: false,
        }
    }

    fn forget_etags(&mut self, path: &str) {
        let path = path::normalize(path);
        let ignore_case = self.case_insensitive;
        self.etags
            .retain(|cached, _| !is_at_or_under(cached, &path, ignore_case));
    }

    fn remember_etags(&mut self, items: &[DavItem]) {
        for item in items {
            let key = path::normalize(&item.path);
            match item.etag.as_deref().and_then(strong_etag) {
                Some(etag) => {
                    self.etags.insert(key, etag.to_string());
                }
                None => {
                    self.etags.remove(&key);
                }
            }
        }
    }

    fn etag_for(&self, target: &str) -> Option<String> {
        if let Some(etag) = self.etags.get(target) {
            return Some(etag.clone());
        }
        if !self.case_insensitive {
            return None;
        }
        // Case-insensitive servers (IIS) answer in the stored case, which
        // can differ from the object ID a panel or transfer holds. Use a
        // case-insensitive match only when it identifies one item.
        let target = target.to_lowercase();
        let mut matches = self
            .etags
            .iter()
            .filter(|(cached, _)| cached.to_lowercase() == target);
        let (_, etag) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(etag.clone())
    }

    fn propfind(&self, folder: &str, depth: &'static str) -> Result<Vec<DavItem>, PortableError> {
        let what = display_name(folder);
        let response = self.client.send(
            "PROPFIND",
            self.client.folder_url(folder),
            vec![
                ("Depth", depth.into()),
                ("Content-Type", "application/xml; charset=utf-8".into()),
            ],
            DavBody::Bytes(PROPFIND_BODY.as_bytes()),
        )?;
        if response.status != 207 {
            return Err(self.client.status_error(response.status, &what));
        }
        let host = self.client.host().to_string();
        let text = response
            .text()
            .map_err(|error| super::client::transport_error(error, &host))?;
        propfind::parse_multistatus(&text, &self.client.account.dav_url)
            .map_err(PortableError::other)
    }

    fn remember_quota(&mut self, item: &DavItem) {
        if item.quota_available.is_some() || item.quota_used.is_some() {
            self.quota = Some((Instant::now(), storage_info_from(item)));
        }
    }

    fn move_to(&mut self, from: &str, to: &str) -> Result<String, PortableError> {
        if from == STORAGE_ID {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "The server's files folder cannot be moved or renamed",
            ));
        }
        let response = self.client.send(
            "MOVE",
            self.client.url(from),
            vec![
                ("Destination", self.client.url(to)),
                ("Overwrite", "F".into()),
            ],
            DavBody::Empty,
        )?;
        match response.status {
            200..=299 => {
                let target = path::normalize(to);
                self.forget_etags(from);
                self.forget_etags(&target);
                Ok(target)
            }
            412 => Err(PortableError::other(format!(
                "{} already exists in {}",
                path::name_of(to),
                display_name(&path::parent_of(to))
            ))),
            status => Err(self.client.status_error(status, path::name_of(from))),
        }
    }

    fn copy_to(
        &mut self,
        from: &str,
        destination: &str,
        name: &str,
    ) -> Result<String, PortableError> {
        if from == STORAGE_ID {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "The server's files folder cannot be copied",
            ));
        }
        let target = path::join(destination, name);
        let response = self.client.send(
            "COPY",
            self.client.url(from),
            vec![
                ("Destination", self.client.url(&target)),
                ("Overwrite", "F".into()),
            ],
            DavBody::Empty,
        )?;
        match response.status {
            // 207 means part of a collection copy failed; remove what landed.
            207 => {
                let _ = self.delete(&target, true);
                Err(PortableError::other(format!(
                    "The server copied only part of {name}"
                )))
            }
            200..=299 => {
                self.forget_etags(&target);
                Ok(path::normalize(&target))
            }
            405 | 501 => Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "The server does not support copying",
            )),
            412 => Err(PortableError::other(format!(
                "{name} already exists in {}",
                display_name(destination)
            ))),
            status => Err(self.client.status_error(status, path::name_of(from))),
        }
    }
}

fn display_name(item: &str) -> String {
    match path::name_of(item) {
        "" => STORAGE_NAME.to_string(),
        name => name.to_string(),
    }
}

/// Whether `cached` is `path` or lives inside it. Paths are normalized. When
/// the server has shown itself to be case-insensitive, comparison ignores
/// case, as IIS can spell paths in any case.
fn is_at_or_under(cached: &str, path: &str, ignore_case: bool) -> bool {
    let (cached, path) = if ignore_case {
        (cached.to_lowercase(), path.to_lowercase())
    } else {
        (cached.to_string(), path.to_string())
    };
    path == STORAGE_ID
        || cached == path
        || cached
            .strip_prefix(&path)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `If-Match` uses strong comparison, so a weak ETag can never satisfy it.
/// Servers that only give weak ETags get an unconditional request instead.
fn strong_etag(etag: &str) -> Option<&str> {
    let etag = etag.trim();
    if etag.is_empty()
        || etag
            .get(..2)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("w/"))
    {
        return None;
    }
    Some(etag)
}

fn changed_on_server(what: &str) -> PortableError {
    PortableError::other(format!(
        "{what} changed on the server since it was listed. Refresh the folder and try again."
    ))
}

/// Whether a response's path names `folder`. Some servers answer in the case
/// the item is stored in, not the case asked for; a child's path is always
/// longer, so ignoring case here cannot hide one.
fn is_same_path(item: &str, folder: &str) -> bool {
    item == folder || item.to_lowercase() == folder.to_lowercase()
}

fn storage_info_from(item: &DavItem) -> StorageInfo {
    let free = item
        .quota_available
        .and_then(|available| u64::try_from(available).ok());
    StorageInfo {
        access: StorageAccess::ReadWrite,
        capacity: free.zip(item.quota_used).map(|(free, used)| free + used),
        free_bytes: free,
        max_object_size: None,
    }
}

fn entry_for(item: &DavItem) -> PortableEntry {
    let name = path::name_of(&item.path).to_string();
    PortableEntry {
        object_id: item.path.clone(),
        kind: propfind::kind_for(&name, item.content_type.as_deref(), item.is_folder).into(),
        name,
        is_folder: item.is_folder,
        size: item.size(),
        modified: item.modified,
    }
}

impl PortableSession for DavSession {
    fn list(
        &mut self,
        parent: &str,
        on_chunk: &mut dyn FnMut(Vec<PortableEntry>),
    ) -> Result<(), PortableError> {
        if parent == DEVICE_ROOT {
            on_chunk(vec![PortableEntry {
                object_id: STORAGE_ID.into(),
                name: STORAGE_NAME.into(),
                is_folder: true,
                size: None,
                kind: "Server Storage".into(),
                modified: None,
            }]);
            return Ok(());
        }
        let folder = path::normalize(parent);
        let items = self.propfind(&folder, "1")?;
        if items
            .iter()
            .any(|item| is_same_path(&item.path, &folder) && item.path != folder)
        {
            self.case_insensitive = true;
        }
        // The listing is authoritative for this folder and its direct
        // children; clear any older cached ETags below it first.
        self.forget_etags(&folder);
        self.remember_etags(&items);
        let mut entries = Vec::with_capacity(items.len().saturating_sub(1));
        for item in &items {
            if is_same_path(&item.path, &folder) {
                // Nextcloud's quota-used-bytes on a subfolder is that folder's
                // size, not the account's usage, so only the root's counts.
                if folder == STORAGE_ID {
                    self.remember_quota(item);
                }
            } else {
                entries.push(entry_for(item));
            }
        }
        let mut entries = entries.into_iter().peekable();
        while entries.peek().is_some() {
            on_chunk(entries.by_ref().take(LISTING_CHUNK).collect());
        }
        Ok(())
    }

    fn storage_info(&mut self, _storage_object_id: &str) -> Result<StorageInfo, PortableError> {
        if let Some((at, info)) = &self.quota {
            if at.elapsed() < QUOTA_REUSE {
                return Ok(info.clone());
            }
        }
        let items = self.propfind(STORAGE_ID, "0")?;
        let root = items
            .iter()
            .find(|item| item.path == STORAGE_ID)
            .cloned()
            .unwrap_or_default();
        let info = storage_info_from(&root);
        self.quota = Some((Instant::now(), info.clone()));
        Ok(info)
    }

    fn caps(&mut self) -> DeviceCaps {
        DeviceCaps {
            move_objects: true,
            copy_objects: true,
            recursive_delete: true,
        }
    }

    fn read(&mut self, object_id: &str) -> Result<Box<dyn PortableRead + '_>, PortableError> {
        let response = self.client.send(
            "GET",
            self.client.url(object_id),
            Vec::new(),
            DavBody::Empty,
        )?;
        if response.status != 200 {
            return Err(self
                .client
                .status_error(response.status, path::name_of(object_id)));
        }
        Ok(Box::new(DavReader {
            body: response.body,
            host: self.client.host().to_string(),
        }))
    }

    fn create_file(
        &mut self,
        parent: &str,
        name: &str,
        size: u64,
    ) -> Result<Box<dyn PortableWrite + '_>, PortableError> {
        let destination = path::join(parent, name);
        self.forget_etags(&destination);
        Ok(Box::new(DavUpload::new(&self.client, destination, size)))
    }

    fn create_folder(&mut self, parent: &str, name: &str) -> Result<String, PortableError> {
        let folder = path::join(parent, name);
        let response = self.client.send(
            "MKCOL",
            self.client.url(&folder),
            Vec::new(),
            DavBody::Empty,
        )?;
        match response.status {
            200..=299 => {
                self.forget_etags(&folder);
                Ok(folder)
            }
            // MKCOL on an existing name.
            405 => Err(PortableError::other(format!(
                "{name} already exists in {}",
                display_name(parent)
            ))),
            status => Err(self.client.status_error(status, name)),
        }
    }

    fn delete(&mut self, object_id: &str, _recursive: bool) -> Result<(), PortableError> {
        let target = path::normalize(object_id);
        if target == STORAGE_ID {
            return Err(PortableError::new(
                PortableErrorKind::NotSupported,
                "The server's files folder cannot be deleted",
            ));
        }
        // When this session listed the item, require the server's ETag to
        // still match. A replacement deletes the old file here after listing
        // it, so a concurrent edit turns into a conflict instead of being
        // overwritten by the subsequent rename of the new copy.
        let precondition = self.etag_for(&target);
        let mut headers = Vec::new();
        if let Some(etag) = &precondition {
            headers.push(("If-Match", etag.clone()));
        }
        // WebDAV DELETE of a folder removes everything in it.
        let response =
            self.client
                .send("DELETE", self.client.url(&target), headers, DavBody::Empty)?;
        match response.status {
            200..=299 => {
                self.forget_etags(&target);
                Ok(())
            }
            412 if precondition.is_some() => Err(changed_on_server(path::name_of(&target))),
            status => Err(self.client.status_error(status, path::name_of(&target))),
        }
    }

    fn rename(&mut self, object_id: &str, name: &str) -> Result<String, PortableError> {
        let target = path::join(&path::parent_of(object_id), name);
        self.move_to(object_id, &target)
    }

    fn move_object(&mut self, object_id: &str, destination: &str) -> Result<String, PortableError> {
        let target = path::join(destination, path::name_of(object_id));
        self.move_to(object_id, &target)
    }

    fn copy_object(&mut self, object_id: &str, destination: &str) -> Result<String, PortableError> {
        self.copy_object_as(object_id, destination, path::name_of(object_id))
    }

    fn copy_object_as(
        &mut self,
        object_id: &str,
        destination: &str,
        name: &str,
    ) -> Result<String, PortableError> {
        self.copy_to(object_id, destination, name)
    }

    fn file_size(&mut self, object_id: &str) -> Result<Option<u64>, PortableError> {
        let response = self.client.send(
            "PROPFIND",
            self.client.url(object_id),
            vec![
                ("Depth", "0".into()),
                ("Content-Type", "application/xml; charset=utf-8".into()),
            ],
            DavBody::Bytes(PROPFIND_BODY.as_bytes()),
        )?;
        if response.status != 207 {
            return Err(self
                .client
                .status_error(response.status, path::name_of(object_id)));
        }
        let host = self.client.host().to_string();
        let text = response
            .text()
            .map_err(|error| super::client::transport_error(error, &host))?;
        let items = propfind::parse_multistatus(&text, &self.client.account.dav_url)
            .map_err(PortableError::other)?;
        Ok(items
            .into_iter()
            .find(|item| is_same_path(&item.path, object_id))
            .and_then(|item| item.size()))
    }
}

struct DavReader {
    body: Box<dyn Read>,
    host: String,
}

impl PortableRead for DavReader {
    fn read_chunk(&mut self, buffer: &mut [u8]) -> Result<usize, PortableError> {
        loop {
            match self.body.read(buffer) {
                Ok(count) => return Ok(count),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(body_error(error, &self.host)),
            }
        }
    }

    fn chunk_size(&self) -> usize {
        READ_CHUNK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webdav::accounts::DavAccount;
    use crate::webdav::transport::fake::FakeTransport;
    use crate::webdav::transport::TransportError;

    const FOLDER: &str = include_str!("../../fixtures/webdav/propfind_folder.xml");
    const ROOT_QUOTA: &str = include_str!("../../fixtures/webdav/propfind_root_quota.xml");

    pub(crate) fn account() -> DavAccount {
        DavAccount::nextcloud(
            "a1".into(),
            "Home cloud".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        )
    }

    fn session(fake: &FakeTransport) -> DavSession {
        DavSession::new(Arc::new(DavClient::new(
            account(),
            "pw",
            Arc::new(fake.clone()),
        )))
    }

    const BASE: &str = "https://cloud.example.com/remote.php/dav/files/jane";

    #[test]
    fn the_device_root_lists_one_storage_without_a_request() {
        let fake = FakeTransport::new();
        let mut rows = Vec::new();
        session(&fake)
            .list(DEVICE_ROOT, &mut |chunk| rows.extend(chunk))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].object_id, "/");
        assert_eq!(rows[0].name, "Files");
        assert!(rows[0].is_folder);
        assert!(fake.requests().is_empty());
    }

    #[test]
    fn listing_skips_the_folder_itself_and_reuses_its_quota() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER);
        let mut session = session(&fake);
        let mut rows = Vec::new();
        session
            .list("/Photos", &mut |chunk| rows.extend(chunk))
            .unwrap();
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Holiday 2024",
                "a b.jpg",
                "100% #1 + more & less?.txt",
                "相片 📷.heic",
                "no-props.bin"
            ]
        );
        assert_eq!(rows[0].kind, "Folder");
        assert_eq!(rows[0].size, Some(987_654));
        assert_eq!(rows[1].kind, "Image File");
        assert_eq!(rows[1].object_id, "/Photos/a b.jpg");
        assert_eq!(rows[4].kind, "File");

        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PROPFIND");
        assert_eq!(requests[0].url, format!("{BASE}/Photos/"));
        assert_eq!(requests[0].header("Depth"), Some("1"));
        assert_eq!(
            requests[0].header("Authorization"),
            Some("Basic amFuZTpwdw==")
        );
        let body = String::from_utf8(requests[0].body.clone()).unwrap();
        for prop in [
            "getlastmodified",
            "oc:size",
            "quota-available-bytes",
            "oc:fileid",
        ] {
            assert!(body.contains(prop), "{prop}");
        }

        // A subfolder's quota-used-bytes is that folder's size, so the
        // storage check asks for the account's quota instead of reusing it.
        fake.respond(207, ROOT_QUOTA);
        session.storage_info(STORAGE_ID).unwrap();
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].header("Depth"), Some("0"));
        assert_eq!(requests[1].url, format!("{BASE}/"));
    }

    #[test]
    fn listing_the_storage_root_reuses_its_quota() {
        let fake = FakeTransport::new();
        fake.respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:quota-available-bytes>5000000000</d:quota-available-bytes><d:quota-used-bytes>20000000000</d:quota-used-bytes></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        );
        let mut session = session(&fake);
        session.list(STORAGE_ID, &mut |_| {}).unwrap();
        let info = session.storage_info(STORAGE_ID).unwrap();
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(info.free_bytes, Some(5_000_000_000));
        assert_eq!(info.capacity, Some(25_000_000_000));
        assert!(info.can_write());
    }

    /// IIS and Windows-backed servers answer hrefs in the stored case.
    #[test]
    fn a_folder_answered_in_another_case_is_not_listed_inside_itself() {
        let fake = FakeTransport::new();
        fake.respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/Remote.php/DAV/files/jane/photos/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/Remote.php/DAV/files/jane/photos/a.jpg</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        );
        let mut rows = Vec::new();
        session(&fake)
            .list("/Photos", &mut |chunk| rows.extend(chunk))
            .unwrap();
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["a.jpg"]);
    }

    #[test]
    fn large_listings_arrive_in_chunks() {
        let mut xml = String::from(r#"<d:multistatus xmlns:d="DAV:">"#);
        xml.push_str("<d:response><d:href>/remote.php/dav/files/jane/Many/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>");
        for index in 0..1_234 {
            xml.push_str(&format!("<d:response><d:href>/remote.php/dav/files/jane/Many/f{index:05}.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>1</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"));
        }
        xml.push_str("</d:multistatus>");
        let fake = FakeTransport::new();
        fake.respond(207, xml);
        let mut chunks = Vec::new();
        session(&fake)
            .list("/Many", &mut |chunk| chunks.push(chunk.len()))
            .unwrap();
        assert_eq!(chunks, [LISTING_CHUNK, LISTING_CHUNK, 234]);
    }

    #[test]
    fn storage_info_asks_for_quota_and_treats_negative_space_as_unknown() {
        let fake = FakeTransport::new();
        fake.respond(207, ROOT_QUOTA);
        let info = session(&fake).storage_info(STORAGE_ID).unwrap();
        assert_eq!(info.free_bytes, None);
        assert_eq!(info.capacity, None);
        let request = &fake.requests()[0];
        assert_eq!(request.method, "PROPFIND");
        assert_eq!(request.header("Depth"), Some("0"));
        assert_eq!(request.url, format!("{BASE}/"));
    }

    #[test]
    fn operations_send_the_expected_requests() {
        let fake = FakeTransport::new();
        fake.respond(201, "")
            .respond(204, "")
            .respond(201, "")
            .respond(201, "")
            .respond(200, "hello");
        let mut session = session(&fake);
        assert_eq!(
            session.create_folder("/Photos", "New & #1").unwrap(),
            "/Photos/New & #1"
        );
        session.delete("/Photos/old.txt", true).unwrap();
        assert_eq!(
            session.rename("/Photos/a b.jpg", "c+d.jpg").unwrap(),
            "/Photos/c+d.jpg"
        );
        assert_eq!(
            session.move_object("/Photos/c+d.jpg", "/Archive").unwrap(),
            "/Archive/c+d.jpg"
        );
        let mut reader = session.read("/Archive/c+d.jpg").unwrap();
        let mut buffer = [0u8; 16];
        let count = reader.read_chunk(&mut buffer).unwrap();
        assert_eq!(&buffer[..count], b"hello");
        assert_eq!(reader.read_chunk(&mut buffer).unwrap(), 0);
        drop(reader);

        let requests = fake.requests();
        let shapes: Vec<(&str, &str)> = requests
            .iter()
            .map(|request| (request.method.as_str(), request.url.as_str()))
            .collect();
        assert_eq!(
            shapes,
            [
                ("MKCOL", &*format!("{BASE}/Photos/New%20%26%20%231")),
                ("DELETE", &*format!("{BASE}/Photos/old.txt")),
                ("MOVE", &*format!("{BASE}/Photos/a%20b.jpg")),
                ("MOVE", &*format!("{BASE}/Photos/c%2Bd.jpg")),
                ("GET", &*format!("{BASE}/Archive/c%2Bd.jpg")),
            ]
        );
        assert_eq!(
            requests[2].header("Destination"),
            Some(&*format!("{BASE}/Photos/c%2Bd.jpg"))
        );
        assert_eq!(requests[2].header("Overwrite"), Some("F"));
        assert_eq!(
            requests[3].header("Destination"),
            Some(&*format!("{BASE}/Archive/c%2Bd.jpg"))
        );
        assert!(requests
            .iter()
            .all(|request| request.header("Authorization").is_some()));
    }

    #[test]
    fn deleting_a_listed_item_sends_its_etag_and_reports_a_conflict_when_it_changed() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER).respond(412, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        let error = session.delete("/Photos/a b.jpg", false).unwrap_err();
        assert!(
            error.message.contains("changed on the server"),
            "{}",
            error.message
        );
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].method, "DELETE");
        assert_eq!(requests[1].header("If-Match"), Some("\"5f2b7c\""));
    }

    #[test]
    fn a_successful_delete_clears_the_cached_etag_and_weak_etags_are_ignored() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER)
            .respond(204, "")
            .respond(204, "")
            .respond(207, r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Weak/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/Weak/a.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>W/"weak"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#)
            .respond(204, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        session.delete("/Photos/a b.jpg", false).unwrap();
        // Without a cached ETag (or with only a weak one), DELETE is plain.
        session.delete("/Photos/a b.jpg", false).unwrap();
        session.list("/Weak", &mut |_| {}).unwrap();
        session.delete("/Weak/a.txt", false).unwrap();

        let requests = fake.requests();
        assert_eq!(requests[1].header("If-Match"), Some("\"5f2b7c\""));
        assert_eq!(requests[2].header("If-Match"), None);
        assert_eq!(requests[4].header("If-Match"), None);
    }

    #[test]
    fn a_newer_listing_replaces_an_older_etag_for_the_same_file() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER).respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Photos/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/Photos/a%20b.jpg</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"new-etag"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        ).respond(204, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        session.list("/Photos", &mut |_| {}).unwrap();
        session.delete("/Photos/a b.jpg", false).unwrap();
        let requests = fake.requests();
        assert_eq!(requests[2].header("If-Match"), Some("\"new-etag\""));
    }

    #[test]
    fn etag_lookup_and_invalidation_tolerate_case_variants() {
        let fake = FakeTransport::new();
        fake.respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/photos/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/photos/A.TXT</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"old"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        ).respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/PHOTOS/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/PHOTOS/a.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"new"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        ).respond(204, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        session.list("/photos", &mut |_| {}).unwrap();
        session.delete("/photos/a.txt", false).unwrap();
        let requests = fake.requests();
        assert_eq!(requests[2].header("If-Match"), Some("\"new\""));
    }

    #[test]
    fn case_sensitive_servers_keep_distinct_cached_etags() {
        let fake = FakeTransport::new();
        fake.respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/A/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/A/x.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"upper"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        ).respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/a/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/a/x.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"lower"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        ).respond(204, "").respond(204, "");
        let mut session = session(&fake);
        session.list("/A", &mut |_| {}).unwrap();
        session.list("/a", &mut |_| {}).unwrap();
        session.delete("/a/x.txt", false).unwrap();
        session.delete("/A/x.txt", false).unwrap();
        let requests = fake.requests();
        assert_eq!(requests[2].header("If-Match"), Some("\"lower\""));
        assert_eq!(requests[3].header("If-Match"), Some("\"upper\""));
    }

    #[test]
    fn mutations_forget_cached_etags_for_destinations_and_renamed_items() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER)
            .respond(201, "")
            .respond(204, "")
            .respond(
                207,
                r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Archive/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/Archive/copy.jpg</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"stale-copy"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
            )
            .respond(201, "")
            .respond(204, "")
            .respond(
                207,
                r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/New/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getetag>"stale-new"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
            )
            .respond(201, "")
            .respond(204, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        let renamed = session.rename("/Photos/a b.jpg", "c.jpg").unwrap();
        session.delete(&renamed, false).unwrap();

        session.list("/Archive", &mut |_| {}).unwrap();
        let copied = session
            .copy_object_as("/Photos/a b.jpg", "/Archive", "copy.jpg")
            .unwrap();
        session.delete(&copied, false).unwrap();

        session.list("/", &mut |_| {}).unwrap();
        let created = session.create_folder("/", "New").unwrap();
        session.delete(&created, false).unwrap();

        let requests = fake.requests();
        let deletes: Vec<_> = requests
            .iter()
            .filter(|request| request.method == "DELETE")
            .collect();
        assert_eq!(deletes.len(), 3);
        assert!(deletes
            .iter()
            .all(|request| request.header("If-Match").is_none()));
    }

    #[test]
    fn relisting_a_folder_drops_stale_child_and_nested_subtree_etags() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER)
            .respond(
                207,
                r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Photos/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
            )
            .respond(204, "")
            .respond(
                207,
                r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Photos/Holiday%202024/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/jane/Photos/Holiday%202024/x.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag>"nested"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
            )
            .respond(207, FOLDER)
            .respond(204, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        session.list("/Photos", &mut |_| {}).unwrap();
        session.delete("/Photos/a b.jpg", false).unwrap();
        session.list("/Photos/Holiday 2024", &mut |_| {}).unwrap();
        session.list("/Photos", &mut |_| {}).unwrap();
        session.delete("/Photos/Holiday 2024/x.txt", false).unwrap();
        let requests = fake.requests();
        assert_eq!(requests[2].header("If-Match"), None);
        assert_eq!(requests[5].header("If-Match"), None);
    }

    #[test]
    fn deleting_a_listed_collection_sends_its_etag_and_reports_a_conflict() {
        let fake = FakeTransport::new();
        fake.respond(207, FOLDER).respond(412, "");
        let mut session = session(&fake);
        session.list("/Photos", &mut |_| {}).unwrap();
        let error = session.delete("/Photos/Holiday 2024", true).unwrap_err();
        assert!(
            error.message.contains("changed on the server"),
            "{}",
            error.message
        );
        let requests = fake.requests();
        assert_eq!(requests[1].method, "DELETE");
        assert_eq!(requests[1].header("If-Match"), Some("\"6760a8bd1f2a5\""));
    }

    #[test]
    fn copy_uses_copy_with_overwrite_false_and_reports_unsupported_servers() {
        let fake = FakeTransport::new();
        fake.respond(201, "").respond(405, "").respond(412, "");
        let mut session = session(&fake);
        assert_eq!(
            session.copy_object("/Photos/a b.jpg", "/Archive").unwrap(),
            "/Archive/a b.jpg"
        );
        assert_eq!(
            session
                .copy_object_as("/Photos/a b.jpg", "/Archive", "copy.jpg")
                .unwrap_err()
                .kind,
            PortableErrorKind::NotSupported
        );
        let taken = session
            .copy_object("/Photos/a b.jpg", "/Archive")
            .unwrap_err();
        assert!(
            taken.message.contains("already exists"),
            "{}",
            taken.message
        );

        let requests = fake.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].method, "COPY");
        assert_eq!(requests[0].url, format!("{BASE}/Photos/a%20b.jpg"));
        assert_eq!(
            requests[0].header("Destination"),
            Some(&*format!("{BASE}/Archive/a%20b.jpg"))
        );
        assert_eq!(requests[0].header("Overwrite"), Some("F"));
        assert_eq!(requests[0].body, b"");
        assert_eq!(
            requests[1].header("Destination"),
            Some(&*format!("{BASE}/Archive/copy.jpg"))
        );
        assert_eq!(
            session.copy_object("/", "/Archive").unwrap_err().kind,
            PortableErrorKind::NotSupported,
            "the server's files folder is not an item to copy"
        );
        assert_eq!(fake.requests().len(), 3);
    }

    #[test]
    fn copy_multistatus_is_an_error_and_removes_the_partial_copy() {
        let fake = FakeTransport::new();
        fake.respond(207, "").respond(204, "");
        let mut session = session(&fake);
        let error = session
            .copy_object("/Photos/folder", "/Archive")
            .unwrap_err();
        assert!(error.message.contains("only part"), "{}", error.message);
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].method, "COPY");
        assert_eq!(requests[1].method, "DELETE");
        assert_eq!(requests[1].url, format!("{BASE}/Archive/folder"));
    }

    #[test]
    fn file_size_asks_propfind_for_the_file_itself() {
        let fake = FakeTransport::new();
        fake.respond(
            207,
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/jane/Photos/a%20b.jpg</d:href><d:propstat><d:prop><d:getcontentlength>42</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
        );
        let mut session = session(&fake);
        assert_eq!(session.file_size("/Photos/a b.jpg").unwrap(), Some(42));
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PROPFIND");
        assert_eq!(requests[0].url, format!("{BASE}/Photos/a%20b.jpg"));
        assert_eq!(requests[0].header("Depth"), Some("0"));
    }

    #[test]
    fn failures_map_to_portable_error_kinds() {
        let fake = FakeTransport::new();
        fake.respond(401, "")
            .respond(404, "")
            .respond(405, "")
            .respond(412, "")
            .respond(507, "")
            .fail(TransportError::Unreachable("refused".into()));
        let mut session = session(&fake);
        let denied = session.list("/", &mut |_| {}).unwrap_err();
        assert_eq!(denied.kind, PortableErrorKind::SignInRequired);
        assert!(
            denied.message.contains("Sign in again"),
            "{}",
            denied.message
        );
        assert_eq!(
            session.read("/gone.txt").err().map(|error| error.kind),
            Some(PortableErrorKind::NotFound)
        );
        let exists = session.create_folder("/", "Photos").unwrap_err();
        assert_eq!(exists.kind, PortableErrorKind::Other);
        assert!(exists.message.contains("already exists"));
        let taken = session.rename("/a.txt", "b.txt").unwrap_err();
        assert!(
            taken.message.contains("b.txt already exists"),
            "{}",
            taken.message
        );
        assert_eq!(
            session.create_folder("/", "x").unwrap_err().kind,
            PortableErrorKind::Full
        );
        let offline = session.delete("/a.txt", false).unwrap_err();
        assert_eq!(offline.kind, PortableErrorKind::Disconnected);
        assert!(offline.message.contains("cloud.example.com"));
    }

    #[test]
    fn the_storage_itself_cannot_be_deleted_or_renamed() {
        let fake = FakeTransport::new();
        let mut session = session(&fake);
        assert_eq!(
            session.delete("/", true).unwrap_err().kind,
            PortableErrorKind::NotSupported
        );
        assert_eq!(
            session.rename("/", "x").unwrap_err().kind,
            PortableErrorKind::NotSupported
        );
        assert!(fake.requests().is_empty());
    }
}
