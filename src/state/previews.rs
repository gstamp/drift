//! Preview state: the worker that loads file previews, and the cache of its results.

use crate::portable_devices::PortableBackend;
use crate::preview::{self, PreviewContent, PreviewKey, PreviewWorker};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

pub(crate) struct Previews {
    pub(crate) worker: PreviewWorker,
    pub(crate) cache: HashMap<PreviewKey, Result<PreviewContent, preview::PreviewError>>,
    pub(crate) cache_order: VecDeque<PreviewKey>,
}

impl Previews {
    pub(crate) fn new(devices: Arc<dyn PortableBackend>) -> Self {
        Self {
            worker: preview::new_preview_worker(devices),
            cache: HashMap::new(),
            cache_order: VecDeque::new(),
        }
    }
}
