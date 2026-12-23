use super::*;
use crate::drag_cue::drag_effect;
use crate::photo_layout::{self, PhotoInput, PhotoItem};
use crate::state::photo_dimensions::PhotoAspect;
use std::borrow::Cow;

/// Path used to read a photo's dimensions without allocating for ordinary
/// listing rows, whose `entry.path` is already set.
fn photo_dimension_path<'a>(
    current_dir: Option<&'a Path>,
    entry: &'a FileEntry,
) -> Option<Cow<'a, Path>> {
    if entry.portable_target.is_some() || current_dir.is_some_and(fs::is_recycle_bin_path) {
        return None;
    }
    if let Some(path) = entry.path.as_deref() {
        return Some(Cow::Borrowed(path));
    }
    let dir = current_dir?;
    Some(Cow::Owned(dir.join(entry.view.name.as_ref())))
}

impl Drift {
    /// Natural aspect of a photo, read from the cached header dimensions.
    /// Queues a header read when missing; non-photos and portable items are
    /// immediately known.
    fn photo_aspect_state(&mut self, current_dir: Option<&Path>, entry: &FileEntry) -> PhotoAspect {
        if entry.is_folder || !is_image_name(entry.view.name.as_ref()) {
            return PhotoAspect::Known(1.0);
        }
        if let Some(item) = &entry.portable_target {
            return PhotoAspect::Known(
                self.listing_portable_thumbnail_aspect(item, entry.modified_time, entry.size_bytes)
                    .unwrap_or(1.0),
            );
        }
        let Some(path) = photo_dimension_path(current_dir, entry) else {
            return PhotoAspect::Known(1.0);
        };
        self.photo_dimensions.aspect_or_request(
            path.as_ref(),
            entry.modified_time,
            entry.size_bytes,
        )
    }

    /// Same lookup without queueing work, for read-only reveal geometry.
    fn photo_aspect_peek(&self, current_dir: Option<&Path>, entry: &FileEntry) -> PhotoAspect {
        if entry.is_folder || !is_image_name(entry.view.name.as_ref()) {
            return PhotoAspect::Known(1.0);
        }
        if let Some(item) = &entry.portable_target {
            return PhotoAspect::Known(
                self.listing_portable_thumbnail_aspect(item, entry.modified_time, entry.size_bytes)
                    .unwrap_or(1.0),
            );
        }
        let Some(path) = photo_dimension_path(current_dir, entry) else {
            return PhotoAspect::Known(1.0);
        };
        self.photo_dimensions
            .peek_aspect(path.as_ref(), entry.modified_time, entry.size_bytes)
    }

    /// Layout the Photos view would use for these already ordered rows.
    pub(crate) fn photos_layout_for_rows(
        &self,
        id: PanelId,
        rows: &[(usize, &FileEntry)],
    ) -> photo_layout::PhotoLayout {
        let panel = self.panels.get(&id);
        let content_width = panel.map_or(800.0, |p| p.content_width);
        let content_scale = panel.map_or(1.0, |p| p.content_scale());
        let rem = self.settings.rem_size_px();
        let card = GridCardLayout::new("medium", rem, content_scale);
        let current_dir = panel.and_then(|p| p.current_path.as_deref());
        let padding = photo_layout::PHOTO_PADDING * content_scale;
        let width = (content_width - padding * 2.0 - 10.0).max(160.0);
        let inputs: Vec<PhotoInput> = rows
            .iter()
            .enumerate()
            .map(|(pos, (_, entry))| {
                // Reveal geometry needs the whole timeline; pending photos
                // use a square placeholder here so scrolling still lands near
                // the target while the render layout withholds their day.
                let (aspect, aspect_known) = match self.photo_aspect_peek(current_dir, entry) {
                    PhotoAspect::Known(aspect) => (aspect, true),
                    PhotoAspect::Pending => (1.0, true),
                };
                PhotoInput {
                    pos,
                    is_photo: photo_layout::is_photo(entry),
                    is_folder: entry.is_folder,
                    modified: entry.modified_time,
                    aspect,
                    aspect_known,
                }
            })
            .collect();
        photo_layout::layout_photos(
            &inputs,
            width,
            content_scale,
            card.card_width,
            card.card_height(),
            card.spacing,
        )
    }

    pub(super) fn photos_content_el(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let devices = self.locations.devices.clone();
        let palette = self.palette;
        let show_file_extensions = self.settings.show_file_extensions;
        let thumbnail_scale = self.settings.thumbnail_scale;

        let mut rows = self.panel_visible(id);
        photo_layout::sort_photo_rows(&mut rows);
        let current_dir = self.panels.get(&id).and_then(|p| p.current_path.clone());
        let content_scale = self.panels.get(&id).map_or(1.0, |p| p.content_scale());
        let rem = self.settings.rem_size_px();
        let grid = GridCardLayout::new("medium", rem, content_scale);
        let padding = photo_layout::PHOTO_PADDING * content_scale;
        let gap = photo_layout::PHOTO_GAP * content_scale;
        let panel_width = self.panels.get(&id).map_or(800.0, |p| p.content_width);
        let width = (panel_width - padding * 2.0 - 10.0).max(160.0);

        let mut inputs: Vec<PhotoInput> = Vec::with_capacity(rows.len());
        for (pos, (_, entry)) in rows.iter().enumerate() {
            let is_photo = photo_layout::is_photo(entry);
            let (aspect, aspect_known) = if is_photo {
                match self.photo_aspect_state(current_dir.as_deref(), entry) {
                    PhotoAspect::Known(aspect) => (aspect, true),
                    PhotoAspect::Pending => (1.0, false),
                }
            } else {
                (1.0, true)
            };
            inputs.push(PhotoInput {
                pos,
                is_photo,
                is_folder: entry.is_folder,
                modified: entry.modified_time,
                aspect,
                aspect_known,
            });
        }
        let signature = photo_layout::layout_signature(
            &inputs,
            width,
            content_scale,
            grid.card_width,
            grid.card_height(),
            grid.spacing,
        );
        let layout = if let Some(layout) = self.photo_layouts.get(id, signature) {
            layout
        } else {
            let layout = std::rc::Rc::new(photo_layout::layout_photos(
                &inputs,
                width,
                content_scale,
                grid.card_width,
                grid.card_height(),
                grid.spacing,
            ));
            self.photo_layouts
                .insert(id, signature, std::rc::Rc::clone(&layout));
            layout
        };

        let selected: HashSet<usize> = self
            .panels
            .get(&id)
            .map(|p| {
                p.selected_indices(p.entries(&self.datasets))
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        let selected_rows = self.panel_selected_rows(id);
        let selected_folders: Vec<PathBuf> = selected_rows
            .iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(path, _)| path.clone())
            .collect();
        let selected_paths: Vec<PathBuf> =
            selected_rows.into_iter().map(|(path, _)| path).collect();
        let selected_portable = self.panel_selected_portable(id);

        let photos_scroll_id = current_dir.as_deref().map_or_else(
            || SharedString::from(format!("p{id}-photos-scroll-empty")),
            |path| panel_path_scroll_id(id, "photos", path),
        );
        let directory_error = current_dir
            .as_deref()
            .and_then(|path| self.directory_error_el(id, path, cx));
        let view_entity = cx.entity();
        let canvas_view = cx.entity();
        let card_view = cx.entity();
        let heights = layout.heights.clone();
        let rows_for_canvas = rows;

        let content = virtual_rows::virtual_rows(heights, 0.0, move |range, window, cx| {
            canvas_view.update(cx, move |this, cx| {
                let current_dir = current_dir.clone();
                let devices = devices.clone();
                let mut rendered = Vec::with_capacity(range.len());
                for item_index in range {
                    let Some(item) = layout.items.get(item_index) else {
                        continue;
                    };
                    match item {
                        PhotoItem::Month { year, month, count } => {
                            let (year, month, count) = (*year, *month, *count);
                            let label = photo_layout::month_label(year, month);
                            let count_label = if count == 1 {
                                "1 photo".to_string()
                            } else {
                                format!("{count} photos")
                            };
                            rendered.push(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .px(px(padding))
                                    .pt(px(2.0 * content_scale))
                                    .child(
                                        div()
                                            .text_size(px(rem * 1.05 * content_scale))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(text_main(palette))
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(rem * 0.78 * content_scale))
                                            .text_color(text_faint(palette))
                                            .child(count_label),
                                    )
                                    .into_any_element(),
                            );
                        }
                        PhotoItem::Day { year, month, day } => {
                            let label = photo_layout::day_label(*year, *month, *day).to_uppercase();
                            rendered.push(
                                div()
                                    .px(px(padding))
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(px(rem * 0.7 * content_scale))
                                            .text_color(text_faint(palette))
                                            .child(label),
                                    )
                                    .into_any_element(),
                            );
                        }
                        PhotoItem::Photos(placements) => {
                            let mut cards: Vec<AnyElement> = Vec::with_capacity(placements.len());
                            for placement in placements {
                                let Some((idx, f)) = rows_for_canvas.get(placement.pos).cloned()
                                else {
                                    continue;
                                };
                                let is_sel = selected.contains(&idx);
                                let name = f.view.name.clone();
                                let modified_time = f.modified_time;
                                let size_bytes = f.size_bytes;
                                let path = row_target_path(current_dir.as_deref(), &f);
                                let portable_target = f.portable_target.clone();
                                let is_pending_cut = path
                                    .as_deref()
                                    .is_some_and(|path| this.is_pending_cut_path(path));
                                let card_devices = devices.clone();
                                let shell_icon = this.resolved_shell_icon_for(
                                    name.as_ref(),
                                    false,
                                    path.as_deref(),
                                    modified_time,
                                    size_bytes,
                                );
                                let load_thumbnails = match portable_target.as_ref() {
                                    Some(item) => thumbnail_policy_portable(item, &this.settings),
                                    None => {
                                        thumbnail_policy_optional(path.as_deref(), &this.settings)
                                    }
                                };
                                let listing_thumbnail =
                                    if load_thumbnails && is_image_name(name.as_ref()) {
                                        match portable_target.as_ref() {
                                            Some(item) => this.listing_portable_thumbnail_for(
                                                item,
                                                modified_time,
                                                size_bytes,
                                                false,
                                            ),
                                            None => path.as_deref().and_then(|path| {
                                                this.listing_thumbnail_for(
                                                    path,
                                                    modified_time,
                                                    size_bytes,
                                                    false,
                                                )
                                            }),
                                        }
                                    } else {
                                        None
                                    };
                                let fallback_size = placement
                                    .width
                                    .min(placement.height)
                                    .clamp(28.0, 64.0 * content_scale);
                                let visual = if let Some(image) = listing_thumbnail {
                                    let thumb_id = SharedString::from(format!(
                                        "thumb-photo-{}",
                                        path.as_ref().map_or_else(
                                            || format!("{name}-{modified_time:?}-{size_bytes:?}"),
                                            |path| path.display().to_string()
                                        )
                                    ));
                                    img(image)
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .with_animation(
                                            thumb_id,
                                            motion::entrance_animation_at(motion::DURATION_REVEAL),
                                            |img, progress| img.opacity(progress),
                                        )
                                        .into_any_element()
                                } else {
                                    div()
                                        .size_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(listing_file_visual_el(
                                            name.as_ref(),
                                            false,
                                            path.clone(),
                                            modified_time,
                                            size_bytes,
                                            thumbnail_scale,
                                            load_thumbnails,
                                            shell_icon,
                                            None,
                                            fallback_size,
                                            fallback_size * 0.55,
                                            palette,
                                        ))
                                        .into_any_element()
                                };
                                let drag_folders: Vec<PathBuf> = if is_sel {
                                    selected_folders.clone()
                                } else {
                                    Vec::new()
                                };
                                let drag_paths = if is_sel {
                                    selected_paths.clone()
                                } else {
                                    path.clone().into_iter().collect()
                                };
                                let drag = FileDrag {
                                    paths: drag_paths,
                                    folders: drag_folders,
                                    portable: crate::portable_ui::drag_items(
                                        &f,
                                        is_sel,
                                        &selected_portable,
                                    ),
                                };
                                let photo_id = SharedString::from(format!("p{id}-photo-{idx}"));
                                let caption_font = rem * 0.72 * content_scale;
                                let caption = div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .px(px(8.0 * content_scale))
                                    .py(px(5.0 * content_scale))
                                    .bg(rgb(0x0b1626).alpha(0.62))
                                    .flex()
                                    .items_center()
                                    .child(grid_name_clamp(
                                        div()
                                            .w_full()
                                            .min_w(px(0.0))
                                            .h(px(caption_font * 1.2))
                                            .text_size(px(caption_font))
                                            .line_height(px(caption_font * 1.2))
                                            .text_color(rgb(0xffffff))
                                            .child(
                                                this.file_name_element(
                                                    id,
                                                    name.as_ref(),
                                                    false,
                                                    show_file_extensions,
                                                    f.path.as_deref(),
                                                    Some(NameWrap {
                                                        width: (placement.width
                                                            - 16.0 * content_scale)
                                                            .max(24.0),
                                                        font_size: caption_font,
                                                    }),
                                                    window,
                                                    cx,
                                                ),
                                            ),
                                        1,
                                    ));
                                cards.push(
                                    div()
                                        .id(photo_id)
                                        .relative()
                                        .w(px(placement.width))
                                        .h(px(placement.height))
                                        .flex_shrink_0()
                                        .rounded(px(6.0 * content_scale))
                                        .overflow_hidden()
                                        .bg(bg_tabbar(palette))
                                        .border_1()
                                        .border_color(if is_sel {
                                            accent(palette)
                                        } else {
                                            bg_main(palette)
                                        })
                                        .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                                        .cursor_pointer()
                                        .when(!is_sel, |el| {
                                            el.hover(|s| s.border_color(border_c(palette)))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                move |this, event: &MouseDownEvent, window, cx| {
                                                    this.gestures.selection_row_pressed = Some(id);
                                                    if this.settings.act_on_press {
                                                        this.active = id;
                                                        window.focus(&this.chrome.focus_handle, cx);
                                                        this.panel_click_row(
                                                            id,
                                                            idx,
                                                            event.modifiers,
                                                            cx,
                                                        );
                                                        if Self::should_open_on_press(
                                                            this.settings.single_click_to_open,
                                                            event.click_count,
                                                        ) {
                                                            this.panel_open_selected(id, cx);
                                                        }
                                                    }
                                                },
                                            ),
                                        )
                                        .on_mouse_move(cx.listener(
                                            move |this, event: &MouseMoveEvent, _, cx| {
                                                this.update_selection_sweep(id, idx, event, cx);
                                            },
                                        ))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if this.settings.act_on_press
                                                    && matches!(event, ClickEvent::Mouse(_))
                                                {
                                                    cx.stop_propagation();
                                                    return;
                                                }
                                                cx.stop_propagation();
                                                this.active = id;
                                                window.focus(&this.chrome.focus_handle, cx);
                                                this.panel_click_row(
                                                    id,
                                                    idx,
                                                    event.modifiers(),
                                                    cx,
                                                );
                                                if this.settings.single_click_to_open
                                                    || Self::is_double_click(event)
                                                {
                                                    this.panel_open_selected(id, cx);
                                                }
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.panel_context_row(id, idx, cx);
                                            }),
                                        )
                                        .on_drag(
                                            drag.clone(),
                                            move |payload: &FileDrag, _, _, cx| {
                                                cx.new(|_| drag_cue::FileDragGhost {
                                                    items: payload.paths.len()
                                                        + payload.portable.len(),
                                                    palette,
                                                })
                                            },
                                        )
                                        .external_drag_payload(move |payload: &FileDrag, _, _| {
                                            crate::portable_ui::external_drag_payload(
                                                card_devices.as_ref(),
                                                payload,
                                            )
                                        })
                                        .child(visual)
                                        .child(caption)
                                        .child(this.selection_bounds_tracker(id, idx))
                                        .test_support()
                                        .into_any_element(),
                                );
                            }
                            rendered.push(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_start()
                                    .gap(px(gap))
                                    .px(px(padding))
                                    .children(cards)
                                    .into_any_element(),
                            );
                        }
                        PhotoItem::OtherHeader {
                            count,
                            folders,
                            photos_above,
                        } => {
                            let (count, folders, photos_above) = (*count, *folders, *photos_above);
                            let title = if photos_above > 0 {
                                "Other files"
                            } else {
                                "All files"
                            };
                            let files = count.saturating_sub(folders);
                            let mut meta = Vec::new();
                            if folders > 0 {
                                meta.push(format!(
                                    "{folders} folder{}",
                                    if folders == 1 { "" } else { "s" }
                                ));
                            }
                            if files > 0 {
                                meta.push(format!(
                                    "{files} file{}",
                                    if files == 1 { "" } else { "s" }
                                ));
                            }
                            rendered.push(
                                div()
                                    .px(px(padding))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(rem * 0.9 * content_scale))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(text_main(palette))
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(rem * 0.78 * content_scale))
                                            .text_color(text_faint(palette))
                                            .child(meta.join(" · ")),
                                    )
                                    .into_any_element(),
                            );
                        }
                        PhotoItem::OtherRow(positions) => {
                            let mut cards: Vec<AnyElement> = Vec::with_capacity(positions.len());
                            for &pos in positions {
                                let Some((idx, f)) = rows_for_canvas.get(pos).cloned() else {
                                    continue;
                                };
                                let is_sel = selected.contains(&idx);
                                let is_folder = f.is_folder;
                                let name = f.view.name.clone();
                                let size = f.view.size.clone();
                                let modified_time = f.modified_time;
                                let size_bytes = f.size_bytes;
                                let path = row_target_path(current_dir.as_deref(), &f);
                                let portable_target = f.portable_target.clone();
                                let size_pending = is_folder
                                    && f.folder_totals.is_none()
                                    && path
                                        .as_deref()
                                        .is_some_and(|path| this.backend.size_pending(path));
                                let is_pending_cut = path
                                    .as_deref()
                                    .is_some_and(|path| this.is_pending_cut_path(path));
                                let is_recent = path
                                    .as_deref()
                                    .is_some_and(|path| this.is_recent_item(path));
                                let shell_icon = this.resolved_shell_icon_for(
                                    name.as_ref(),
                                    is_folder,
                                    path.as_deref(),
                                    modified_time,
                                    size_bytes,
                                );
                                let load_thumbnails = match portable_target.as_ref() {
                                    Some(item) => thumbnail_policy_portable(item, &this.settings),
                                    None => {
                                        thumbnail_policy_optional(path.as_deref(), &this.settings)
                                    }
                                };
                                let listing_thumbnail = if load_thumbnails
                                    && (is_folder || is_image_name(name.as_ref()))
                                {
                                    match portable_target.as_ref() {
                                        Some(item) => this.listing_portable_thumbnail_for(
                                            item,
                                            modified_time,
                                            size_bytes,
                                            is_folder,
                                        ),
                                        None => path.as_deref().and_then(|path| {
                                            this.listing_thumbnail_for(
                                                path,
                                                modified_time,
                                                size_bytes,
                                                is_folder,
                                            )
                                        }),
                                    }
                                } else {
                                    None
                                };
                                let card_devices = devices.clone();
                                let drop_target = path.clone();
                                let drop_is_folder = is_folder;
                                let portable_drop_target = if is_folder {
                                    portable_target.clone()
                                } else {
                                    None
                                };
                                let drag_folders: Vec<PathBuf> = if is_sel {
                                    selected_folders.clone()
                                } else if is_folder {
                                    path.iter().cloned().collect()
                                } else {
                                    Vec::new()
                                };
                                let drag_paths = if is_sel {
                                    selected_paths.clone()
                                } else {
                                    path.clone().into_iter().collect()
                                };
                                let drag = FileDrag {
                                    paths: drag_paths,
                                    folders: drag_folders,
                                    portable: crate::portable_ui::drag_items(
                                        &f,
                                        is_sel,
                                        &selected_portable,
                                    ),
                                };
                                let card = div()
                                    .id(SharedString::from(format!("p{id}-card-{idx}")))
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(px(grid.inner_gap))
                                    .w(px(grid.card_width))
                                    .h(px(grid.card_height()))
                                    .flex_shrink_0()
                                    .p(px(grid.padding))
                                    .rounded_lg()
                                    .bg(if is_sel {
                                        bg_selection(palette)
                                    } else {
                                        bg_main(palette)
                                    })
                                    .border_1()
                                    .border_color(if is_sel {
                                        accent(palette).alpha(0.35)
                                    } else {
                                        bg_main(palette)
                                    })
                                    .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                                    .cursor_pointer()
                                    .hover(|s| {
                                        if is_sel {
                                            s
                                        } else {
                                            s.bg(bg_hover(palette)).border_color(border_c(palette))
                                        }
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(
                                            move |this, event: &MouseDownEvent, window, cx| {
                                                this.gestures.selection_row_pressed = Some(id);
                                                if this.settings.act_on_press {
                                                    this.active = id;
                                                    window.focus(&this.chrome.focus_handle, cx);
                                                    this.panel_click_row(
                                                        id,
                                                        idx,
                                                        event.modifiers,
                                                        cx,
                                                    );
                                                    if Self::should_open_on_press(
                                                        this.settings.single_click_to_open,
                                                        event.click_count,
                                                    ) {
                                                        this.panel_open_selected(id, cx);
                                                    }
                                                }
                                            },
                                        ),
                                    )
                                    .on_mouse_move(cx.listener(
                                        move |this, event: &MouseMoveEvent, _, cx| {
                                            this.update_selection_sweep(id, idx, event, cx);
                                        },
                                    ))
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if this.settings.act_on_press
                                                && matches!(event, ClickEvent::Mouse(_))
                                            {
                                                cx.stop_propagation();
                                                return;
                                            }
                                            cx.stop_propagation();
                                            this.active = id;
                                            window.focus(&this.chrome.focus_handle, cx);
                                            this.panel_click_row(id, idx, event.modifiers(), cx);
                                            if this.settings.single_click_to_open
                                                || Self::is_double_click(event)
                                            {
                                                this.panel_open_selected(id, cx);
                                            }
                                        },
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.panel_context_row(id, idx, cx);
                                        }),
                                    )
                                    .map(|element| {
                                        this.right_drop_row(
                                            element,
                                            id,
                                            drop_target.clone(),
                                            portable_drop_target.clone(),
                                            drop_is_folder,
                                            cx,
                                        )
                                    })
                                    .drag_over::<FileDrag>(move |style, _, _, _| {
                                        if is_folder {
                                            style
                                                .bg(accent(palette).alpha(0.12))
                                                .border_color(accent(palette))
                                        } else {
                                            style
                                        }
                                    })
                                    .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                        if is_folder {
                                            style
                                                .bg(accent(palette).alpha(0.12))
                                                .border_color(accent(palette))
                                        } else {
                                            style
                                        }
                                    })
                                    .on_drag(drag.clone(), move |payload: &FileDrag, _, _, cx| {
                                        cx.new(|_| drag_cue::FileDragGhost {
                                            items: payload.paths.len() + payload.portable.len(),
                                            palette,
                                        })
                                    })
                                    .external_drag_payload(move |payload: &FileDrag, _, _| {
                                        crate::portable_ui::external_drag_payload(
                                            card_devices.as_ref(),
                                            payload,
                                        )
                                    })
                                    .on_drop({
                                        let view = card_view.clone();
                                        let target = drop_target.clone();
                                        let portable_target = portable_drop_target.clone();
                                        move |payload: &FileDrag, window, cx: &mut App| {
                                            view.update(cx, |this, cx| {
                                                this.drop_paths_on_row(
                                                    crate::portable_ui::drag_sources(payload),
                                                    target.clone(),
                                                    portable_target.clone(),
                                                    drop_is_folder,
                                                    drag_effect(
                                                        window.modifiers(),
                                                        fs::TransferMode::Move,
                                                    ),
                                                    cx,
                                                );
                                            });
                                        }
                                    })
                                    .on_drop({
                                        let view = card_view.clone();
                                        let target = drop_target;
                                        let portable_target = portable_drop_target;
                                        move |paths: &ExternalPaths, window, cx: &mut App| {
                                            view.update(cx, |this, cx| {
                                                this.drop_paths_on_row(
                                                    paths.paths().to_vec(),
                                                    target.clone(),
                                                    portable_target.clone(),
                                                    drop_is_folder,
                                                    drag_effect(
                                                        window.modifiers(),
                                                        fs::TransferMode::Copy,
                                                    ),
                                                    cx,
                                                );
                                            });
                                        }
                                    })
                                    .child(listing_file_visual_el(
                                        name.as_ref(),
                                        is_folder,
                                        path.clone(),
                                        modified_time,
                                        size_bytes,
                                        thumbnail_scale,
                                        load_thumbnails,
                                        shell_icon,
                                        listing_thumbnail,
                                        grid.icon_box,
                                        grid.glyph,
                                        palette,
                                    ))
                                    .child(grid_name_clamp(
                                        div()
                                            .w_full()
                                            .min_w(px(0.0))
                                            .h(px(grid.name_height()))
                                            .text_center()
                                            .text_size(px(grid.name_font))
                                            .line_height(px(grid.name_line))
                                            .text_color(text_main(palette))
                                            .child(this.file_name_element(
                                                id,
                                                name.as_ref(),
                                                is_folder,
                                                show_file_extensions,
                                                f.path.as_deref(),
                                                Some(NameWrap {
                                                    width: grid.card_width
                                                        - 2.0 * (grid.padding + 1.0),
                                                    font_size: grid.name_font,
                                                }),
                                                window,
                                                cx,
                                            )),
                                        GRID_NAME_LINES,
                                    ))
                                    .when(is_recent, |element| {
                                        element.child(
                                            div()
                                                .absolute()
                                                .top_1()
                                                .right_1()
                                                .child(recent_item_marker(true, palette)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(grid.size_font))
                                            .line_height(px(grid.size_line))
                                            .text_color(text_faint(palette))
                                            .when(size_pending, |label| {
                                                label
                                                    .h(px(grid.size_line))
                                                    .flex()
                                                    .items_center()
                                                    .child(size_pending_dots(
                                                        format!("p{id}-size-pending-{idx}").into(),
                                                        palette,
                                                    ))
                                            })
                                            .when(!size_pending, |label| label.child(size)),
                                    );
                                cards.push(
                                    card.child(this.selection_bounds_tracker(id, idx))
                                        .test_support()
                                        .into_any_element(),
                                );
                            }
                            rendered.push(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_start()
                                    .gap(px(grid.spacing))
                                    .px(px(padding))
                                    .children(cards)
                                    .into_any_element(),
                            );
                        }
                        PhotoItem::Loading { remaining } => {
                            rendered.push(
                                div()
                                    .px(px(padding))
                                    .flex()
                                    .items_center()
                                    .text_size(px(rem * 0.8 * content_scale))
                                    .text_color(text_dim(palette))
                                    .child(format!(
                                        "Reading photo sizes… {remaining} photo{} left",
                                        if *remaining == 1 { "" } else { "s" }
                                    ))
                                    .into_any_element(),
                            );
                        }
                    }
                }
                rendered
            })
        });

        let selection_overlay = self.selection_rectangle_overlay(id);
        div()
            .id(photos_scroll_id.clone())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
            .id(photos_scroll_id)
            .with_scroll_handle(self.tab_scroll(id, "photos"))
            .py(px(6.0 * content_scale))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.begin_rectangle_selection(id, event);
                }),
            )
            .map(|element| self.right_drop_background(element, id, cx))
            .on_drop({
                let view = view_entity.clone();
                move |paths: &ExternalPaths, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.drop_into_panel(
                            id,
                            paths.paths().to_vec(),
                            drag_effect(window.modifiers(), fs::TransferMode::Copy),
                        );
                        cx.notify();
                    });
                }
            })
            .on_drop({
                let view = view_entity;
                move |payload: &FileDrag, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.drop_into_panel(
                            id,
                            crate::portable_ui::drag_sources(payload),
                            drag_effect(window.modifiers(), fs::TransferMode::Move),
                        );
                        cx.notify();
                    });
                }
            })
            .child(content)
            .children(directory_error)
            .when(self.settings.scroll_beyond_last_item, |element| {
                element.child(div().w_full().h(px(160.0)))
            })
            .when_some(selection_overlay, |element, overlay| element.child(overlay))
            .into_any_element()
    }
}
