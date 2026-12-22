use super::*;

impl Drift {
    pub(super) fn goto_popup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let presence = motion::popup_motion("goto", self.overlays.is(Overlay::GoTo), window, cx);
        if !presence.should_render {
            return None;
        }
        let width = (f32::from(window.bounds().size.width) - 16.0).clamp(1.0, 720.0);
        let left = ((f32::from(window.bounds().size.width) - width) / 2.0).max(0.0);
        let height = f32::from(window.bounds().size.height);
        let anchor = self
            .layout_cache
            .measures(self.active)
            .breadcrumb_dropdown_anchor
            .get()
            .1;
        let top = (if anchor > 0.0 {
            anchor + 12.0
        } else {
            f32::from(TITLE_BAR_HEIGHT) + 46.0
        })
        .min((height - 90.0).max(0.0));
        // Editing an address in place: the input covers the path area of the
        // panel's address field and the suggestions drop down beneath it.
        let inline = self
            .goto_state
            .inline
            .and_then(|panel| self.panels.get(&panel).map(|_| panel))
            .and_then(|panel| {
                let measures = self.layout_cache.measures(panel);
                Some((
                    measures.address_bounds.get()?,
                    measures.address_path_bounds.get()?,
                ))
            });
        if let Some((field, path)) = inline {
            let window_width = f32::from(window.bounds().size.width);
            let list_left = f32::from(field.left());
            let list_width = f32::from(field.size.width)
                .max(360.0)
                .min((window_width - list_left - 8.0).max(1.0));
            let list_top = f32::from(field.bottom()) + 4.0;
            let content = self.goto_strip((height - list_top - 8.0).max(80.0), false, cx);
            let input_left = f32::from(path.left());
            return Some(
                div()
                    .absolute()
                    .inset_0()
                    .when(self.overlays.is(Overlay::GoTo), |element| {
                        element.child(
                            overlay::dismiss_layer("goto-dismiss")
                                .test_support()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.close_overlays();
                                        window.focus(&this.chrome.focus_handle, cx);
                                        cx.notify();
                                    }),
                                ),
                        )
                    })
                    .child(
                        overlay::popup_surface("goto-inline-field")
                            .test_support()
                            .capture_action(cx.listener(
                                |this, _: &gpui_kit::component::input::IndentInline, window, cx| {
                                    this.goto_complete_selected(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .absolute()
                            .left(px(input_left))
                            .top(field.top())
                            .w(px((f32::from(field.right()) - input_left).max(1.0)))
                            .h(field.size.height)
                            .flex()
                            .items_center()
                            .rounded_r(px(8.0))
                            .bg(bg_hover(self.palette))
                            .font_family(ADDRESS_FONT)
                            .text_size(px(13.0))
                            .child(
                                Input::new(&self.goto_state.query.input)
                                    .small()
                                    .appearance(false)
                                    .bordered(false)
                                    .suffix(
                                        div()
                                            .id("goto-close")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_overlays();
                                                window.focus(&this.chrome.focus_handle, cx);
                                                cx.notify();
                                            }))
                                            .child(Icon::new(IconName::X).small()),
                                    ),
                            ),
                    )
                    .child(
                        overlay::popup_surface("goto-popup")
                            .test_support()
                            .absolute()
                            .left(px(list_left))
                            .w(px(list_width))
                            .child(content)
                            .opacity(presence.opacity)
                            .top(px(list_top + presence.offset)),
                    )
                    .into_any_element(),
            );
        }
        let content = self.goto_strip((height - top - 8.0).max(80.0), true, cx);
        Some(
            div()
                .absolute()
                .inset_0()
                // During the exit fade the popup is no longer interactive:
                // leave the dismiss layer unmounted so clicks reach the UI
                // underneath immediately instead of waiting for the fade.
                .when(self.overlays.is(Overlay::GoTo), |element| {
                    element.child(
                        overlay::dismiss_layer("goto-dismiss")
                            .test_support()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlays();
                                    window.focus(&this.chrome.focus_handle, cx);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlays();
                                    window.focus(&this.chrome.focus_handle, cx);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlays();
                                    window.focus(&this.chrome.focus_handle, cx);
                                    cx.notify();
                                }),
                            ),
                    )
                })
                .child(
                    overlay::popup_surface("goto-popup")
                        .test_support()
                        // Tab is a bound input action in a native Root window.
                        // Handle it here before Root falls back to focus traversal.
                        .capture_action(cx.listener(
                            |this, _: &gpui_kit::component::input::IndentInline, window, cx| {
                                this.goto_complete_selected(window, cx);
                                cx.stop_propagation();
                            },
                        ))
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .child(content)
                        .opacity(presence.opacity)
                        .top(px(top + presence.offset)),
                )
                .into_any_element(),
        )
    }

    fn goto_strip(
        &mut self,
        max_height: f32,
        with_input: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let suggestions = self.goto_suggestions();
        let query = normalize_goto_input(self.goto_state.query.text());
        let sections = [
            GoToSection::Recents,
            GoToSection::Bookmarks,
            GoToSection::Storage,
            GoToSection::Places,
        ];
        let visible_count = suggestions
            .iter()
            .filter(|suggestion| {
                suggestion
                    .section
                    .is_none_or(|section| !self.goto_state.collapsed_sections.contains(&section))
            })
            .count();
        let selected = self.goto_state.sel.min(visible_count.saturating_sub(1));
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut selection_index = 0;
        if query.is_empty() {
            for section in sections {
                if !suggestions
                    .iter()
                    .any(|suggestion| suggestion.section == Some(section))
                {
                    continue;
                }
                rows.push(self.goto_section_header(section, cx));
                if self.goto_state.collapsed_sections.contains(&section) {
                    continue;
                }
                for suggestion in suggestions
                    .iter()
                    .filter(|suggestion| suggestion.section == Some(section))
                {
                    rows.push(self.goto_suggestion_row(
                        suggestion,
                        selection_index,
                        self.goto_state.selection_active && selection_index == selected,
                        &query,
                        cx,
                    ));
                    selection_index += 1;
                }
            }
        } else {
            for suggestion in &suggestions {
                rows.push(self.goto_suggestion_row(
                    suggestion,
                    selection_index,
                    self.goto_state.selection_active && selection_index == selected,
                    &query,
                    cx,
                ));
                selection_index += 1;
            }
        }
        let loading = self.goto_suggestions_loading();
        let loading_label = if goto_input_is_path(&query) {
            "Reading folder entries…"
        } else {
            "Searching locations…"
        };
        div()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .when(!with_input, |element| element.pt_1())
            .when(with_input, |element| element.child(
                div().px_1().pt_1().child(
                    Input::new(&self.goto_state.query.input)
                        .small()
                        .appearance(false)
                        .bordered(false)
                        .prefix(Icon::new(IconName::Search).text_color(text_faint(self.palette)))
                        .suffix(div().id("goto-close").cursor_pointer().on_click(cx.listener(|this, _, window, cx| {
                            this.close_overlays(); window.focus(&this.chrome.focus_handle, cx); cx.notify();
                        })).child(Icon::new(IconName::X).small())),
                ),
            ))
            .child(
                div()
                    .id("goto-completions")
                    .h(px((rows.len() as f32 * 25.0).min((max_height - 68.0).max(0.0))))
                    .max_h(px((max_height - 68.0).max(0.0)))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(self.goto_state.scroll.clone())
                    .id("goto-completions-scroll")
                    .children(rows),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child(if loading {
                        loading_label
                    } else {
                        "↑↓ to navigate · Enter to use · Tab to expand · Ctrl+Enter to open in panel · Escape to dismiss"
                    }),
            )
            .into_any_element()
    }

    fn goto_section_header(&mut self, section: GoToSection, cx: &mut Context<Self>) -> AnyElement {
        let collapsed = self.goto_state.collapsed_sections.contains(&section);
        let (icon, tint) = match section {
            GoToSection::Recents => (IconName::Clock, text_dim(self.palette)),
            GoToSection::Bookmarks => (IconName::Bookmark, folder_yellow(self.palette)),
            GoToSection::Storage => (IconName::HardDrive, text_dim(self.palette)),
            GoToSection::Places => (IconName::Folder, folder_yellow(self.palette)),
        };
        div()
            .id(SharedString::from(format!("goto-section-{}", section.id())))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(24.0))
            .text_xs()
            .text_color(text_dim(self.palette))
            .cursor_pointer()
            .hover(|style| style.bg(bg_hover(self.palette)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.goto_state.collapsed_sections.remove(&section) {
                    this.goto_state.collapsed_sections.insert(section);
                }
                this.goto_state.sel = 0;
                this.goto_state.selection_active = false;
                cx.notify();
            }))
            .child(Icon::new(icon).text_color(tint))
            .child(section.label())
            .child(div().flex_1())
            .child(Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            }))
            .into_any_element()
    }

    fn goto_suggestion_row(
        &mut self,
        suggestion: &GoToSuggestion,
        index: usize,
        selected: bool,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, tint) = if !suggestion.is_folder {
            file_icon_for(&suggestion.label, false, self.palette)
        } else if suggestion.section == Some(GoToSection::Storage) {
            (IconName::HardDrive, text_dim(self.palette))
        } else if suggestion.path.eq_ignore_ascii_case("This PC") {
            (IconName::Computer, rgb(0x3b82f6))
        } else {
            match suggestion.label.as_str() {
                "Desktop" => (IconName::Monitor, rgb(0x3b82f6)),
                "Downloads" => (IconName::Download, rgb(0x22a355)),
                "Documents" => (IconName::FileText, text_dim(self.palette)),
                "Music" => (IconName::Music, rgb(0xd9534f)),
                "Pictures" => (IconName::Image, rgb(0x3b82f6)),
                "$Recycle.Bin" => (IconName::Trash, rgb(0x888888)),
                "Favorites" => (IconName::Star, folder_yellow(self.palette)),
                _ if suggestion.section == Some(GoToSection::Bookmarks) => {
                    (IconName::Bookmark, folder_yellow(self.palette))
                }
                _ => (IconName::Folder, folder_yellow(self.palette)),
            }
        };
        let suggestion = suggestion.clone();
        let suggestion_for_click = suggestion.clone();
        let label_color = if selected {
            rgb(0xffffff)
        } else {
            text_main(self.palette)
        };
        let detail_color = if selected {
            rgb(0xe5f5ff)
        } else {
            text_faint(self.palette)
        };
        div()
            .id(SharedString::from(format!("goto-{index}")))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(25.0))
            .rounded_md()
            .mx_1()
            .text_sm()
            .bg(if selected {
                accent(self.palette)
            } else {
                bg_main(self.palette)
            })
            .text_color(label_color)
            .cursor_pointer()
            .when(!selected, |el| {
                el.hover(|style| style.bg(bg_hover(self.palette)))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.goto_activate_suggestion(suggestion_for_click.clone(), false, window, cx);
            }))
            .child(Icon::new(icon).text_color(tint))
            .child(goto_highlighted_text(
                &suggestion.label,
                query,
                label_color,
                accent(self.palette),
            ))
            .child(div().flex_1())
            .when(!suggestion.detail.is_empty(), |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(detail_color)
                        .child(goto_highlighted_text(
                            &suggestion.detail,
                            query,
                            detail_color,
                            accent(self.palette),
                        )),
                )
            })
            .into_any_element()
    }

    pub(super) fn search_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let key = self.current_search_query_key();
        if self.search_state.query_key.as_ref() != Some(&key) {
            self.cancel_search_query();
            self.search_state.query_key = Some(key.clone());
        }
        if key.query.is_empty() {
            self.search_state.query_results.get_or_insert_with(|| {
                (
                    key.clone(),
                    search::SearchResults {
                        rows: Vec::new(),
                        offset: key.offset,
                        total_matches: 0,
                        matches_truncated: false,
                        index_incomplete: false,
                    },
                )
            });
        } else if self
            .search_state
            .query_results
            .as_ref()
            .is_none_or(|(cached_key, _)| cached_key != &key)
            && !self.search_state.query_pending
        {
            self.start_search_query(key.clone());
        }
        if self.search_state.query_stale_during_indexing && !self.search_state.content_scanning {
            self.search_state.query_stale_during_indexing = false;
            self.search_state.query_generation =
                self.search_state.query_generation.wrapping_add(1).max(1);
            self.search_state.query_key = Some(key.clone());
            self.search_state.query_results = None;
            if !key.query.is_empty() && !self.search_state.query_pending {
                self.start_search_query(key.clone());
            }
        }
        let result_is_current = self
            .search_state
            .query_results
            .as_ref()
            .is_some_and(|(cached_key, _)| cached_key == &key);
        let results = self
            .search_state
            .query_results
            .as_ref()
            .filter(|(cached_key, _)| cached_key == &key)
            .map_or_else(
                || search::SearchResults {
                    rows: Vec::new(),
                    offset: key.offset,
                    total_matches: 0,
                    matches_truncated: false,
                    index_incomplete: false,
                },
                |(_, results)| results.clone(),
            );
        let hits: Vec<_> = results
            .rows
            .iter()
            .map(|hit| (hit.path.clone(), hit.name.clone(), hit.is_folder))
            .collect();
        if result_is_current {
            if let Some(selected_path) = self.search_selected_path.as_ref() {
                if let Some(position) = results
                    .rows
                    .iter()
                    .position(|hit| &hit.path == selected_path)
                {
                    self.search_sel = position;
                }
            }
            self.search_sel = self.search_sel.min(hits.len().saturating_sub(1));
            self.search_selected_path = hits.get(self.search_sel).map(|(path, _, _)| path.clone());
            if let Some(target) = self.search_scroll_target.take() {
                if !hits.is_empty() {
                    self.search_scroll
                        .scroll_to_item(target.min(hits.len().saturating_sub(1)));
                }
            }
        }
        let selected = self.search_sel.min(hits.len().saturating_sub(1));
        let indexing = self.search_state.content_scanning;
        let searching =
            self.search_state.query_pending || (!key.query.is_empty() && !result_is_current);
        let scanning = indexing || searching;
        let portable_error = self
            .search_state
            .portable_search_error
            .as_ref()
            .filter(|(root, _)| root == &key.root)
            .map(|(_, message)| message.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        for (n, (destination, name, is_folder)) in hits.iter().enumerate() {
            let destination = destination.clone();
            let is_folder = *is_folder;
            let shown =
                if crate::portable_devices::parse_location_key(&destination.to_string_lossy())
                    .is_some()
                {
                    crate::search_ui::location_detail(&destination.to_string_lossy())
                } else {
                    destination.to_string_lossy().into_owned()
                };
            let is_selected = n == selected;
            // Search hits carry no listing metadata, so executables in results
            // are keyed by path alone until a listing supplies their identity.
            let shell_icon =
                self.resolved_shell_icon_for(name, is_folder, Some(&destination), None, None);
            rows.push(
                div()
                    .id(SharedString::from(format!("srch-{n}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(5.0))
                    .rounded_md()
                    .mx_1()
                    .text_sm()
                    .bg(if is_selected {
                        accent(self.palette)
                    } else {
                        bg_main(self.palette)
                    })
                    .text_color(if is_selected {
                        rgb(0xffffff)
                    } else {
                        text_main(self.palette)
                    })
                    .cursor_pointer()
                    .when(!is_selected, |el| {
                        el.hover(|s| s.bg(bg_hover(self.palette)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let a = this.active;
                        this.close_search_overlay();
                        this.panel_reveal_search_result(a, &destination, is_folder, cx);
                        window.focus(&this.chrome.focus_handle, cx);
                    }))
                    .child(file_shell_icon_el(
                        name,
                        is_folder,
                        shell_icon,
                        16.0,
                        16.0,
                        self.palette,
                    ))
                    .child(div().truncate().child(name.clone()))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_faint(self.palette))
                            .child(shown),
                    )
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(text_faint(self.palette))
                    .child(if searching {
                        "Searching…".to_string()
                    } else if indexing {
                        "Indexing folders…".to_string()
                    } else if let Some(error) = portable_error {
                        format!("Can't search this folder: {error}")
                    } else if self.search.text().is_empty() {
                        "Search this folder and its subfolders · add ext:png to filter by type."
                            .to_string()
                    } else {
                        "No matches.".to_string()
                    })
                    .into_any_element(),
            );
        }
        let dialog = modal_dialog::card("search-dialog", 720.0, cx, self.palette)
            .test_support()
            .child(modal_dialog::header("Search", None, self.palette))
            .child(
                div().px_4().pb_2().child(
                    Input::new(&self.search.input)
                        .appearance(true)
                        .bordered(true)
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).text_color(text_faint(self.palette))),
                ),
            )
            .child(
                div()
                    .id("search-results")
                    .h(px((rows.len() as f32 * 48.0).min(440.0)))
                    .max_h(px(440.0))
                    .min_h(px(0.0))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(self.search_scroll.clone())
                    .id("search-results-scroll")
                    .children(rows),
            )
            .when(results.total_matches > 0, |el| {
                let first = results.offset + 1;
                let last = results.offset + hits.len();
                let count = results.total_matches;
                let previous_offset = results.offset.saturating_sub(60);
                let next_offset = results.offset + 60;
                let has_previous = results.offset > 0;
                let has_next = results.matches_truncated;
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .border_t_1()
                        .border_color(border_c(self.palette))
                        .child(
                            div()
                                .text_xs()
                                .text_color(text_faint(self.palette))
                                .flex_1()
                                .child(if scanning {
                                    format!("{first}–{last} of at least {count} results · indexing")
                                } else {
                                    format!("{first}–{last} of {count} results")
                                }),
                        )
                        .child(
                            div()
                                .id("search-previous")
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_xs()
                                .text_color(if has_previous { text_main(self.palette) } else { text_faint(self.palette) })
                                .when(has_previous, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.bg(bg_hover(self.palette)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.search_offset = previous_offset;
                                            this.search_sel = 0;
                                            this.search_selected_path = None;
                                            this.search_scroll_target = Some(0);
                                            cx.notify();
                                        }))
                                })
                                .child("Previous"),
                        )
                        .child(
                            div()
                                .id("search-next")
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_xs()
                                .text_color(if has_next { text_main(self.palette) } else { text_faint(self.palette) })
                                .when(has_next, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.bg(bg_hover(self.palette)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.search_offset = next_offset;
                                            this.search_sel = 0;
                                            this.search_selected_path = None;
                                            this.search_scroll_target = Some(0);
                                            cx.notify();
                                        }))
                                })
                                .child("Next"),
                        ),
                )
            })
            .when(results.index_incomplete, |el| {
                el.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(text_dim(self.palette))
                        .child("Index incomplete: some entries could not be read or the scan limit was reached."),
                )
            })
            .when(results.matches_truncated, |el| {
                el.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(text_dim(self.palette))
                        .child("More matches are available on the next page."),
                )
            })
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child("↑↓ selects · Enter opens selected result · ext:png filters by type · Esc closes"),
            );
        modal_dialog::backdrop(
            "search-dialog-backdrop",
            |this, window, cx| {
                this.close_search_overlay();
                window.focus(&this.chrome.focus_handle, cx);
                cx.notify();
            },
            cx,
        )
        .test_support()
        .child(dialog)
        .into_any_element()
    }
}
