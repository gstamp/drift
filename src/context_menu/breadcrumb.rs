//! Breadcrumb actions and live directory selector.
use super::*;

impl Drift {
    pub(crate) fn show_breadcrumb_menu(
        &mut self,
        id: PanelId,
        key: String,
        children: bool,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays();
        self.active = id;
        if children {
            let (key, path) = crate::panels::PanelView::canonical_key(&key);
            crate::panels::Store {
                datasets: &mut self.datasets,
                backend: &mut self.backend,
                listing: fs::ListingOptions {
                    show_hidden: self.settings.show_hidden,
                    show_system_files: self.settings.show_system_files,
                },
                portable: Some(&mut self.locations.portable_device_worker),
                async_directory_reads: true,
            }
            .ensure_dataset(&key, path.as_deref());
        }
        let position = self
            .layout_cache
            .measures(id)
            .breadcrumb_bounds
            .borrow()
            .get(&key)
            .copied()
            .map_or(position, |bounds| {
                (f32::from(bounds.left()), f32::from(bounds.bottom()) + 4.0)
            });
        self.set_context_menu(Some(SearchableContextMenu {
            paths: Vec::new(),
            background: None,
            single_selected_folder: false,
            anchor_x: position.0,
            anchor_y: position.1,
            shell_actions: ShellActions::Ready(Vec::new()),
            breadcrumb: Some((id, key, children)),
            breadcrumb_initial_selection: children,
            breadcrumb_reveal_selection: children,
            breadcrumb_count: None,
            breadcrumb_restore_target: None,
            breadcrumb_scroll: ScrollHandle::new(),
            expanded: HashMap::new(),
            popup_top: None,
            pointer_position: window.mouse_position(),
            file_entries: Vec::new(),
        }));
        self.context.reset_text();
        self.context_menus.sel = 0;
        self.context_menus.scroll.scroll_to_item(0);
        self.context.input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.set_placeholder(
                if children {
                    "Filter files..."
                } else {
                    "Search actions..."
                },
                window,
                cx,
            );
        });
        if let Some(menu) = self.context_menus.menu.as_mut() {
            menu.breadcrumb_initial_selection = children;
            menu.breadcrumb_reveal_selection = children;
        }
        if children {
            window.focus(&self.context.input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.chrome.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn breadcrumb_menu_matches(&self, id: PanelId, key: &str) -> bool {
        self.context_menus
            .menu
            .as_ref()
            .and_then(|m| m.breadcrumb.as_ref())
            .is_some_and(|(panel, target, _)| *panel == id && target == key)
    }

    fn breadcrumb_child_target(&self, id: PanelId, key: &str) -> Option<String> {
        if key == "This PC" {
            return None;
        }
        let panel = self.panels.get(&id)?;
        let crumbs = if self.settings.show_path_breadcrumbs {
            panel.visited_crumbs()
        } else {
            panel.crumbs()
        };
        let index = crumbs
            .iter()
            .position(|crumb| crumb.eq_ignore_ascii_case(key))?;
        crumbs.get(index + 1).cloned()
    }

    pub(super) fn breadcrumb_filter_changed(&mut self) {
        if let Some(menu) = self
            .context_menus
            .menu
            .as_mut()
            .filter(|menu| menu.breadcrumb.is_some())
        {
            menu.breadcrumb_initial_selection = false;
            menu.breadcrumb_reveal_selection = true;
        }
    }

    pub(crate) fn breadcrumb_menu_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .context_menus
            .menu
            .as_ref()
            .is_some_and(|menu| menu.breadcrumb.is_some())
        {
            return false;
        }
        let contents = self
            .context_menus
            .menu
            .as_ref()
            .and_then(|menu| menu.breadcrumb.as_ref())
            .is_some_and(|breadcrumb| breadcrumb.2);
        let count = self.filtered_context_menu_entries().len();
        match key {
            "escape" => {
                let contents = self
                    .context_menus
                    .menu
                    .as_ref()
                    .and_then(|menu| menu.breadcrumb.as_ref())
                    .is_some_and(|breadcrumb| breadcrumb.2);
                if contents && !self.context.text().is_empty() {
                    let target = self
                        .filtered_context_menu_entries()
                        .get(self.context_menus.sel)
                        .and_then(|entry| match &entry.action {
                            ContextMenuAction::Location(_, key, _) => Some(key.clone()),
                            _ => None,
                        });
                    self.context.reset_text();
                    self.context
                        .input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    if let Some(menu) = self.context_menus.menu.as_mut() {
                        menu.breadcrumb_restore_target = target;
                        menu.breadcrumb_reveal_selection = true;
                    }
                    cx.notify();
                } else {
                    self.dismiss_context_menu(window, cx);
                }
            }
            "enter" => self.run_context_menu_item(self.context_menus.sel, window, cx),
            "up" | "down" | "home" | "end" | "pageup" | "pagedown" => {
                let last = count.saturating_sub(1);
                self.context_menus.sel = match key {
                    "up" if self.context_menus.sel == usize::MAX => last,
                    "down" if self.context_menus.sel == usize::MAX => 0,
                    "up" => self.context_menus.sel.saturating_sub(1),
                    "down" => self.context_menus.sel.saturating_add(1).min(last),
                    "home" => 0,
                    "end" => last,
                    "pageup" if self.context_menus.sel == usize::MAX => 0,
                    "pageup" => self.context_menus.sel.saturating_sub(10),
                    _ => self.context_menus.sel.saturating_add(10).min(last),
                };
                if let Some(menu) = self.context_menus.menu.as_mut() {
                    menu.breadcrumb_initial_selection = false;
                    menu.breadcrumb_reveal_selection = true;
                }
                cx.notify();
            }
            _ => return !contents,
        }
        true
    }

    fn breadcrumb_menu_row(
        &self,
        index: usize,
        entry: &ContextMenuEntry,
        contents: bool,
        root: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = index == self.context_menus.sel;
        let action = match &entry.action {
            ContextMenuAction::Location(_, _, action) => action.as_str(),
            _ => "",
        };
        let (icon, tint) = if contents {
            if root {
                (IconName::HardDrive, text_dim(self.palette))
            } else {
                crate::file_icon_for(&entry.label, action != "file", self.palette)
            }
        } else {
            (
                match action {
                    "open" => IconName::FolderOpen,
                    "tab" => IconName::Plus,
                    "window" => IconName::AppWindow,
                    "right" => IconName::Columns2,
                    "bottom" => IconName::Rows2,
                    "edit" => IconName::TextCursorInput,
                    "copy" => IconName::Copy,
                    "compact" => IconName::Folder,
                    _ => IconName::ChevronRight,
                },
                text_dim(self.palette),
            )
        };
        let checked = (action == "compact" && self.settings.compact_paths)
            || (action == "breadcrumbs" && self.settings.show_path_breadcrumbs);
        div()
            .id(SharedString::from(format!("ctx-action-{index}")))
            .test_support()
            .flex()
            .items_center()
            .gap_2()
            .h(px(25.0))
            .px_1()
            .mx_1()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .bg(if on {
                accent(self.palette)
            } else {
                bg_main(self.palette)
            })
            .text_color(if on {
                rgb(0xffffff)
            } else {
                text_main(self.palette)
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.context_menus.sel != index {
                    this.context_menus.sel = index;
                    cx.notify();
                }
            }))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.run_context_menu_item(index, window, cx)
                }),
            )
            .child(
                Icon::new(icon)
                    .small()
                    .text_color(if on { rgb(0xffffff) } else { tint }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(entry.label.clone()),
            )
            .when(!entry.shortcut.is_empty(), |el| {
                el.child(entry.shortcut.clone())
            })
            .when(
                !contents && ["compact", "breadcrumbs"].contains(&action),
                |el| el.child(crate::render::option_checkbox_el(checked, self.palette)),
            )
            .into_any_element()
    }

    pub(super) fn breadcrumb_menu_strip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let all_entries = self.breadcrumb_menu_entries();
        let count = all_entries.len();
        let width_chars = all_entries
            .iter()
            .map(|entry| entry.label.chars().count())
            .max()
            .unwrap_or(16);
        let query = self.context.text().trim().to_lowercase();
        let entries: Vec<_> = all_entries
            .into_iter()
            .filter(|entry| query.is_empty() || entry.label.to_lowercase().contains(&query))
            .collect();
        let Some((_, key, contents)) = self
            .context_menus
            .menu
            .as_ref()
            .and_then(|menu| menu.breadcrumb.clone())
        else {
            return div().into_any_element();
        };
        let loading = contents && self.directory_read_pending(&PathBuf::from(&key));
        let Some(menu) = self.context_menus.menu.as_mut() else {
            return div().into_any_element();
        };
        if menu.breadcrumb_initial_selection && !loading {
            self.context_menus.sel = entries
                .iter()
                .position(|entry| !entry.shortcut.is_empty())
                .unwrap_or(usize::MAX);
            menu.breadcrumb_initial_selection = false;
            menu.breadcrumb_reveal_selection = true;
        }
        if let Some(target) = menu.breadcrumb_restore_target.take() {
            self.context_menus.sel = entries.iter().position(|entry| matches!(&entry.action, ContextMenuAction::Location(_, key, _) if key == &target)).unwrap_or(usize::MAX);
        }
        if self.context_menus.sel != usize::MAX {
            self.context_menus.sel = self.context_menus.sel.min(entries.len().saturating_sub(1));
        }
        let row_height = 25.0;
        let width = width_chars as f32 * 7.0 + 58.0;
        let width = width
            .clamp(188.0, 420.0)
            .min(f32::from(window.bounds().size.width) - 16.0);
        let x = menu.anchor_x.clamp(
            8.0,
            (f32::from(window.bounds().size.width) - width - 8.0).max(8.0),
        );
        let header = if contents { 34.0 } else { 0.0 };
        let separators = if contents { 0.0 } else { 32.0 };
        let row_count = if contents && !loading {
            entries.len()
        } else {
            entries.len().max(1)
        };
        let desired_height = row_height * row_count as f32;
        let chrome = header + separators + if contents { 6.0 } else { 2.0 };
        let window_height = f32::from(window.bounds().size.height);
        let below = (window_height - menu.anchor_y - chrome - 8.0).max(0.0);
        let above = (menu.anchor_y - chrome - 8.0).max(0.0);
        let flip = desired_height > below && above > below;
        let available = if flip { above } else { below };
        let list_height = desired_height.min(available);
        let scroll = menu.breadcrumb_scroll.clone();
        if menu.breadcrumb_reveal_selection && self.context_menus.sel != usize::MAX {
            let top = self.context_menus.sel as f32 * row_height;
            let current = -f32::from(scroll.offset().y);
            let offset = if top < current {
                top
            } else if top + row_height > current + list_height {
                top + row_height - list_height
            } else {
                current
            };
            scroll.set_offset(point(px(0.0), px(-offset)));
            menu.breadcrumb_reveal_selection = false;
        }
        let total_height = chrome + list_height;
        let y = if flip {
            (menu.anchor_y - total_height).max(8.0)
        } else {
            menu.anchor_y
                .min((window_height - total_height - 8.0).max(8.0))
        };
        let count_changed = contents
            && self
                .context_menus
                .menu
                .as_ref()
                .is_some_and(|menu| menu.breadcrumb_count != Some(count));
        if count_changed {
            if let Some(menu) = self.context_menus.menu.as_mut() {
                menu.breadcrumb_count = Some(count);
            }
            self.context.input.update(cx, |input, cx| {
                input.set_placeholder(format!("Filter {count} files..."), window, cx)
            });
        }
        let root = key == "This PC";
        let view = cx.entity();
        let content = if contents && !entries.is_empty() {
            crate::virtual_rows::virtual_rows(
                std::iter::repeat_n(row_height, entries.len()),
                width - 2.0,
                move |range, _, cx| {
                    view.update(cx, |this, cx| {
                        range
                            .map(|index| {
                                this.breadcrumb_menu_row(index, &entries[index], true, root, cx)
                            })
                            .collect()
                    })
                },
            )
        } else if contents {
            div()
                .h(px(if loading { row_height } else { 0.0 }))
                .px_2()
                .text_sm()
                .text_color(text_faint(self.palette))
                .when(loading, |el| el.child("Loading..."))
                .into_any_element()
        } else {
            let mut rows = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                if [1, 5, 7].contains(&index) {
                    rows.push(div().h(px(8.0)).into_any_element());
                }
                rows.push(self.breadcrumb_menu_row(index, entry, false, false, cx));
            }
            div()
                .flex()
                .flex_col()
                .py_1()
                .children(rows)
                .into_any_element()
        };
        crate::overlay::popup_surface("context-menu-popup")
            .test_support()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .when(contents, |el| el.pb_1())
            .when(contents, |el| {
                el.child(
                    div().h(px(header)).px_1().child(
                        Input::new(&self.context.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .prefix(
                                Icon::new(IconName::Search).text_color(text_faint(self.palette)),
                            )
                            .suffix(
                                div()
                                    .id("breadcrumb-filter-close")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.breadcrumb_menu_key("escape", window, cx);
                                    }))
                                    .child(Icon::new(IconName::X).small()),
                            ),
                    ),
                )
            })
            .child(
                div()
                    .id("context-menu-list")
                    .h(px(list_height + separators))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(scroll)
                    .id("context-menu-list-scroll")
                    .child(content),
            )
            .into_any_element()
    }

    pub(super) fn breadcrumb_menu_entries(&self) -> Vec<ContextMenuEntry> {
        if let Some((id, key, children)) = self
            .context_menus
            .menu
            .as_ref()
            .and_then(|m| m.breadcrumb.as_ref())
        {
            let entry = |label: String, action: &str, target: String| {
                ContextMenuEntry::new(
                    label,
                    String::new(),
                    MenuSection::Builtin,
                    ContextMenuAction::Location(*id, target, action.into()),
                )
            };
            if *children {
                let mut rows: Vec<_> = self.datasets.get(key).into_iter().flatten().collect();
                rows.sort_by(|a, b| {
                    if key == "This PC" {
                        let a_path = a.path.as_deref().unwrap_or(std::path::Path::new(""));
                        let b_path = b.path.as_deref().unwrap_or(std::path::Path::new(""));
                        let a_unc = a_path.to_string_lossy().starts_with(r"\");
                        let b_unc = b_path.to_string_lossy().starts_with(r"\");
                        return b_unc.cmp(&a_unc).then_with(|| {
                            crate::listing_sort::natural_name_cmp(
                                &a_path.to_string_lossy(),
                                &b_path.to_string_lossy(),
                            )
                        });
                    }
                    b.is_folder.cmp(&a.is_folder).then_with(|| {
                        crate::listing_sort::natural_name_cmp(&a.view.name, &b.view.name)
                    })
                });
                let branch_target = self.breadcrumb_child_target(*id, key);
                return rows
                    .iter()
                    .map(|row| {
                        let path = row
                            .path
                            .clone()
                            .unwrap_or_else(|| PathBuf::from(key).join(row.view.name.as_ref()));
                        let mut item = entry(
                            row.view.name.to_string(),
                            if row.is_folder { "open" } else { "file" },
                            path.to_string_lossy().into_owned(),
                        );
                        if branch_target.as_ref().is_some_and(|target| {
                            target.eq_ignore_ascii_case(&path.to_string_lossy())
                        }) {
                            item.shortcut = "←".into();
                        }
                        item
                    })
                    .collect();
            }
            return [
                ("Open", "open"),
                ("Open In New Tab", "tab"),
                ("Open In New Window", "window"),
                ("Open In Right Split", "right"),
                ("Open In Bottom Split", "bottom"),
                ("Edit Path", "edit"),
                ("Copy Path", "copy"),
                ("Compact Paths", "compact"),
                ("Path Breadcrumbs", "breadcrumbs"),
            ]
            .into_iter()
            .map(|(label, action)| entry(label.into(), action, key.clone()))
            .collect();
        }
        Vec::new()
    }
}
