//! Shell-provided assets: file icons and types, shortcut targets and icons, and
//! icons for arbitrary paths. Each lookup runs on a worker, and its result is
//! cached here.

use crate::shell_icons::{self, PathIconCache, ShellIconResult};
use crate::shortcut_links::{self, ShortcutResult};
use crate::worker::Worker;
use gpui_kit::{Image, SharedString};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) struct ShellAssets {
    pub(crate) icon_worker: Worker<String, String, ShellIconResult>,
    pub(crate) icon_cache: HashMap<String, Option<Arc<Image>>>,
    pub(crate) type_cache: HashMap<String, Option<SharedString>>,
    pub(crate) path_icon_worker:
        Worker<shell_icons::PathIconKey, shell_icons::PathIconKey, Option<Vec<u8>>>,
    pub(crate) path_icon_cache: PathIconCache<Option<Arc<Image>>>,
    pub(crate) shortcut_worker: Worker<PathBuf, PathBuf, ShortcutResult>,
    pub(crate) shortcut_targets: HashMap<PathBuf, Option<PathBuf>>,
    pub(crate) shortcut_icons: HashMap<PathBuf, Option<Arc<Image>>>,
}

impl ShellAssets {
    pub(crate) fn new(asset_cache_limit_bytes: usize) -> Self {
        Self {
            icon_worker: shell_icons::new_shell_icon_worker(),
            icon_cache: HashMap::new(),
            type_cache: HashMap::new(),
            path_icon_worker: Worker::new("drift-path-icons", |key: shell_icons::PathIconKey| {
                shell_icons::load_icon_for_path(&key.path)
            }),
            path_icon_cache: PathIconCache::new(asset_cache_limit_bytes),
            shortcut_worker: Worker::new("drift-shortcuts", |path: PathBuf| {
                let (target, icon) = shortcut_links::resolve(&path);
                ShortcutResult { path, target, icon }
            }),
            shortcut_targets: HashMap::new(),
            shortcut_icons: HashMap::new(),
        }
    }
}
