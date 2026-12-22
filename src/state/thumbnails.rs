//! Listing thumbnail state: the worker that decodes thumbnails, the cache of its
//! results, and images evicted from the cache that the renderer may still hold.

use crate::thumbnail_cache::{ListingThumbnailCache, ListingThumbnailWorker};
use gpui_kit::RenderImage;
use std::sync::Arc;

pub(crate) struct Thumbnails {
    pub(crate) worker: ListingThumbnailWorker,
    pub(crate) cache: ListingThumbnailCache,
    pub(crate) retired: Vec<Arc<RenderImage>>,
}

impl Thumbnails {
    pub(crate) fn new(
        asset_cache_limit_bytes: usize,
        devices: std::sync::Arc<dyn crate::portable_devices::PortableBackend>,
    ) -> Self {
        Self {
            worker: crate::thumbnail_cache::new_listing_thumbnail_worker(devices),
            cache: ListingThumbnailCache::new(asset_cache_limit_bytes),
            retired: Vec::new(),
        }
    }
}
