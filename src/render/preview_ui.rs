use super::file_details::file_details_el;
use super::preview_content::{
    git_diff_paths_match, git_project_diff_file_el, preview_bitmap_el, preview_document_el,
    preview_markdown_el, ProjectDiffFileRow,
};
use super::*;

impl Drift {
    pub(crate) fn markdown_preview_state(
        &mut self,
        id: PanelId,
        source: &SharedString,
        cx: &mut Context<Self>,
    ) -> Entity<gpui_kit::base::text::TextViewState> {
        if let Some(existing) = self.inspector_state.markdown_views.get(&id) {
            if existing.source == *source {
                return existing.state.clone();
            }
        }
        let text = source.clone();
        let state =
            cx.new(move |cx| gpui_kit::base::text::TextViewState::markdown(text.as_ref(), cx));
        self.inspector_state.markdown_views.insert(
            id,
            state::inspector::MarkdownPreviewState {
                source: source.clone(),
                state: state.clone(),
            },
        );
        state
    }

    pub(super) fn git_diff_scroll_handle(&mut self, id: PanelId, root: &Path) -> ScrollHandle {
        let root = root.to_path_buf();
        if self
            .git
            .diff_scrolls
            .get(&id)
            .is_none_or(|(current, _)| current != &root)
        {
            self.git.diff_scroll_targets.remove(&id);
            self.git
                .diff_scrolls
                .insert(id, (root, ScrollHandle::new()));
        }
        self.git.diff_scrolls[&id].1.clone()
    }

    pub(super) fn git_diff_preview_el(
        &mut self,
        id: PanelId,
        path: Option<&Path>,
        is_folder: bool,
        code_font_family: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let message = |text: &str| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .px_4()
                .text_sm()
                .text_color(text_dim(palette))
                .child(text.to_string())
                .into_any_element()
        };

        if !self.settings.show_git_status {
            return message("Git status is turned off in settings.");
        }
        let Some(root) = self
            .git
            .snapshots
            .get(&id)
            .map(|snapshot| snapshot.root.clone())
        else {
            return if self.git.status_pending.contains(&id) {
                message("Loading project Git status…")
            } else {
                message("This folder is not inside a Git project.")
            };
        };
        let result = self.request_git_diff(&root);
        let project = match result {
            None => return message("Loading project changes…"),
            Some(Err(error)) => return message(error.message()),
            Some(Ok(project)) => project,
        };
        if project.files.is_empty() {
            return message("No Git changes in this project.");
        }

        let has_staged = project
            .files
            .iter()
            .any(|file| file.content.staged.is_some());
        let has_unstaged = project
            .files
            .iter()
            .any(|file| file.content.unstaged.is_some());
        let selected_path = path.filter(|_| !is_folder);
        let selected_file = selected_path.and_then(|path| {
            project
                .files
                .iter()
                .find(|file| git_diff_paths_match(&file.path, path))
        });
        if has_staged && has_unstaged {
            let currently_staged = self.git.diff_staged.contains(&id);
            let desired_staged = selected_file.and_then(|file| {
                if file.content.staged.is_some() && file.content.unstaged.is_none() {
                    Some(true)
                } else if file.content.unstaged.is_some() && file.content.staged.is_none() {
                    Some(false)
                } else {
                    None
                }
            });
            if desired_staged.is_some_and(|desired| desired != currently_staged) {
                if desired_staged == Some(true) {
                    self.git.diff_staged.insert(id);
                } else {
                    self.git.diff_staged.remove(&id);
                }
                self.git.diff_scroll_targets.remove(&id);
            }
        }
        let show_staged = if has_staged && !has_unstaged {
            true
        } else {
            self.git.diff_staged.contains(&id)
        };
        let side = if show_staged { "Staged" } else { "Unstaged" };
        let visible_files: Vec<_> = project
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                let section = if show_staged {
                    file.content.staged.as_ref()
                } else {
                    file.content.unstaged.as_ref()
                };
                (section.is_some() || file.content.is_conflict).then_some((index, file, section))
            })
            .collect();

        let mut selected_scroll_anchor = None;
        if let Some(selected_path) = selected_path {
            if visible_files
                .iter()
                .any(|(_, file, _)| git_diff_paths_match(&file.path, selected_path))
            {
                let scroll = self.git_diff_scroll_handle(id, &root);
                if self.git.diff_scroll_targets.get(&id).map(PathBuf::as_path)
                    != Some(selected_path)
                {
                    let anchor = ScrollAnchor::for_handle(scroll);
                    anchor.scroll_to(window, cx);
                    selected_scroll_anchor = Some(anchor);
                    self.git
                        .diff_scroll_targets
                        .insert(id, selected_path.to_path_buf());
                }
            } else {
                self.git
                    .diff_scroll_targets
                    .insert(id, selected_path.to_path_buf());
            }
        } else {
            self.git.diff_scroll_targets.remove(&id);
        }

        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0));
        if has_staged && has_unstaged {
            let selected_staged = self.git.diff_staged.contains(&id);
            let staged_count = project
                .files
                .iter()
                .filter(|file| file.content.staged.is_some())
                .count();
            let unstaged_count = project
                .files
                .iter()
                .filter(|file| file.content.unstaged.is_some())
                .count();
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .px_2()
                    .pb_2()
                    .child(
                        div()
                            .id(SharedString::from(format!("p{id}-git-diff-unstaged")))
                            .test_support()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .cursor_pointer()
                            .bg(if selected_staged {
                                bg_main(palette)
                            } else {
                                bg_hover(palette)
                            })
                            .text_color(if selected_staged {
                                text_dim(palette)
                            } else {
                                accent(palette)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git.diff_staged.remove(&id);
                                this.git.diff_scroll_targets.remove(&id);
                                cx.notify();
                            }))
                            .child(format!("Unstaged · {unstaged_count}")),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("p{id}-git-diff-staged")))
                            .test_support()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .cursor_pointer()
                            .bg(if selected_staged {
                                bg_hover(palette)
                            } else {
                                bg_main(palette)
                            })
                            .text_color(if selected_staged {
                                accent(palette)
                            } else {
                                text_dim(palette)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git.diff_staged.insert(id);
                                this.git.diff_scroll_targets.remove(&id);
                                cx.notify();
                            }))
                            .child(format!("Staged · {staged_count}")),
                    ),
            );
        }
        if visible_files.is_empty() {
            let empty_message = if has_staged {
                "No staged changes in this project."
            } else {
                "No unstaged changes in this project."
            };
            body = body.child(message(empty_message));
        } else {
            let scroll = self.git_diff_scroll_handle(id, &root);
            let cards = visible_files
                .iter()
                .enumerate()
                .map(|(index, (_, file, section))| {
                    let selected =
                        selected_path.is_some_and(|path| git_diff_paths_match(&file.path, path));
                    git_project_diff_file_el(
                        ProjectDiffFileRow {
                            id,
                            index,
                            root: &root,
                            file,
                            side,
                            section: *section,
                            selected,
                            scroll_anchor: selected
                                .then(|| selected_scroll_anchor.clone())
                                .flatten(),
                        },
                        code_font_family,
                        &self.git.diff_expanded_contexts,
                        cx,
                        palette,
                    )
                });
            body = body.child(
                div()
                    .id(SharedString::from(format!("p{id}-git-project-diff-scroll")))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .children(cards)
                    .drift_overflow_xy_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(scroll),
            );
        }
        body.into_any_element()
    }

    pub(crate) fn preview_pane_el(
        &mut self,
        id: PanelId,
        pane_width: f32,
        pane_height: Option<f32>,
        image_target: preview::ImageTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = self.palette;
        let show_file_extensions = self.settings.show_file_extensions;
        let thumbnail_scale = self.settings.thumbnail_scale;
        let inspector_text_font = self.settings.inspector_text_font.clone();
        let inspector_code_font = self.settings.inspector_code_font.clone();
        let (entry, cur_path) = self
            .panels
            .get(&id)
            .and_then(|p| p.preview)
            .and_then(|i| self.panel_entries(id).get(i).cloned())
            .map(|f| {
                let dir = self.panels.get(&id).and_then(|p| p.current_path.clone());
                (f, dir)
            })?;
        let f = entry;
        let displayed_type = self
            .shell_type_name_for(f.view.name.as_ref(), f.is_folder)
            .unwrap_or_else(|| f.view.kind.clone());
        let preview_fit = self.panels.get(&id).is_none_or(|panel| panel.preview_fit);
        let preview_expanded = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.preview_expanded);
        let git_diff_mode = self.git.diff_mode.contains(&id);
        let full = row_target_path(cur_path.as_deref(), &f);
        let preview_source = full
            .as_ref()
            .map(|path| preview::PreviewSource::Filesystem(path.clone()))
            .or_else(|| {
                f.portable_target
                    .clone()
                    .map(preview::PreviewSource::Portable)
            });
        let inspector_directory = f.is_folder.then(|| full.clone()).flatten();
        let inspector_portable = f.is_folder.then(|| f.portable_target.clone()).flatten();
        let mut inspector_loading = false;
        let mut inspector_error = inspector_directory
            .as_deref()
            .and_then(|directory| self.backend.read_dir_error(directory));
        let kids: Vec<FileEntry> = if let Some(directory) = inspector_directory.as_ref() {
            let key = directory.to_string_lossy().into_owned();
            let rows = if let Some(rows) = self.datasets.get(&key) {
                rows.clone()
            } else if let Some(rows) = self
                .backend
                .cached_directory(directory, self.listing_options())
            {
                self.datasets.insert(key, rows.clone());
                rows
            } else {
                self.backend
                    .request_directory_read(directory, self.listing_options());
                inspector_loading = true;
                Vec::new()
            };
            inspector_loading |= self.directory_read_pending(directory)
                || self.directory_watch.retry_pending.contains_key(directory);
            rows
        } else if let Some(folder) = inspector_portable.as_ref() {
            let key = folder.key();
            let rows = if let Some(rows) = self.datasets.get(&key) {
                rows.clone()
            } else if let Some(directory) =
                self.locations.portable_device_worker.cached_directory(&key)
            {
                let rows = portable_devices::file_entries(folder, &directory.entries);
                self.datasets.insert(key.clone(), rows.clone());
                rows
            } else {
                self.locations
                    .portable_device_worker
                    .request_directory(&key);
                inspector_loading = true;
                Vec::new()
            };
            if inspector_error.is_none() {
                inspector_error = self
                    .locations
                    .portable_device_worker
                    .cached_directory(&key)
                    .filter(|directory| directory.complete)
                    .and_then(|directory| directory.error.clone());
            }
            inspector_loading |= matches!(
                self.locations.portable_device_worker.location_state(&key),
                crate::portable_devices::LocationState::Loading
            );
            rows
        } else {
            Vec::new()
        };
        let filter_input = if let Some(input) = self.inspector_state.filter_inputs.get(&id) {
            input.clone()
        } else {
            let input = new_input(window, cx, "Filter preview content...");
            let subscription = cx.subscribe_in(
                &input,
                window,
                move |this: &mut Drift, state, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.inspector_state
                            .filters
                            .insert(id, state.read(cx).value().to_string());
                        cx.notify();
                    }
                },
            );
            self._subs.push(subscription);
            self.inspector_state.filter_inputs.insert(id, input.clone());
            input
        };
        if self.inspector_state.filter_paths.get(&id) != full.as_ref() {
            if let Some(path) = full.clone() {
                self.inspector_state.filter_paths.insert(id, path);
            } else {
                self.inspector_state.filter_paths.remove(&id);
            }
            self.inspector_state.filters.remove(&id);
            filter_input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let inspector_scroll_id = full.as_deref().map_or_else(
            || SharedString::from(format!("p{id}-inspector-scroll-empty")),
            |path| panel_path_scroll_id(id, "inspector", path),
        );
        let is_image = !f.is_folder && is_image_name(f.view.name.as_ref());
        let text_controls = has_text_controls(f.view.name.as_ref(), f.is_folder);
        // A preview request goes out for images that need one, and for every
        // other file: text and code are read directly, documents render
        // through the shell, and anything else falls back to the file's large
        // shell icon.
        let wants_preview = !f.is_folder && !is_image;
        // Images inside archives have no file path for GPUI to load, so the
        // preview worker always reads them.
        let in_archive = is_image && full.as_deref().is_some_and(archives::is_member);
        let preview_image_scaled = is_image
            && ((preview_fit && preview::supports_sized_image(f.view.name.as_ref())) || in_archive);
        let preview_image_requested = is_image
            && (((preview_fit || self.inspector_state.minimap || self.inspector_state.details)
                && preview::supports_sized_image(f.view.name.as_ref()))
                || in_archive);
        let preview_result = if !git_diff_mode && (preview_image_requested || wants_preview) {
            preview_source.and_then(|source| {
                self.request_preview(
                    source,
                    f.view.name.as_ref(),
                    preview_image_requested.then_some(image_target),
                )
            })
        } else {
            None
        };
        let minimap_image_available = preview_result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|content| content.image.is_some());

        // The header is two rows. The title row says what is being previewed
        // and holds navigation; the controls row holds the view switch and
        // the toggles for the current kind of preview. Find gets its own
        // full-width row so it is never squeezed off the end.
        let (file_icon, file_icon_color) =
            file_icon_for(f.view.name.as_ref(), f.is_folder, palette);
        let layout = self
            .panels
            .get(&id)
            .map_or_else(|| "auto".to_string(), |p| p.inspector_layout.clone());
        let (layout_icon, layout_label, next_layout) = match layout.as_str() {
            "right" => (IconName::Columns2, "Layout: right", "bottom"),
            "bottom" => (IconName::Rows2, "Layout: below", "auto"),
            _ => (IconName::LayoutGrid, "Layout: auto", "right"),
        };

        let title_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(38.0))
            .pl_3()
            .pr_1()
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(file_icon_color)
                    .child(Icon::new(file_icon).small()),
            )
            .child(
                div()
                    .ml_1()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_main(palette))
                    .child(f.view.name.clone()),
            )
            .child(
                inspector_icon_button(
                    format!("p{id}-preview-previous"),
                    IconName::ChevronLeft,
                    false,
                    palette,
                )
                .when(self.settings.tooltips_enabled, |el| {
                    tooltip::attach(el, self.chrome.tooltip_layer.clone(), |window, cx| {
                        Tooltip::new("Previous item").build(window, cx)
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_move_selection(id, -1, Modifiers::default(), cx);
                })),
            )
            .child(
                inspector_icon_button(
                    format!("p{id}-preview-next"),
                    IconName::ChevronRight,
                    false,
                    palette,
                )
                .when(self.settings.tooltips_enabled, |el| {
                    tooltip::attach(el, self.chrome.tooltip_layer.clone(), |window, cx| {
                        Tooltip::new("Next item").build(window, cx)
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_move_selection(id, 1, Modifiers::default(), cx);
                })),
            )
            .child(inspector_divider(palette))
            .child(
                inspector_icon_button(
                    format!("p{id}-inspector-layout"),
                    layout_icon,
                    false,
                    palette,
                )
                .when(true, |el| {
                    self.info_tip(
                        el,
                        vec![
                            format!("{layout_label}. Click to change."),
                            "Auto puts the inspector to the right or below, whichever has room."
                                .into(),
                        ],
                        vec![self.tooltip_command("Toggle Inspector Layout", "inspector.layout")],
                        true,
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.panels.get_mut(&id) {
                        p.inspector_layout = next_layout.into();
                    }
                    this.save_layout();
                    cx.notify();
                }))
                .test_support(),
            )
            .child(
                inspector_icon_button("preview-close", IconName::X, false, palette)
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec!["Close inspector.".into()],
                            vec![self.tooltip_command("Toggle Inspector", "preview.toggle")],
                            true,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(panel) = this.panels.get_mut(&id) {
                            panel.preview = None;
                            panel.preview_expanded = false;
                        }
                        cx.notify();
                    }))
                    .test_support(),
            );

        // Preview and Git Diff are two views of the same item, so they read as
        // one segmented switch rather than two loose labels.
        let mut view_switch = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded_md()
            .bg(bg_hover(palette));
        for (label, is_diff) in [("Preview", false), ("Git Diff", true)] {
            let selected = git_diff_mode == is_diff;
            view_switch = view_switch.child(
                div()
                    .id(SharedString::from(format!(
                        "p{id}-inspector-view-{}",
                        if is_diff { "git-diff" } else { "preview" }
                    )))
                    .test_support()
                    .h(px(22.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(5.0))
                    .text_xs()
                    .cursor_pointer()
                    .when(selected, |el| {
                        el.bg(bg_main(palette))
                            .shadow_sm()
                            .text_color(text_main(palette))
                    })
                    .when(!selected, |el| {
                        el.text_color(text_dim(palette))
                            .hover(|style| style.text_color(text_main(palette)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_diff {
                            this.git.diff_mode.insert(id);
                        } else {
                            this.git.diff_mode.remove(&id);
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut controls_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(34.0))
            .px_2()
            .child(view_switch)
            .child(div().flex_1().min_w(px(4.0)));

        if is_image && !git_diff_mode {
            let minimap = self.inspector_state.minimap;
            controls_row = controls_row
                .child(
                    inspector_icon_button(
                        format!("p{id}-preview-fit"),
                        IconName::Maximize2,
                        preview_fit,
                        palette,
                    )
                    .when(self.settings.tooltips_enabled, |el| {
                        tooltip::attach(el, self.chrome.tooltip_layer.clone(), |window, cx| {
                            Tooltip::new("Fit image to pane").build(window, cx)
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_set_preview_fit(id, true, cx);
                    })),
                )
                .child(
                    inspector_text_button(
                        format!("p{id}-preview-actual-size"),
                        "1:1",
                        !preview_fit,
                        palette,
                    )
                    .when(self.settings.tooltips_enabled, |el| {
                        tooltip::attach(el, self.chrome.tooltip_layer.clone(), |window, cx| {
                            Tooltip::new("Show image at 100%").build(window, cx)
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_set_preview_fit(id, false, cx);
                    })),
                )
                .child(
                    inspector_icon_button(
                        format!("p{id}-inspector-image-minimap"),
                        IconName::Map,
                        minimap,
                        palette,
                    )
                    .when(true, |el| {
                        self.control_tip(el, "Toggle Image Map", "inspector.image-minimap")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_state.minimap = !this.inspector_state.minimap;
                        cx.notify();
                    })),
                )
                .child(
                    inspector_icon_button(
                        format!("p{id}-preview-expand"),
                        if preview_expanded {
                            IconName::Minimize2
                        } else {
                            IconName::Fullscreen
                        },
                        preview_expanded,
                        palette,
                    )
                    .when(self.settings.tooltips_enabled, |el| {
                        tooltip::attach(el, self.chrome.tooltip_layer.clone(), move |window, cx| {
                            Tooltip::new(if preview_expanded {
                                "Restore preview pane"
                            } else {
                                "Expand preview pane"
                            })
                            .build(window, cx)
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_toggle_preview_expanded(id, cx);
                    })),
                )
                .child(inspector_divider(palette));
        }

        let filter_open = self.inspector_state.filter_open.contains(&id);
        if text_controls && !git_diff_mode {
            for (label, icon, enabled, action) in [
                (
                    "Toggle Word Wrap",
                    IconName::TextWrap,
                    self.settings.inspector_word_wrap,
                    "inspector.word-wrap",
                ),
                (
                    "Toggle Whitespace",
                    IconName::Pilcrow,
                    self.settings.inspector_whitespace,
                    "inspector.whitespace",
                ),
                (
                    "Toggle Line Numbers",
                    IconName::ListOrdered,
                    self.settings.inspector_line_numbers,
                    "inspector.line-numbers",
                ),
                (
                    "Find in Preview",
                    IconName::TextSearch,
                    filter_open,
                    "inspector.filter",
                ),
            ] {
                controls_row = controls_row.child(
                    inspector_icon_button(
                        format!("p{id}-inspector-{action}"),
                        icon,
                        enabled,
                        palette,
                    )
                    .when(true, |el| self.control_tip(el, label, action))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match action {
                            "inspector.word-wrap" => {
                                this.settings.inspector_word_wrap =
                                    !this.settings.inspector_word_wrap;
                                this.save_settings();
                            }
                            "inspector.whitespace" => {
                                this.settings.inspector_whitespace =
                                    !this.settings.inspector_whitespace;
                                this.save_settings();
                            }
                            "inspector.line-numbers" => {
                                this.settings.inspector_line_numbers =
                                    !this.settings.inspector_line_numbers;
                                this.save_settings();
                            }
                            _ => {
                                let open = !this.inspector_state.filter_open.contains(&id);
                                this.inspector_set_filter_open(id, open, window, cx);
                            }
                        }
                        cx.notify();
                    }))
                    .test_support(),
                );
            }
            controls_row = controls_row.child(inspector_divider(palette));
        }

        // Details is a side pane for the selected item, so it stays available
        // for every preview the toolbar can show.
        controls_row = controls_row.child(
            inspector_icon_button(
                format!("p{id}-inspector-details"),
                IconName::Info,
                self.inspector_state.details,
                palette,
            )
            .when(true, |el| {
                self.control_tip(el, "Toggle Details Pane", "inspector.details")
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.inspector_state.details = !this.inspector_state.details;
                cx.notify();
            })),
        );

        let mut header = overlay::popup_surface(format!("p{id}-inspector-toolbar"))
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_b_1()
            .border_color(border_c(palette))
            .rounded_t(px(CARD_RADIUS))
            .bg(bg_main(palette))
            .child(title_row)
            .child(controls_row);

        if filter_open && text_controls && !git_diff_mode {
            if self.inspector_state.filter_focus_pending.remove(&id) {
                window.focus(&filter_input.read(cx).focus_handle(cx), cx);
            }
            header = header.child(
                div()
                    .id(SharedString::from(format!("p{id}-inspector-find")))
                    .px_2()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .h(px(30.0))
                            .pl_2()
                            .pr_1()
                            .rounded_md()
                            .border_1()
                            .border_color(accent(palette))
                            .bg(bg_main(palette))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(text_dim(palette))
                                    .child(Icon::new(IconName::Search).xsmall()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("p{id}-inspector-find-input")))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .capture_key_down(cx.listener(
                                        move |this, event: &KeyDownEvent, window, cx| {
                                            if event.keystroke.key == "escape" {
                                                this.inspector_set_filter_open(
                                                    id, false, window, cx,
                                                );
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(
                                        Input::new(&filter_input)
                                            .small()
                                            .appearance(false)
                                            .bordered(false)
                                            .cleanable(false),
                                    ),
                            )
                            .child(
                                inspector_icon_button(
                                    format!("p{id}-inspector-find-close"),
                                    IconName::X,
                                    false,
                                    palette,
                                )
                                .size(px(22.0))
                                .when(self.settings.tooltips_enabled, |el| {
                                    tooltip::attach(
                                        el,
                                        self.chrome.tooltip_layer.clone(),
                                        |window, cx| Tooltip::new("Close (Esc)").build(window, cx),
                                    )
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.inspector_set_filter_open(id, false, window, cx);
                                }))
                                .test_support(),
                            ),
                    )
                    .with_animation(
                        SharedString::from(format!("p{id}-inspector-find-enter")),
                        motion::entrance_animation(),
                        |row, progress| {
                            let eased = motion::ease_out_cubic(progress);
                            row.h(px(38.0 * eased)).opacity(eased)
                        },
                    ),
            );
        }

        let footer_meta = if f.is_folder {
            format!(
                "{} · {} folders · {} files",
                displayed_type, f.view.folders, f.view.files
            )
        } else {
            format!("{} · {}", displayed_type, f.view.size)
        };
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .flex_shrink_0()
            .px_3()
            .h(px(28.0))
            .border_t_1()
            .border_color(border_c(palette))
            .text_xs()
            .text_color(text_faint(palette))
            .child(div().flex_1().min_w(px(0.0)).truncate().child(footer_meta))
            .child(div().flex_shrink_0().child("Space to close · ↑↓ to browse"));

        let mut pane = div()
            .flex()
            .flex_col()
            .w(px(pane_width))
            .when_some(pane_height, |el, height| el.h(px(height)))
            .min_h(px(0.0))
            .flex_shrink_0()
            .bg(bg_main(palette))
            .rounded(px(CARD_RADIUS))
            .child(header);

        if is_image && !git_diff_mode {
            let checkerboard = canvas(
                |_, _, _| (),
                |bounds, _, window, _| {
                    let tile: f32 = 48.0;
                    let width: f32 = bounds.size.width.into();
                    let height: f32 = bounds.size.height.into();
                    let mut y = 0.0;
                    let mut row = 0usize;
                    while y < height {
                        let tile_height = tile.min(height - y);
                        let mut x = 0.0;
                        let mut column = 0usize;
                        while x < width {
                            let tile_width = tile.min(width - x);
                            let color = if (row + column).is_multiple_of(2) {
                                rgb(0xf1f1f1)
                            } else {
                                rgb(0xffffff)
                            };
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
                                    size(px(tile_width), px(tile_height)),
                                ),
                                color,
                            ));
                            x += tile;
                            column += 1;
                        }
                        y += tile;
                        row += 1;
                    }
                },
            )
            .absolute()
            .size_full();

            let image: AnyElement = if preview_image_scaled {
                match preview_result.as_ref() {
                    Some(Ok(content)) => content.image.as_ref().map_or_else(
                        || {
                            div()
                                .text_sm()
                                .text_color(text_dim(palette))
                                .child("This image could not be previewed.")
                                .into_any_element()
                        },
                        |image| {
                            img(image.clone())
                                .object_fit(ObjectFit::ScaleDown)
                                .size_full()
                                .into_any_element()
                        },
                    ),
                    Some(Err(error)) => div()
                        .text_sm()
                        .text_color(text_dim(palette))
                        .child(error.message().to_string())
                        .into_any_element(),
                    None => div()
                        .text_sm()
                        .text_color(text_dim(palette))
                        .child("Loading image…")
                        .into_any_element(),
                }
            } else {
                match full.clone() {
                    Some(path) => {
                        thumbnail_cache::register_freshness(&path, f.modified_time, f.size_bytes);
                        let image = img(path)
                            .object_fit(if preview_fit {
                                ObjectFit::ScaleDown
                            } else {
                                ObjectFit::None
                            })
                            .with_loading(move || {
                                div()
                                    .text_sm()
                                    .text_color(text_dim(palette))
                                    .child("Loading image…")
                                    .into_any_element()
                            })
                            .with_fallback(move || {
                                div()
                                    .text_sm()
                                    .text_color(text_dim(palette))
                                    .child("This image could not be previewed.")
                                    .into_any_element()
                            });
                        if preview_fit {
                            image.size_full()
                        } else {
                            image.flex_shrink_0()
                        }
                        .into_any_element()
                    }
                    None => div()
                        .text_sm()
                        .text_color(text_dim(palette))
                        .child("Image path is unavailable.")
                        .into_any_element(),
                }
            };

            let image_scroll = self
                .inspector_state
                .image_scrolls
                .entry(id)
                .or_default()
                .clone();
            let minimap_scroll = image_scroll.clone();
            let scroll_max = image_scroll.max_offset();
            let cached_viewport = self
                .inspector_state
                .image_minimap_bounds
                .borrow()
                .get(&id)
                .and_then(|bounds| bounds.viewport);
            let (image_view_width, image_view_height) = cached_viewport
                .map_or((1.0, 1.0), |(_, _, width, height)| {
                    (width.max(1.0), height.max(1.0))
                });
            let max_x = f32::from(scroll_max.x).max(0.0);
            let max_y = f32::from(scroll_max.y).max(0.0);
            let image_size = preview_result
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .and_then(|content| content.image_size)
                .map_or(
                    (image_view_width + max_x, image_view_height + max_y),
                    |(width, height)| (width as f32, height as f32),
                );
            {
                let mut geometries = self.inspector_state.image_minimap_bounds.borrow_mut();
                let geometry = geometries.entry(id).or_default();
                geometry.image_size = (image_size.0.max(1.0), image_size.1.max(1.0));
                if !self.inspector_state.minimap || !minimap_image_available {
                    geometry.map = None;
                }
            }
            let image_canvas = div()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .when(preview_fit, |element| element.size_full())
                .when(!preview_fit, |element| element.flex_shrink_0())
                .child(checkerboard)
                .child(image);
            let image_scroller = div()
                .id(SharedString::from(format!("p{id}-image-scroll")))
                .absolute()
                .inset_0()
                .child(image_canvas)
                .map(|element| {
                    if preview_fit {
                        element.overflow_hidden().into_any_element()
                    } else {
                        element
                            .drift_overflow_xy_scrollbar(self.settings.reverse_scroll_direction)
                            .with_scroll_handle(image_scroll)
                            .into_any_element()
                    }
                });
            let mut image_viewport = div()
                .id(SharedString::from(format!("p{id}-image-preview")))
                .relative()
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .bg(rgb(0xffffff))
                .child(image_scroller)
                .child(
                    div()
                        .absolute()
                        .bottom_2()
                        .right_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(accent(palette))
                        .text_xs()
                        .text_color(rgb(0xffffff))
                        .child(if preview_fit { "Fit" } else { "100%" }),
                );
            image_viewport = image_viewport.child(image_geometry_tracker(
                self.inspector_state.image_minimap_bounds.clone(),
                id,
            ));
            if self.inspector_state.minimap {
                let minimap_image = match preview_result.as_ref() {
                    Some(Ok(content)) => content.image.as_ref().map_or_else(
                        || {
                            div()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(text_faint(palette))
                                .child("Image map is unavailable for this format.")
                                .into_any_element()
                        },
                        |image| {
                            img(image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        },
                    ),
                    Some(Err(error)) => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child(error.message().to_string())
                        .into_any_element(),
                    None if preview_image_requested => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child("Loading image map…")
                        .into_any_element(),
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child("Image map is unavailable for this format.")
                        .into_any_element(),
                };
                image_viewport = image_viewport.child(
                    div()
                        .id(SharedString::from(format!("p{id}-image-minimap")))
                        .absolute()
                        .top_2()
                        .right_2()
                        .w(px(MINIMAP_WIDTH))
                        .h(px(MINIMAP_HEIGHT))
                        .p_1()
                        .rounded_md()
                        .bg(bg_main(palette))
                        .border_1()
                        .border_color(border_c(palette))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.inspector_state.image_minimap_drag = Some(id);
                                this.move_image_from_minimap(id, event.position);
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                        .child(div().relative().size_full().child(minimap_image).when(
                            minimap_image_available,
                            |element| {
                                element.child(image_minimap_overlay(
                                    self.inspector_state.image_minimap_bounds.clone(),
                                    id,
                                    minimap_scroll,
                                    palette,
                                ))
                            },
                        )),
                );
            }
            pane = pane.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(image_viewport)
                    .when(self.inspector_state.details, |element| {
                        element.child(
                            div()
                                .flex()
                                .w_full()
                                .h(px(INSPECTOR_DETAILS_HEIGHT))
                                .flex_shrink_0()
                                .min_w(px(0.0))
                                .min_h(px(0.0))
                                .p_2()
                                .relative()
                                .child(file_details_el(
                                    id,
                                    &f,
                                    &displayed_type,
                                    full.as_deref(),
                                    preview_result
                                        .as_ref()
                                        .and_then(|result| result.as_ref().ok())
                                        .and_then(|content| content.image_size),
                                    self.settings.reverse_scroll_direction,
                                    palette,
                                ))
                                .child(self.details_close_button(id, cx)),
                        )
                    }),
            );
        } else {
            let body: AnyElement = if git_diff_mode {
                self.git_diff_preview_el(
                    id,
                    full.as_deref(),
                    f.is_folder,
                    &inspector_code_font,
                    window,
                    cx,
                )
            } else if !f.is_folder {
                match preview_result {
                    None => div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(text_dim(palette))
                        .child("Loading preview…")
                        .into_any_element(),
                    Some(Err(message)) => div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .px_4()
                        .text_sm()
                        .text_color(text_dim(palette))
                        .child(message.message().to_string())
                        .into_any_element(),
                    Some(Ok(content)) => match &content.image {
                        Some(image) => preview_bitmap_el(
                            id,
                            &content.label,
                            image.clone(),
                            content.image_size,
                            palette,
                        ),
                        None if content.is_markdown => {
                            let markdown_state = self.markdown_preview_state(id, &content.text, cx);
                            preview_markdown_el(
                                id,
                                content,
                                markdown_state,
                                &inspector_text_font,
                                &inspector_code_font,
                                self.settings.reverse_scroll_direction,
                                full.as_ref()
                                    .filter(|path| !archives::is_member(path))
                                    .and_then(|path| path.parent().map(Path::to_path_buf)),
                                palette,
                            )
                        }
                        None => preview_document_el(
                            id,
                            content,
                            &inspector_text_font,
                            &inspector_code_font,
                            self.settings.reverse_scroll_direction,
                            self.settings.inspector_word_wrap,
                            self.settings.inspector_whitespace,
                            self.settings.inspector_line_numbers,
                            self.inspector_state
                                .filters
                                .get(&id)
                                .map_or("", String::as_str),
                            palette,
                        ),
                    },
                }
            } else {
                let mut contents = Vec::with_capacity(kids.len());
                for child in kids {
                    let child_name = child.view.name.clone();
                    let child_is_folder = child.is_folder;
                    let target = row_target_path(inspector_directory.as_deref(), &child);
                    let target_portable = child.portable_target.clone();
                    let shell_icon = self.resolved_shell_icon_for(
                        child_name.as_ref(),
                        child.is_folder,
                        target.as_deref(),
                        child.modified_time,
                        child.size_bytes,
                    );
                    let child_type_name =
                        self.shell_type_name_for(child_name.as_ref(), child.is_folder);
                    let visual_path = target.clone();
                    let portable_target = child.portable_target.clone();
                    let load_thumbnails = match portable_target.as_ref() {
                        Some(item) => thumbnail_policy_portable(item, &self.settings),
                        None => thumbnail_policy_optional(visual_path.as_deref(), &self.settings),
                    };
                    let listing_thumbnail = if load_thumbnails
                        && (child.is_folder || is_image_name(child_name.as_ref()))
                    {
                        match portable_target.as_ref() {
                            Some(item) => self.listing_portable_thumbnail_for(
                                item,
                                child.modified_time,
                                child.size_bytes,
                                child.is_folder,
                            ),
                            None => visual_path.as_deref().and_then(|path| {
                                self.listing_thumbnail_for(
                                    path,
                                    child.modified_time,
                                    child.size_bytes,
                                    child.is_folder,
                                )
                            }),
                        }
                    } else {
                        None
                    };
                    contents.push(
                        div()
                            .id(SharedString::from(format!(
                                "p{id}-preview-child-{}",
                                child_name
                            )))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py(px(3.0))
                            .rounded_md()
                            .text_sm()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .hover(|style| {
                                style.bg(bg_hover(palette)).text_color(text_main(palette))
                            })
                            .when(target.is_some() || target_portable.is_some(), |element| {
                                element.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(path) = target.as_ref() {
                                        this.panel_reveal_path(id, path, cx);
                                    } else if let Some(item) = target_portable.as_ref() {
                                        if child_is_folder {
                                            this.panel_navigate(id, &item.key(), cx);
                                        } else if let Some(parent) = item.parent() {
                                            this.panel_navigate(id, &parent.key(), cx);
                                            if let Some(panel) = this.panels.get_mut(&id) {
                                                panel.pending_selection =
                                                    Some((item.name.clone(), true));
                                            }
                                        }
                                    }
                                }))
                            })
                            .child(listing_file_visual_el(
                                child_name.as_ref(),
                                child.is_folder,
                                visual_path.clone(),
                                child.modified_time,
                                child.size_bytes,
                                thumbnail_scale,
                                load_thumbnails,
                                shell_icon,
                                listing_thumbnail,
                                18.0,
                                14.0,
                                palette,
                            ))
                            .child(div().flex_1().min_w(px(0.0)).truncate().child(
                                display_file_name(
                                    child_name.as_ref(),
                                    child.is_folder,
                                    show_file_extensions,
                                ),
                            ))
                            .child(
                                div()
                                    .w(px(100.0))
                                    .flex_shrink_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .child(child_type_name.unwrap_or(child.view.kind)),
                            )
                            .child(
                                div()
                                    .w(px(64.0))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_right()
                                    .text_color(text_faint(palette))
                                    .child(child.view.size),
                            )
                            .into_any_element(),
                    );
                }
                let contents_empty = contents.is_empty();
                let contents_placeholder = if inspector_loading {
                    Some(
                        div()
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(text_faint(palette))
                            .child("Reading folder…")
                            .into_any_element(),
                    )
                } else if let Some(error) = inspector_error {
                    let retry_path = inspector_directory.clone();
                    Some(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(text_dim(palette))
                            .child(format!("Could not read this folder: {error}"))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "p{id}-preview-retry-directory-{}",
                                        inspector_directory
                                            .as_deref()
                                            .map(|path| path.display().to_string())
                                            .unwrap_or_default()
                                    )))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(border_c(palette))
                                    .text_color(text_main(palette))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(bg_hover(palette)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(path) = retry_path.as_ref() {
                                            this.panel_retry_directory(id, path.clone(), cx);
                                        }
                                    }))
                                    .child("Retry"),
                            )
                            .into_any_element(),
                    )
                } else {
                    Some(
                        div()
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(text_faint(palette))
                            .child("This folder is empty.")
                            .into_any_element(),
                    )
                };
                div()
                    .id(inspector_scroll_id.clone())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .id(inspector_scroll_id)
                    .with_scroll_handle(self.tab_scroll(id, "inspector"))
                    .children(contents)
                    .when(contents_empty, |element| {
                        element.children(contents_placeholder)
                    })
                    .into_any_element()
            };

            pane = pane.child(
                div()
                    .flex()
                    .flex_col()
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
                            .pt_2()
                            .px_3()
                            .child(body),
                    )
                    .when(self.inspector_state.details, |element| {
                        element.child(
                            div()
                                .flex()
                                .w_full()
                                .h(px(INSPECTOR_DETAILS_HEIGHT))
                                .flex_shrink_0()
                                .min_w(px(0.0))
                                .min_h(px(0.0))
                                .p_2()
                                .relative()
                                .child(file_details_el(
                                    id,
                                    &f,
                                    &displayed_type,
                                    full.as_deref(),
                                    None,
                                    self.settings.reverse_scroll_direction,
                                    palette,
                                ))
                                .child(self.details_close_button(id, cx)),
                        )
                    }),
            );
        }
        let pane = pane.child(footer);

        Some(
            pane.relative()
                .with_animation(
                    SharedString::from(format!("p{id}-inspector-enter")),
                    motion::entrance_animation(),
                    |pane, progress| {
                        pane.opacity(progress)
                            .top(px(motion::entrance_offset(progress)))
                    },
                )
                .into_any_element(),
        )
    }

    pub(super) fn move_image_from_minimap(&mut self, id: PanelId, position: Point<Pixels>) {
        let Some(bounds) = self
            .inspector_state
            .image_minimap_bounds
            .borrow()
            .get(&id)
            .copied()
        else {
            return;
        };
        let (Some(viewport), Some(map)) = (bounds.viewport, bounds.map) else {
            return;
        };
        let Some(scroll) = self.inspector_state.image_scrolls.get(&id) else {
            return;
        };
        let max = scroll.max_offset();
        let (x, y) = image_scroll_offset_from_minimap(
            viewport,
            map,
            bounds.image_size,
            (f32::from(max.x), f32::from(max.y)),
            (f32::from(position.x), f32::from(position.y)),
        );
        scroll.set_offset(point(px(-x), px(-y)));
    }
}

impl Drift {
    /// Opens or closes the preview's find row. Opening focuses the box so the
    /// user can type straight away; closing clears the query and hands the
    /// keyboard back to the listing.
    pub(crate) fn inspector_set_filter_open(
        &mut self,
        id: PanelId,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.inspector_state.filter_inputs.get(&id).cloned();
        if open {
            self.inspector_state.filter_open.insert(id);
            self.inspector_state.filter_focus_pending.insert(id);
        } else {
            self.inspector_state.filter_open.remove(&id);
            self.inspector_state.filter_focus_pending.remove(&id);
            self.inspector_state.filters.remove(&id);
            if let Some(input) = input {
                let had_focus = input.read(cx).focus_handle(cx).is_focused(window);
                input.update(cx, |input, cx| input.set_value("", window, cx));
                if had_focus {
                    window.focus(&self.chrome.focus_handle, cx);
                }
            }
        }
        cx.notify();
    }
}

impl Drift {
    /// The ✕ in the details card's corner. It sits outside the card's scroll
    /// area so it stays put while the rows scroll.
    fn details_close_button(&self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        div()
            .absolute()
            .top(px(16.0))
            .right(px(16.0))
            .child(
                inspector_icon_button(
                    format!("p{id}-details-close"),
                    IconName::X,
                    false,
                    self.palette,
                )
                .size(px(22.0))
                .when(true, |el| {
                    self.control_tip(el, "Close Details Pane", "inspector.details")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector_state.details = false;
                    cx.notify();
                }))
                .test_support(),
            )
            .into_any_element()
    }
}

/// A square toolbar button holding one icon. `active` marks a toggle that is on.
fn inspector_icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    active: bool,
    palette: config::Resolved,
) -> Stateful<Div> {
    inspector_button_base(id, active, palette)
        .size(px(26.0))
        .justify_center()
        .child(Icon::new(icon).small())
}

/// A toolbar button holding a short label, styled like the icon buttons.
fn inspector_text_button(
    id: impl Into<ElementId>,
    label: &'static str,
    active: bool,
    palette: config::Resolved,
) -> Stateful<Div> {
    inspector_button_base(id, active, palette)
        .h(px(26.0))
        .px_2()
        .text_xs()
        .child(label)
}

fn inspector_button_base(
    id: impl Into<ElementId>,
    active: bool,
    palette: config::Resolved,
) -> Stateful<Div> {
    let rest = if active {
        accent(palette)
    } else {
        text_dim(palette)
    };
    let hovered = if active {
        accent(palette)
    } else {
        text_main(palette)
    };
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(rest)
        .when(active, |el| el.bg(bg_hover(palette)))
        .hover(move |style| style.bg(bg_hover(palette)).text_color(hovered))
}

fn inspector_divider(palette: config::Resolved) -> Div {
    div()
        .flex_shrink_0()
        .w(px(1.0))
        .h(px(16.0))
        .mx_1()
        .bg(border_c(palette))
}
