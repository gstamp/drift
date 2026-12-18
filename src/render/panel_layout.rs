use super::*;

impl Drift {
    // Recursive panel rendering carries geometry and footer presentation per child.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_node(
        &mut self,
        node: &PanelNode,
        window: &mut Window,
        cx: &mut Context<Self>,
        path: &mut Vec<bool>,
        base_width: f32,
        base_height: f32,
        panel_height: f32,
        show_footer_percent: bool,
        scale_factor: f32,
    ) -> AnyElement {
        match node {
            PanelNode::Leaf(id) => {
                let id = *id;
                let preview_expanded = self
                    .panels
                    .get(&id)
                    .is_some_and(|panel| panel.preview_expanded);
                let stored_preview_ratio = self
                    .panels
                    .get(&id)
                    .map_or(config::DEFAULT_PREVIEW_RATIO, |panel| panel.preview_ratio);
                let leaf_extent = self
                    .tree
                    .leaf_extent_for_axis(id, SplitDir::SideBySide, base_width, SPLIT_DIVIDER_SIZE)
                    .unwrap_or(base_width);
                let layout = self
                    .panels
                    .get(&id)
                    .map_or("auto", |p| p.inspector_layout.as_str());
                let below = layout == "bottom" || (layout == "auto" && leaf_extent < panel_height);
                let has_preview = self.panels.get(&id).is_some_and(|p| p.preview.is_some());
                let axis_extent = if below { panel_height } else { leaf_extent };
                let preview_extent = if preview_expanded {
                    axis_extent
                } else if below {
                    ((axis_extent - SPLIT_DIVIDER_SIZE) * stored_preview_ratio).clamp(
                        100.0f32.min(axis_extent * 0.4),
                        (axis_extent - 120.0).max(axis_extent * 0.5),
                    )
                } else {
                    preview_pane_width(leaf_extent, stored_preview_ratio)
                };
                let preview_width = if below { leaf_extent } else { preview_extent };
                let pane_height = below.then_some(preview_extent);
                let divider_extent = (axis_extent - SPLIT_DIVIDER_SIZE).max(1.0);
                let preview_ratio = if preview_expanded {
                    stored_preview_ratio
                } else {
                    (preview_extent / divider_extent).clamp(0.15, 0.85)
                };
                let image_target = preview::ImageTarget::from_bounds(
                    preview_width,
                    pane_height.unwrap_or(panel_height),
                    scale_factor,
                );
                let list_height = if below && has_preview {
                    panel_height - preview_extent - SPLIT_DIVIDER_SIZE
                } else {
                    panel_height
                };
                let list_content_height = (list_height
                    - LIST_PANEL_CHROME_HEIGHT
                    - if self.panel_tabs_in_titlebar(id) {
                        0.0
                    } else {
                        32.0
                    })
                .max(1.0);
                if let Some(panel) = self.panels.get_mut(&id) {
                    panel.content_height = list_content_height;
                    panel.content_width = if has_preview && !below {
                        (leaf_extent - preview_extent - SPLIT_DIVIDER_SIZE).max(1.0)
                    } else {
                        leaf_extent
                    };
                }
                let main = (!preview_expanded).then(|| {
                    self.render_leaf(id, list_content_height, show_footer_percent, window, cx)
                });
                let body = match self.preview_pane_el(
                    id,
                    preview_width,
                    pane_height,
                    image_target,
                    window,
                    cx,
                ) {
                    Some(pane) if preview_expanded => div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .child(pane)
                        .into_any_element(),
                    Some(pane) => {
                        // The divider eases into a held state while it is being
                        // dragged. The ratio itself stays pointer-exact; only
                        // the affordance animates.
                        let grabbed = self.gestures.split_drag.as_ref().is_some_and(|drag| {
                            matches!(&drag.target, SplitDragTarget::Inspector(target) if *target == id)
                        });
                        let (base, hovered) = if grabbed {
                            (
                                accent(self.palette).alpha(0.35),
                                accent(self.palette).alpha(0.55),
                            )
                        } else {
                            (bg_ground(self.palette), accent(self.palette).alpha(0.22))
                        };
                        let divider_id = SharedString::from(format!(
                            "p{id}-inspector-divider-{}",
                            if below { "bottom" } else { "side" }
                        ));
                        let mut divider = motion::animated_hover(
                            div().id(divider_id.clone()),
                            divider_id,
                            base,
                            hovered,
                            window,
                            cx,
                        )
                        .when(!below, |el| el.w(px(SPLIT_DIVIDER_SIZE)))
                        .when(below, |el| el.h(px(SPLIT_DIVIDER_SIZE)).w_full())
                        .flex_shrink_0()
                        .when(!below, |el| el.cursor_col_resize())
                        .when(below, |el| el.cursor_row_resize())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.gestures.split_drag = Some(SplitDrag {
                                    target: SplitDragTarget::Inspector(id),
                                    dir: if below {
                                        SplitDir::Stacked
                                    } else {
                                        SplitDir::SideBySide
                                    },
                                    start_position: f32::from(if below {
                                        event.position.y
                                    } else {
                                        event.position.x
                                    }),
                                    start_ratio: preview_ratio,
                                    extent: divider_extent,
                                });
                                cx.notify();
                            }),
                        );
                        divider = divider
                            .when(!below, |el| {
                                el.h_full()
                                    .items_center()
                                    .child(div().w(px(1.0)).h_full().bg(border_c(self.palette)))
                            })
                            .when(below, |el| {
                                el.child(div().h(px(1.0)).w_full().bg(border_c(self.palette)))
                            });
                        div()
                            .flex()
                            .when(!below, |el| el.flex_row())
                            .when(below, |el| el.flex_col())
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .min_h(px(0.0))
                                    .child(main.unwrap_or_else(|| {
                                        self.render_leaf(
                                            id,
                                            list_content_height,
                                            show_footer_percent,
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                            .child(divider)
                            .child(pane)
                            .into_any_element()
                    }
                    None => main.unwrap_or_else(|| {
                        self.render_leaf(id, list_content_height, show_footer_percent, window, cx)
                    }),
                };
                let strip =
                    (!self.panel_tabs_in_titlebar(id)).then(|| self.panel_tab_strip(id, cx));
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .when(id != self.active, |element| {
                        element.opacity(self.settings.inactive_panel_opacity.clamp(0.25, 1.0))
                    })
                    .when_some(strip, |el, strip| el.child(strip))
                    .child(body)
                    .child(self.tab_geometry_tracker(id, "panel", None))
                    .into_any_element()
            }
            PanelNode::Split {
                dir,
                ratio,
                first,
                second,
            } => {
                let row = *dir == SplitDir::SideBySide;
                let drag_path = path.clone();
                let split_dir = *dir;
                let split_ratio = *ratio;
                let extent = self
                    .tree
                    .split_extent_at_path(
                        path,
                        *dir,
                        if row { base_width } else { base_height },
                        SPLIT_DIVIDER_SIZE,
                    )
                    .unwrap_or(if row { base_width } else { base_height });
                let available_child_height = (extent - SPLIT_DIVIDER_SIZE).max(1.0);
                let first_panel_height = if row {
                    panel_height
                } else {
                    available_child_height * split_ratio
                };
                let second_panel_height = if row {
                    panel_height
                } else {
                    (available_child_height - first_panel_height).max(1.0)
                };
                let grabbed = self.gestures.split_drag.as_ref().is_some_and(|drag| {
                    matches!(&drag.target, SplitDragTarget::Panel(target) if target == &drag_path)
                });
                let (base, hovered) = if grabbed {
                    (
                        accent(self.palette).alpha(0.35),
                        accent(self.palette).alpha(0.55),
                    )
                } else {
                    (bg_ground(self.palette), accent(self.palette).alpha(0.22))
                };
                let divider_id = SharedString::from(format!(
                    "split-divider-{}",
                    drag_path
                        .iter()
                        .map(|branch| if *branch { '1' } else { '0' })
                        .collect::<String>()
                ));
                let mut divider = motion::animated_hover(
                    div().id(divider_id.clone()),
                    divider_id,
                    base,
                    hovered,
                    window,
                    cx,
                )
                .flex_shrink_0()
                .cursor_col_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.gestures.split_drag = Some(SplitDrag {
                            target: SplitDragTarget::Panel(drag_path.clone()),
                            dir: split_dir,
                            start_position: if row {
                                f32::from(event.position.x)
                            } else {
                                f32::from(event.position.y)
                            },
                            start_ratio: split_ratio,
                            extent: (extent - SPLIT_DIVIDER_SIZE).max(1.0),
                        });
                        cx.notify();
                    }),
                );
                if row {
                    divider = divider
                        .w(px(SPLIT_DIVIDER_SIZE))
                        .h_full()
                        .items_center()
                        .child(div().w(px(1.0)).h_full().bg(border_c(self.palette)));
                } else {
                    divider = divider
                        .h(px(SPLIT_DIVIDER_SIZE))
                        .w_full()
                        .justify_center()
                        .cursor_row_resize()
                        .child(div().h(px(1.0)).w_full().bg(border_c(self.palette)));
                }

                path.push(false);
                let first_el = self.render_node(
                    first,
                    window,
                    cx,
                    path,
                    base_width,
                    base_height,
                    first_panel_height,
                    show_footer_percent,
                    scale_factor,
                );
                path.pop();
                path.push(true);
                let second_el = self.render_node(
                    second,
                    window,
                    cx,
                    path,
                    base_width,
                    base_height,
                    second_panel_height,
                    show_footer_percent,
                    scale_factor,
                );
                path.pop();

                let first_wrap = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_grow(*ratio)
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(first_el);
                let second_wrap = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_grow(1.0 - *ratio)
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(second_el);
                if row {
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(first_wrap)
                        .child(divider)
                        .child(second_wrap)
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(first_wrap)
                        .child(divider)
                        .child(second_wrap)
                        .into_any_element()
                }
            }
        }
    }

    fn panel_menu_popup(
        &mut self,
        id: PanelId,
        presence: motion::PopupMotion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bookmarked = self
            .panel_directory(id)
            .is_some_and(|path| self.is_bookmarked(&path));
        let bookmark_label = if bookmarked {
            "Remove bookmark"
        } else {
            "Bookmark this folder"
        };
        let mut menu_items: Vec<(String, String, Option<u64>, bool)> = [
            ("m-open", "Open"),
            ("m-pin", bookmark_label),
            ("m-term", "Open in Terminal"),
            ("m-copy", "Copy as path"),
            ("m-cut", "Cut"),
            ("m-copy-files", "Copy"),
            ("m-paste", "Paste"),
            ("m-new-folder", "New folder..."),
            ("m-new-file", "New file..."),
            ("m-del", "Delete"),
            ("m-ren", "Rename"),
            ("m-prop", "Properties"),
            ("m-explorer", "Show in File Explorer"),
        ]
        .into_iter()
        .map(|(id, label)| (id.to_string(), label.to_string(), None, false))
        .collect();
        for action in &self.settings.shell_actions {
            menu_items.push((
                format!("m-shell-{}", action.id),
                action.name.clone(),
                Some(action.id),
                false,
            ));
        }
        menu_items.push((
            "m-shell-manage".into(),
            "Manage saved commands...".into(),
            None,
            true,
        ));
        let menu_top = 36.0;
        let menu = overlay::popup_surface(SharedString::from(format!("p{id}-action-menu-popup")))
            .test_support()
            .absolute()
            .top(px(menu_top))
            .right(px(8.0))
            .w(px(260.0))
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .children(
                menu_items
                    .into_iter()
                    .map(|(mid, label, saved_action, manage)| {
                        let menu_id = mid.clone();
                        let menu_label = label.clone();
                        div()
                            .id(SharedString::from(format!("mwrap-{mid}")))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.active = id;
                                if let Some(panel) = this.panels.get_mut(&id) {
                                    panel.show_menu = false;
                                }
                                if manage {
                                    this.open_overlay(Overlay::Options);
                                    this.settings_ui.advanced_open = false;
                                    cx.notify();
                                    return;
                                }
                                if let Some(action_id) = saved_action {
                                    this.run_shell_action(action_id, cx);
                                    return;
                                }
                                let action = match mid.as_str() {
                                    "m-open" => "file.open",
                                    "m-pin" => "bookmark.toggle",
                                    "m-term" => "file.terminal",
                                    "m-copy" => "file.copy-path",
                                    "m-cut" => "file.cut",
                                    "m-copy-files" => "file.copy",
                                    "m-paste" => "file.paste",
                                    "m-new-folder" => "file.new-folder",
                                    "m-new-file" => "file.new-file",
                                    "m-del" => "file.delete",
                                    "m-ren" => "rename.open",
                                    "m-prop" => "file.properties",
                                    "m-explorer" => "file.reveal",
                                    _ => return,
                                };
                                this.run_action(action, window, cx);
                                cx.notify();
                            }))
                            .child(menu_item(&menu_id, &menu_label, self.palette))
                            .into_any_element()
                    })
                    .collect::<Vec<_>>(),
            )
            .opacity(presence.opacity)
            .top(px(menu_top + presence.offset));
        let backdrop = if presence.active {
            overlay::dismiss_layer(SharedString::from(format!("p{id}-action-menu-dismiss")))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(panel) = this.panels.get_mut(&id) {
                        panel.show_menu = false;
                    }
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                }))
                .child(menu)
        } else {
            div()
                .id(SharedString::from(format!("p{id}-action-menu-exiting")))
                .child(menu)
        };
        backdrop.into_any_element()
    }

    fn render_leaf(
        &mut self,
        id: PanelId,
        list_content_height: f32,
        show_footer_percent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(panel) = self.panels.get_mut(&id) {
            if panel.listing.filter_reset_pending {
                panel.listing.filter_reset_pending = false;
                let query = panel.listing.file_query.clone();
                panel
                    .listing
                    .file_filter
                    .update(cx, |input, cx| input.set_value(query, window, cx));
            }
        }
        let (history_len, history_idx) = match self.panels.get(&id) {
            Some(p) => (p.history.entries.len(), p.history.index),
            None => return div().flex_1().into_any_element(),
        };
        let show_menu = self.panels.get(&id).is_some_and(|p| p.show_menu);
        let menu_presence = motion::popup_motion(
            SharedString::from(format!("p{id}-action-menu")),
            show_menu,
            window,
            cx,
        );
        let can_back = history_idx > 0;
        let can_fwd = history_idx + 1 < history_len;
        let preview_on = self.panels.get(&id).is_some_and(|p| p.preview.is_some());
        let filter_folded = self.panels.get(&id).is_some_and(|panel| {
            let focused = panel
                .listing
                .file_filter
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            super::panel_content::filter_field_width(
                focused,
                panel.listing.file_query.is_empty(),
                panel.content_width,
            )
            .1
        });
        let measures = self.layout_cache.measures(id);
        let (address_bounds, address_path_bounds) = (
            measures.address_bounds.clone(),
            measures.address_path_bounds.clone(),
        );
        let filter_mode_open = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.listing.show_filter);
        let folder_view_menu_open = self.overlays.is(Overlay::FolderViewMenu(id));
        let closed_tab_history_open = self.overlays.is(Overlay::ClosedTabHistory(id));
        let tab_switcher_open = self.overlays.is(Overlay::TabSwitcher(id));
        let tab_options_open = self.overlays.is(Overlay::TabOptions(id));
        let folder_view_scope = self.folder_view_scope_for(id);
        let details_column_menu = self
            .details_columns_menu_open
            .as_ref()
            .filter(|menu| menu.panel_id == id)
            .map(|menu| self.detail_column_menu_el(id, &menu.column, cx));
        div()
            .id(SharedString::from(format!("panel-{id}")))
            .relative()
            // Mouse side buttons move the panel under the pointer through
            // its history, like Explorer. The root handles the rest of the window.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.panel_go_relative_history(id, false, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.panel_go_relative_history(id, true, cx);
                }),
            )
            .on_drag_move::<FileDrag>(cx.listener(
                move |this, event: &DragMoveEvent<FileDrag>, _, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if this.gestures.drag_sources.is_empty() {
                        // Once per drag, so spring-loading skips dragged folders.
                        this.gestures.drag_sources = event.drag(cx).paths.clone();
                    }
                    let items = event.drag(cx).paths.len();
                    this.track_drag_cue(id, inside, items, fs::TransferMode::Move, cx);
                },
            ))
            .on_drag_move::<ExternalPaths>(cx.listener(
                move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if this.gestures.drag_sources.is_empty() {
                        this.gestures.drag_sources = event.drag(cx).paths().to_vec();
                    }
                    let items = event.drag(cx).paths().len();
                    this.track_drag_cue(id, inside, items, fs::TransferMode::Copy, cx);
                },
            ))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .bg(bg_main(self.palette))
            .rounded(px(CARD_RADIUS))
            // The first tab sits flush on the card's left edge, so when it is
            // active the corner under it is square and the two join cleanly.
            .when(
                self.panels.get(&id).is_some_and(|panel| panel.active_tab == 0),
                |element| element.rounded_tl(px(0.0)),
            )
            // With one panel there is nothing to tell apart, so only splits
            // ring the active card.
            .border_1()
            .border_color(if id == self.active && self.tree.leaf_count() > 1 {
                accent(self.palette).alpha(0.55)
            } else {
                bg_main(self.palette)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                for panel in this.panels.values_mut() {
                    panel.show_menu = false;
                }
                this.set_active(id, cx);
                this.close_overlay_matching(|o| matches!(o, Overlay::TabOptions(_)));
                this.close_overlay_matching(|o| matches!(o, Overlay::TabSwitcher(_)));
                if let Some(panel) = this.panels.get_mut(&id) {
                    panel.listing.show_filter = false;
                }
                if this
                    .details_columns_menu_open
                    .as_ref()
                    .is_some_and(|menu| menu.panel_id == id)
                {
                    this.set_details_columns_menu(None);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-navbar")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .h(px(NAV_ROW_HEIGHT))
                    .flex_shrink_0()
                    .pt(px(8.0))
                    .px(px(10.0))
                    .gap(px(2.0))
                    .rounded_t(px(CARD_RADIUS))
                    .child(
                        nav_button(SharedString::from(format!("p{id}-back")), self.palette)
                            .when(can_back, |el| self.info_tip(el, self.panels.get(&id).and_then(|p| p.history.index.checked_sub(1).and_then(|n| p.history.entries.get(n))).cloned().into_iter().collect(), vec![self.tooltip_command("Back", "navigation.back")], false))
                            .text_color(if can_back { text_dim(self.palette) } else { text_faint(self.palette).alpha(0.6) })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active = id;
                                if let Some(p) = this.panels.get(&id) {
                                    if p.history.index > 0 {
                                        let n = p.history.index - 1;
                                        this.panel_go_history(id, n, cx);
                                    }
                                }
                            }))
                            .child(Icon::new(IconName::ArrowLeft)),
                    )
                    .child(
                        nav_button(SharedString::from(format!("p{id}-fwd")), self.palette)
                            .when(can_fwd, |el| self.info_tip(el, self.panels.get(&id).and_then(|p| p.history.entries.get(p.history.index + 1)).cloned().into_iter().collect(), vec![self.tooltip_command("Forward", "navigation.forward")], false))
                            .text_color(if can_fwd { text_dim(self.palette) } else { text_faint(self.palette).alpha(0.6) })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active = id;
                                let go = this
                                    .panels
                                    .get(&id)
                                    .is_some_and(|p| p.history.index + 1 < p.history.entries.len());
                                if go {
                                    if let Some(p) = this.panels.get(&id) {
                                        let n = p.history.index + 1;
                                        this.panel_go_history(id, n, cx);
                                    }
                                }
                            }))
                            .child(Icon::new(IconName::ArrowRight)),
                    )
                    .child(
                        nav_button(SharedString::from(format!("p{id}-up")), self.palette)
                            .when(true, |el| self.info_tip(el, self.panels.get(&id).and_then(|p| p.current_path.as_ref()).and_then(|path| path.parent()).map(|path| path.to_string_lossy().into_owned()).into_iter().collect(), vec![self.tooltip_command("Up To Folder", "navigation.up")], false))
                            .text_color(text_dim(self.palette))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active = id;
                                if let Some(p) = this.panels.get(&id) {
                                    if let Some(dir) = p.current_path.clone() {
                                        if let Some(par) = dir.parent() {
                                            let par = par.to_path_buf();
                                            this.panel_navigate_path(id, &par, cx);
                                            return;
                                        }
                                    }
                                }
                                this.panel_navigate(id, "This PC", cx);
                            }))
                            .child(Icon::new(IconName::ArrowUp)),
                    )
                    .child(
                        // The address line: folder controls, the path, then the
                        // filter after a `›` prompt, all in one field.
                        div()
                            .id(SharedString::from(format!("p{id}-address")))
                            .test_support()
                            .relative()
                            .child(bounds_tracker(address_bounds))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(32.0))
                            .ml(px(6.0))
                            .pl(px(4.0))
                            .rounded(px(8.0))
                            .bg(bg_hover(self.palette))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .flex_shrink_0()
                                    .pr(px(4.0))
                                    .mr(px(4.0))
                                    .border_r_1()
                                    .border_color(border_c(self.palette))
                                    .child(
                                        address_button(SharedString::from(format!("p{id}-saved-views")), self.palette)
                                            .when(true, |el| self.info_tip(el, vec![match folder_view_scope.as_str() {
                                                "folder" => "Using saved view settings for this folder.",
                                                "hierarchy" => "Using saved view settings for this folder and its subfolders.",
                                                _ => "No saved view settings. Using default view settings.",
                                            }.to_string()], vec![("Folder View Settings".into(), Vec::new())], true))
                                            .text_color(if folder_view_scope == "none" { text_faint(self.palette) } else { accent(self.palette) })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.active = id;
                                                this.toggle_overlay(Overlay::FolderViewMenu(id));
                                                cx.notify();
                                            }))
                                            .child(Icon::new(IconName::Lock).small()),
                                    )
                                    .child({
                                        let bookmarked = self.panels.get(&id).and_then(|p| p.current_path.as_ref())
                                            .is_some_and(|path| self.is_bookmarked(path));
                                        address_button(SharedString::from(format!("p{id}-bookmark")), self.palette)
                                            .when(true, |el| {
                                                self.info_tip(el, vec![if bookmarked { "This path is bookmarked." } else { "This path is not bookmarked." }.into()],
                                                    vec![("Toggle Folder Bookmark".into(), Vec::new())], true)
                                            })
                                            .text_color(if bookmarked { accent(self.palette) } else { text_faint(self.palette) })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(path) = this.panels.get(&id).and_then(|p| p.current_path.clone()) {
                                                    this.toggle_bookmark(&path);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(Icon::new(IconName::Bookmark).small())
                                    })
                                    .child(
                                        address_button(SharedString::from(format!("p{id}-eyebtn")), self.palette)
                                            .when(true, |el| self.control_tip(el, "Toggle Inspector", "preview.toggle"))
                                            .text_color(if preview_on { accent(self.palette) } else { text_faint(self.palette) })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.active = id;
                                                this.panel_toggle_preview(id, cx);
                                            }))
                                            .child(Icon::new(IconName::Eye).small()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    // The filter follows the path directly and takes the
                                    // rest of the line; once it folds, the path area does.
                                    .when(filter_folded, |element| element.flex_1())
                                    .min_w(px(0.0))
                                    .h_full()
                                    .font_family(ADDRESS_FONT)
                                    .text_size(px(13.0))
                                    .children(self.crumb_els(id, cx))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("p{id}-breadcrumb-edit")))
                                            .test_support()
                                            // With the filter open, only a sliver: the
                                            // current segment also opens the editor.
                                            .when(filter_folded, |element| element.flex_1().min_w(px(16.0)))
                                            .when(!filter_folded, |element| element.w(px(4.0)))
                                            .flex_shrink_0()
                                            .h_full()
                                            .cursor_text()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                let path = this.panels[&id].current.clone();
                                                this.open_address_selector(id, &path, window, cx);
                                            })),
                                    )
                                    .id(SharedString::from(format!("p{id}-breadcrumb-scroll")))
                                    .test_support()
                                    .overflow_hidden()
                                    .relative()
                                    .child(bounds_tracker(address_path_bounds)),
                            )
                            .child(self.leaf_filter_field(id, window, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_shrink_0()
                            .ml(px(6.0))
                            .gap(px(2.0))
                            .child(
                                nav_button(SharedString::from(format!("p{id}-splitv")), self.palette)
                                    .when(true, |el| self.control_tip(el, "Split Right", "panel.split-v"))
                                    .text_color(text_dim(self.palette))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.active = id;
                                        this.split_active(id, SplitDir::SideBySide, window, cx);
                                    }))
                                    .child(Icon::new(IconName::Columns2)),
                            )
                            .child(
                                nav_button(SharedString::from(format!("p{id}-splith")), self.palette)
                                    .when(true, |el| self.control_tip(el, "Split Bottom", "panel.split-h"))
                                    .text_color(text_dim(self.palette))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.active = id;
                                        this.split_active(id, SplitDir::Stacked, window, cx);
                                    }))
                                    .child(Icon::new(IconName::Rows2)),
                            )
                            .child(
                                nav_button(SharedString::from(format!("p{id}-closep")), self.palette)
                                    .when(true, |el| self.control_tip(el, "Close Panel", "panel.close"))
                                    .text_color(text_dim(self.palette))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_panel(id, window, cx);
                                    }))
                                    .child(Icon::new(IconName::X)),
                            )
                            .child(
                                nav_button(SharedString::from(format!("p{id}-menu")), self.palette)
                                    .test_support()
                                    .when(true, |el| self.control_tip(el, "Quick Commands", ""))
                                    .text_color(text_dim(self.palette))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.active = id;
                                        if let Some(p) = this.panels.get_mut(&id) {
                                            p.show_menu = !p.show_menu;
                                        }
                                        cx.notify();
                                    }))
                                    .child(Icon::new(IconName::EllipsisVertical)),
                            ),
                    ),
            )
            .child(self.leaf_title_row(id))
            .child(self.leaf_header(id, cx))
            .child(self.content_el(id, list_content_height, cx))
            .child(self.leaf_footer(id, show_footer_percent, window, cx))
            .children(self.operation_cards(id, window, cx))
            .when(self.view_popup_open(id), |el| el.child(self.view_selector_popup(id, cx)))
            .when(self.overlays.is(Overlay::ZoomMenu(id)), |el| el.child(self.zoom_menu_popup(id, cx)))
            .when(filter_mode_open, |element| {
                element.child(self.filter_mode_popup(id, cx))
            })
            .when(closed_tab_history_open, |element| {
                element.child(self.closed_tab_history_popup(id, cx))
            })
            .when(tab_switcher_open, |element| {
                element.child(self.tab_switcher_popup(id, cx))
            })
            .when(tab_options_open, |element| {
                element.child(self.tab_options_popup(id, cx))
            })
            .when(folder_view_menu_open, |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!("p{id}-saved-view-popup")))
                        .absolute()
                        .top(px(32.0))
                        .left(px(78.0))
                        .w(px(300.0))
                        .p_1()
                        .rounded_lg()
                        .bg(bg_main(self.palette))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .px_3()
                                .pt_2()
                                .pb_1()
                                .text_sm()
                                .text_color(text_main(self.palette))
                                .child("Saved view settings"),
                        )
                        .child(self.folder_view_scope_row(
                            id,
                            "none",
                            "None",
                            folder_view_scope == "none",
                            cx,
                        ))
                        .child(self.folder_view_scope_row(
                            id,
                            "folder",
                            "This folder",
                            folder_view_scope == "folder",
                            cx,
                        ))
                        .child(self.folder_view_scope_row(
                            id,
                            "hierarchy",
                            "This folder and subfolders",
                            folder_view_scope == "hierarchy",
                            cx,
                        ))
                        .child(div().mx_2().my_1().h(px(1.0)).bg(border_c(self.palette)))
                        .child(
                            div()
                                .id(SharedString::from(format!("p{id}-set-view-default")))
                                .flex()
                                .items_center()
                                .h(px(32.0))
                                .px_2()
                                .rounded_md()
                                .cursor_pointer()
                                .text_sm()
                                .text_color(text_dim(self.palette))
                                .hover(|s| s.bg(bg_hover(self.palette)).text_color(text_main(self.palette)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active = id;
                                    this.panel_set_folder_view_default(id, cx);
                                }))
                                .child("Set as default"),
                        ),
                )
            })
            .when_some(details_column_menu, |element, menu| element.child(menu))
            .when(menu_presence.should_render, |element| {
                element.child(self.panel_menu_popup(id, menu_presence, cx))
            })
            .into_any_element()
    }
}

/// A square icon button in the panel's navigation row.
fn nav_button(id: SharedString, palette: config::Resolved) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(|style| style.bg(bg_hover(palette)).text_color(text_main(palette)))
}

/// A small icon button inside the address field.
fn address_button(id: SharedString, palette: config::Resolved) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(24.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|style| style.bg(bg_main(palette)).text_color(text_main(palette)))
}

/// Records an element's window bounds each frame. Add it as a child of a
/// `relative()` element.
fn bounds_tracker(cell: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>) -> AnyElement {
    canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| ())
        .absolute()
        .inset_0()
        .into_any_element()
}
