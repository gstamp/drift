use super::*;

pub(crate) fn image_geometry_tracker(
    geometry: Rc<RefCell<HashMap<PanelId, ImageMinimapBounds>>>,
    panel: PanelId,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            let rect = (
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            );
            let mut geometry = geometry.borrow_mut();
            let entry = geometry.entry(panel).or_default();
            entry.viewport = Some(rect);
        },
    )
    // Pin the geometry tracker to the full viewport, independent of child flow.
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

pub(crate) fn image_minimap_overlay(
    geometry: Rc<RefCell<HashMap<PanelId, ImageMinimapBounds>>>,
    panel: PanelId,
    scroll: ScrollHandle,
    palette: config::Resolved,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let map = (
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            );
            let (image_size, viewport) = {
                let mut geometries = geometry.borrow_mut();
                let entry = geometries.entry(panel).or_default();
                entry.map = Some(map);
                (entry.image_size, entry.viewport)
            };
            let Some(viewport) = viewport else {
                return;
            };
            let max = scroll.max_offset();
            let offset = scroll.offset();
            let image_rect = minimap_image_rect((0.0, 0.0, map.2, map.3), image_size);
            let marker = minimap_marker(
                image_rect,
                (viewport.2, viewport.3),
                (f32::from(max.x), f32::from(max.y)),
                (f32::from(offset.x), f32::from(offset.y)),
            );
            let marker_bounds = Bounds::new(
                point(
                    bounds.origin.x + px(marker.0),
                    bounds.origin.y + px(marker.1),
                ),
                size(px(marker.2), px(marker.3)),
            );
            window.paint_quad(fill(marker_bounds, accent(palette).alpha(0.16)));
            let edge = px(1.0);
            for outline in [
                Bounds::new(marker_bounds.origin, size(marker_bounds.size.width, edge)),
                Bounds::new(
                    point(
                        marker_bounds.origin.x,
                        marker_bounds.origin.y + marker_bounds.size.height - edge,
                    ),
                    size(marker_bounds.size.width, edge),
                ),
                Bounds::new(marker_bounds.origin, size(edge, marker_bounds.size.height)),
                Bounds::new(
                    point(
                        marker_bounds.origin.x + marker_bounds.size.width - edge,
                        marker_bounds.origin.y,
                    ),
                    size(edge, marker_bounds.size.height),
                ),
            ] {
                window.paint_quad(fill(outline, accent(palette)));
            }
        },
    )
    // The image child is normal-flow content; anchor the canvas so it doesn't
    // inherit the static position after that image.
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

pub(crate) fn list_viewport_tracker(
    bounds_by_panel: ListViewportBounds,
    panel: PanelId,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            bounds_by_panel.borrow_mut().insert(
                panel,
                (
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                ),
            );
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

pub(crate) fn minimap_image_rect(
    bounds: (f32, f32, f32, f32),
    image_size: (f32, f32),
) -> (f32, f32, f32, f32) {
    let (left, top, width, height) = bounds;
    let (image_width, image_height) = image_size;
    if width <= 0.0 || height <= 0.0 || image_width <= 0.0 || image_height <= 0.0 {
        return (left, top, 0.0, 0.0);
    }
    let scale = (width / image_width).min(height / image_height);
    let fitted_width = image_width * scale;
    let fitted_height = image_height * scale;
    (
        left + (width - fitted_width) * 0.5,
        top + (height - fitted_height) * 0.5,
        fitted_width,
        fitted_height,
    )
}

pub(crate) fn minimap_marker(
    image_rect: (f32, f32, f32, f32),
    view_size: (f32, f32),
    max_scroll: (f32, f32),
    scroll_offset: (f32, f32),
) -> (f32, f32, f32, f32) {
    let (left, top, width, height) = image_rect;
    let (max_x, max_y) = (max_scroll.0.max(0.0), max_scroll.1.max(0.0));
    let viewport_width = (view_size.0 / (view_size.0 + max_x).max(1.0)).clamp(0.0, 1.0);
    let viewport_height = (view_size.1 / (view_size.1 + max_y).max(1.0)).clamp(0.0, 1.0);
    let marker_width = viewport_width.clamp(MINIMAP_MIN_MARKER, 1.0);
    let marker_height = viewport_height.clamp(MINIMAP_MIN_MARKER, 1.0);
    let x_progress = (-scroll_offset.0 / max_x.max(1.0)).clamp(0.0, 1.0);
    let y_progress = (-scroll_offset.1 / max_y.max(1.0)).clamp(0.0, 1.0);
    (
        left + x_progress * (width - width * marker_width),
        top + y_progress * (height - height * marker_height),
        width * marker_width,
        height * marker_height,
    )
}

pub(crate) fn image_scroll_offset_from_minimap(
    viewport: (f32, f32, f32, f32),
    map: (f32, f32, f32, f32),
    image_size: (f32, f32),
    max_scroll: (f32, f32),
    pointer: (f32, f32),
) -> (f32, f32) {
    let content = minimap_image_rect(map, image_size);
    let x_ratio = ((pointer.0 - content.0) / content.2.max(1.0)).clamp(0.0, 1.0);
    let y_ratio = ((pointer.1 - content.1) / content.3.max(1.0)).clamp(0.0, 1.0);
    let view_width = viewport.2.max(1.0);
    let view_height = viewport.3.max(1.0);
    let max_x = max_scroll.0.max(0.0);
    let max_y = max_scroll.1.max(0.0);
    (
        (x_ratio * (view_width + max_x) - view_width * 0.5).clamp(0.0, max_x),
        (y_ratio * (view_height + max_y) - view_height * 0.5).clamp(0.0, max_y),
    )
}
