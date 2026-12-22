use super::*;
use crate::drag_cue::drag_effect;

impl Drift {
    pub(super) fn tree_content_el(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let devices = self.locations.devices.clone();
        let palette = self.palette;
        let show_file_extensions = self.settings.show_file_extensions;
        let selection_boxes_setting = self.settings.show_selection_boxes;
        let Some(root) = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone())
        else {
            return self.content_el_standard(id, cx);
        };
        if fs::is_recycle_bin_path(&root) {
            return self.content_el_standard(id, cx);
        }
        let expanded = self
            .panels
            .get(&id)
            .map(|panel| panel.expanded_tree_dirs.clone())
            .unwrap_or_default();
        let rows = self.panel_tree_rows(id);
        let selected_set: HashSet<PathBuf> = self
            .panels
            .get(&id)
            .map(|panel| panel.selection.native_paths().into_iter().collect())
            .unwrap_or_default();
        let selection_order: Rc<Vec<PathBuf>> =
            Rc::new(rows.iter().map(|(path, _, _)| path.clone()).collect());
        let thumbnail_scale = self.settings.thumbnail_scale;
        let selected_paths: Vec<PathBuf> = selection_order
            .iter()
            .filter(|path| selected_set.contains(*path))
            .cloned()
            .collect();
        let selected_folders: Vec<PathBuf> = rows
            .iter()
            .filter(|(path, entry, _)| entry.is_folder && selected_set.contains(path))
            .map(|(path, _, _)| path.clone())
            .collect();
        let show_selection_boxes = selection_indicator::should_show_checkbox(
            selection_boxes_setting,
            selected_paths.len(),
        );
        let view = cx.entity();
        enum TreeItem {
            File(usize),
            Message(AnyElement),
        }
        let row_height = self.panel_row_height(id);
        let mut items = Vec::new();
        let mut heights = Vec::new();
        for (row_idx, (path, entry, depth)) in rows.iter().enumerate() {
            items.push(Some(TreeItem::File(row_idx)));
            heights.push(row_height);
            let is_folder = entry.is_folder;
            let open = expanded.contains(path);
            let mut messages = Vec::new();
            if is_folder && open {
                if let Some(error) = self.tree_directory_error_el(id, path, depth + 1, cx) {
                    messages.push(error);
                } else if self.directory_read_pending(path)
                    && self
                        .datasets
                        .get(path.to_string_lossy().as_ref())
                        .is_none_or(Vec::is_empty)
                {
                    messages.push(
                        div()
                            .id(SharedString::from(format!(
                                "tree-loading-{id}-{}",
                                path.display()
                            )))
                            .flex()
                            .items_center()
                            .h(px(self.panel_row_height(id)))
                            .pl(px(8.0 + (depth + 1) as f32 * 17.0))
                            .text_xs()
                            .text_color(text_faint(palette))
                            .child("Reading folder…")
                            .into_any_element(),
                    );
                }
            }

            for message in messages {
                items.push(Some(TreeItem::Message(message)));
                heights.push(row_height);
            }
        }
        if let Some(error) = self.directory_error_el(id, &root, cx) {
            items.push(Some(TreeItem::Message(error)));
            heights.push(96.0);
        }
        let tree_view = view.clone();
        let row_view = view.clone();
        let tree_content = virtual_rows::virtual_rows(heights, 720.0, move |range, window, cx| {
            tree_view.update(cx, |this, cx| {
                let mut rendered = Vec::with_capacity(range.len());
                for item_index in range {
                    let Some(item) = items[item_index].take() else {
                        continue;
                    };
                    let row_idx = match item {
                        TreeItem::Message(message) => {
                            rendered.push(message);
                            continue;
                        }
                        TreeItem::File(index) => index,
                    };
                    let (path, entry, depth) = rows[row_idx].clone();
                    let name = entry.view.name.clone();
                    let is_folder = entry.is_folder;
                    let is_selected = selected_set.contains(&path);
                    let is_pending_cut = this.is_pending_cut_path(&path);
                    let is_recent = this.is_recent_item(&path);
                    let kind = entry.view.kind.clone();
                    let modified = entry.view.modified.clone();
                    let modified_time = entry.modified_time;
                    let size_bytes = entry.size_bytes;
                    let size_pending = is_folder
                        && entry.folder_totals.is_none()
                        && this.backend.size_pending(&path);
                    let (folders, files) = if size_pending {
                        (SharedString::default(), SharedString::default())
                    } else {
                        (entry.view.folders.clone(), entry.view.files.clone())
                    };
                    let size = entry.view.size.clone();
                    let open = expanded.contains(&path);
                    let shell_icon = this.resolved_shell_icon_for(
                        name.as_ref(),
                        is_folder,
                        Some(&path),
                        modified_time,
                        size_bytes,
                    );
                    let shell_type_name = this.shell_type_name_for(name.as_ref(), is_folder);
                    let load_thumbnails = thumbnail_policy(&path, &this.settings);
                    let listing_thumbnail =
                        if load_thumbnails && (is_folder || is_image_name(name.as_ref())) {
                            this.listing_thumbnail_for(&path, modified_time, size_bytes, is_folder)
                        } else {
                            None
                        };
                    let click_path = path.clone();
                    let press_path = path.clone();
                    let context_path = path.clone();
                    let toggle_path = path.clone();
                    let drop_target = Some(path.clone());
                    let drop_is_folder = is_folder;
                    let drag_paths = if is_selected {
                        selected_paths.clone()
                    } else {
                        vec![path.clone()]
                    };
                    let drag_folders = if is_selected {
                        selected_folders.clone()
                    } else if is_folder {
                        vec![path.clone()]
                    } else {
                        Vec::new()
                    };
                    let drag_payload = FileDrag {
                        paths: drag_paths,
                        folders: drag_folders,
                        portable: Vec::new(),
                    };
                    let icon_group = SharedString::from(format!("tree-{id}-{}", path.display()));
                    rendered.push(
                        div()
                            .id(SharedString::from(format!(
                                "tree-row-{id}-{}",
                                path.display()
                            )))
                            .flex()
                            .flex_row()
                            .items_center()
                            .h(px(this.panel_row_height(id)))
                            .pl(px(8.0 + depth as f32 * 17.0))
                            .pr_2()
                            .mx_1()
                            .rounded_md()
                            .group(icon_group.clone())
                            .cursor_pointer()
                            .bg(if is_selected {
                                bg_selection(palette)
                            } else {
                                bg_main(palette)
                            })
                            .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                            .text_color(text_main(palette))
                            .hover(|style| {
                                if is_selected {
                                    style
                                } else {
                                    style.bg(bg_hover(palette))
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    this.gestures.selection_row_pressed = Some(id);
                                    if !this.settings.act_on_press {
                                        return;
                                    }
                                    this.active = id;
                                    window.focus(&this.chrome.focus_handle, cx);
                                    this.panel_select_tree_path(
                                        id,
                                        &press_path,
                                        event.modifiers,
                                        cx,
                                    );
                                    if Self::should_open_on_press(
                                        this.settings.single_click_to_open,
                                        event.click_count,
                                    ) {
                                        if is_folder {
                                            this.panel_navigate_path(id, &press_path, cx);
                                        } else {
                                            this.open_path_with_default_app(press_path.clone(), cx);
                                        }
                                    }
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                move |this, event: &MouseMoveEvent, _, cx| {
                                    this.update_tree_selection_sweep(id, row_idx, event, cx);
                                },
                            ))
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if this.settings.act_on_press
                                    && matches!(event, ClickEvent::Mouse(_))
                                {
                                    cx.stop_propagation();
                                    return;
                                }
                                cx.stop_propagation();
                                this.active = id;
                                window.focus(&this.chrome.focus_handle, cx);
                                this.panel_select_tree_path(id, &click_path, event.modifiers(), cx);
                                if this.settings.single_click_to_open
                                    || Self::is_double_click(event)
                                {
                                    if is_folder {
                                        this.panel_navigate_path(id, &click_path, cx);
                                    } else {
                                        this.open_path_with_default_app(click_path.clone(), cx);
                                    }
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.panels.get(&id).is_some_and(|panel| {
                                        panel.selection.contains_path(&context_path)
                                    }) {
                                        this.panel_select_tree_path(
                                            id,
                                            &context_path,
                                            Modifiers::default(),
                                            cx,
                                        );
                                    }
                                    this.defer_context_menu(id, None, cx);
                                }),
                            )
                            .on_drag(drag_payload, move |payload: &FileDrag, _, _, cx| {
                                cx.new(|_| drag_cue::FileDragGhost {
                                    items: payload.paths.len() + payload.portable.len(),
                                    palette,
                                })
                            })
                            .map(|element| {
                                this.right_drop_row(
                                    element,
                                    id,
                                    drop_target.clone(),
                                    None,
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
                            .external_drag_payload({
                                let devices = devices.clone();
                                move |payload: &FileDrag, _, _| {
                                    crate::portable_ui::external_drag_payload(
                                        devices.as_ref(),
                                        payload,
                                    )
                                }
                            })
                            .on_drop({
                                let view = row_view.clone();
                                let target = drop_target.clone();
                                move |payload: &FileDrag, window, cx: &mut App| {
                                    view.update(cx, |this, cx| {
                                        this.drop_paths_on_item(
                                            crate::portable_ui::drag_sources(payload),
                                            target.clone(),
                                            drop_is_folder,
                                            drag_effect(window.modifiers(), fs::TransferMode::Move),
                                            cx,
                                        );
                                    });
                                }
                            })
                            .on_drop({
                                let view = row_view.clone();
                                let target = drop_target;
                                move |paths: &ExternalPaths, window, cx: &mut App| {
                                    view.update(cx, |this, cx| {
                                        this.drop_paths_on_item(
                                            paths.paths().to_vec(),
                                            target.clone(),
                                            drop_is_folder,
                                            drag_effect(window.modifiers(), fs::TransferMode::Copy),
                                            cx,
                                        );
                                    });
                                }
                            })
                            .child(Self::tree_selection_checkbox_el(
                                id,
                                row_idx,
                                path.clone(),
                                icon_group.clone(),
                                is_selected,
                                selection_order.clone(),
                                show_selection_boxes,
                                cx,
                                palette,
                            ))
                            .child(if is_folder {
                                div()
                                    .id(SharedString::from(format!("tree-chevron-{id}-{row_idx}")))
                                    .w(px(16.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_tree_dir(id, toggle_path.clone(), cx);
                                    }))
                                    .child(
                                        Icon::new(if open {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .small(),
                                    )
                            } else {
                                div()
                                    .id(SharedString::from(format!("tree-file-{id}-{row_idx}")))
                                    .w(px(16.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Icon::new(IconName::File).small())
                            })
                            .child(
                                div()
                                    .group(icon_group.clone())
                                    .child(listing_file_visual_el(
                                        name.as_ref(),
                                        is_folder,
                                        Some(path.clone()),
                                        modified_time,
                                        size_bytes,
                                        thumbnail_scale,
                                        load_thumbnails,
                                        shell_icon,
                                        listing_thumbnail,
                                        20.0,
                                        16.0,
                                        palette,
                                    )),
                            )
                            .child(div().ml_1().flex_1().min_w(px(0.0)).truncate().child(
                                this.file_name_element(
                                    id,
                                    name.as_ref(),
                                    is_folder,
                                    show_file_extensions,
                                    Some(&path),
                                    None,
                                    window,
                                    cx,
                                ),
                            ))
                            .child(recent_item_marker(is_recent, palette))
                            .child(
                                div()
                                    .w(px(140.0))
                                    .flex_shrink_0()
                                    .pl_2()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .truncate()
                                    .child(shell_type_name.unwrap_or(kind)),
                            )
                            .child(
                                div()
                                    .w(px(150.0))
                                    .flex_shrink_0()
                                    .pl_2()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .truncate()
                                    .child(modified),
                            )
                            .child(
                                div()
                                    .w(px(58.0))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .text_center()
                                    .child(folders),
                            )
                            .child(
                                div()
                                    .w(px(58.0))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .text_center()
                                    .child(files),
                            )
                            .child(
                                div()
                                    .w(px(90.0))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .text_right()
                                    .when(size_pending, |cell| {
                                        cell.flex().justify_end().items_center().child(
                                            super::size_pending_dots(
                                                format!("p{id}-tree-size-pending-{row_idx}").into(),
                                                palette,
                                            ),
                                        )
                                    })
                                    .when(!size_pending, |cell| cell.child(size)),
                            )
                            .child(this.selection_bounds_tracker(id, row_idx))
                            .into_any_element(),
                    );
                }
                rendered
            })
        });
        let selection_overlay = self.selection_rectangle_overlay(id);
        let tree_scroll_id = panel_path_scroll_id(id, "tree", &root);
        div()
            .id(tree_scroll_id.clone())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
            .id(tree_scroll_id)
            .with_scroll_handle(self.tab_scroll(id, "tree"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.begin_rectangle_selection(id, event);
                }),
            )
            .map(|element| self.right_drop_background(element, id, cx))
            .on_drop({
                let view = view.clone();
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
                let view = view.clone();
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
            .child(tree_content)
            .when(self.settings.scroll_beyond_last_item, |element| {
                element.child(div().h(px(160.0)))
            })
            .when_some(selection_overlay, |element, overlay| element.child(overlay))
            .into_any_element()
    }
}
