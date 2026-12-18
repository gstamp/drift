use super::panel_layout::bounds_tracker;
use super::*;

/// One option of the bookmark row popup: `py_1` padding around a `text_sm` line.
const BOOKMARK_POPUP_ROW: f32 = 28.0;
/// The popup's own `p_1` padding and border.
const BOOKMARK_POPUP_PADDING: f32 = 10.0;

impl Drift {
    fn cloud_storage_sidebar_rows(
        &self,
        query: &str,
        current_key: &str,
        current_path: Option<&Path>,
        collapsed: bool,
        row_padding: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let tooltips_enabled = self.settings.tooltips_enabled;
        let matches = |value: &str| query.is_empty() || value.to_lowercase().contains(query);
        let mut rows = vec![div()
            .id("hdr-cloud-storage")
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.close_overlays();
                    this.set_sidebar_group_menu(Some(("Cloud Storage".into(), event.position)));
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                }),
            )
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_sidebar_group("Cloud Storage");
                cx.notify();
            }))
            .child(section_header(
                "Cloud Storage",
                !self.sidebar_state.hide_cloud_storage,
                IconName::Cloud,
                collapsed,
                row_padding,
                tooltips_enabled,
                self.chrome.tooltip_layer.clone(),
                self.palette,
            ))
            .into_any_element()];
        if self.sidebar_state.hide_cloud_storage {
            return rows;
        }

        let mut visible_roots = 0;
        for root in &self.locations.cloud_storage_roots {
            let path = root.path.clone();
            let label = root.label.clone();
            let provider = root.provider.display_name().to_string();
            let path_text = path.to_string_lossy().into_owned();
            if !matches(&label) && !matches(&provider) && !matches(&path_text) {
                continue;
            }
            visible_roots += 1;
            let active =
                current_path.is_some_and(|current| cloud_sync::path_is_within(current, &path));
            let row_label = if self
                .settings
                .sidebar_path_groups
                .iter()
                .any(|group| group == "Cloud Storage")
            {
                path_text.clone()
            } else {
                label
            };
            let click_path = path.clone();
            let middle_path = path.clone();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            path.hash(&mut hasher);
            let row_id = format!("cloud-root-{:x}", hasher.finish());
            rows.push(
                self.info_tip(
                    div().id(SharedString::from(format!("wrap-{row_id}"))),
                    vec![provider, path_text],
                    vec![(
                        "Open In New Tab".into(),
                        vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                    )],
                    true,
                )
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_location_tab(
                            this.active,
                            &middle_path.to_string_lossy(),
                            window,
                            cx,
                        );
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.modifiers().control {
                        this.open_location_tab(
                            this.active,
                            &click_path.to_string_lossy(),
                            window,
                            cx,
                        );
                        return;
                    }
                    let active = this.active;
                    this.panel_navigate_path(active, &click_path, cx);
                }))
                .child(side_row(
                    &row_id,
                    cloud_provider_icon(&root.provider),
                    rgb(0x4285f4),
                    row_label,
                    active,
                    collapsed,
                    row_padding,
                    self.palette,
                ))
                .into_any_element(),
            );
        }
        let server_rows = self.server_sidebar_rows(query, current_key, collapsed, row_padding, cx);
        let servers_shown = !server_rows.is_empty();
        rows.extend(server_rows);
        if visible_roots == 0
            && !servers_shown
            && !collapsed
            && matches("No cloud folders detected")
        {
            rows.push(
                div()
                    .id("cloud-storage-empty")
                    .pl(px(SIDEBAR_CHILD_INDENT + 20.0))
                    .py(px(row_padding))
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child("No cloud folders detected")
                    .into_any_element(),
            );
        }
        if matches("Add server…") || matches("nextcloud") || matches("webdav") {
            rows.push(
                div()
                    .id("wrap-cloud-add-server")
                    .test_support()
                    .when(true, |element| {
                        self.info_tip(
                            element,
                            vec![
                                "Add server…".into(),
                                "Connect to Nextcloud or another WebDAV server".into(),
                            ],
                            Vec::new(),
                            true,
                        )
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_add_server(None, window, cx);
                    }))
                    .child(
                        div()
                            .id("cloud-add-server")
                            .test_support()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_1()
                            .py(px(row_padding))
                            .mx_1()
                            .when(!collapsed, |element| element.ml(px(SIDEBAR_CHILD_INDENT)))
                            .when(collapsed, |element| element.justify_center())
                            .rounded_md()
                            .text_sm()
                            .text_color(text_faint(self.palette))
                            .hover(|style| {
                                style
                                    .bg(bg_hover(self.palette))
                                    .text_color(text_main(self.palette))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(Icon::new(IconName::Plus).small()),
                            )
                            .when(!collapsed, |element| {
                                element.child(div().flex_1().truncate().child("Add server…"))
                            }),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    /// Server accounts in the Cloud Storage group. A row opens the
    /// account's files, shows its quota once known, and has a menu for
    /// signing in again or signing out.
    fn server_sidebar_rows(
        &self,
        query: &str,
        current_key: &str,
        collapsed: bool,
        row_padding: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let matches = |value: &str| query.is_empty() || value.to_lowercase().contains(query);
        let worker = &self.locations.portable_device_worker;
        let current = portable_devices::parse_location_key(current_key);
        let mut rows = Vec::new();
        for device in worker
            .devices()
            .iter()
            .filter(|device| device.kind != portable_devices::DeviceKind::Portable)
        {
            let account = self.servers.manager.account_for_device(&device.id);
            let address = account
                .as_ref()
                .map(|account| account.server_url.clone())
                .unwrap_or_default();
            let kind_label = device.kind.label();
            if !matches(&device.name) && !matches(&address) && !matches(kind_label) {
                continue;
            }
            let files = crate::server_ui::server_files_location(device);
            let key = files.key();
            let active = current
                .as_ref()
                .is_some_and(|location| location.device_id == device.id);
            let quota = worker
                .storage_info(&files)
                .and_then(|info| info.capacity.zip(info.free_bytes))
                .filter(|(capacity, _)| *capacity > 0);
            let used = quota
                .map(|(capacity, free)| capacity.saturating_sub(free) as f32 / capacity as f32);
            let mut details = vec![device.name.clone(), kind_label.to_string()];
            if !address.is_empty() {
                details.push(address.clone());
            }
            if let Some(account) = account.as_ref() {
                details.push(format!("Signed in as {}", account.login_name));
            }
            if let Some((capacity, free)) = quota {
                details.push(format!("Free Space: {}", fs::format_size(free).0));
                details.push(format!("Quota: {}", fs::format_size(capacity).0));
            }
            let row_id = format!("server-{}", device.id.trim_start_matches("dav:"));
            let click_key = key.clone();
            let middle_key = key;
            let menu_id = device.id.clone();
            let icon = super::server_ui::server_icon(device.kind).small();
            let mark: AnyElement = match used {
                // The quota ring circles the server's mark.
                Some(used) => div()
                    .relative()
                    .size(px(22.0))
                    .flex_shrink_0()
                    .child(usage_ring(used, 22.0, self.palette))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(super::server_ui::server_icon(device.kind).size(px(11.0))),
                    )
                    .into_any_element(),
                None => div()
                    .flex_shrink_0()
                    .text_color(accent(self.palette))
                    .child(icon)
                    .into_any_element(),
            };
            let row = div()
                .id(SharedString::from(row_id.clone()))
                .test_support()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_1()
                .py(px(row_padding))
                .mx_1()
                .when(!collapsed, |element| element.ml(px(SIDEBAR_CHILD_INDENT)))
                .when(collapsed, |element| element.justify_center())
                .rounded_md()
                .when(active, |element| {
                    element.bg(bg_sidebar_active(self.palette))
                })
                .text_sm()
                .text_color(text_main(self.palette))
                .child(mark)
                .when(!collapsed, |element| {
                    element.child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(div().truncate().child(device.name.clone()))
                            .when_some(quota.zip(used), |element, ((_, free), used)| {
                                element.child(free_space_label(free, used, self.palette))
                            }),
                    )
                });
            let just_added = self.servers.added.as_deref() == Some(device.id.as_str());
            let mut glow = accent(self.palette);
            glow.a = 0.24;
            let rest = if active {
                bg_sidebar_active(self.palette)
            } else {
                motion::transparent()
            };
            let row = if just_added {
                // A new account slides in and glows once, so the eye finds
                // it, then settles on its usual background.
                row.with_animation(
                    SharedString::from(format!("{row_id}-added")),
                    motion::entrance_animation_at(Duration::from_millis(900)),
                    move |element, progress| {
                        element
                            .opacity((progress * 3.0).min(1.0))
                            .when(!collapsed, |element| {
                                element.ml(px(SIDEBAR_CHILD_INDENT + (1.0 - progress) * 14.0))
                            })
                            .bg(motion::lerp_color(glow, rest, progress))
                    },
                )
                .into_any_element()
            } else {
                row.into_any_element()
            };
            rows.push(
                div()
                    .id(SharedString::from(format!("wrap-{row_id}")))
                    .test_support()
                    .when(true, |element| {
                        self.info_tip(
                            element,
                            details,
                            vec![
                                (
                                    "Open In New Tab".into(),
                                    vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                                ),
                                ("Server Options".into(), vec!["MouseRight".into()]),
                            ],
                            true,
                        )
                    })
                    .cursor_pointer()
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_location_tab(this.active, &middle_key, window, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_server_menu(menu_id.clone(), event.position, window, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.modifiers().control {
                            this.open_location_tab(this.active, &click_key, window, cx);
                            return;
                        }
                        let active = this.active;
                        this.panel_navigate(active, &click_key, cx);
                    }))
                    .child(row)
                    .into_any_element(),
            );
        }
        rows
    }

    pub(super) fn sidebar_els(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = self.palette;
        // Keep the contents mounted while the panel slides out; dropping them
        // on the first hidden frame would leave an empty strip animating shut.
        if !self.settings.quick_access_visible && self.sidebar_state.display_width < 1.0 {
            return Vec::new();
        }
        let (cur_key, cur_path) = self
            .panels
            .get(&self.active)
            .map(|p| (p.current.clone(), p.current_path.clone()))
            .unwrap_or_default();
        let mut side: Vec<AnyElement> = Vec::new();
        let sq = self.sidebar.text().to_lowercase();
        let smatch = |s: &str| sq.is_empty() || s.to_lowercase().contains(&sq);
        let collapsed = self.sidebar_state.collapsed;
        let row_padding = (self.settings.row_h() - 22.0) / 2.0;
        let tooltips_enabled = self.settings.tooltips_enabled;
        if !collapsed {
            side.push(
                div()
                    .id("sidebar-filter-tip")
                    .when(true, |el| self.control_tip(el, "Filter Quick Access", ""))
                    .px_2()
                    .pb_3()
                    .mb_1()
                    .child(
                        Input::new(&self.sidebar.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search).text_color(text_faint(self.palette)),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let filter_prefix = std::mem::take(&mut side);
        let mut sections = Vec::new();
        side.push(
            div()
                .id("hdr-recent")
                .test_support()
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseUpEvent, window, cx| {
                        this.close_overlays();
                        this.set_sidebar_group_menu(Some(("Recents".into(), event.position)));
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sidebar_group("Recents");
                    cx.notify();
                }))
                .child(section_header(
                    "Recents",
                    !self.sidebar_state.hide_recents,
                    IconName::Clock,
                    collapsed,
                    row_padding,
                    tooltips_enabled,
                    self.chrome.tooltip_layer.clone(),
                    self.palette,
                ))
                .into_any_element(),
        );
        if !self.sidebar_state.hide_recents {
            let recent_paths = self.recent_location_paths(8);
            for (index, path) in recent_paths.iter().enumerate() {
                let path_buf = PathBuf::from(path);
                let is_file = self.is_recent_file(&path_buf);
                let label = if is_file
                    || self
                        .settings
                        .sidebar_path_groups
                        .iter()
                        .any(|g| g == "Recents")
                {
                    path.clone()
                } else {
                    self.path_short_label(path)
                };
                if !smatch(&label) && !smatch(path) {
                    continue;
                }
                let active = cur_path.as_ref() == Some(&path_buf);
                let target = path_buf.clone();
                let (icon, tint) = if is_file {
                    file_icon_for(
                        path_buf
                            .file_name()
                            .map(|name| name.to_string_lossy())
                            .as_deref()
                            .unwrap_or(path),
                        false,
                        self.palette,
                    )
                } else {
                    (IconName::Clock, text_dim(self.palette))
                };
                side.push(
                    div()
                        .id(SharedString::from(format!("recent-{index}")))
                        .when(true, |el| self.location_tip(el, path))
                        .cursor_pointer()
                        .on_mouse_up(MouseButton::Middle, {
                            let key = path.clone();
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_location_tab(this.active, &key, window, cx);
                            })
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().control {
                                this.open_location_tab(
                                    this.active,
                                    &target.to_string_lossy(),
                                    window,
                                    cx,
                                );
                            } else if this.is_recent_file(&target) {
                                this.open_path_with_default_app(target.clone(), cx);
                            } else {
                                let active = this.active;
                                this.panel_navigate_path(active, &target, cx);
                            }
                        }))
                        .child(side_row(
                            &format!("recent-row-{index}"),
                            icon,
                            tint,
                            label,
                            active,
                            collapsed,
                            row_padding,
                            self.palette,
                        ))
                        .into_any_element(),
                );
            }
        }
        sections.push(("Recents".to_string(), std::mem::take(&mut side)));
        side.push(
            div()
                .id("hdr-bm")
                .test_support()
                .relative()
                .child(bounds_tracker(
                    self.layout_cache.sidebar_bookmarks_bounds.clone(),
                ))
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseUpEvent, window, cx| {
                        this.close_overlays();
                        this.set_sidebar_group_menu(Some(("Bookmarks".into(), event.position)));
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sidebar_group("Bookmarks");
                    cx.notify();
                }))
                // Folders dropped on the header are added at the end. A bookmark
                // dropped here goes to the top.
                .drag_over::<FileDrag>(file_drop_highlight(palette))
                .drag_over::<BookmarkDrag>(drop_highlight(palette))
                .on_drag_move::<FileDrag>(cx.listener(
                    |this, event: &DragMoveEvent<FileDrag>, _, cx| {
                        // Once per drag: does it carry a folder worth a drop line?
                        if !this.sidebar_state.file_drag_has_folder
                            && !event.drag(cx).folders.is_empty()
                        {
                            this.sidebar_state.file_drag_has_folder = true;
                            cx.notify();
                        }
                    },
                ))
                .on_drop(cx.listener(|this, payload: &FileDrag, _, cx| {
                    this.add_bookmarks_from_drop(&payload.paths, &payload.folders, None);
                    cx.notify();
                }))
                .on_drop(cx.listener(|this, payload: &BookmarkDrag, _, cx| {
                    this.reorder_bookmark(payload.index, 0);
                    cx.notify();
                }))
                .child(section_header(
                    "Bookmarks",
                    !self.sidebar_state.hide_bookmarks,
                    IconName::Bookmark,
                    collapsed,
                    row_padding,
                    tooltips_enabled,
                    self.chrome.tooltip_layer.clone(),
                    self.palette,
                ))
                .into_any_element(),
        );
        if !self.sidebar_state.hide_bookmarks {
            for (index, path) in self.settings.bookmarks.iter().enumerate() {
                let path_buf = PathBuf::from(path);
                let label = self.sidebar_bookmark_label(path);
                if !smatch(&label) && !smatch(path) {
                    continue;
                }
                let renaming = self.sidebar_state.bookmark_rename.as_deref() == Some(path.as_str());
                let active = cur_path.as_ref() == Some(&path_buf);
                let click_path = path_buf.clone();
                let menu_path = path.clone();
                let drag_label = label.clone();
                let el = if renaming && !collapsed {
                    side_row_editing(
                        &format!("bm-{index}"),
                        &self.sidebar_state.bookmark_rename_input,
                        row_padding,
                        self.palette,
                    )
                } else {
                    side_row(
                        &format!("bm-{index}"),
                        IconName::Folder,
                        folder_yellow(self.palette),
                        label,
                        active,
                        collapsed,
                        row_padding,
                        self.palette,
                    )
                };
                let palette = self.palette;
                let group = SharedString::from(format!("bm-group-{index}"));
                // The drop line sits above the row, or below it when a bookmark
                // from above is dragged down onto it.
                let below = self
                    .sidebar_state
                    .bookmark_drag_from
                    .is_some_and(|from| from < index);
                let line = |id: &str, bottom: bool| {
                    div()
                        .id(SharedString::from(format!("bm-line-{id}-{index}")))
                        .absolute()
                        .left(px(SIDEBAR_CHILD_INDENT))
                        .right_1()
                        .h(px(2.0))
                        .rounded_full()
                        .when(bottom, |el| el.bottom_0())
                        .when(!bottom, |el| el.top_0())
                };
                // Drop lines exist only while a drag that could use them is on.
                let file_line = self.sidebar_state.file_drag_has_folder.then(|| {
                    line("file", false)
                        .group_drag_over::<FileDrag>(group.clone(), |s| s.bg(accent(palette)))
                });
                let move_line = self.sidebar_state.bookmark_drag_from.is_some().then(|| {
                    line("move", below)
                        .group_drag_over::<BookmarkDrag>(group.clone(), |s| s.bg(accent(palette)))
                });
                // Only the bookmark just added animates in, and only once.
                let entrance = self
                    .chrome
                    .bookmark_motion
                    .as_ref()
                    .filter(|motion| {
                        motion.added
                            && recent_locations::same_bookmark_path(
                                path,
                                &motion.path.to_string_lossy(),
                            )
                    })
                    .map(|motion| motion.row_entrance());
                side.push(
                    div()
                        .id(SharedString::from(format!("wrap-bm-{index}")))
                        .when_some(entrance, |el, (opacity, offset)| {
                            el.relative()
                                .left(px(offset))
                                .opacity(opacity)
                                .child(bounds_tracker(
                                    self.layout_cache.sidebar_new_bookmark_bounds.clone(),
                                ))
                        })
                        .group(group.clone())
                        .when(!renaming, |el| self.location_tip(el, path))
                        .when(!renaming, |el| {
                            el.cursor_pointer()
                                .on_mouse_up(MouseButton::Middle, {
                                    let key = path.clone();
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_location_tab(this.active, &key, window, cx);
                                    })
                                })
                                .on_click(cx.listener(
                                    move |this, event: &ClickEvent, window, cx| {
                                        if event.modifiers().control {
                                            this.open_location_tab(
                                                this.active,
                                                &click_path.to_string_lossy(),
                                                window,
                                                cx,
                                            );
                                            return;
                                        }
                                        let active = this.active;
                                        this.panel_navigate_path(active, &click_path, cx);
                                    },
                                ))
                                .on_mouse_up(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.close_overlays();
                                        this.set_sidebar_bookmark_menu(Some((
                                            menu_path.clone(),
                                            event.position,
                                        )));
                                        window.focus(&this.chrome.focus_handle, cx);
                                        cx.notify();
                                    }),
                                )
                                // Drag to reorder. A plain click never starts a drag.
                                .on_drag(
                                    BookmarkDrag {
                                        index,
                                        label: drag_label,
                                    },
                                    {
                                        let view = cx.entity();
                                        move |payload: &BookmarkDrag, _, _, cx| {
                                            let from = payload.index;
                                            // Starting a drag redraws the window; the
                                            // frame clears this when the drag ends.
                                            view.update(cx, |this, _| {
                                                this.sidebar_state.bookmark_drag_from = Some(from);
                                            });
                                            cx.new(|_| TabDragGhost(payload.label.clone(), palette))
                                        }
                                    },
                                )
                                // Folders dropped here are inserted before this row;
                                // a dragged bookmark takes this row's place.
                                .on_drop(cx.listener(move |this, payload: &FileDrag, _, cx| {
                                    this.add_bookmarks_from_drop(
                                        &payload.paths,
                                        &payload.folders,
                                        Some(index),
                                    );
                                    cx.notify();
                                }))
                                .on_drop(cx.listener(move |this, payload: &BookmarkDrag, _, cx| {
                                    this.reorder_bookmark(payload.index, index);
                                    cx.notify();
                                }))
                        })
                        .relative()
                        .children(file_line)
                        .children(move_line)
                        .child(el)
                        .into_any_element(),
                );
            }
        }
        if !self.sidebar_state.hide_bookmarks
            && !collapsed
            && sq.is_empty()
            && self.settings.bookmarks.is_empty()
        {
            let shortcut = self
                .keymap
                .get(Command::BookmarkToggle)
                .map(|binding| format_shortcut_binding(binding));
            let text = match shortcut {
                Some(shortcut) => format!(
                    "Press {shortcut} or click the bookmark icon in the address bar to save a folder here."
                ),
                None => "Click the bookmark icon in the address bar to save a folder here.".into(),
            };
            side.push(
                div()
                    .id("bm-empty-hint")
                    .test_support()
                    .drag_over::<FileDrag>(file_drop_highlight(self.palette))
                    .on_drop(cx.listener(|this, payload: &FileDrag, _, cx| {
                        this.add_bookmarks_from_drop(&payload.paths, &payload.folders, None);
                        cx.notify();
                    }))
                    .mx_1()
                    .ml(px(SIDEBAR_CHILD_INDENT))
                    .px_1()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child(text)
                    .into_any_element(),
            );
        }
        sections.push(("Bookmarks".to_string(), std::mem::take(&mut side)));
        side.push(
            div()
                .id("hdr-st")
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseUpEvent, window, cx| {
                        this.close_overlays();
                        this.set_sidebar_group_menu(Some(("Storage".into(), event.position)));
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sidebar_group("Storage");
                    cx.notify();
                }))
                .child(section_header(
                    "Storage",
                    !self.sidebar_state.hide_storage,
                    IconName::HardDrive,
                    collapsed,
                    row_padding,
                    tooltips_enabled,
                    self.chrome.tooltip_layer.clone(),
                    self.palette,
                ))
                .into_any_element(),
        );
        if !self.sidebar_state.hide_storage {
            let storage_start = side.len();
            for drive in self.drive_entries() {
                let name = drive.view.name.to_string();
                if !smatch(&name) {
                    continue;
                }
                let path = drive.path.clone().or_else(|| fs::resolve_place(&name));
                if path.as_deref().is_some_and(|drive_path| {
                    self.locations
                        .cloud_storage_roots
                        .iter()
                        .any(|root| cloud_sync::path_equal(drive_path, &root.path))
                }) {
                    continue;
                }
                let is_network = drive.view.kind.as_ref() == "Network Drive";
                let usage = path
                    .as_ref()
                    .and_then(|path| path.to_string_lossy().chars().next())
                    .and_then(|letter| {
                        self.locations
                            .drive_inventory
                            .usage_by_letter
                            .get(&letter)
                            .copied()
                    });
                let pct = usage.map_or(0.0, |(total, free)| {
                    if total == 0 {
                        0.0
                    } else {
                        (1.0 - free as f64 / total as f64).clamp(0.0, 1.0) as f32
                    }
                });
                let active = path.as_ref().is_some_and(|path| {
                    cur_path
                        .as_ref()
                        .is_some_and(|current| current.starts_with(path))
                });
                let n = name.clone();
                let target_path = path.clone();
                let mut storage_lines = vec![
                    name.clone(),
                    path.as_ref()
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                ];
                if drive.view.filesystem.as_ref() != "--" {
                    storage_lines.push(format!("File System: {}", drive.view.filesystem));
                }
                if let Some((total, free)) = usage {
                    storage_lines.push(format!("Free Space: {}", fs::format_size(free).0));
                    storage_lines.push(format!("Size: {}", fs::format_size(total).0));
                }
                side.push(
                    div()
                        .id(SharedString::from(format!("disk-{name}")))
                        .flex()
                        .when(!collapsed, |element| element.flex_col())
                        .when(collapsed, |element| {
                            element.flex_row().items_center().justify_center()
                        })
                        .when(true, |el| {
                            self.info_tip(
                                el,
                                storage_lines.clone(),
                                vec![(
                                    "Open In New Tab".into(),
                                    vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                                )],
                                true,
                            )
                        })
                        .gap_1()
                        .px_1()
                        .mx_1()
                        .when(!collapsed, |element| element.ml(px(SIDEBAR_CHILD_INDENT)))
                        .py(px(row_padding))
                        .rounded_md()
                        .when(active, |el| el.bg(bg_sidebar_active(self.palette)))
                        .cursor_pointer()
                        .on_mouse_up(MouseButton::Middle, {
                            let key = path
                                .as_ref()
                                .map_or_else(|| name.clone(), |p| p.to_string_lossy().into_owned());
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_location_tab(this.active, &key, window, cx);
                            })
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().control {
                                this.open_location_tab(
                                    this.active,
                                    &target_path.as_ref().map_or_else(
                                        || n.clone(),
                                        |p| p.to_string_lossy().into_owned(),
                                    ),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            let a = this.active;
                            if let Some(path) = target_path.as_ref() {
                                this.panel_navigate_path(a, path, cx);
                            } else {
                                this.panel_navigate(a, &n, cx);
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .text_color(text_main(self.palette))
                                .child(match usage {
                                    Some(_) => usage_ring(pct, 22.0, self.palette),
                                    None => div()
                                        .text_color(if is_network {
                                            accent(self.palette)
                                        } else {
                                            text_dim(self.palette)
                                        })
                                        .child(Icon::new(if is_network {
                                            IconName::Network
                                        } else {
                                            IconName::HardDrive
                                        }))
                                        .into_any_element(),
                                })
                                .when(!collapsed, |element| {
                                    element.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w(px(0.0))
                                            .child(
                                                div().truncate().child(
                                                    if self
                                                        .settings
                                                        .sidebar_path_groups
                                                        .iter()
                                                        .any(|g| g == "Storage")
                                                    {
                                                        path.as_ref().map_or_else(
                                                            || name.clone(),
                                                            |p| p.to_string_lossy().into_owned(),
                                                        )
                                                    } else {
                                                        name.clone()
                                                    },
                                                ),
                                            )
                                            .when_some(usage, |element, (_, free)| {
                                                element.child(free_space_label(
                                                    free,
                                                    pct,
                                                    self.palette,
                                                ))
                                            }),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            let drive_rows = side.len() - storage_start;
            for (index, device) in self
                .locations
                .portable_device_worker
                .devices()
                .iter()
                .enumerate()
            {
                // Server accounts are listed under Cloud Storage.
                if device.kind != portable_devices::DeviceKind::Portable {
                    continue;
                }
                if !smatch(&device.name) && !device.manufacturer.as_deref().is_some_and(smatch) {
                    continue;
                }
                let key = device.root().key();
                let active = portable_devices::parse_location_key(&cur_key)
                    .is_some_and(|location| location.device_id == device.id);
                let mut details = vec![device.name.clone(), device.kind.label().to_string()];
                if let Some(manufacturer) = device.manufacturer.as_ref() {
                    details.push(format!("Manufacturer: {manufacturer}"));
                }
                let click_key = key.clone();
                let middle_key = key;
                side.push(
                    div()
                        .id(SharedString::from(format!("wrap-portable-device-{index}")))
                        .test_support()
                        .when(true, |element| {
                            self.info_tip(
                                element,
                                details,
                                vec![(
                                    "Open In New Tab".into(),
                                    vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                                )],
                                true,
                            )
                        })
                        .cursor_pointer()
                        .on_mouse_up(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_location_tab(this.active, &middle_key, window, cx);
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().control {
                                this.open_location_tab(this.active, &click_key, window, cx);
                                return;
                            }
                            let active = this.active;
                            this.panel_navigate(active, &click_key, cx);
                        }))
                        .child(side_row(
                            &format!("portable-device-{index}"),
                            IconName::Smartphone,
                            text_dim(self.palette),
                            device.name.clone(),
                            active,
                            collapsed,
                            row_padding,
                            self.palette,
                        ))
                        .into_any_element(),
                );
            }
            for share in &self.locations.network_shares {
                let name = share.view.name.to_string();
                if !smatch(&name) {
                    continue;
                }
                let path = share.path.clone();
                let active = path.as_ref().is_some_and(|path| {
                    cur_path
                        .as_ref()
                        .is_some_and(|current| current.starts_with(path))
                });
                let target_path = path.clone();
                let target_name = name.clone();
                let usage = share
                    .volume_bytes
                    .filter(|(total, _)| *total > 0)
                    .map(|(total, free)| total.saturating_sub(free) as f32 / total as f32);
                let free = share
                    .volume_bytes
                    .filter(|(total, _)| *total > 0)
                    .map(|(_, free)| free);
                let storage_lines = vec![
                    name.clone(),
                    path.as_ref()
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                ];
                side.push(
                    div()
                        .id(SharedString::from(format!("storage-share-{name}")))
                        .test_support()
                        .flex()
                        .when(!collapsed, |element| element.flex_col())
                        .when(collapsed, |element| {
                            element.flex_row().items_center().justify_center()
                        })
                        .when(true, |el| {
                            self.info_tip(
                                el,
                                storage_lines.clone(),
                                vec![(
                                    "Open In New Tab".into(),
                                    vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                                )],
                                true,
                            )
                        })
                        .gap_1()
                        .px_1()
                        .mx_1()
                        .when(!collapsed, |element| element.ml(px(SIDEBAR_CHILD_INDENT)))
                        .py(px(row_padding))
                        .rounded_md()
                        .when(active, |el| el.bg(bg_sidebar_active(self.palette)))
                        .cursor_pointer()
                        .on_mouse_up(MouseButton::Middle, {
                            let key = path
                                .as_ref()
                                .map_or_else(|| name.clone(), |p| p.to_string_lossy().into_owned());
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_location_tab(this.active, &key, window, cx);
                            })
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().control {
                                this.open_location_tab(
                                    this.active,
                                    &target_path.as_ref().map_or_else(
                                        || target_name.clone(),
                                        |p| p.to_string_lossy().into_owned(),
                                    ),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            let active = this.active;
                            if let Some(path) = target_path.as_ref() {
                                this.panel_navigate_path(active, path, cx);
                            } else {
                                this.panel_navigate(active, &target_name, cx);
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .text_color(text_main(self.palette))
                                .child(match usage {
                                    Some(used) => usage_ring(used, 22.0, self.palette),
                                    None => div()
                                        .text_color(accent(self.palette))
                                        .child(Icon::new(IconName::Network))
                                        .into_any_element(),
                                })
                                .when(!collapsed, |element| {
                                    element.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w(px(0.0))
                                            .child(
                                                div().truncate().child(
                                                    if self
                                                        .settings
                                                        .sidebar_path_groups
                                                        .iter()
                                                        .any(|g| g == "Storage")
                                                    {
                                                        path.as_ref().map_or_else(
                                                            || name.clone(),
                                                            |p| p.to_string_lossy().into_owned(),
                                                        )
                                                    } else {
                                                        name.clone()
                                                    },
                                                ),
                                            )
                                            .when_some(free, |element, free| {
                                                element.child(free_space_label(
                                                    free,
                                                    usage.unwrap_or(0.0),
                                                    self.palette,
                                                ))
                                            }),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            side[storage_start..].rotate_left(drive_rows);
        }
        sections.push(("Storage".to_string(), std::mem::take(&mut side)));
        sections.push((
            "Cloud Storage".to_string(),
            self.cloud_storage_sidebar_rows(
                &sq,
                &cur_key,
                cur_path.as_deref(),
                collapsed,
                row_padding,
                cx,
            ),
        ));
        side.push(
            div()
                .id("hdr-pl")
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseUpEvent, window, cx| {
                        this.close_overlays();
                        this.set_sidebar_group_menu(Some(("Places".into(), event.position)));
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sidebar_group("Places");
                    cx.notify();
                }))
                .child(section_header(
                    "Places",
                    !self.sidebar_state.hide_places,
                    IconName::Folder,
                    collapsed,
                    row_padding,
                    tooltips_enabled,
                    self.chrome.tooltip_layer.clone(),
                    self.palette,
                ))
                .into_any_element(),
        );
        if !self.sidebar_state.hide_places {
            let places: Vec<(&str, IconName, Rgba)> = vec![
                ("This PC", IconName::Computer, rgb(0x3b82f6)),
                ("Home", IconName::Folder, folder_yellow(self.palette)),
                ("Desktop", IconName::Monitor, rgb(0x3b82f6)),
                ("Downloads", IconName::Download, rgb(0x22a355)),
                ("Documents", IconName::FileText, text_dim(self.palette)),
                ("Music", IconName::Music, rgb(0xd9534f)),
                ("Pictures", IconName::Image, rgb(0x3b82f6)),
                ("Videos", IconName::Clapperboard, rgb(0x8e5bd6)),
                ("$Recycle.Bin", IconName::Trash, rgb(0x888888)),
                ("Favorites", IconName::Star, folder_yellow(self.palette)),
            ];
            for (name, icon, c) in places {
                let label = fs::place_label(name);
                if !smatch(label) {
                    continue;
                }
                let active = if name == "This PC" {
                    cur_key == "This PC"
                } else {
                    match fs::resolve_place(name) {
                        Some(p) => cur_path.as_ref() == Some(&p),
                        None => cur_key == name,
                    }
                };
                let n = name.to_string();
                let el = side_row(
                    &format!("place-{name}"),
                    icon,
                    c,
                    if self
                        .settings
                        .sidebar_path_groups
                        .iter()
                        .any(|g| g == "Places")
                        && label == name
                    {
                        fs::resolve_place(name)
                            .map_or_else(|| name.to_string(), |p| p.to_string_lossy().into_owned())
                    } else {
                        label.to_string()
                    },
                    active,
                    collapsed,
                    row_padding,
                    self.palette,
                );
                side.push(
                    div()
                        .id(SharedString::from(format!("wrap-{name}")))
                        .test_support()
                        .when(true, |el| self.location_tip(el, name))
                        .cursor_pointer()
                        .on_mouse_up(MouseButton::Middle, {
                            let key = name.to_string();
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_location_tab(this.active, &key, window, cx);
                            })
                        })
                        .when(name == "$Recycle.Bin", |el| {
                            el.on_mouse_up(
                                MouseButton::Right,
                                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.close_overlays();
                                    this.show_background_context_menu(
                                        this.active,
                                        PathBuf::from(fs::RECYCLE_BIN_PATH),
                                        (event.position.x.into(), event.position.y.into()),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().control {
                                this.open_location_tab(this.active, &n.clone(), window, cx);
                                return;
                            }
                            let a = this.active;
                            this.panel_navigate(a, &n, cx);
                        }))
                        .child(el)
                        .into_any_element(),
                );
            }
        }
        sections.push(("Places".to_string(), side));
        let mut side = filter_prefix;
        for title in self.sidebar_group_order() {
            if let Some(index) = sections.iter().position(|(name, _)| name == &title) {
                side.append(&mut sections.remove(index).1);
            }
        }
        side.push(div().flex_1().into_any_element());
        side
    }

    pub(crate) fn sidebar_group_order(&self) -> Vec<String> {
        let mut order = Vec::new();
        for name in self
            .settings
            .sidebar_group_order
            .iter()
            .map(String::as_str)
            .chain(["Recents", "Bookmarks", "Storage", "Cloud Storage", "Places"])
        {
            if ["Recents", "Bookmarks", "Storage", "Cloud Storage", "Places"].contains(&name)
                && !order.iter().any(|n| n == name)
            {
                order.push(name.to_string());
            }
        }
        order
    }

    pub(super) fn sidebar_group_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (group, anchor) = self.sidebar_state.group_menu.as_ref()?;
        let order = self.sidebar_group_order();
        let index = order.iter().position(|name| name == group).unwrap_or(0);
        let paths = self.settings.sidebar_path_groups.contains(group);
        let mut options = vec![
            ("collapse", "Collapse All", true),
            ("expand", "Expand All", true),
            ("paths", "Show Paths", true),
            ("up", "Shift Group Up", index > 0),
            ("down", "Shift Group Down", index + 1 < order.len()),
            ("restore", "Restore Groups Order", true),
        ];
        if group == "Recents" {
            options.extend([
                ("all-recents", "Show All Recents", true),
                ("clear", "Clear Recents", true),
            ]);
        }
        if group == "Bookmarks" {
            options.push(("clear", "Clear Bookmarks", true));
        }
        let group = group.clone();
        let rows = options
            .into_iter()
            .map(|(action, label, enabled)| {
                let group = group.clone();
                let checked = (action == "paths" && paths)
                    || (action == "all-recents" && self.settings.show_all_recents);
                div()
                    .id(SharedString::from(format!("sidebar-group-{action}")))
                    .test_support()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_color(if enabled {
                        text_main(self.palette)
                    } else {
                        text_faint(self.palette)
                    })
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(bg_hover(self.palette)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                match action {
                                    "collapse" | "expand" => {
                                        let hidden = action == "collapse";
                                        this.sidebar_state.hide_recents = hidden;
                                        this.sidebar_state.hide_bookmarks = hidden;
                                        this.sidebar_state.hide_storage = hidden;
                                        this.sidebar_state.hide_cloud_storage = hidden;
                                        this.sidebar_state.hide_places = hidden;
                                        this.persist_sidebar_groups();
                                    }
                                    "paths" => {
                                        if let Some(i) = this
                                            .settings
                                            .sidebar_path_groups
                                            .iter()
                                            .position(|g| g == &group)
                                        {
                                            this.settings.sidebar_path_groups.remove(i);
                                        } else {
                                            this.settings.sidebar_path_groups.push(group.clone());
                                        }
                                    }
                                    "up" | "down" => {
                                        let mut order = this.sidebar_group_order();
                                        if let Some(i) = order.iter().position(|g| g == &group) {
                                            let n = if action == "up" {
                                                i.saturating_sub(1)
                                            } else {
                                                (i + 1).min(order.len() - 1)
                                            };
                                            order.swap(i, n);
                                            this.settings.sidebar_group_order = order;
                                        }
                                    }
                                    "restore" => this.settings.sidebar_group_order.clear(),
                                    "all-recents" => {
                                        this.settings.show_all_recents =
                                            !this.settings.show_all_recents
                                    }
                                    "clear" => {
                                        this.confirm_clear = Some(if group == "Recents" {
                                            "recents"
                                        } else {
                                            "bookmarks"
                                        })
                                    }
                                    _ => {}
                                }
                                this.set_sidebar_group_menu(None);
                                this.save_settings();
                                window.focus(&this.chrome.focus_handle, cx);
                                cx.notify();
                            }))
                    })
                    .child(format!("{label}{}", if checked { "  ✓" } else { "" }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let x = f32::from(anchor.x).min((f32::from(window.bounds().size.width) - 220.0).max(0.0));
        let y = f32::from(anchor.y).min((f32::from(window.bounds().size.height) - 300.0).max(0.0));
        Some(
            overlay::dismiss_layer("sidebar-group-dismiss")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_sidebar_group_menu(None);
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                }))
                .child(
                    overlay::popup_surface("sidebar-group-popup")
                        .test_support()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(220.0))
                        .p_1()
                        .bg(bg_main(self.palette))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .rounded_lg()
                        .shadow_lg()
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    pub(super) fn sidebar_bookmark_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (stored, anchor) = self.sidebar_state.bookmark_menu.as_ref()?;
        let index = self
            .settings
            .bookmarks
            .iter()
            .position(|item| item == stored)?;
        let last = self.settings.bookmarks.len() - 1;
        // Renaming happens in the row's own input, which the collapsed rail has no room for.
        let options: Vec<_> = [
            ("open", "Open", true),
            ("open-tab", "Open in New Tab", true),
            ("rename", "Rename…", !self.sidebar_state.collapsed),
            ("up", "Move Up", index > 0),
            ("down", "Move Down", index < last),
            ("remove", recent_locations::REMOVE_BOOKMARK, true),
        ]
        .into_iter()
        .filter(|(action, _, enabled)| *action != "rename" || *enabled)
        .collect();
        let height = options.len() as f32 * BOOKMARK_POPUP_ROW + BOOKMARK_POPUP_PADDING;
        let rows = options
            .into_iter()
            .map(|(action, label, enabled)| {
                let stored = stored.clone();
                div()
                    .id(SharedString::from(format!("sidebar-bookmark-{action}")))
                    .test_support()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_color(if enabled {
                        text_main(self.palette)
                    } else {
                        text_faint(self.palette)
                    })
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(bg_hover(self.palette)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_sidebar_bookmark_menu(None);
                                if let Some(index) = this
                                    .settings
                                    .bookmarks
                                    .iter()
                                    .position(|item| *item == stored)
                                {
                                    match action {
                                        "open" => {
                                            let active = this.active;
                                            this.panel_navigate_path(
                                                active,
                                                &PathBuf::from(&stored),
                                                cx,
                                            );
                                        }
                                        "open-tab" => {
                                            this.open_location_tab(this.active, &stored, window, cx)
                                        }
                                        "rename" => {
                                            // The row's input takes focus; don't hand it back.
                                            this.start_bookmark_rename(&stored, window, cx);
                                            cx.notify();
                                            return;
                                        }
                                        "up" | "down" => {
                                            this.move_bookmark(index, action == "down")
                                        }
                                        "remove" => this.remove_bookmark_at(index, cx),
                                        _ => {}
                                    }
                                }
                                window.focus(&this.chrome.focus_handle, cx);
                                cx.notify();
                            }))
                    })
                    .child(label)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let x = f32::from(anchor.x).min((f32::from(window.bounds().size.width) - 220.0).max(0.0));
        let y = f32::from(anchor.y).min((f32::from(window.bounds().size.height) - height).max(0.0));
        Some(
            overlay::dismiss_layer("sidebar-bookmark-dismiss")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_sidebar_bookmark_menu(None);
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                }))
                .child(
                    overlay::popup_surface("sidebar-bookmark-popup")
                        .test_support()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(220.0))
                        .p_1()
                        .bg(bg_main(self.palette))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .rounded_lg()
                        .shadow_lg()
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn location_tip<E>(&self, element: E, key: &str) -> E
    where
        E: StatefulInteractiveElement + ElementExt + Sized,
    {
        if !self.settings.tooltips_enabled {
            return element;
        }
        let path = fs::resolve_place(key).unwrap_or_else(|| PathBuf::from(key));
        if !path.is_absolute() || fs::is_recycle_bin_path(&path) {
            return self.info_tip(
                element,
                vec![key.into()],
                vec![(
                    "Open In New Tab".into(),
                    vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                )],
                true,
            );
        }
        let cache = self.location_info_cache.clone();
        let hidden = self.settings.show_hidden;
        let system = self.settings.show_system_files;
        tooltip::attach_with_delay(
            element,
            self.chrome.tooltip_layer.clone(),
            tooltip::INFO_DELAY,
            move |window, cx| {
                cx.new(|cx| {
                    location_info::LocationCard::new(
                        path.clone(),
                        hidden,
                        system,
                        cache.clone(),
                        window,
                        cx,
                    )
                })
                .into()
            },
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn side_row(
    id: &str,
    icon: impl Into<Icon>,
    icon_color: Rgba,
    label: String,
    active: bool,
    compact: bool,
    row_padding: f32,
    palette: config::Resolved,
) -> AnyElement {
    div()
        .id(SharedString::from(id.to_string()))
        .test_support()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(row_padding))
        .mx_1()
        .when(!compact, |element| element.ml(px(SIDEBAR_CHILD_INDENT)))
        .when(compact, |element| element.justify_center())
        .rounded_md()
        .when(active, |el| el.bg(bg_sidebar_active(palette)))
        .text_color(text_main(palette))
        .text_sm()
        .cursor_pointer()
        .child(
            div()
                .flex_shrink_0()
                .text_color(icon_color)
                .child(Icon::new(icon).small()),
        )
        .when(!compact, |element| {
            element.child(div().flex_1().truncate().child(label))
        })
        .into_any_element()
}

/// The tint a bookmark drop target takes while a drag hovers it, matching the
/// highlight other drop targets use.
fn drop_highlight<T: 'static>(
    palette: config::Resolved,
) -> impl Fn(StyleRefinement, &T, &mut Window, &mut App) -> StyleRefinement {
    move |style, _, _, _| {
        style
            .bg(accent(palette).alpha(0.12))
            .border_color(accent(palette))
    }
}

/// The tint a file drag gets over a bookmark target, but only when the drag
/// carries a folder: otherwise a drop would add nothing.
fn file_drop_highlight(
    palette: config::Resolved,
) -> impl Fn(StyleRefinement, &FileDrag, &mut Window, &mut App) -> StyleRefinement {
    move |style, drag, _, _| {
        if drag.folders.is_empty() {
            style
        } else {
            style
                .bg(accent(palette).alpha(0.12))
                .border_color(accent(palette))
        }
    }
}

/// A bookmark row whose label is an input, for renaming in place.
fn side_row_editing(
    id: &str,
    input: &Entity<InputState>,
    row_padding: f32,
    palette: config::Resolved,
) -> AnyElement {
    div()
        .id(SharedString::from(id.to_string()))
        .test_support()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(row_padding))
        .mx_1()
        .ml(px(SIDEBAR_CHILD_INDENT))
        .rounded_md()
        // A field look, so the row reads as being edited rather than selected.
        .bg(bg_main(palette))
        .border_1()
        .border_color(accent(palette))
        .text_color(text_main(palette))
        .text_sm()
        .child(
            div()
                .flex_shrink_0()
                .text_color(folder_yellow(palette))
                .child(Icon::new(IconName::Folder).small()),
        )
        .child(
            div()
                .flex_1()
                .child(Input::new(input).small().appearance(false).bordered(false)),
        )
        .into_any_element()
}

fn cloud_provider_icon(provider: &cloud_sync::CloudProvider) -> Icon {
    let icon = Icon::new(IconName::Cloud);
    match provider {
        cloud_sync::CloudProvider::Dropbox => icon.data(include_bytes!(
            "../../assets/cloud-provider-icons/dropbox.svg"
        )),
        cloud_sync::CloudProvider::GoogleDrive => icon.data(include_bytes!(
            "../../assets/cloud-provider-icons/google-drive.svg"
        )),
        cloud_sync::CloudProvider::OneDrive => icon.data(include_bytes!(
            "../../assets/cloud-provider-icons/onedrive.svg"
        )),
        cloud_sync::CloudProvider::PhoneLink => Icon::new(IconName::Smartphone),
        cloud_sync::CloudProvider::Other(_) => icon,
    }
}

#[allow(clippy::too_many_arguments)]
fn section_header(
    title: &str,
    open: bool,
    icon: IconName,
    compact: bool,
    row_padding: f32,
    show_tooltip: bool,
    tooltip_layer: Entity<tooltip::TooltipLayer>,
    palette: config::Resolved,
) -> AnyElement {
    let tooltip_title = title.to_string();
    div()
        .id(SharedString::from(format!("sidebar-section-{title}")))
        .flex()
        .flex_row()
        .items_center()
        .px_1()
        .py(px(row_padding + 1.0))
        .gap_2()
        .when(compact, |element| element.justify_center())
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(text_faint(palette))
        .when(!compact, |element| element.pt(px(row_padding + 8.0)))
        .when(show_tooltip, |element| {
            tooltip::attach(element, tooltip_layer, move |window, cx| {
                tooltip::information_tooltip(
                    vec![tooltip_title.clone()],
                    vec![("Show Group Options".into(), vec!["MouseRight".into()])],
                )
                .build(window, cx)
            })
        })
        .when(compact, |element| {
            element.child(div().flex_shrink_0().child(Icon::new(icon).small()))
        })
        .when(!compact, |element| {
            element
                .child(div().flex_1().pl_1().child(title.to_uppercase()))
                .child(
                    div()
                        .text_color(text_faint(palette))
                        .child(Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })),
                )
        })
        .into_any_element()
}

/// Used space as a ring: the track in the border color, the used arc in the
/// accent, or amber once a volume is more than 80% full.
fn usage_ring(used: f32, size: f32, palette: config::Resolved) -> AnyElement {
    let used = used.clamp(0.0, 1.0);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let stroke = (size * 0.17).max(3.0);
            let radius = (size - stroke) * 0.5;
            let center = bounds.center();
            let arc = |from: f32, to: f32| {
                let mut builder = PathBuilder::stroke(px(stroke));
                let steps = ((to - from) * 64.0).ceil().max(2.0) as usize;
                for step in 0..=steps {
                    let t = from + (to - from) * step as f32 / steps as f32;
                    let angle = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let point = point(
                        center.x + px(radius * angle.cos()),
                        center.y + px(radius * angle.sin()),
                    );
                    if step == 0 {
                        builder.move_to(point);
                    } else {
                        builder.line_to(point);
                    }
                }
                builder.build().ok()
            };
            if let Some(track) = arc(0.0, 1.0) {
                window.paint_path(
                    track,
                    config::mix(bg_ground(palette), text_main(palette), 0.14),
                );
            }
            if used > 0.005 {
                if let Some(fill) = arc(0.0, used) {
                    window.paint_path(fill, usage_color(used, palette));
                }
            }
        },
    )
    .size(px(size))
    .flex_shrink_0()
    .into_any_element()
}

fn free_space_label(free: u64, used: f32, palette: config::Resolved) -> AnyElement {
    div()
        .text_size(px(11.0))
        .font_family(ADDRESS_FONT)
        .text_color(match UsageLevel::of(used) {
            UsageLevel::Roomy => text_faint(palette),
            _ => usage_color(used, palette),
        })
        .child(format!("{} free", fs::format_size(free).0))
        .into_any_element()
}

/// How full a volume is, for its ring and free-space colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UsageLevel {
    /// Under 60% used: plenty of room.
    Roomy,
    /// 60% to 85% used: filling up.
    Filling,
    /// 85% used or more: nearly full.
    Full,
}

impl UsageLevel {
    pub(crate) fn of(used: f32) -> Self {
        if used >= 0.85 {
            Self::Full
        } else if used >= 0.6 {
            Self::Filling
        } else {
            Self::Roomy
        }
    }
}

fn usage_color(used: f32, palette: config::Resolved) -> Rgba {
    match UsageLevel::of(used) {
        UsageLevel::Roomy => accent(palette),
        UsageLevel::Filling => warning(),
        UsageLevel::Full => danger(),
    }
}
