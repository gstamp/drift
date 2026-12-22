use super::*;
use crate::drag_cue::drag_effect;

impl Drift {
    pub(super) fn columns_content_el(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let devices = self.locations.devices.clone();
        let palette = self.palette;
        let show_file_extensions = self.settings.show_file_extensions;
        let selection_boxes_setting = self.settings.show_selection_boxes;
        let Some(current) = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone())
        else {
            return self.content_el_standard(id, cx);
        };
        if fs::is_recycle_bin_path(&current) {
            return self.content_el_standard(id, cx);
        }
        let chain = self.panel_columns_visible_chain(id, &current);
        if chain.last().is_some_and(|path| path != &current) {
            if let Some(preview) = chain.last().cloned() {
                self.ensure_column_directory(&preview);
            }
        }
        let view = cx.entity();
        let mut columns = Vec::new();
        for (column_idx, dir) in chain.iter().enumerate() {
            let scroll_id = panel_path_scroll_id(id, "columns", dir);
            let entries = self.panel_column_rows(id, dir);
            let next = chain.get(column_idx + 1).cloned();
            let selected_for_column: HashSet<PathBuf> = self
                .panels
                .get(&id)
                .filter(|panel| panel.column_selection_parent.as_ref() == Some(dir))
                .map(|panel| panel.selection.native_paths().into_iter().collect())
                .unwrap_or_default();
            let selected_paths: Vec<PathBuf> = entries
                .iter()
                .map(|entry| dir.join(entry.view.name.as_ref()))
                .filter(|path| selected_for_column.contains(path))
                .collect();
            let selected_folders: Vec<PathBuf> = entries
                .iter()
                .filter(|entry| entry.is_folder)
                .map(|entry| dir.join(entry.view.name.as_ref()))
                .filter(|path| selected_for_column.contains(path))
                .collect();
            let show_selection_boxes = selection_indicator::should_show_checkbox(
                selection_boxes_setting,
                selected_paths.len(),
            );
            let row_height = self.panel_row_height(id);
            let directory = dir.clone();
            let column_view = view.clone();
            let row_view = view.clone();
            let devices = devices.clone();
            let content = virtual_rows::virtual_rows(
                std::iter::repeat_n(row_height, entries.len()),
                230.0,
                move |range, window, cx| {
                    column_view.update(cx, |this, cx| {
                        let dir = &directory;
                        let mut items = Vec::with_capacity(range.len());
                        for index in range {
                            let entry = entries[index].clone();
                            let name = entry.view.name.clone();
                            let path = dir.join(name.as_ref());
                            let is_pending_cut = this.is_pending_cut_path(&path);
                            let click_parent = dir.to_path_buf();
                            let click_path = path.clone();
                            let context_parent = dir.to_path_buf();
                            let context_path = path.clone();
                            let checkbox_parent = click_parent.clone();
                            let checkbox_path = click_path.clone();
                            let icon_group = SharedString::from(format!(
                                "p{id}-column-item-{column_idx}-{index}"
                            ));
                            let is_folder = entry.is_folder;
                            let highlighted = next.as_ref() == Some(&path);
                            let is_selected = selected_for_column.contains(&path);
                            let press_parent = click_parent.clone();
                            let press_path = click_path.clone();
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
                                paths: drag_paths.clone(),
                                folders: drag_folders,
                                portable: Vec::new(),
                            };
                            let drop_target = Some(path.clone());
                            let drop_is_folder = is_folder;
                            let drop_view = row_view.clone();
                            let shell_icon = this.resolved_shell_icon_for(
                                name.as_ref(),
                                is_folder,
                                Some(&path),
                                entry.modified_time,
                                entry.size_bytes,
                            );
                            items.push(
                                div()
                                    .id(SharedString::from(format!(
                                        "column-{id}-{column_idx}-{}",
                                        name
                                    )))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .px_2()
                                    .h(px(row_height))
                                    .mx_1()
                                    .rounded_md()
                                    .bg(if is_selected {
                                        bg_selection(palette)
                                    } else if highlighted {
                                        bg_hover(palette)
                                    } else {
                                        bg_main(palette)
                                    })
                                    .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                                    .text_color(text_main(palette))
                                    .group(icon_group.clone())
                                    .cursor_pointer()
                                    .when(!is_selected, |el| el.hover(|s| s.bg(bg_hover(palette))))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                            if !this.settings.act_on_press {
                                                return;
                                            }
                                            this.active = id;
                                            if event.modifiers.control {
                                                this.panel_select_column_path(
                                                    id,
                                                    &press_parent,
                                                    &press_path,
                                                    true,
                                                    cx,
                                                );
                                            } else if is_folder {
                                                if event.click_count >= 2 {
                                                    this.panel_enter_column_folder(
                                                        id,
                                                        &press_path,
                                                        cx,
                                                    );
                                                } else {
                                                    this.panel_select_column_path(
                                                        id,
                                                        &press_parent,
                                                        &press_path,
                                                        false,
                                                        cx,
                                                    );
                                                }
                                            } else {
                                                this.panel_select_column_path(
                                                    id,
                                                    &press_parent,
                                                    &press_path,
                                                    false,
                                                    cx,
                                                );
                                                if event.click_count >= 2 {
                                                    this.open_path_with_default_app(
                                                        press_path.clone(),
                                                        cx,
                                                    );
                                                }
                                            }
                                        }),
                                    )
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, _, cx| {
                                            if this.settings.act_on_press
                                                && matches!(event, ClickEvent::Mouse(_))
                                            {
                                                cx.stop_propagation();
                                                return;
                                            }
                                            cx.stop_propagation();
                                            this.active = id;
                                            if event.modifiers().control {
                                                this.panel_select_column_path(
                                                    id,
                                                    &click_parent,
                                                    &click_path,
                                                    true,
                                                    cx,
                                                );
                                            } else if is_folder {
                                                if Self::is_double_click(event) {
                                                    this.panel_enter_column_folder(
                                                        id,
                                                        &click_path,
                                                        cx,
                                                    );
                                                } else {
                                                    this.panel_select_column_path(
                                                        id,
                                                        &click_parent,
                                                        &click_path,
                                                        false,
                                                        cx,
                                                    );
                                                }
                                            } else {
                                                this.panel_select_column_path(
                                                    id,
                                                    &click_parent,
                                                    &click_path,
                                                    false,
                                                    cx,
                                                );
                                                if Self::is_double_click(event) {
                                                    this.open_path_with_default_app(
                                                        click_path.clone(),
                                                        cx,
                                                    );
                                                }
                                            }
                                        },
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let already_selected =
                                                this.panels.get(&id).is_some_and(|panel| {
                                                    panel.column_selection_parent.as_ref()
                                                        == Some(&context_parent)
                                                        && panel
                                                            .selection
                                                            .contains_path(&context_path)
                                                });
                                            if !already_selected {
                                                this.panel_select_column_path(
                                                    id,
                                                    &context_parent,
                                                    &context_path,
                                                    false,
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
                                        let view = drop_view.clone();
                                        let target = drop_target.clone();
                                        move |payload: &FileDrag, window, cx: &mut App| {
                                            view.update(cx, |this, cx| {
                                                this.drop_paths_on_item(
                                                    crate::portable_ui::drag_sources(payload),
                                                    target.clone(),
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
                                        let view = drop_view;
                                        let target = drop_target;
                                        move |paths: &ExternalPaths, window, cx: &mut App| {
                                            view.update(cx, |this, cx| {
                                                this.drop_paths_on_item(
                                                    paths.paths().to_vec(),
                                                    target.clone(),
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
                                    .child(
                                        selection_indicator::icon_slot(
                                            SharedString::from(format!(
                                                "p{id}-column-icon-{column_idx}-{index}"
                                            )),
                                            selection_indicator::Placement::ReplaceIcon(20.0),
                                            file_shell_icon_el(
                                                name.as_ref(),
                                                is_folder,
                                                shell_icon,
                                                18.0,
                                                16.0,
                                                palette,
                                            ),
                                            Self::column_selection_checkbox_el(
                                                id,
                                                column_idx,
                                                index,
                                                checkbox_parent,
                                                checkbox_path,
                                                icon_group.clone(),
                                                is_selected,
                                                show_selection_boxes,
                                                cx,
                                                palette,
                                            ),
                                            icon_group,
                                            is_selected,
                                            show_selection_boxes,
                                        )
                                        .test_support(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .truncate()
                                            .text_size(px(this.settings.rem_size_px()
                                                * 0.875
                                                * this
                                                    .panels
                                                    .get(&id)
                                                    .map_or(1.0, |p| p.content_scale())))
                                            .child(this.file_name_element(
                                                id,
                                                name.as_ref(),
                                                is_folder,
                                                show_file_extensions,
                                                Some(&path),
                                                None,
                                                window,
                                                cx,
                                            )),
                                    )
                                    .child(if is_folder {
                                        Icon::new(IconName::ChevronRight).small()
                                    } else {
                                        Icon::new(IconName::File).small()
                                    })
                                    .child(
                                        this.selection_bounds_tracker(
                                            id,
                                            (column_idx << 32) | index,
                                        ),
                                    )
                                    .test_support()
                                    .into_any_element(),
                            );
                        }
                        items
                    })
                },
            );
            let error = self.directory_error_el(id, dir, cx);
            let heading = dir.file_name().map_or_else(
                || dir.to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
            columns.push(
                div()
                    .flex()
                    .flex_col()
                    .w(px(240.0))
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(border_c(palette))
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_xs()
                            .text_color(text_faint(palette))
                            .truncate()
                            .child(heading),
                    )
                    .child(
                        div()
                            .id(scroll_id.clone())
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.0))
                            .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                            .id(scroll_id)
                            .with_scroll_handle(
                                self.tab_scroll(id, format!("columns-{}", dir.to_string_lossy())),
                            )
                            .child(content)
                            .children(error)
                            .when(self.settings.scroll_beyond_last_item, |element| {
                                element.child(div().h(px(160.0)))
                            }),
                    )
                    .into_any_element(),
            );
        }
        let reveal_current = self
            .panels
            .get_mut(&id)
            .is_some_and(|panel| std::mem::take(&mut panel.columns_scroll_pending));
        let horizontal_scroll = self.tab_scroll(id, "columns-horizontal");
        let reveal_scroll = horizontal_scroll.clone();
        let reveal_view = view.clone();
        div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .drift_overflow_x_scrollbar(self.settings.reverse_scroll_direction)
            .id(SharedString::from(format!(
                "p{id}-columns-horizontal-scroll"
            )))
            .with_scroll_handle(horizontal_scroll)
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
            .children(columns)
            .when(reveal_current, |element| {
                element.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, cx| {
                            let offset = reveal_scroll.offset();
                            reveal_scroll
                                .set_offset(point(-reveal_scroll.max_offset().x, offset.y));
                            reveal_view.update(cx, |_, cx| cx.notify());
                            window.request_animation_frame();
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .into_any_element()
    }
}
