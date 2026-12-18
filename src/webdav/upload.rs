//! Uploads: one PUT for small files; Nextcloud chunked upload v2 or a
//! spooled single PUT for large ones.
//!
//! Nothing reaches the destination path before `commit`: chunks are staged
//! in the account's upload folder (Nextcloud) or a local temporary file
//! (other servers), and `revert` removes whichever was used. The final PUT
//! or MOVE refuses to replace an existing item, as a phone would never
//! overwrite on create; replacing goes through the transfer code's
//! write-then-swap.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;

use super::client::DavClient;
use super::path;
use super::transport::DavBody;
use crate::portable_devices::{PortableError, PortableErrorKind, PortableWrite};

/// Writes are gathered into pieces this big. A file no larger is sent in one
/// PUT; Nextcloud wants every chunk but the last to be at least 5 MiB.
pub const UPLOAD_CHUNK: usize = 10 * 1024 * 1024;
/// What the transfer code hands over per write.
const WRITE_SIZE: usize = 1024 * 1024;

enum Stage {
    /// Everything so far is in `buffer`.
    Buffered,
    /// Nextcloud upload folder created; `next` is the next chunk number.
    Chunked { folder_url: String, next: u32 },
    /// Plain WebDAV: earlier pieces are in a temporary file.
    Spooled { file: File, path: PathBuf },
}

pub struct DavUpload<'a> {
    client: &'a DavClient,
    destination: String,
    size: u64,
    written: u64,
    buffer: Vec<u8>,
    stage: Stage,
}

impl<'a> DavUpload<'a> {
    pub fn new(client: &'a DavClient, destination: String, size: u64) -> Self {
        let capacity = usize::try_from(size)
            .unwrap_or(UPLOAD_CHUNK)
            .min(UPLOAD_CHUNK);
        Self {
            client,
            destination,
            size,
            written: 0,
            buffer: Vec::with_capacity(capacity),
            stage: Stage::Buffered,
        }
    }

    fn name(&self) -> &str {
        path::name_of(&self.destination)
    }

    /// Send or spool one full piece taken from the front of the buffer.
    fn flush(&mut self, piece: &[u8]) -> Result<(), PortableError> {
        if matches!(self.stage, Stage::Buffered) {
            self.stage = match self.client.account.uploads_url() {
                Some(uploads) => self.start_chunked(&uploads)?,
                None => start_spool()?,
            };
        }
        match &mut self.stage {
            Stage::Buffered => Ok(()),
            Stage::Chunked { folder_url, next } => {
                let url = format!("{folder_url}/{next:05}");
                *next += 1;
                let response = self.client.send(
                    "PUT",
                    url,
                    vec![
                        ("Destination", self.client.url(&self.destination)),
                        ("OC-Total-Length", self.size.to_string()),
                    ],
                    DavBody::Bytes(piece),
                )?;
                if response.is_success() {
                    Ok(())
                } else {
                    Err(self
                        .client
                        .status_error(response.status, path::name_of(&self.destination)))
                }
            }
            Stage::Spooled { file, .. } => file.write_all(piece).map_err(spool_error),
        }
    }

    fn start_chunked(&self, uploads: &str) -> Result<Stage, PortableError> {
        let folder_url = format!("{uploads}/drift-{}", super::random_id());
        let response = self.client.send(
            "MKCOL",
            folder_url.clone(),
            vec![("Destination", self.client.url(&self.destination))],
            DavBody::Empty,
        )?;
        if !response.is_success() {
            return Err(self.client.status_error(response.status, self.name()));
        }
        Ok(Stage::Chunked {
            folder_url,
            next: 1,
        })
    }

    /// Remove the staged chunks or temporary file. Safe to call twice.
    fn discard(&mut self) {
        match std::mem::replace(&mut self.stage, Stage::Buffered) {
            Stage::Buffered => {}
            Stage::Chunked { folder_url, .. } => {
                let _ = self
                    .client
                    .send("DELETE", folder_url, Vec::new(), DavBody::Empty);
            }
            Stage::Spooled { file, path } => {
                drop(file);
                let _ = std::fs::remove_file(path);
            }
        }
        self.buffer = Vec::new();
    }

    fn finish(&mut self) -> Result<String, PortableError> {
        if self.written != self.size {
            return Err(PortableError::other(format!(
                "{} changed size while it was being copied",
                self.name()
            )));
        }
        let destination_url = self.client.url(&self.destination);
        let response = match std::mem::replace(&mut self.stage, Stage::Buffered) {
            Stage::Buffered => self.client.send(
                "PUT",
                destination_url,
                vec![("If-None-Match", "*".into())],
                DavBody::Bytes(&self.buffer),
            )?,
            Stage::Chunked { folder_url, next } => {
                // Keep the stage so a failure below still removes the folder.
                self.stage = Stage::Chunked {
                    folder_url: folder_url.clone(),
                    next,
                };
                if !self.buffer.is_empty() {
                    let last = std::mem::take(&mut self.buffer);
                    self.flush(&last)?;
                }
                let response = self.client.send(
                    "MOVE",
                    format!("{folder_url}/.file"),
                    vec![
                        ("Destination", destination_url),
                        ("OC-Total-Length", self.size.to_string()),
                        ("Overwrite", "F".into()),
                    ],
                    DavBody::Empty,
                )?;
                if response.is_success() {
                    // The server removes the upload folder once assembled.
                    self.stage = Stage::Buffered;
                }
                response
            }
            Stage::Spooled { mut file, path } => {
                let sent = (|| {
                    file.write_all(&self.buffer).map_err(spool_error)?;
                    file.flush().map_err(spool_error)?;
                    file.seek(SeekFrom::Start(0)).map_err(spool_error)?;
                    self.client.send(
                        "PUT",
                        destination_url,
                        vec![("If-None-Match", "*".into())],
                        DavBody::Reader {
                            reader: &mut file,
                            length: self.size,
                        },
                    )
                })();
                drop(file);
                let _ = std::fs::remove_file(&path);
                sent?
            }
        };
        match response.status {
            200..=299 => Ok(self.destination.clone()),
            status => Err(self.client.status_error(status, self.name())),
        }
    }
}

fn start_spool() -> Result<Stage, PortableError> {
    let path = std::env::temp_dir().join(format!("drift-upload-{}.tmp", super::random_id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(spool_error)?;
    Ok(Stage::Spooled { file, path })
}

fn spool_error(error: std::io::Error) -> PortableError {
    let kind = if error.kind() == std::io::ErrorKind::StorageFull {
        PortableErrorKind::Full
    } else {
        PortableErrorKind::Other
    };
    PortableError::new(
        kind,
        format!("Could not stage the upload in the temporary folder: {error}"),
    )
}

impl PortableWrite for DavUpload<'_> {
    fn write_chunk(&mut self, data: &[u8]) -> Result<(), PortableError> {
        self.written += data.len() as u64;
        if self.written > self.size {
            return Err(PortableError::other(format!(
                "{} grew while it was being copied",
                self.name()
            )));
        }
        self.buffer.extend_from_slice(data);
        // Flush only past a full piece, so a file of exactly one piece is
        // still a single PUT and the final chunk is never empty.
        while self.buffer.len() > UPLOAD_CHUNK {
            let rest = self.buffer.split_off(UPLOAD_CHUNK);
            let piece = std::mem::replace(&mut self.buffer, rest);
            self.flush(&piece)?;
        }
        Ok(())
    }

    fn chunk_size(&self) -> usize {
        WRITE_SIZE
    }

    fn commit(mut self: Box<Self>) -> Result<String, PortableError> {
        let result = self.finish();
        if result.is_err() {
            self.discard();
        }
        result
    }

    fn revert(mut self: Box<Self>) {
        self.discard();
    }
}

impl Drop for DavUpload<'_> {
    fn drop(&mut self) {
        // A writer dropped without commit or revert must not leave a
        // temporary file behind. Staged server chunks need a request, which
        // revert makes; Nextcloud also expires abandoned upload folders.
        if let Stage::Spooled { .. } = self.stage {
            self.discard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable_devices::PortableSession;
    use crate::webdav::accounts::DavAccount;
    use crate::webdav::session::DavSession;
    use crate::webdav::transport::fake::FakeTransport;
    use std::sync::Arc;

    const FILES: &str = "https://cloud.example.com/remote.php/dav/files/jane";
    const UPLOADS: &str = "https://cloud.example.com/remote.php/dav/uploads/jane/drift-";

    fn nextcloud() -> DavAccount {
        DavAccount::nextcloud(
            "a1".into(),
            "Home cloud".into(),
            "https://cloud.example.com",
            "jane".into(),
            "jane".into(),
        )
    }

    fn plain() -> DavAccount {
        DavAccount::webdav(
            "b2".into(),
            "NAS".into(),
            "https://nas.example.com/dav/",
            "me".into(),
        )
    }

    fn session(account: DavAccount, fake: &FakeTransport) -> DavSession {
        DavSession::new(Arc::new(DavClient::new(
            account,
            "pw",
            Arc::new(fake.clone()),
        )))
    }

    fn data(size: usize) -> Vec<u8> {
        (0..size).map(|index| (index % 251) as u8).collect()
    }

    fn upload(session: &mut DavSession, name: &str, bytes: &[u8]) -> Result<String, PortableError> {
        let mut writer = session.create_file("/Docs", name, bytes.len() as u64)?;
        for piece in bytes.chunks(writer.chunk_size()) {
            writer.write_chunk(piece)?;
        }
        writer.commit()
    }

    fn spool_path(upload: &DavUpload<'_>) -> Option<PathBuf> {
        match &upload.stage {
            Stage::Spooled { path, .. } => Some(path.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_small_file_is_one_put_that_refuses_to_overwrite() {
        let fake = FakeTransport::new();
        fake.respond(201, "");
        let bytes = data(UPLOAD_CHUNK);
        let id = upload(&mut session(nextcloud(), &fake), "a b.txt", &bytes).unwrap();
        assert_eq!(id, "/Docs/a b.txt");
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PUT");
        assert_eq!(requests[0].url, format!("{FILES}/Docs/a%20b.txt"));
        assert_eq!(requests[0].header("If-None-Match"), Some("*"));
        assert_eq!(requests[0].body, bytes);
    }

    #[test]
    fn a_taken_name_is_reported_as_existing() {
        let fake = FakeTransport::new();
        fake.respond(412, "");
        let error = upload(&mut session(nextcloud(), &fake), "a.txt", b"x").unwrap_err();
        assert!(
            error.message.contains("already exists"),
            "{}",
            error.message
        );
    }

    #[test]
    fn large_nextcloud_files_use_chunked_upload_v2() {
        let fake = FakeTransport::new();
        fake.respond(201, "")
            .respond(201, "")
            .respond(201, "")
            .respond(201, "")
            .respond(201, "");
        let bytes = data(UPLOAD_CHUNK * 2 + 123);
        let id = upload(&mut session(nextcloud(), &fake), "big.bin", &bytes).unwrap();
        assert_eq!(id, "/Docs/big.bin");

        let requests = fake.requests();
        let methods: Vec<&str> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["MKCOL", "PUT", "PUT", "PUT", "MOVE"]);
        let folder = requests[0].url.clone();
        assert!(folder.starts_with(UPLOADS), "{folder}");
        let destination = format!("{FILES}/Docs/big.bin");
        assert_eq!(requests[0].header("Destination"), Some(&*destination));
        for (index, request) in requests[1..4].iter().enumerate() {
            assert_eq!(request.url, format!("{folder}/{:05}", index + 1));
            assert_eq!(request.header("Destination"), Some(&*destination));
            assert_eq!(
                request.header("OC-Total-Length"),
                Some(&*bytes.len().to_string())
            );
        }
        // Every chunk but the last is at least 5 MiB.
        assert_eq!(requests[1].body.len(), UPLOAD_CHUNK);
        assert_eq!(requests[2].body.len(), UPLOAD_CHUNK);
        assert_eq!(requests[3].body.len(), 123);
        let sent: Vec<u8> = requests[1..4]
            .iter()
            .flat_map(|request| request.body.clone())
            .collect();
        assert_eq!(sent, bytes);
        assert_eq!(requests[4].url, format!("{folder}/.file"));
        assert_eq!(requests[4].header("Destination"), Some(&*destination));
        assert_eq!(requests[4].header("Overwrite"), Some("F"));
        assert_eq!(
            requests[4].header("OC-Total-Length"),
            Some(&*bytes.len().to_string())
        );
    }

    #[test]
    fn reverting_after_some_chunks_deletes_the_upload_folder_only() {
        let fake = FakeTransport::new();
        fake.respond(201, "").respond(201, "").respond(204, "");
        let mut session = session(nextcloud(), &fake);
        let bytes = data(UPLOAD_CHUNK * 3);
        let mut writer = session
            .create_file("/Docs", "big.bin", bytes.len() as u64)
            .unwrap();
        for piece in bytes[..UPLOAD_CHUNK + WRITE_SIZE].chunks(WRITE_SIZE) {
            writer.write_chunk(piece).unwrap();
        }
        writer.revert();
        let requests = fake.requests();
        let methods: Vec<&str> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["MKCOL", "PUT", "DELETE"]);
        assert_eq!(requests[2].url, requests[0].url);
        // Nothing ever touched the destination.
        assert!(requests
            .iter()
            .all(|request| !request.url.starts_with(FILES)));
    }

    #[test]
    fn a_failed_final_move_removes_the_staged_chunks() {
        let fake = FakeTransport::new();
        fake.respond(201, "")
            .respond(201, "")
            .respond(201, "")
            .respond(507, "")
            .respond(204, "");
        let bytes = data(UPLOAD_CHUNK + 1);
        let error = upload(&mut session(nextcloud(), &fake), "big.bin", &bytes).unwrap_err();
        assert_eq!(error.kind, PortableErrorKind::Full);
        let requests = fake.requests();
        let methods: Vec<&str> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["MKCOL", "PUT", "PUT", "MOVE", "DELETE"]);
        assert_eq!(requests[4].url, requests[0].url);
    }

    #[test]
    fn reverting_a_small_file_sends_nothing() {
        let fake = FakeTransport::new();
        let mut session = session(nextcloud(), &fake);
        let mut writer = session.create_file("/Docs", "a.txt", 10).unwrap();
        writer.write_chunk(b"12345").unwrap();
        writer.revert();
        assert!(fake.requests().is_empty());
    }

    #[test]
    fn plain_webdav_spools_large_files_and_sends_one_put() {
        let fake = FakeTransport::new();
        fake.respond(201, "");
        let client = DavClient::new(plain(), "pw", Arc::new(fake.clone()));
        let bytes = data(UPLOAD_CHUNK * 2 + 7);
        let mut writer = Box::new(DavUpload::new(
            &client,
            "/Docs/big.bin".into(),
            bytes.len() as u64,
        ));
        for piece in bytes.chunks(WRITE_SIZE) {
            writer.write_chunk(piece).unwrap();
        }
        let spool = spool_path(&writer).unwrap();
        assert!(spool.exists());
        assert!(fake.requests().is_empty(), "nothing is sent before commit");
        assert_eq!(writer.commit().unwrap(), "/Docs/big.bin");
        assert!(!spool.exists(), "the temporary file was left behind");
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "PUT");
        assert_eq!(requests[0].url, "https://nas.example.com/dav/Docs/big.bin");
        assert_eq!(requests[0].header("If-None-Match"), Some("*"));
        assert_eq!(requests[0].body, bytes);
    }

    #[test]
    fn reverting_or_dropping_a_spooled_upload_removes_the_temporary_file() {
        let fake = FakeTransport::new();
        let client = DavClient::new(plain(), "pw", Arc::new(fake.clone()));
        let bytes = data(UPLOAD_CHUNK + WRITE_SIZE);
        for revert in [true, false] {
            let mut writer = Box::new(DavUpload::new(
                &client,
                "/Docs/big.bin".into(),
                bytes.len() as u64 * 2,
            ));
            for piece in bytes.chunks(WRITE_SIZE) {
                writer.write_chunk(piece).unwrap();
            }
            let spool = spool_path(&writer).unwrap();
            assert!(spool.exists());
            if revert {
                writer.revert();
            } else {
                drop(writer);
            }
            assert!(!spool.exists());
        }
        assert!(fake.requests().is_empty());
    }

    #[test]
    fn a_size_mismatch_fails_before_anything_is_sent() {
        let fake = FakeTransport::new();
        let mut session = session(nextcloud(), &fake);
        let mut writer = session.create_file("/Docs", "a.txt", 10).unwrap();
        writer.write_chunk(b"123").unwrap();
        assert!(writer.commit().is_err());
        let mut writer = session.create_file("/Docs", "a.txt", 2).unwrap();
        assert!(writer.write_chunk(b"123").is_err());
        writer.revert();
        assert!(fake.requests().is_empty());
    }
}
