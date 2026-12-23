use super::*;

impl Drift {
    pub(super) fn shell_extension_for(name: &str, is_folder: bool) -> Option<String> {
        if is_folder {
            return None;
        }
        let extension = name
            .rsplit_once('.')
            .map(|(_, extension)| extension.trim())
            .filter(|extension| !extension.is_empty() && extension.chars().count() <= 64)?
            .to_lowercase();
        Some(extension)
    }

    pub(super) fn request_shell_info(&mut self, extension: &str) {
        let key = extension.to_string();
        if self.shell_assets.icon_worker.is_pending(&key) {
            return;
        }
        if !self
            .shell_assets
            .icon_worker
            .request(key.clone(), key.clone())
        {
            self.shell_assets.icon_cache.insert(key.clone(), None);
            self.shell_assets.type_cache.insert(key, None);
        }
    }

    pub(super) fn shell_icon_for(&mut self, name: &str, is_folder: bool) -> Option<Arc<Image>> {
        if is_image_name(name) {
            return None;
        }
        let extension = Self::shell_extension_for(name, is_folder)?;
        if let Some(image) = self.shell_assets.icon_cache.get(&extension) {
            return image.clone();
        }
        self.request_shell_info(&extension);
        self.shell_assets
            .icon_cache
            .get(&extension)
            .cloned()
            .flatten()
    }

    pub(super) fn listing_thumbnail_for(
        &mut self,
        path: &Path,
        modified_time: Option<SystemTime>,
        size_bytes: Option<u64>,
        is_folder: bool,
    ) -> Option<Arc<RenderImage>> {
        let retired = self
            .thumbnails
            .cache
            .set_max_bytes(self.settings.asset_cache_limit_bytes());
        self.thumbnails.retired.extend(retired);

        let key = thumbnail_cache::ListingThumbnailKey::new(
            path.to_path_buf(),
            modified_time,
            size_bytes,
            is_folder,
        );
        if let Some(image) = self.thumbnails.cache.get(&key) {
            return image;
        }
        if !self.thumbnails.worker.is_pending(&key) {
            self.thumbnails.worker.request(key.clone(), key);
        }
        None
    }

    pub(super) fn listing_portable_thumbnail_for(
        &mut self,
        item: &crate::portable_devices::PortableItemRef,
        modified_time: Option<SystemTime>,
        size_bytes: Option<u64>,
        is_folder: bool,
    ) -> Option<Arc<RenderImage>> {
        let retired = self
            .thumbnails
            .cache
            .set_max_bytes(self.settings.asset_cache_limit_bytes());
        self.thumbnails.retired.extend(retired);

        let key = thumbnail_cache::ListingThumbnailKey::new_portable(
            item.clone(),
            modified_time,
            size_bytes,
            is_folder,
        );
        if let Some(image) = self.thumbnails.cache.get(&key) {
            return image;
        }
        if !self.thumbnails.worker.is_pending(&key) {
            self.thumbnails.worker.request(key.clone(), key);
        }
        None
    }

    fn thumbnail_aspect(image: Option<Arc<RenderImage>>) -> Option<f32> {
        let image = image?;
        let size = image.size(0);
        let width = size.width.0 as f32;
        let height = size.height.0 as f32;
        (width > 0.0 && height > 0.0).then_some(width / height)
    }

    /// Aspect ratio of an already-decoded portable listing thumbnail. Local
    /// files use the header-dimension cache instead; portable items have no
    /// readable path, so they fall back to their decoded thumbnail.
    pub(super) fn listing_portable_thumbnail_aspect(
        &self,
        item: &crate::portable_devices::PortableItemRef,
        modified_time: Option<SystemTime>,
        size_bytes: Option<u64>,
    ) -> Option<f32> {
        let key = thumbnail_cache::ListingThumbnailKey::new_portable(
            item.clone(),
            modified_time,
            size_bytes,
            false,
        );
        Self::thumbnail_aspect(self.thumbnails.cache.peek(&key)?)
    }

    pub(super) fn is_shortcut_name(name: &str) -> bool {
        name.to_ascii_lowercase().ends_with(".lnk")
    }

    /// Icon for a listed row. Shortcuts use their resolved target's icon, and
    /// executables use the icon embedded in their own file, in every view. All
    /// other rows, and any row whose own icon is pending or unavailable, use the
    /// extension-based shell icon. `modified` and `size_bytes` identify the file
    /// for the executable icon cache; pass `None` when the listing has no metadata.
    pub(super) fn resolved_shell_icon_for(
        &mut self,
        name: &str,
        is_folder: bool,
        path: Option<&Path>,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
    ) -> Option<Arc<Image>> {
        let ordinary = self.shell_icon_for(name, is_folder);
        if is_folder {
            return ordinary;
        }
        if Self::is_shortcut_name(name) {
            let path = path?;
            return self.shortcut_icon_for(path).or(ordinary);
        }
        if shell_icons::is_executable_name(name) {
            return self
                .executable_icon_for(path, modified, size_bytes)
                .or(ordinary);
        }
        ordinary
    }

    /// The icon embedded in one executable, extracted off the UI thread and
    /// cached per file identity. Returns `None` while pending or when the file
    /// has no usable icon, so the caller falls back to the generic `.exe` icon.
    fn executable_icon_for(
        &mut self,
        path: Option<&Path>,
        modified: Option<SystemTime>,
        size_bytes: Option<u64>,
    ) -> Option<Arc<Image>> {
        let path = path?;
        // Archive members are not files the Shell can read by path.
        if crate::archives::is_member(path) {
            return None;
        }
        let key = shell_icons::PathIconKey {
            path: path.to_path_buf(),
            modified,
            size_bytes,
        };
        self.shell_assets
            .path_icon_cache
            .set_max_bytes(self.settings.asset_cache_limit_bytes());
        if let Some(icon) = self.shell_assets.path_icon_cache.get(&key) {
            return icon;
        }
        if !self.shell_assets.path_icon_worker.is_pending(&key) {
            self.shell_assets.path_icon_worker.request(key.clone(), key);
        }
        None
    }

    /// Resolved target of a shortcut, requested in the background on first use.
    pub(super) fn shortcut_target_for(&mut self, path: &Path) -> Option<PathBuf> {
        if let Some(target) = self.shell_assets.shortcut_targets.get(path) {
            return target.clone();
        }
        if !self
            .shell_assets
            .shortcut_worker
            .is_pending(&path.to_path_buf())
        {
            self.shell_assets
                .shortcut_worker
                .request(path.to_path_buf(), path.to_path_buf());
        }
        None
    }

    /// Icon of the shortcut's target, not the generic `.lnk` registry icon.
    pub(super) fn shortcut_icon_for(&mut self, path: &Path) -> Option<Arc<Image>> {
        if let Some(icon) = self.shell_assets.shortcut_icons.get(path) {
            return icon.clone();
        }
        if !self
            .shell_assets
            .shortcut_worker
            .is_pending(&path.to_path_buf())
        {
            self.shell_assets
                .shortcut_worker
                .request(path.to_path_buf(), path.to_path_buf());
        }
        None
    }

    pub(super) fn shell_type_name_for(
        &mut self,
        name: &str,
        is_folder: bool,
    ) -> Option<SharedString> {
        let extension = Self::shell_extension_for(name, is_folder)?;
        if let Some(type_name) = self.shell_assets.type_cache.get(&extension) {
            return type_name.clone();
        }
        self.request_shell_info(&extension);
        self.shell_assets
            .type_cache
            .get(&extension)
            .cloned()
            .flatten()
    }
}
