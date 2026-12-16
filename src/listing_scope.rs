//! Streaming descendant listing. Each panel owns and cancels its own scan.
use crate::{fs, location_info, FileEntry};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

enum Message {
    Rows(Vec<FileEntry>),
    Done(bool),
}

pub struct Scan {
    pub root: PathBuf,
    pub hidden: bool,
    pub system: bool,
    pub rows: Vec<FileEntry>,
    pub scanning: bool,
    pub complete: bool,
    rx: Receiver<Message>,
    cancel: Arc<AtomicBool>,
}

impl Scan {
    pub fn new(root: PathBuf, hidden: bool, system: bool) -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_root = root.clone();
        std::thread::spawn(move || {
            let mut pending = VecDeque::from([worker_root]);
            let mut complete = true;
            while let Some(dir) = pending.pop_front() {
                if worker_cancel.load(Ordering::Relaxed) {
                    return;
                }
                let read = fs::read_directory_snapshot(&dir, hidden, system);
                complete &= read.error.is_none();
                let mut batch = Vec::with_capacity(256);
                for mut entry in read.rows {
                    if worker_cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let path = entry
                        .path
                        .clone()
                        .unwrap_or_else(|| dir.join(entry.view.name.as_ref()));
                    if entry.is_folder && !location_info::is_link(&path) {
                        pending.push_back(path.clone());
                    }
                    entry.path = Some(path);
                    batch.push(entry);
                    if batch.len() == 256
                        && tx.send(Message::Rows(std::mem::take(&mut batch))).is_err()
                    {
                        return;
                    }
                }
                if !batch.is_empty() && tx.send(Message::Rows(batch)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Message::Done(complete));
        });
        Self {
            root,
            hidden,
            system,
            rows: Vec::new(),
            scanning: true,
            complete: false,
            rx,
            cancel,
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        // Bound work per UI poll; a large tree cannot monopolize a frame.
        for _ in 0..4 {
            match self.rx.try_recv() {
                Ok(Message::Rows(mut batch)) => {
                    self.rows.append(&mut batch);
                    changed = true;
                }
                Ok(Message::Done(complete)) => {
                    self.scanning = false;
                    self.complete = complete;
                    changed = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    changed |= self.scanning;
                    self.scanning = false;
                    break;
                }
            }
        }
        changed
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendants_stream_with_distinct_paths_and_cancel_on_drop() {
        let root = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("same.txt"), "root").unwrap();
        std::fs::write(root.join("child/same.txt"), "child").unwrap();
        let mut scan = Scan::new(root.to_path_buf(), false, false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while scan.scanning && std::time::Instant::now() < deadline {
            scan.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!scan.scanning);
        assert!(scan.complete);
        assert_eq!(scan.rows.len(), 3);
        assert!(scan
            .rows
            .iter()
            .any(|row| row.path.as_deref() == Some(root.join("same.txt").as_path())));
        assert!(scan
            .rows
            .iter()
            .any(|row| row.path.as_deref() == Some(root.join("child/same.txt").as_path())));
        let cancel = scan.cancel.clone();
        drop(scan);
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn unreadable_scope_is_reported_as_incomplete() {
        let root = std::env::temp_dir().join(format!("drift-missing-scope-{}", std::process::id()));
        let mut scan = Scan::new(root, false, false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while scan.scanning && std::time::Instant::now() < deadline {
            scan.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!scan.scanning);
        assert!(!scan.complete);
        assert!(scan.rows.is_empty());
    }
}
