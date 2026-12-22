use super::*;

fn file_glyph_el(icon: IconName, tint: Rgba, box_size: f32, glyph_size: f32) -> AnyElement {
    div()
        .size(px(box_size))
        .flex()
        .items_center()
        .justify_center()
        .text_color(tint)
        .child(Icon::new(icon).size(px(glyph_size)))
        .into_any_element()
}

/// Drift's folder mark: a solid body in the folder color over a lighter back
/// tab. Drawn rather than taken from the icon font so it reads as a filled
/// shape at listing sizes.
fn folder_glyph_el(box_size: f32, glyph_size: f32, palette: config::Resolved) -> AnyElement {
    let width = glyph_size * 0.94;
    let body_height = glyph_size * 0.64;
    let tab_height = glyph_size * 0.22;
    let left = (box_size - width) * 0.5;
    let top = (box_size - body_height - tab_height * 0.7) * 0.5;
    let radius = (glyph_size * 0.14).max(2.0);
    div()
        .relative()
        .flex_shrink_0()
        .size(px(box_size))
        .child(
            div()
                .absolute()
                .top(px(top))
                .left(px(left))
                .w(px(width * 0.46))
                .h(px(tab_height + radius))
                .rounded(px(radius))
                .bg(folder_tab(palette)),
        )
        .child(
            div()
                .absolute()
                .top(px(top + tab_height * 0.7))
                .left(px(left))
                .w(px(width))
                .h(px(body_height))
                .rounded(px(radius))
                .bg(folder_yellow(palette)),
        )
        .into_any_element()
}

pub(super) fn file_shell_icon_el(
    name: &str,
    is_folder: bool,
    shell_icon: Option<Arc<Image>>,
    box_size: f32,
    glyph_size: f32,
    palette: config::Resolved,
) -> AnyElement {
    let (icon, tint) = file_icon_for(name, is_folder, palette);
    if is_folder && shell_icon.is_none() {
        return folder_glyph_el(box_size, glyph_size, palette);
    }
    if let Some(shell_icon) = shell_icon {
        let loading_icon = icon;
        let fallback_icon = icon;
        return img(shell_icon)
            .size(px(box_size))
            .object_fit(ObjectFit::ScaleDown)
            .with_loading(move || file_glyph_el(loading_icon, tint, box_size, glyph_size))
            .with_fallback(move || file_glyph_el(fallback_icon, tint, box_size, glyph_size))
            .into_any_element();
    }
    file_glyph_el(icon, tint, box_size, glyph_size)
}

// Keep image-loading and fallback rendering options explicit at this UI boundary.
#[allow(clippy::too_many_arguments)]
fn file_visual_el(
    name: &str,
    is_folder: bool,
    path: Option<PathBuf>,
    modified_time: Option<SystemTime>,
    size_bytes: Option<u64>,
    thumbnail_scale: crate::config::ThumbnailScale,
    load_thumbnails: bool,
    shell_icon: Option<Arc<Image>>,
    box_size: f32,
    glyph_size: f32,
    palette: config::Resolved,
) -> AnyElement {
    let (icon, tint) = file_icon_for(name, is_folder, palette);
    if !is_folder && is_image_name(name) {
        if let Some(path) = path {
            if load_thumbnails {
                thumbnail_cache::register_freshness(&path, modified_time, size_bytes);
                let loading_icon = icon;
                let fallback_icon = icon;
                return img(path)
                    .size(px(box_size))
                    .object_fit(match thumbnail_scale {
                        crate::config::ThumbnailScale::Fill => ObjectFit::Cover,
                        crate::config::ThumbnailScale::Fit => ObjectFit::Contain,
                    })
                    .with_loading(move || file_glyph_el(loading_icon, tint, box_size, glyph_size))
                    .with_fallback(move || file_glyph_el(fallback_icon, tint, box_size, glyph_size))
                    .into_any_element();
            }
        }
    }
    if let Some(shell_icon) = shell_icon {
        return file_shell_icon_el(
            name,
            is_folder,
            Some(shell_icon),
            box_size,
            glyph_size,
            palette,
        );
    }
    if is_folder {
        return folder_glyph_el(box_size, glyph_size, palette);
    }
    file_glyph_el(icon, tint, box_size, glyph_size)
}

fn folder_tile_visual_el(box_size: f32, palette: config::Resolved) -> AnyElement {
    let width = box_size * 0.86;
    let height = box_size * 0.66;
    let left = (box_size - width) * 0.5;
    let top = (box_size - height) * 0.5;
    let folder = folder_yellow(palette);
    let folder_edge = folder_yellow(palette);

    div()
        .relative()
        .size(px(box_size))
        .child(
            div()
                .absolute()
                .top(px(top + height * 0.02))
                .left(px(left + width * 0.08))
                .w(px(width * 0.48))
                .h(px(height * 0.29))
                .rounded_lg()
                .bg(folder_tab(palette)),
        )
        .child(
            div()
                .absolute()
                .top(px(top + height * 0.19))
                .left(px(left))
                .w(px(width))
                .h(px(height * 0.77))
                .rounded_lg()
                .border_1()
                .border_color(folder_edge)
                .bg(folder),
        )
        .child(
            div()
                .absolute()
                .top(px(top + height * 0.27))
                .left(px(left + width * 0.08))
                .w(px(width * 0.84))
                .h(px(height * 0.1))
                .rounded_md()
                .bg(folder_tab(palette)),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn listing_file_visual_el(
    name: &str,
    is_folder: bool,
    path: Option<PathBuf>,
    modified_time: Option<SystemTime>,
    size_bytes: Option<u64>,
    thumbnail_scale: crate::config::ThumbnailScale,
    load_thumbnails: bool,
    shell_icon: Option<Arc<Image>>,
    listing_thumbnail: Option<Arc<RenderImage>>,
    box_size: f32,
    glyph_size: f32,
    palette: config::Resolved,
) -> AnyElement {
    if load_thumbnails && (is_folder || is_image_name(name)) {
        if let Some(image) = listing_thumbnail {
            // The element only mounts once the worker has decoded the image, so
            // a oneshot fade starts exactly when the thumbnail becomes ready.
            // GPUI skips the animation (and its frames) under reduce motion.
            let thumb_id = SharedString::from(format!(
                "thumb-{}",
                path.as_ref().map_or_else(
                    || format!("{name}-{modified_time:?}-{size_bytes:?}"),
                    |path| path.display().to_string()
                )
            ));
            return img(image)
                .size(px(box_size))
                .object_fit(match thumbnail_scale {
                    crate::config::ThumbnailScale::Fill => ObjectFit::Cover,
                    crate::config::ThumbnailScale::Fit => ObjectFit::Contain,
                })
                .with_animation(
                    thumb_id,
                    motion::entrance_animation_at(motion::DURATION_REVEAL),
                    |img, progress| img.opacity(progress),
                )
                .into_any_element();
        }
        if is_folder {
            return folder_tile_visual_el(box_size, palette);
        }
        let (icon, tint) = file_icon_for(name, false, palette);
        return file_glyph_el(icon, tint, box_size, glyph_size);
    }

    file_visual_el(
        name,
        is_folder,
        path,
        modified_time,
        size_bytes,
        thumbnail_scale,
        false,
        shell_icon,
        box_size,
        glyph_size,
        palette,
    )
}
