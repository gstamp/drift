//! Bounded image cache for Grid, Tree, and preview image elements.

use gpui_kit::{
    AnyImageCache, App, AppContext, Context, ElementId, Entity, ImageCache, ImageCacheError,
    ImageCacheItem, ImageCacheProvider, RenderImage, Resource, Window,
};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use crate::worker::Worker;

const LISTING_THUMBNAIL_SIZE: u32 = 256;
const MAX_LISTING_THUMBNAIL_REQUESTS: usize = 128;
const MAX_LISTING_THUMBNAILS: usize = 2048;

const MAX_FRESHNESS_ENTRIES: usize = 4096;
const MAX_CACHED_IMAGES: usize = 4096;

#[derive(Clone, Copy)]
struct ImageFreshness {
    modified: Option<SystemTime>,
    size_bytes: Option<u64>,
}

struct FreshnessEntry {
    freshness: ImageFreshness,
    order: u64,
}

#[derive(Default)]
struct FreshnessRegistry {
    next_order: u64,
    entries: HashMap<PathBuf, FreshnessEntry>,
    oldest_to_newest: VecDeque<(u64, PathBuf)>,
}

impl FreshnessRegistry {
    fn touch(&mut self, path: PathBuf, freshness: ImageFreshness) {
        self.next_order = self.next_order.wrapping_add(1);
        let order = self.next_order;
        self.entries
            .insert(path.clone(), FreshnessEntry { freshness, order });
        self.oldest_to_newest.push_back((order, path));

        if self.oldest_to_newest.len() > MAX_FRESHNESS_ENTRIES * 2 {
            self.oldest_to_newest.retain(|(queued_order, queued_path)| {
                self.entries
                    .get(queued_path)
                    .is_some_and(|entry| entry.order == *queued_order)
            });
        }

        while self.entries.len() > MAX_FRESHNESS_ENTRIES {
            let Some((oldest_order, oldest_path)) = self.oldest_to_newest.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&oldest_path)
                .is_some_and(|entry| entry.order == oldest_order)
            {
                self.entries.remove(&oldest_path);
            }
        }
    }

    fn get(&mut self, path: &Path) -> Option<ImageFreshness> {
        let freshness = self.entries.get(path)?.freshness;
        self.touch(path.to_path_buf(), freshness);
        Some(freshness)
    }
}

fn freshness_registry() -> &'static Mutex<FreshnessRegistry> {
    static REGISTRY: OnceLock<Mutex<FreshnessRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(FreshnessRegistry::default()))
}

/// Associate listing metadata with an image path before it enters GPUI's cache.
/// This keeps cache-key generation off the filesystem while still invalidating
/// decoded images when a refreshed listing reports a changed source.
pub fn register_freshness(path: &Path, modified: Option<SystemTime>, size_bytes: Option<u64>) {
    let registry = freshness_registry();
    let mut registry = registry.lock().unwrap_or_else(|error| error.into_inner());
    registry.touch(
        path.to_path_buf(),
        ImageFreshness {
            modified,
            size_bytes,
        },
    );
}

/// Identity for a thumbnail used in a file listing. File metadata is part of
/// the key so a refreshed listing cannot keep showing an older image.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ListingThumbnailKey {
    path: PathBuf,
    portable: Option<crate::portable_devices::PortableItemRef>,
    modified: Option<SystemTime>,
    size_bytes: Option<u64>,
    is_folder: bool,
}

impl ListingThumbnailKey {
    pub fn new(
        path: PathBuf,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
        is_folder: bool,
    ) -> Self {
        Self {
            path,
            portable: None,
            modified,
            size_bytes,
            is_folder,
        }
    }

    pub fn new_portable(
        item: crate::portable_devices::PortableItemRef,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
        is_folder: bool,
    ) -> Self {
        Self {
            path: PathBuf::from(item.key()),
            portable: Some(item),
            modified,
            size_bytes,
            is_folder,
        }
    }
}

/// Shell thumbnail calls run on one background thread, off the UI thread. The
/// bounded queue refuses requests while it is full, so a fast scroll through a
/// large folder does not build an unbounded backlog. A refused row asks again on
/// a later frame.
pub type ListingThumbnailWorker =
    Worker<ListingThumbnailKey, ListingThumbnailKey, Option<Arc<RenderImage>>>;

pub fn new_listing_thumbnail_worker(
    devices: Arc<dyn crate::portable_devices::PortableBackend>,
) -> ListingThumbnailWorker {
    ListingThumbnailWorker::bounded(
        "drift-listing-thumbnails",
        MAX_LISTING_THUMBNAIL_REQUESTS,
        move |key: ListingThumbnailKey| load_listing_thumbnail(&key, devices.as_ref()),
    )
}

fn load_portable_listing_thumbnail(
    key: &ListingThumbnailKey,
    backend: &dyn crate::portable_devices::PortableBackend,
    target: &crate::portable_devices::PortableItemRef,
) -> Option<Arc<RenderImage>> {
    use image::ImageDecoder as _;
    if key.is_folder || !crate::is_image_name(&target.name) {
        return None;
    }
    let (bytes, truncated) =
        crate::portable_devices::read_preview_bytes(backend, target, 32 * 1_048_576, true).ok()?;
    if truncated {
        return None;
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let mut bitmap = decoded
        .thumbnail(LISTING_THUMBNAIL_SIZE, LISTING_THUMBNAIL_SIZE)
        .to_rgba8();
    for pixel in bitmap.pixels_mut() {
        let [red, green, blue, alpha] = pixel.0;
        pixel.0 = [blue, green, red, alpha];
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(bitmap)])))
}

fn load_listing_thumbnail(
    key: &ListingThumbnailKey,
    backend: &dyn crate::portable_devices::PortableBackend,
) -> Option<Arc<RenderImage>> {
    use crate::shell_previews::{self, ShellImageKind};
    use image::ImageDecoder as _;

    if let Some(target) = &key.portable {
        return load_portable_listing_thumbnail(key, backend, target);
    }

    if crate::archives::is_member(&key.path) {
        if key.is_folder {
            return None;
        }
        let (bytes, truncated) = crate::archives::read_bytes(&key.path, 32 * 1_048_576).ok()?;
        if truncated {
            return None;
        }
        let mut bitmap = image::load_from_memory(&bytes)
            .ok()?
            .thumbnail(LISTING_THUMBNAIL_SIZE, LISTING_THUMBNAIL_SIZE)
            .to_rgba8();
        for pixel in bitmap.pixels_mut() {
            let [red, green, blue, alpha] = pixel.0;
            pixel.0 = [blue, green, red, alpha];
        }
        return Some(Arc::new(RenderImage::new(vec![image::Frame::new(bitmap)])));
    }

    let shell_image =
        shell_previews::load(&key.path, LISTING_THUMBNAIL_SIZE, ShellImageKind::Thumbnail);
    let mut bitmap = if let Some(shell_image) = shell_image {
        image::load_from_memory(&shell_image.png).ok()?.to_rgba8()
    } else {
        if key.is_folder {
            return None;
        }
        let reader = image::ImageReader::open(&key.path)
            .ok()?
            .with_guessed_format()
            .ok()?;
        let mut decoder = reader.into_decoder().ok()?;
        let orientation = decoder.orientation().ok()?;
        let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
        decoded.apply_orientation(orientation);
        decoded
            .thumbnail(LISTING_THUMBNAIL_SIZE, LISTING_THUMBNAIL_SIZE)
            .to_rgba8()
    };

    if bitmap.width() > LISTING_THUMBNAIL_SIZE || bitmap.height() > LISTING_THUMBNAIL_SIZE {
        bitmap = image::DynamicImage::ImageRgba8(bitmap)
            .thumbnail(LISTING_THUMBNAIL_SIZE, LISTING_THUMBNAIL_SIZE)
            .to_rgba8();
    }
    for pixel in bitmap.pixels_mut() {
        let [red, green, blue, alpha] = pixel.0;
        pixel.0 = [blue, green, red, alpha];
    }

    Some(Arc::new(RenderImage::new(vec![image::Frame::new(bitmap)])))
}

/// LRU storage for already-sized listing images. A viewport of thumbnails now
/// fits in the normal asset-cache budget instead of evicting each other as
/// full-resolution source files load.
pub struct ListingThumbnailCache {
    max_bytes: usize,
    resident_bytes: usize,
    entries: HashMap<ListingThumbnailKey, Option<Arc<RenderImage>>>,
    item_sizes: HashMap<ListingThumbnailKey, usize>,
    oldest_to_newest: VecDeque<ListingThumbnailKey>,
}

impl ListingThumbnailCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes: max_bytes.max(1),
            resident_bytes: 0,
            entries: HashMap::new(),
            item_sizes: HashMap::new(),
            oldest_to_newest: VecDeque::new(),
        }
    }

    pub fn set_max_bytes(&mut self, max_bytes: usize) -> Vec<Arc<RenderImage>> {
        self.max_bytes = max_bytes.max(1);
        self.evict_to_budget()
    }

    pub fn get(&mut self, key: &ListingThumbnailKey) -> Option<Option<Arc<RenderImage>>> {
        let image = self.entries.get(key)?.clone();
        self.mark_recent(key);
        Some(image)
    }

    /// Read a cached thumbnail without touching LRU order, for layout passes
    /// that only need the image's dimensions.
    pub fn peek(&self, key: &ListingThumbnailKey) -> Option<Option<Arc<RenderImage>>> {
        self.entries.get(key).cloned()
    }

    pub fn insert(
        &mut self,
        key: ListingThumbnailKey,
        image: Option<Arc<RenderImage>>,
    ) -> Vec<Arc<RenderImage>> {
        let mut evicted = Vec::new();
        let bytes = image.as_ref().map_or(0, |image| {
            (0..image.frame_count()).fold(0usize, |total, frame| {
                total.saturating_add(image.as_bytes(frame).map_or(0, |bytes| bytes.len()))
            })
        });
        if let Some(previous) = self.entries.remove(&key) {
            let previous_bytes = self.item_sizes.remove(&key).unwrap_or_default();
            self.resident_bytes = self.resident_bytes.saturating_sub(previous_bytes);
            if let Some(previous) = previous {
                evicted.push(previous);
            }
        }
        self.item_sizes.insert(key.clone(), bytes);
        self.resident_bytes = self.resident_bytes.saturating_add(bytes);
        self.entries.insert(key.clone(), image);
        self.mark_recent(&key);
        evicted.extend(self.evict_to_budget());
        evicted
    }

    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.resident_bytes = 0;
        self.item_sizes.clear();
        self.oldest_to_newest.clear();
        std::mem::take(&mut self.entries)
            .into_values()
            .flatten()
            .collect()
    }

    fn mark_recent(&mut self, key: &ListingThumbnailKey) {
        if let Some(position) = self.oldest_to_newest.iter().position(|item| item == key) {
            self.oldest_to_newest.remove(position);
        }
        self.oldest_to_newest.push_back(key.clone());
    }

    fn evict_to_budget(&mut self) -> Vec<Arc<RenderImage>> {
        let mut evicted = Vec::new();
        while self.entries.len() > 1
            && (self.resident_bytes > self.max_bytes || self.entries.len() > MAX_LISTING_THUMBNAILS)
        {
            let Some(oldest) = self.oldest_to_newest.pop_front() else {
                break;
            };
            let Some(image) = self.entries.remove(&oldest) else {
                continue;
            };
            let bytes = self.item_sizes.remove(&oldest).unwrap_or_default();
            self.resident_bytes = self.resident_bytes.saturating_sub(bytes);
            if let Some(image) = image {
                evicted.push(image);
            }
        }
        evicted
    }
}

pub struct BoundedImageCacheProvider {
    id: ElementId,
    max_bytes: usize,
}

pub fn bounded_image_cache(
    id: impl Into<ElementId>,
    max_bytes: usize,
) -> BoundedImageCacheProvider {
    BoundedImageCacheProvider {
        id: id.into(),
        max_bytes: max_bytes.max(1),
    }
}

impl ImageCacheProvider for BoundedImageCacheProvider {
    fn provide(&mut self, window: &mut Window, cx: &mut App) -> AnyImageCache {
        let cache: Entity<BoundedImageCache> =
            window.with_global_id(self.id.clone(), |global_id, window| {
                window.with_element_state::<Entity<BoundedImageCache>, _>(
                    global_id,
                    |cache, _window| {
                        let cache = cache.unwrap_or_else(|| {
                            cx.new(|cx| BoundedImageCache::new(self.max_bytes, cx))
                        });
                        (cache.clone(), cache)
                    },
                )
            });
        let max_bytes = self.max_bytes;
        cache.update(cx, |cache, cx| {
            cache.max_bytes = max_bytes;
            cache.evict_to_budget(window, cx);
        });
        cache.into()
    }
}

struct BoundedImageCache {
    max_bytes: usize,
    accounting: CacheAccounting,
    items: HashMap<u64, ImageCacheItem>,
}

#[derive(Default)]
struct CacheAccounting {
    resident_bytes: usize,
    oldest_to_newest: VecDeque<u64>,
    item_sizes: HashMap<u64, usize>,
}

impl CacheAccounting {
    fn mark_recent(&mut self, key: u64) {
        if let Some(position) = self.oldest_to_newest.iter().position(|item| *item == key) {
            self.oldest_to_newest.remove(position);
        }
        self.oldest_to_newest.push_back(key);
    }

    fn remember_size(&mut self, key: u64, bytes: usize) {
        let previous = self.item_sizes.insert(key, bytes).unwrap_or_default();
        self.resident_bytes = self
            .resident_bytes
            .saturating_sub(previous)
            .saturating_add(bytes);
    }

    fn needs_eviction(&self, item_count: usize, max_bytes: usize) -> bool {
        item_count > 1 && (self.resident_bytes > max_bytes || item_count > MAX_CACHED_IMAGES)
    }

    fn remove_oldest(&mut self) -> Option<u64> {
        let key = self.oldest_to_newest.pop_front()?;
        let bytes = self.item_sizes.remove(&key).unwrap_or_default();
        self.resident_bytes = self.resident_bytes.saturating_sub(bytes);
        Some(key)
    }
}

impl BoundedImageCache {
    fn new(max_bytes: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|cache, cx| {
            for item in std::mem::take(&mut cache.items).into_values() {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();

        Self {
            max_bytes,
            accounting: CacheAccounting::default(),
            items: HashMap::new(),
        }
    }

    fn resource_key(resource: &Resource) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        resource.hash(&mut hasher);
        if let Resource::Path(path) = resource {
            let freshness = freshness_registry()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(path.as_ref());
            if let Some(freshness) = freshness {
                freshness.size_bytes.hash(&mut hasher);
                freshness.modified.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    fn decoded_bytes(image: &RenderImage) -> usize {
        (0..image.frame_count()).fold(0usize, |total, frame| {
            total.saturating_add(image.as_bytes(frame).map_or(0, |bytes| bytes.len()))
        })
    }

    fn evict_to_budget(&mut self, window: &mut Window, cx: &mut App) {
        while self
            .accounting
            .needs_eviction(self.items.len(), self.max_bytes)
        {
            let Some(oldest) = self.accounting.remove_oldest() else {
                break;
            };
            let Some(item) = self.items.remove(&oldest) else {
                continue;
            };
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }
}

impl ImageCache for BoundedImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = Self::resource_key(resource);
        if let Some(item) = self.items.get_mut(&key) {
            let image = item.use_image(window);
            if let Some(Ok(image)) = image.as_ref() {
                self.accounting
                    .remember_size(key, Self::decoded_bytes(image));
            }
            self.accounting.mark_recent(key);
            self.evict_to_budget(window, cx);
            return image;
        }

        let item = ImageCacheItem::new(resource, cx);
        let image = item.use_image(window);
        self.items.insert(key, item);
        if let Some(Ok(image)) = image.as_ref() {
            self.accounting
                .remember_size(key, Self::decoded_bytes(image));
        }
        self.accounting.mark_recent(key);
        self.evict_to_budget(window, cx);
        image
    }
}

#[cfg(test)]
mod tests {
    use super::{
        load_listing_thumbnail, CacheAccounting, ListingThumbnailCache, ListingThumbnailKey,
        MAX_CACHED_IMAGES,
    };
    use gpui_kit::RenderImage;
    use std::sync::Arc;

    fn test_render_image(size: u32) -> Arc<RenderImage> {
        let pixels = image::RgbaImage::from_pixel(size, size, image::Rgba([40, 80, 120, 255]));
        Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
    }

    #[test]
    fn cache_accounting_updates_replacements_and_evicts_least_recent_first() {
        let mut accounting = CacheAccounting::default();
        accounting.remember_size(1, 12);
        accounting.mark_recent(1);
        accounting.remember_size(2, 8);
        accounting.mark_recent(2);
        assert_eq!(accounting.resident_bytes, 20);

        accounting.remember_size(1, 16);
        accounting.mark_recent(1);
        assert_eq!(accounting.resident_bytes, 24);
        assert_eq!(accounting.remove_oldest(), Some(2));
        assert_eq!(accounting.resident_bytes, 16);
        assert_eq!(accounting.remove_oldest(), Some(1));
        assert_eq!(accounting.resident_bytes, 0);
    }

    #[test]
    fn cache_budget_allows_one_oversized_active_image_but_bounds_entry_count() {
        let mut accounting = CacheAccounting::default();
        accounting.remember_size(1, 32);
        assert!(!accounting.needs_eviction(1, 16));
        assert!(accounting.needs_eviction(MAX_CACHED_IMAGES + 1, usize::MAX));
    }

    #[test]
    fn listing_thumbnail_cache_keeps_multiple_display_sized_images_under_budget() {
        let mut cache = ListingThumbnailCache::new(512 * 1024);
        let first = ListingThumbnailKey::new("first.png".into(), None, Some(1), false);
        let second = ListingThumbnailKey::new("second.png".into(), None, Some(1), false);

        assert!(cache
            .insert(first.clone(), Some(test_render_image(256)))
            .is_empty());
        assert!(cache
            .insert(second.clone(), Some(test_render_image(256)))
            .is_empty());

        assert!(cache.get(&first).is_some_and(|image| image.is_some()));
        assert!(cache.get(&second).is_some_and(|image| image.is_some()));
    }

    #[test]
    fn listing_thumbnail_cache_remembers_missing_folder_previews() {
        let mut cache = ListingThumbnailCache::new(512 * 1024);
        let folder = ListingThumbnailKey::new("folder".into(), None, None, true);

        cache.insert(folder.clone(), None);

        assert!(matches!(cache.get(&folder), Some(None)));
    }

    #[test]
    fn listing_thumbnail_loader_reduces_large_source_images() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-thumbnail-{unique}")),
        );
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("large.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            1024,
            512,
            image::Rgba([30, 100, 190, 255]),
        ))
        .save(&path)
        .unwrap();

        let key = ListingThumbnailKey::new(path, None, Some(1), false);
        let backend = crate::portable_devices::default_backend();
        let thumbnail =
            load_listing_thumbnail(&key, backend.as_ref()).expect("generated image is previewable");
        let source_bytes = 1024 * 512 * 4;
        assert!(thumbnail.as_bytes(0).unwrap().len() < source_bytes);
    }
}
