//! Hover metadata, read on the background executor with cancellable traversal.
use crate::clock::Clock;
use crate::{fs, tooltip};
use gpui_kit::{Context, IntoElement, Render, Task, Window};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

type Key = (PathBuf, bool, bool);
type Records = HashMap<Key, (Instant, Vec<String>)>;

/// Recent metadata per location. Entries age by the app's clock.
#[derive(Clone)]
pub struct Cache {
    records: Arc<Mutex<Records>>,
    clock: Arc<dyn Clock>,
}

impl Cache {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            records: Arc::new(Mutex::new(HashMap::new())),
            clock,
        }
    }
}

pub struct LocationCard {
    lines: Vec<String>,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
}

impl LocationCard {
    pub fn new(
        path: PathBuf,
        hidden: bool,
        system: bool,
        cache: Cache,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = (path.clone(), hidden, system);
        let now = cache.clock.now();
        let cached = cache.records.lock().ok().and_then(|records| {
            records
                .get(&key)
                .filter(|(time, _)| now.saturating_duration_since(*time) < Duration::from_secs(30))
                .map(|(_, lines)| lines.clone())
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let mut card = Self {
            lines: cached.clone().unwrap_or_else(|| {
                vec![
                    path.to_string_lossy().into_owned(),
                    "Reading metadata…".into(),
                ]
            }),
            cancel: cancel.clone(),
            task: None,
        };
        if cached.is_none() {
            let clock = cache.clock.clone();
            card.task = Some(cx.spawn_in(window, async move |this, cx| {
                let basic_path = path.clone();
                let basic = cx
                    .background_executor()
                    .spawn(async move { basic_metadata(&basic_path) })
                    .await;
                let Ok((mut lines, folder)) = basic else {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.lines = vec![
                            path.to_string_lossy().into_owned(),
                            "Metadata unavailable. The location may be offline or inaccessible."
                                .into(),
                        ];
                        cx.notify();
                    });
                    return;
                };
                let shown = lines.clone();
                let _ = this.update_in(cx, |this, _, cx| {
                    this.lines = shown;
                    if folder {
                        this.lines
                            .push("Calculating subfolders, files and size…".into());
                    }
                    cx.notify();
                });
                if folder {
                    let stats = cx
                        .background_executor()
                        .spawn(async move { recursive_totals(&path, hidden, system, &cancel) })
                        .await;
                    let Some((folders, files, bytes, complete)) = stats else {
                        return;
                    };
                    let prefix = if complete { "" } else { "≥ " };
                    lines.extend([
                        format!("Subfolders: {prefix}{}", fs::format_count(folders)),
                        format!("Subfiles: {prefix}{}", fs::format_count(files)),
                        format!("Size: {prefix}{}", fs::format_size(bytes).0),
                    ]);
                    if !complete {
                        lines.push("Some locations could not be read.".into());
                    }
                }
                if let Ok(mut records) = cache.records.lock() {
                    if records.len() >= 128 {
                        if let Some(oldest) = records
                            .iter()
                            .min_by_key(|(_, (time, _))| *time)
                            .map(|(key, _)| key.clone())
                        {
                            records.remove(&oldest);
                        }
                    }
                    records.insert(key, (clock.now(), lines.clone()));
                }
                let _ = this.update_in(cx, |this, _, cx| {
                    this.lines = lines;
                    cx.notify();
                });
            }));
        }
        card
    }
}

fn basic_metadata(path: &Path) -> Result<(Vec<String>, bool), std::io::Error> {
    let metadata = std::fs::metadata(path)?;
    let mut lines = vec![path.to_string_lossy().into_owned()];
    for (name, time) in [
        ("Created", metadata.created()),
        ("Modified", metadata.modified()),
    ] {
        if let Ok(time) = time {
            lines.push(format!("{name}: {}", fs::format_modified(time).0));
        }
    }
    if !metadata.is_dir() {
        lines.push(format!("Size: {}", fs::format_size(metadata.len()).0));
    }
    Ok((lines, metadata.is_dir()))
}

fn recursive_totals(
    root: &Path,
    hidden: bool,
    system: bool,
    cancel: &AtomicBool,
) -> Option<(u64, u64, u64, bool)> {
    let mut pending = VecDeque::from([root.to_path_buf()]);
    let (mut folders, mut files, mut bytes, mut complete) = (0, 0, 0u64, true);
    while let Some(dir) = pending.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let read = fs::read_directory_snapshot(&dir, hidden, system);
        complete &= read.error.is_none();
        for entry in read.rows {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let path = entry
                .path
                .clone()
                .unwrap_or_else(|| dir.join(entry.view.name.as_ref()));
            if entry.is_folder {
                folders += 1;
                if !is_link(&path) {
                    pending.push_back(path);
                }
            } else {
                files += 1;
                bytes = bytes.saturating_add(entry.size_bytes.unwrap_or(0));
            }
        }
    }
    Some((folders, files, bytes, complete))
}

pub(crate) fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map_or(true, |metadata| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        }
        #[cfg(not(windows))]
        {
            metadata.file_type().is_symlink()
        }
    })
}

impl Drop for LocationCard {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Render for LocationCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        tooltip::information_tooltip(
            self.lines.clone(),
            vec![(
                "Open In New Tab".into(),
                vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
            )],
        )
        .build(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_metadata_counts_descendants_and_honors_cancellation() {
        let root = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-hover-metadata-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(root.join("child/grandchild")).unwrap();
        std::fs::write(root.join("a.txt"), "123").unwrap();
        std::fs::write(root.join("child/b.txt"), "45678").unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(
            recursive_totals(&root, false, false, &cancel),
            Some((2, 2, 8, true))
        );
        let (lines, folder) = basic_metadata(&root.join("a.txt")).unwrap();
        assert!(!folder);
        assert!(lines.iter().any(|line| line == "Size: 3 B"));
        cancel.store(true, Ordering::Relaxed);
        assert!(recursive_totals(&root, false, false, &cancel).is_none());
    }
}
