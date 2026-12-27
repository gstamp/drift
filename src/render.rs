mod bookmark_ui;
mod command_ui;
mod content_zoom;
mod delete_confirm_ui;
mod file_details;
mod file_visuals;
mod geometry_trackers;
mod layout_save_ui;
mod modal_dialog;
mod operation_feedback;
mod operation_progress;
mod operation_results_ui;
mod options;
mod panel_content;
mod panel_layout;
mod preview_content;
mod preview_ui;
mod prompt_ui;
mod search_overlay_ui;
mod server_ui;
mod setup_ui;
mod sidebar_ui;
mod tab_render;
mod title_bar;
use crate::commands::{shortcut_aliases, shortcut_sequence_candidates};
#[cfg(test)]
pub(super) use file_details::file_detail_rows;
use file_visuals::{file_shell_icon_el, listing_file_visual_el};
pub(super) use geometry_trackers::{
    image_geometry_tracker, image_minimap_overlay, image_scroll_offset_from_minimap,
    list_viewport_tracker,
};
#[cfg(test)]
pub(super) use geometry_trackers::{minimap_image_rect, minimap_marker};
pub(super) use options::option_checkbox_el;
pub(crate) use panel_content::CONTENT_ZOOM_STEP;
#[cfg(test)]
pub(crate) use panel_content::{
    filter_field_width, folder_summary, ViewPreviewKind, CONTENT_ZOOM_MAX, CONTENT_ZOOM_MIN,
    CONTENT_ZOOM_PRESETS, VIEW_SELECTOR_CHOICES,
};
#[cfg(test)]
pub(super) use preview_content::git_diff_paths_match;
#[cfg(test)]
pub(crate) use sidebar_ui::UsageLevel;

use super::*;
use crate::commands::Command;

impl Drift {
    fn tooltip_command(&self, label: &str, action: &str) -> (String, Vec<String>) {
        let bindings = self
            .keymap
            .binding_for_id(action)
            .map(|binding| shortcut_aliases(binding).map(str::to_string).collect())
            .unwrap_or_default();
        (label.to_string(), bindings)
    }

    pub(super) fn control_tip<E>(&self, element: E, label: &str, action: &str) -> E
    where
        E: StatefulInteractiveElement + ElementExt + Sized,
    {
        self.info_tip(
            element,
            Vec::new(),
            vec![self.tooltip_command(label, action)],
            false,
        )
    }

    fn info_tip<E>(
        &self,
        element: E,
        lines: Vec<String>,
        commands: Vec<(String, Vec<String>)>,
        delayed: bool,
    ) -> E
    where
        E: StatefulInteractiveElement + ElementExt + Sized,
    {
        if !self.settings.tooltips_enabled {
            return element;
        }
        let build = move |window: &mut Window, cx: &mut App| {
            tooltip::information_tooltip(lines.clone(), commands.clone()).build(window, cx)
        };
        if delayed {
            tooltip::attach_with_delay(
                element,
                self.chrome.tooltip_layer.clone(),
                tooltip::INFO_DELAY,
                build,
            )
        } else {
            tooltip::attach(element, self.chrome.tooltip_layer.clone(), build)
        }
    }
}

fn cloud_status_icon(
    status: cloud_sync::CloudFileStatus,
    palette: config::Resolved,
) -> Option<(IconName, Rgba)> {
    use cloud_sync::{CloudAvailability as Availability, CloudSyncState as Sync};

    if !status.is_cloud_file() {
        return None;
    }
    if status.sync == Sync::NotInSync {
        return Some((IconName::CloudSync, rgb(0xd99a24)));
    }
    match status.availability {
        Availability::NotCloudFile => None,
        Availability::OnlineOnly => Some((IconName::Cloud, rgb(0x4285f4))),
        Availability::PartiallyAvailable => Some((IconName::CloudSync, rgb(0xd99a24))),
        Availability::AvailableLocally => Some((IconName::CloudCheck, rgb(0x22a355))),
        Availability::Unknown => Some((IconName::CircleQuestionMark, text_faint(palette))),
    }
}

fn recent_item_marker(is_recent: bool, palette: config::Resolved) -> AnyElement {
    div()
        .ml_1()
        .w(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_color(accent(palette))
        .when(is_recent, |element| element.child("◷"))
        .into_any_element()
}

fn format_shortcut_binding(binding: &str) -> String {
    binding
        .split('|')
        .map(str::trim)
        .map(|alias| {
            alias
                .split(", ")
                .map(|stroke| {
                    stroke
                        .split('-')
                        .map(|part| match part.to_ascii_lowercase().as_str() {
                            "ctrl" => "Ctrl".to_string(),
                            "shift" => "Shift".to_string(),
                            "alt" => "Alt".to_string(),
                            "win" => "Win".to_string(),
                            "pageup" => "Page Up".to_string(),
                            "pagedown" => "Page Down".to_string(),
                            "numpad0" => "Num 0".to_string(),
                            "numpad1" => "Num 1".to_string(),
                            "numpad2" => "Num 2".to_string(),
                            "numpad3" => "Num 3".to_string(),
                            "numpad4" => "Num 4".to_string(),
                            "numpad5" => "Num 5".to_string(),
                            "numpad6" => "Num 6".to_string(),
                            "numpad7" => "Num 7".to_string(),
                            "numpad8" => "Num 8".to_string(),
                            "numpad9" => "Num 9".to_string(),
                            "numpadadd" => "Num +".to_string(),
                            "numpadsubtract" => "Num −".to_string(),
                            "numpadmultiply" => "Num *".to_string(),
                            "numpaddivide" => "Num /".to_string(),
                            "numpaddecimal" => "Num .".to_string(),
                            "numpadseparator" => "Num Separator".to_string(),
                            _ => {
                                let mut chars = part.chars();
                                chars
                                    .next()
                                    .map(|first| {
                                        first.to_uppercase().collect::<String>() + chars.as_str()
                                    })
                                    .unwrap_or_default()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("+")
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn menu_item(id: &str, label: &str, palette: config::Resolved) -> AnyElement {
    div()
        .id(SharedString::from(id.to_string()))
        .flex()
        .flex_row()
        .items_center()
        .px_3()
        .py(px(6.0))
        .rounded_md()
        .text_sm()
        .text_color(text_main(palette))
        .hover(|s| s.bg(bg_hover(palette)))
        .cursor_pointer()
        .child(label.to_string())
        .into_any_element()
}

fn col_div(palette: config::Resolved) -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(14.0))
        .bg(border_c(palette))
        .into_any_element()
}

impl Render for Drift {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = startup_trace::frame();
        startup_trace::first_listing(|| !self.panel_visible(self.active).is_empty());
        self.cancel_stale_inline_rename(window, cx);
        self.drop_hidden_bookmark_rename(window, cx);
        // A finished or cancelled drag leaves no event behind; drop its cue.
        if !cx.has_active_drag() {
            self.gestures.drag_cue = None;
            self.gestures.drag_sources.clear();
            self.gestures.drag_portable_sources.clear();
            self.sidebar_state.bookmark_drag_from = None;
            self.sidebar_state.file_drag_has_folder = false;
        }
        for image in self.thumbnails.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        let reveal: Vec<_> = self
            .panels
            .iter_mut()
            .filter_map(|(id, panel)| {
                std::mem::take(&mut panel.pending_selection_reveal).then_some(*id)
            })
            .collect();
        if !reveal.is_empty() {
            cx.on_next_frame(window, move |this, _, cx| {
                for id in reveal {
                    this.reveal_panel_selection(id);
                }
                cx.notify();
            });
        }
        if self.overlays.is(Overlay::OperationDetails) {
            window.focus(&self.chrome.focus_handle, cx);
        }
        window.set_rem_size(px(self.settings.rem_size_px()));
        // Sample once per frame so the painted sidebar, the workspace geometry
        // and the title-bar header all agree while Quick Access slides.
        self.sidebar_state.window_width = f32::from(window.bounds().size.width);
        self.sidebar_state.display_width = motion::sidebar_width(
            self.sidebar_target_width(),
            self.sidebar_state.resize.is_some(),
            window,
            cx,
        );
        let active_key = self
            .panels
            .get(&self.active)
            .map_or_else(|| "This PC".to_string(), |panel| panel.current.clone());
        let desired_title = self.window_title_for(&active_key);
        if desired_title != self.chrome.last_window_title {
            self.chrome.last_window_title = desired_title.clone();
            window.set_window_title(&desired_title);
        }
        self.ensure_tab_ui(window, cx);
        {
            let mut geometry = self.tab_ui.geometry.borrow_mut();
            geometry.panels.retain(|id, _| self.panels.contains_key(id));
            geometry.strips.retain(|id, _| self.panels.contains_key(id));
            geometry.tabs.retain(|(id, tab), _| {
                self.panels
                    .get(id)
                    .is_some_and(|p| p.tabs.index_of(*tab).is_some())
            });
        }
        self.apply_pending_tab_restores(window, cx);
        self.gestures.selection_bounds.borrow_mut().clear();
        let mut visible_panel_ids = Vec::new();
        self.tree.leaf_ids(&mut visible_panel_ids);
        let visible_panel_ids: HashSet<_> = visible_panel_ids.into_iter().collect();
        self.list_viewport_bounds
            .borrow_mut()
            .retain(|panel, _| visible_panel_ids.contains(panel));
        self.inspector_state
            .image_minimap_bounds
            .borrow_mut()
            .retain(|panel, _| visible_panel_ids.contains(panel));
        self.inspector_state
            .markdown_views
            .retain(|panel, _| visible_panel_ids.contains(panel));
        if self.size_update_task.is_none() {
            self.size_update_task = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let updated = this.update(cx, |this, cx| {
                    let backend_changed = this.poll_backend();
                    this.start_due_bookmark_check(cx);
                    let launch_received = this.process_launch_requests(cx);
                    this.poll_system_theme(cx);
                    if backend_changed || launch_received {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }));
        }
        if self.overlays.is(Overlay::Search) {
            self.ensure_search_indexed();
        }
        if self.tick_bookmark_motion(std::time::Instant::now(), cx.reduce_motion()) {
            window.request_animation_frame();
        }
        let focus_handle = self.chrome.focus_handle.clone();
        let side = self.sidebar_els(cx);
        let sidebar_resize_handle = self.sidebar_resize_handle(window, cx);
        let tree = self.tree.clone();
        let window_size = window.bounds().size;
        let scale_factor = window.scale_factor();
        let sidebar_width = self.sidebar_width();
        let base_width = (f32::from(window_size.width) - sidebar_width - WORKSPACE_GUTTER).max(0.0);
        let base_height =
            (f32::from(window_size.height) - f32::from(TITLE_BAR_HEIGHT) - WORKSPACE_GUTTER)
                .max(0.0);
        self.tab_ui.geometry.borrow_mut().workspace = tab_workspace::Rect {
            x: sidebar_width,
            y: f32::from(TITLE_BAR_HEIGHT),
            width: base_width,
            height: base_height,
        };
        let show_footer_percent = f32::from(window_size.width) >= 1180.0;
        let body = self.render_node(
            &tree,
            window,
            cx,
            &mut Vec::new(),
            base_width,
            base_height,
            base_height,
            show_footer_percent,
            scale_factor,
        );
        let palette_open =
            self.overlays.is(Overlay::CommandPalette) && !self.overlays.is(Overlay::ContextMenu);
        let palette_presence = motion::popup_motion("command-palette", palette_open, window, cx);
        let quick_presence = motion::popup_motion(
            "quick-commands",
            self.overlays.is(Overlay::QuickCommands) && !palette_open,
            window,
            cx,
        );
        let (overlay, palette_popup, quick_commands_popup) = if palette_presence.should_render {
            (None, Some(self.palette_strip(palette_presence, cx)), None)
        } else if quick_presence.should_render {
            (
                None,
                None,
                Some(self.quick_commands_strip(window, quick_presence, cx)),
            )
        } else {
            (
                self.overlay_strip(window, cx, base_width, base_height),
                None,
                None,
            )
        };
        let title_bar = self.title_bar_el(window, cx);
        let app_menu = if self.overlays.is(Overlay::AppMenu) {
            Some(self.app_menu_el(window, cx))
        } else {
            None
        };
        let app_menu_click_catcher = if self.overlays.is(Overlay::AppMenu) {
            Some(
                div()
                    .id("app-menu-dismiss-surface")
                    .absolute()
                    .top(px(f32::from(TITLE_BAR_HEIGHT)))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_overlay_if(Overlay::AppMenu);
                        cx.notify();
                    }))
                    .into_any_element(),
            )
        } else {
            None
        };
        let context_menu_overlay = self.context_menu_overlay(window, cx);
        let right_drag_ghost = self.right_drag_ghost();
        let drop_menu_overlay = self.drop_menu_overlay(window, cx);
        let goto_popup = self.goto_popup(window, cx);
        let layout_save_popup = self.layout_save_popup(window, cx);
        let clear_confirmation = self.clear_confirmation(cx);
        let server_dialog = self.server_dialog_el(cx);
        let server_properties = self.server_properties_el(cx);
        let server_remove = self.server_remove_el(cx);
        let server_menu = self.server_menu_el(window, cx);
        let operation_result = self.operation_result_popup(window, cx);
        let delete_confirm = self.delete_confirm_popup(window, cx);
        let setup_dialog = self.setup_dialog_el(window, cx);
        if self.chrome.window_handle == 0 {
            self.chrome.window_handle = windows_tab_drag::handle(window);
        }
        self.operations_hub
            .jobs
            .forget_closed_panels(|panel| visible_panel_ids.contains(&panel));
        let pill_state = self.operations_hub.jobs.pill(self.clock.now());
        let operation_pill = self.operation_pill(&pill_state, window, cx);
        let operation_list = self.operation_list(window, cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .relative()
            .image_cache(thumbnail_cache::bounded_image_cache(
                "drift-image-cache",
                self.settings.asset_cache_limit_bytes(),
            ))
            .bg(bg_ground(self.palette))
            .text_color(text_main(self.palette))
            .text_sm()
            .when(self.settings.app_font_family != "system", |element| {
                element.font_family(self.settings.app_font_family.clone())
            })
            .id("drift-root")
            .track_focus(&focus_handle)
            // Modifier presses do not redraw a drag on their own. Redraw so the
            // drag ghost and drop hint follow Ctrl, Shift and Alt at once.
            .on_modifiers_changed(|_, window, cx| {
                if cx.has_active_drag() {
                    window.refresh();
                }
            })
            // Any click leaves filter typing, so Space previews what was clicked.
            .capture_any_mouse_down(
                cx.listener(|this, _: &MouseDownEvent, _, _| this.clear_filter_typing()),
            )
            // Side buttons outside any panel (sidebar, title bar) step the
            // active panel's history. Panels handle their own first.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.panel_go_relative_history(this.active, false, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.panel_go_relative_history(this.active, true, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    let geometry = this.tab_ui.geometry.borrow();
                    let on_tab = geometry.tabs.values().any(|rect| rect.contains(x, y));
                    drop(geometry);
                    let point = (x, y);
                    let list_bounds = this.list_viewport_bounds.borrow();
                    let row_bounds = this.gestures.selection_bounds.borrow();
                    let item_bounds: HashMap<_, _> = row_bounds
                        .iter()
                        .map(|(key, bounds)| {
                            (
                                *key,
                                (
                                    f32::from(bounds.origin.x),
                                    f32::from(bounds.origin.y),
                                    f32::from(bounds.size.width),
                                    f32::from(bounds.size.height),
                                ),
                            )
                        })
                        .collect();
                    let mut visible_panel_ids = Vec::new();
                    this.tree.leaf_ids(&mut visible_panel_ids);
                    let visible_panel_ids: HashSet<_> = visible_panel_ids.into_iter().collect();
                    let on_blank_listing = point_is_blank_live_listing(
                        point,
                        &visible_panel_ids,
                        &list_bounds,
                        &item_bounds,
                    );
                    drop(row_bounds);
                    drop(list_bounds);
                    // Tabs retain their close gesture. File rows retain their
                    // item behavior, while blank listing space opens Quick Commands.
                    if on_tab || !on_blank_listing {
                        return;
                    }
                    this.toggle_quick_commands_at(Some(point), window, cx);
                }),
            )
            .when(true, |element| rename_keys::bind(element, cx))
            .capture_action(cx.listener(
                |this, _: &rename_commands::InsertIncrementalId, window, cx| {
                    if this.rename.inline.is_some() {
                        this.insert_inline_value(
                            rename_commands::Insertion::IncrementalId,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &rename_commands::InsertCurrentDate, window, cx| {
                    if this.rename.inline.is_some() {
                        this.insert_inline_value(
                            rename_commands::Insertion::CurrentDate,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &rename_commands::InsertCreatedDate, window, cx| {
                    if this.rename.inline.is_some() {
                        this.insert_inline_value(
                            rename_commands::Insertion::CreatedDate,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &rename_commands::InsertModifiedDate, window, cx| {
                    if this.rename.inline.is_some() {
                        this.insert_inline_value(
                            rename_commands::Insertion::ModifiedDate,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(
                cx.listener(|this, _: &gpui_kit::component::input::Cut, window, cx| {
                    if this.inline_input_focused(window, cx)
                        && !this.overlays.is(Overlay::CommandPalette)
                    {
                        this.capture_inline_selection(window, cx);
                    }
                }),
            )
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Delete, window, cx| {
                    if this.inline_input_focused(window, cx)
                        && !this.overlays.is(Overlay::CommandPalette)
                    {
                        this.capture_inline_selection(window, cx);
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::IndentInline, window, cx| {
                    if this.inline_input_focused(window, cx)
                        && !this.overlays.is(Overlay::CommandPalette)
                    {
                        if this.inline_is_composing(window, cx) {
                            return;
                        }
                        this.advance_inline_rename(1, window, cx);
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::OutdentInline, window, cx| {
                    if this.inline_input_focused(window, cx)
                        && !this.overlays.is(Overlay::CommandPalette)
                    {
                        if this.inline_is_composing(window, cx) {
                            return;
                        }
                        this.advance_inline_rename(-1, window, cx);
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Paste, window, cx| {
                    if this.inline_input_focused(window, cx)
                        && !this.overlays.is(Overlay::CommandPalette)
                    {
                        this.capture_inline_selection(window, cx);
                        if this.paste_inline_names(window, cx) {
                            cx.stop_propagation();
                        } else if let Some(text) = cx
                            .read_from_clipboard()
                            .and_then(|clipboard| clipboard.text())
                        {
                            this.mirror_unchanged_inline_text(&text, window, cx);
                        }
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Enter, window, cx| {
                    if this.rename.inline.is_some() {
                        if this.overlays.is(Overlay::CommandPalette) {
                            this.finish_inline_palette(true, window, cx);
                        } else if this.inline_input_focused(window, cx)
                            && !this.inline_is_composing(window, cx)
                        {
                            this.commit_inline_rename(window, cx);
                        } else {
                            return;
                        }
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Escape, window, cx| {
                    if this.bookmark_rename_showing() {
                        this.cancel_bookmark_rename(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if this.rename.inline.is_some() && this.overlays.is(Overlay::CommandPalette) {
                        this.finish_inline_palette(false, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    // A deliberately focused filter box escapes in two stages:
                    // the input clears its own text first (`clean_on_escape`),
                    // and once the box is empty the next Escape hands focus back
                    // to the listing so arrows and shortcuts work again.
                    if this.rename.inline.is_none() {
                        let focused_filter = this.panels.values().find_map(|panel| {
                            panel
                                .listing
                                .file_filter
                                .read(cx)
                                .focus_handle(cx)
                                .is_focused(window)
                                .then(|| panel.listing.file_filter.clone())
                        });
                        if let Some(input) = focused_filter {
                            let empty = input.read(cx).value().is_empty();
                            let composing = input.update(cx, |input, cx| {
                                input.marked_text_range(window, cx).is_some()
                            });
                            if empty && !composing {
                                window.focus(&this.chrome.focus_handle, cx);
                                cx.notify();
                                cx.stop_propagation();
                            }
                            return;
                        }
                    }
                    if !this.inline_input_focused(window, cx)
                        || this.inline_is_composing(window, cx)
                    {
                        return;
                    }
                    if this.rename.inline.is_some() {
                        this.cancel_inline_rename();
                        this.rename.error = None;
                        this.chrome.status_message = Some("Rename canceled".into());
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let key = e.keystroke.key.as_str();
                if this.breadcrumb_menu_key(key, window, cx)
                    || this.file_context_menu_key(key, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if this.rename.inline.is_some() && this.overlays.is(Overlay::CommandPalette) {
                    match key {
                        "enter" => this.finish_inline_palette(true, window, cx),
                        "escape" => this.finish_inline_palette(false, window, cx),
                        "up" | "down" => {
                            let count = this.palette_items().len();
                            if key == "up" {
                                this.pickers.palette_sel =
                                    this.pickers.palette_sel.saturating_sub(1);
                            } else {
                                this.pickers.palette_sel =
                                    (this.pickers.palette_sel + 1).min(count.saturating_sub(1));
                            }
                            this.pickers
                                .palette_scroll
                                .scroll_to_item(this.pickers.palette_sel);
                            cx.notify();
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.rename.inline.is_some() {
                    if !this.inline_input_focused(window, cx) {
                        return;
                    }
                    if matches!(key, "enter" | "tab" | "escape")
                        && this.inline_is_composing(window, cx)
                    {
                        return;
                    }
                    if let Some(action) =
                        this.action_for_key(&Drift::event_name(e)).filter(|action| {
                            *action == Command::PaletteOpen
                                || action.id().starts_with("rename.insert-")
                                || matches!(action, Command::RenameNext | Command::RenamePrevious)
                        })
                    {
                        this.run_action(action.id(), window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if !matches!(key, "enter" | "tab" | "escape") {
                        this.capture_inline_selection(window, cx);
                        let modifiers = e.keystroke.modifiers;
                        if !modifiers.control
                            && !modifiers.alt
                            && !modifiers.platform
                            && !modifiers.function
                        {
                            if let Some(text) = e.keystroke.key_char.as_deref() {
                                this.mirror_unchanged_inline_text(text, window, cx);
                            }
                        }
                    }
                    if e.keystroke.modifiers.control
                        && key == "v"
                        && this.paste_inline_names(window, cx)
                    {
                        cx.stop_propagation();
                        return;
                    }
                    match key {
                        "escape" => {
                            this.cancel_inline_rename();
                            this.rename.error = None;
                            this.chrome.status_message = Some("Rename canceled".into());
                            window.focus(&this.chrome.focus_handle, cx);
                            cx.notify();
                        }
                        "enter" => this.commit_inline_rename(window, cx),
                        "tab" => this.advance_inline_rename(
                            if e.keystroke.modifiers.shift { -1 } else { 1 },
                            window,
                            cx,
                        ),
                        // Let the focused text control receive editing and
                        // IME input without routing it to listing shortcuts.
                        _ => return,
                    }
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let key = e.keystroke.key.as_str();
                let modifiers = e.keystroke.modifiers;
                let printable = !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                    && !modifiers.function
                    && e.keystroke
                        .key_char
                        .as_deref()
                        .is_some_and(|value| !value.chars().any(char::is_control));
                if !printable && !(key == "backspace" && !modifiers.modified()) {
                    this.clear_filter_typing();
                }
                if this.rename.inline.is_some() {
                    return;
                }
                if let Some(used) =
                    this.server_overlay_key(key, e.keystroke.modifiers.shift, window, cx)
                {
                    if used {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.drop_menu_key(key, cx) {
                    cx.stop_propagation();
                    return;
                }
                if (this.overlays.is(Overlay::SidebarGroupMenu)
                    || this.overlays.is(Overlay::SidebarBookmarkMenu)
                    || this.view_peek.is_some()
                    || matches!(this.overlays.current(), Some(Overlay::ViewSelector(_)))
                    || matches!(this.overlays.current(), Some(Overlay::ZoomMenu(_))))
                    && key == "escape"
                {
                    this.close_view_selector();
                    this.overlays
                        .close_if_matches(|o| matches!(o, Overlay::ZoomMenu(_)));
                    this.set_sidebar_group_menu(None);
                    this.set_sidebar_bookmark_menu(None);
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }

                // The setup dialog takes every key too: Escape cancels and Enter applies.
                if this.overlays.is(Overlay::Setup) {
                    if !e.is_held && !e.keystroke.modifiers.modified() {
                        match key {
                            "escape" => this.cancel_setup(window, cx),
                            "enter" => this.submit_setup(cx),
                            _ => {}
                        }
                    }
                    cx.stop_propagation();
                    return;
                }

                // The delete confirmation takes every key, so nothing behind it
                // runs while it asks. A held key never answers it.
                if this.overlays.is(Overlay::DeleteConfirm) {
                    if !e.is_held && !e.keystroke.modifiers.modified() {
                        match key {
                            "escape" => this.cancel_delete_confirm(window, cx),
                            "enter" => this.accept_delete_confirm(window, cx),
                            _ => {}
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.overlays.is(Overlay::OperationDetails) {
                    if matches!(key, "escape" | "enter") && !e.is_held {
                        this.close_operation_results(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.overlays.is(Overlay::OperationList) && key == "escape" {
                    this.close_operation_list(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if let Some(category) = this.confirm_clear {
                    if key == "escape" {
                        this.confirm_clear = None;
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                    } else if key == "enter" {
                        this.apply_clear(category, cx);
                        window.focus(&this.chrome.focus_handle, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.overlays.is(Overlay::QuickCommands) {
                    let quick_ids = this.quick_command_ids();
                    let count = quick_ids.len();
                    match key {
                        "escape" => {
                            this.close_overlay_if(Overlay::QuickCommands);
                            this.pickers.quick_commands_anchor = None;
                            window.focus(&this.chrome.focus_handle, cx);
                        }
                        "up" if count > 0 => {
                            this.pickers.quick_commands_sel =
                                this.pickers.quick_commands_sel.saturating_sub(1);
                            this.pickers
                                .quick_commands_scroll
                                .scroll_to_item(this.pickers.quick_commands_sel);
                        }
                        "down" if count > 0 => {
                            this.pickers.quick_commands_sel =
                                (this.pickers.quick_commands_sel + 1).min(count - 1);
                            this.pickers
                                .quick_commands_scroll
                                .scroll_to_item(this.pickers.quick_commands_sel);
                        }
                        "enter" => {
                            if let Some(id) =
                                quick_ids.get(this.pickers.quick_commands_sel).cloned()
                            {
                                this.close_overlay_if(Overlay::QuickCommands);
                                this.pickers.quick_commands_anchor = None;
                                this.run_palette_item(&id, window, cx);
                            }
                        }
                        _ => {
                            cx.stop_propagation();
                            return;
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                // OS auto-repeat re-delivers held keys. Keep navigation keys
                // repeating so held arrows move the selection continuously,
                // but suppress repeats for everything else so destructive
                // actions (Enter, Space, Delete) and type-ahead don't re-fire.
                // Ctrl+Up/Down only move the cursor, so they repeat too; Ctrl+Space
                // toggles a file and stays single-shot.
                let ctrl_cursor = e.keystroke.modifiers.control && matches!(key, "up" | "down");
                let repeatable = this.keys.capturing.is_none()
                    && (!e.keystroke.modifiers.control || ctrl_cursor)
                    && !e.keystroke.modifiers.alt
                    && !e.keystroke.modifiers.platform
                    && matches!(
                        key,
                        "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown"
                    );
                if e.is_held && !repeatable {
                    return;
                }
                if this.tabs_busy() {
                    if key == "escape" {
                        this.cancel_tab_drag(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.overlays.is(Overlay::LayoutSave) && !e.keystroke.modifiers.modified() {
                    match key {
                        "escape" => this.layout_save_escape(window, cx),
                        "enter" => this.layout_save_submit(window, cx),
                        "up" | "down" => this.layout_save_move(key == "down", cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                    return;
                }
                if key == "escape" {
                    if this.overlays.is(Overlay::GoTo) && !this.goto_state.query.text().is_empty() {
                        this.goto_state.query.reset_text();
                        this.goto_state.sel = 0;
                        this.goto_state
                            .query
                            .input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.keys.capturing.take().is_some() {
                        this.keys.capturing_alias = false;
                        this.keys.captured_sequence.clear();
                        cx.notify();
                        return;
                    }
                    if this.overlays.is(Overlay::CommandPalette)
                        || this.overlays.is(Overlay::QuickCommands)
                        || this.overlays.is(Overlay::GoTo)
                        || this.overlays.is(Overlay::Search)
                        || this.overlays.is(Overlay::ContextMenu)
                        || matches!(this.overlays.current(), Some(Overlay::FolderViewMenu(_)))
                        || matches!(this.overlays.current(), Some(Overlay::ClosedTabHistory(_)))
                        || matches!(this.overlays.current(), Some(Overlay::TabSwitcher(_)))
                        || matches!(this.overlays.current(), Some(Overlay::TabOptions(_)))
                        || this.overlays.is(Overlay::DetailsColumns)
                        || this.overlays.is(Overlay::Rename)
                        || this.overlays.is(Overlay::NamePrompt)
                        || this.overlays.is(Overlay::ServerProperties)
                        || this.overlays.is(Overlay::Options)
                        || this.overlays.is(Overlay::AppMenu)
                        || this.confirm_clear.is_some()
                    {
                        this.close_overlays();
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                        return;
                    }
                    // Escape clears an active listing filter before anything
                    // else it could dismiss. When the filter box itself has
                    // focus, `clean_on_escape` handles this without reaching
                    // here; this covers the type-to-filter flow where the
                    // listing keeps focus while a query is active.
                    let a = this.active;
                    if let Some(p) = this.panels.get_mut(&a) {
                        if !p.listing.file_query.is_empty() {
                            p.listing.file_query.clear();
                            let input = p.listing.file_filter.clone();
                            input.update(cx, |state, cx| state.set_value("", window, cx));
                            cx.notify();
                            return;
                        }
                    }
                    if let Some(p) = this.panels.get_mut(&a) {
                        if p.preview.take().is_some() {
                            cx.notify();
                            return;
                        }
                        if p.show_menu {
                            p.show_menu = false;
                            window.focus(&this.chrome.focus_handle, cx);
                            cx.notify();
                            return;
                        }
                        if p.listing.show_filter {
                            p.listing.show_filter = false;
                            cx.notify();
                            return;
                        }
                    }
                    if this.cancel_pending_cut(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    return;
                }
                if let Some(action) = this.keys.capturing {
                    if key == "enter" && !this.keys.captured_sequence.is_empty() {
                        let sequence = this.keys.captured_sequence.clone();
                        this.finish_shortcut_capture(action, &sequence, cx);
                    } else if is_modifier_only_key(key) {
                        this.chrome.status_message = Some(
                            "Hold modifiers and press a regular key to record a shortcut".into(),
                        );
                        cx.notify();
                    } else {
                        this.keys.captured_sequence.push(Drift::event_name(e));
                        if this.keys.captured_sequence.len() >= 3 {
                            let sequence = this.keys.captured_sequence.clone();
                            this.finish_shortcut_capture(action, &sequence, cx);
                        } else {
                            let prefix = this.keys.captured_sequence.join(", ");
                            this.chrome.status_message = Some(format!(
                                "Shortcut prefix {prefix}; press another key or Enter to save"
                            ));
                            cx.notify();
                        }
                    }
                    return;
                }
                if key == "f10" && !e.keystroke.modifiers.modified() {
                    this.overlays
                        .set(Overlay::AppMenu, !this.overlays.is(Overlay::AppMenu));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let mut typing = this
                    .sidebar
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                    || this
                        .pickers
                        .palette
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .goto_state
                        .query
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .search
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .context
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .pickers
                        .tab_switcher
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .rename
                        .find
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .rename
                        .replace
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .rename
                        .name
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .session
                        .layout_save_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .session
                        .layout_load_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .terminal_program
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .shell_action_name
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .shell_action_program
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .shell_action_args
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window);
                if !typing {
                    for p in this.panels.values() {
                        if p.listing
                            .file_filter
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                        {
                            typing = true;
                            break;
                        }
                    }
                }
                let active = this.active;
                if typing {
                    this.clear_filter_typing();
                    if let Some(panel_id) = this.overlays.tab_switcher().filter(|panel_id| {
                        this.pickers
                            .tab_switcher
                            .input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                            && *panel_id == this.active
                    }) {
                        if key == "up" || key == "down" {
                            let len = this.tab_switcher_matches(panel_id).len();
                            if len > 0 {
                                if key == "up" {
                                    this.pickers.tab_switcher_sel =
                                        this.pickers.tab_switcher_sel.saturating_sub(1);
                                } else {
                                    this.pickers.tab_switcher_sel = (this.pickers.tab_switcher_sel
                                        + 1)
                                    .min(len.saturating_sub(1));
                                }
                                this.pickers
                                    .tab_switcher_scroll
                                    .scroll_to_item(this.pickers.tab_switcher_sel);
                            }
                            cx.notify();
                            return;
                        }
                    }
                    if this.overlays.is(Overlay::GoTo)
                        && this
                            .goto_state
                            .query
                            .input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                        && (key == "up" || key == "down")
                    {
                        let len = this.goto_completions().len();
                        if !this.goto_state.selection_active && len > 0 {
                            this.goto_state.sel = if key == "up" { len - 1 } else { 0 };
                        } else if key == "up" {
                            this.goto_state.sel = this.goto_state.sel.saturating_sub(1);
                        } else if len > 0 {
                            this.goto_state.sel = (this.goto_state.sel + 1).min(len - 1);
                        }
                        this.goto_state.scroll.scroll_to_item(this.goto_state.sel);
                        this.goto_state.selection_active = len > 0;
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.overlays.is(Overlay::Search)
                        && this
                            .search
                            .input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                        && (key == "up" || key == "down")
                    {
                        let results = this.current_search_results().cloned();
                        let hits = results
                            .as_ref()
                            .map(|results| results.rows.as_slice())
                            .unwrap_or_default();
                        let mut changed_page = false;
                        if key == "up" {
                            if this.search_sel > 0 {
                                this.search_sel -= 1;
                            } else if let Some(results) = results.as_ref().filter(|r| r.offset > 0)
                            {
                                this.search_offset = results.offset.saturating_sub(60);
                                this.search_sel = 59;
                                this.search_selected_path = None;
                                changed_page = true;
                            }
                        } else if this.search_sel + 1 < hits.len() {
                            this.search_sel += 1;
                        } else if let Some(results) =
                            results.as_ref().filter(|r| r.matches_truncated)
                        {
                            this.search_offset = results.offset.saturating_add(60);
                            this.search_sel = 0;
                            this.search_selected_path = None;
                            changed_page = true;
                        }
                        if !changed_page {
                            this.search_selected_path =
                                hits.get(this.search_sel).map(|hit| hit.path.clone());
                        }
                        this.search_scroll_target = Some(this.search_sel);
                        cx.notify();
                        return;
                    }
                    if key == "enter" {
                        if let Some(panel_id) = this.overlays.tab_switcher().filter(|panel_id| {
                            this.pickers
                                .tab_switcher
                                .input
                                .read(cx)
                                .focus_handle(cx)
                                .is_focused(window)
                                && *panel_id == this.active
                        }) {
                            let matching_tabs = this.tab_switcher_matches(panel_id);
                            if let Some((result_panel, tab_index)) =
                                matching_tabs.get(this.pickers.tab_switcher_sel).copied()
                            {
                                this.overlays
                                    .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
                                this.active = result_panel;
                                this.panel_activate_tab(result_panel, tab_index, window, cx);
                                window.focus(&this.chrome.focus_handle, cx);
                            }
                            return;
                        }
                        if this.overlays.is(Overlay::NamePrompt) {
                            this.submit_name_prompt(window, cx);
                            let focus = this.rename.prompt.as_ref().map_or_else(
                                || this.chrome.focus_handle.clone(),
                                |_| this.rename.name.input.read(cx).focus_handle(cx),
                            );
                            window.focus(&focus, cx);
                            return;
                        }
                        if this.overlays.is(Overlay::CommandPalette) {
                            let items = this.palette_items();
                            if let Some((aid, _)) = items.get(this.pickers.palette_sel).cloned() {
                                this.close_overlay_if(Overlay::CommandPalette);
                                this.run_palette_item(&aid, window, cx);
                                this.focus_after_palette(window, cx);
                            }
                            return;
                        }
                        if this.overlays.is(Overlay::GoTo) {
                            this.goto_confirm(e.keystroke.modifiers.control, window, cx);
                            return;
                        }
                        if this.overlays.is(Overlay::Search) {
                            let selected_path = this
                                .current_search_results()
                                .map(|results| results.rows.clone())
                                .unwrap_or_default();
                            let selected_path = selected_path
                                .get(this.search_sel.min(selected_path.len().saturating_sub(1)))
                                .map(|hit| (hit.path.clone(), hit.is_folder));
                            if let Some((path, is_folder)) = selected_path {
                                this.close_search_overlay();
                                this.panel_reveal_search_result(active, &path, is_folder, cx);
                                window.focus(&this.chrome.focus_handle, cx);
                            }
                            return;
                        }
                    }
                    if this.overlays.is(Overlay::CommandPalette)
                        && !e.keystroke.modifiers.modified()
                        && (key == "up" || key == "down")
                    {
                        let len = this.palette_items().len().max(1);
                        if key == "up" {
                            this.pickers.palette_sel = this.pickers.palette_sel.saturating_sub(1);
                        } else {
                            this.pickers.palette_sel = (this.pickers.palette_sel + 1).min(len - 1);
                        }
                        this.pickers
                            .palette_scroll
                            .scroll_to_item(this.pickers.palette_sel);
                        cx.notify();
                        return;
                    }
                    return;
                }
                // In "Type In Filter" mode typing feeds the filter without
                // focusing it, so Backspace mirrors typing: it trims the query
                // while the query has text and only walks to the parent folder
                // once the filter is empty. This branch is only reached when no
                // text field has focus, so the caret-editing path in the filter
                // box is unaffected.
                if key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && this.settings.character_key_action
                        == crate::config::CharacterKeyAction::TypeInFilter
                {
                    let active = this.active;
                    if let Some(panel) = this.panels.get_mut(&active) {
                        if !panel.listing.file_query.is_empty() {
                            panel.listing.file_query.pop();
                            panel.listing.filter_typing = !panel.listing.file_query.is_empty();
                            let value = panel.listing.file_query.clone();
                            let input = panel.listing.file_filter.clone();
                            input.update(cx, |state, cx| state.set_value(value, window, cx));
                            cx.notify();
                            return;
                        }
                    }
                }
                let plain_text = !e.keystroke.modifiers.control
                    && !e.keystroke.modifiers.alt
                    && !e.keystroke.modifiers.platform
                    && !e.keystroke.modifiers.function;
                let text_character = e
                    .keystroke
                    .key_char
                    .as_deref()
                    .filter(|value| !value.chars().any(char::is_control));
                // While a type-to-filter query is still being typed, Space is
                // a character in that query so names with spaces can be
                // matched. Once the user navigates the results or clicks,
                // Space previews.
                if key == "space"
                    && !e.keystroke.modifiers.modified()
                    && this.settings.character_key_action
                        == crate::config::CharacterKeyAction::TypeInFilter
                {
                    let active = this.active;
                    if let Some(panel) = this.panels.get_mut(&active) {
                        if panel.listing.filter_typing && !panel.listing.file_query.is_empty() {
                            panel.listing.file_query.push(' ');
                            let value = panel.listing.file_query.clone();
                            let input = panel.listing.file_filter.clone();
                            input.update(cx, |state, cx| state.set_value(value, window, cx));
                            cx.notify();
                            return;
                        }
                    }
                }
                if !(plain_text && text_character.is_some()) {
                    this.clear_filter_typing();
                }
                let stroke = Drift::event_name(e);
                let now = this.clock.now();
                let pending = this.keys.pending_key_sequence.take();
                let candidates = shortcut_sequence_candidates(
                    pending
                        .as_ref()
                        .map(|(prefix, started)| (prefix.as_str(), *started)),
                    &stroke,
                    now,
                );
                for candidate in candidates {
                    if this.has_key_sequence_prefix(&candidate) {
                        this.keys.pending_key_sequence = Some((candidate, now));
                        cx.notify();
                        return;
                    }
                    if let Some(action) = this.action_for_key(&candidate) {
                        this.run_action(action.id(), window, cx);
                        return;
                    }
                }
                let modifiers = e.keystroke.modifiers;
                let unmodified_text = !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                    && !modifiers.function;
                if unmodified_text {
                    if let Some(character) = e
                        .keystroke
                        .key_char
                        .as_deref()
                        .filter(|value| !value.chars().any(char::is_control))
                    {
                        match this.settings.character_key_action {
                            crate::config::CharacterKeyAction::TypeInFilter => {
                                // Type-to-filter appends to the query without
                                // moving focus into the filter box: filtering
                                // and navigation stay usable at the same time
                                // (arrows, Enter, shortcuts all keep working).
                                if let Some(panel) = this.panels.get_mut(&active) {
                                    let value =
                                        format!("{}{}", panel.listing.file_query, character);
                                    panel.listing.file_query = value.clone();
                                    panel.listing.filter_typing = true;
                                    let input = panel.listing.file_filter.clone();
                                    input
                                        .update(cx, |state, cx| state.set_value(value, window, cx));
                                    cx.notify();
                                }
                                return;
                            }
                            crate::config::CharacterKeyAction::SelectTypedItem => {
                                let now = this.clock.now();
                                if clock::type_select_expired(this.keys.type_select_started_at, now)
                                {
                                    this.keys.type_select_buffer.clear();
                                }
                                this.keys.type_select_buffer.push_str(character);
                                this.keys.type_select_started_at = Some(now);
                                let prefix = this.keys.type_select_buffer.to_lowercase();
                                let is_tree = this
                                    .panels
                                    .get(&active)
                                    .is_some_and(|panel| panel.view_options.view == ViewMode::Tree);
                                if is_tree {
                                    if let Some(path) = this
                                        .panel_tree_rows(active)
                                        .into_iter()
                                        .find(|(_, entry, _)| {
                                            entry.view.name.to_lowercase().starts_with(&prefix)
                                        })
                                        .map(|(path, _, _)| path)
                                    {
                                        this.panel_select_tree_path(
                                            active,
                                            &path,
                                            Modifiers::default(),
                                            cx,
                                        );
                                    }
                                } else if let Some(index) = this
                                    .panel_visible(active)
                                    .into_iter()
                                    .find(|(_, entry)| {
                                        entry.view.name.to_lowercase().starts_with(&prefix)
                                    })
                                    .map(|(index, _)| index)
                                {
                                    this.set_panel_selection(active, &[index], Some(index));
                                    if let Some(panel) = this.panels.get_mut(&active) {
                                        panel.preview = None;
                                    }
                                    cx.notify();
                                }
                                return;
                            }
                            _ => {}
                        }
                    }
                }
                if e.keystroke.modifiers.control && key == "a" {
                    this.panel_select_all(active, cx);
                    return;
                }
                let modifiers = e.keystroke.modifiers;
                match key {
                    "up" if !modifiers.modified() || modifiers.shift => {
                        let step = if this.panels[&active].view_options.view == ViewMode::Grid {
                            this.grid_scroll_geometry(active).0 as isize
                        } else {
                            1
                        };
                        this.panel_move_selection(active, -step, modifiers, cx);
                    }
                    "down" if !modifiers.modified() || modifiers.shift => {
                        let step = if this.panels[&active].view_options.view == ViewMode::Grid {
                            this.grid_scroll_geometry(active).0 as isize
                        } else {
                            1
                        };
                        this.panel_move_selection(active, step, modifiers, cx);
                    }
                    "left" | "right"
                        if !modifiers.modified()
                            && this.panels[&active].view_options.view == ViewMode::Columns =>
                    {
                        this.panel_move_columns_horizontally(
                            active,
                            if key == "left" { -1 } else { 1 },
                            cx,
                        );
                    }
                    "left" | "right"
                        if (!modifiers.modified() || modifiers.shift)
                            && this.panels[&active].view_options.view == ViewMode::Grid =>
                    {
                        this.panel_move_selection(
                            active,
                            if key == "left" { -1 } else { 1 },
                            modifiers,
                            cx,
                        );
                    }
                    "left" | "right"
                        if (!modifiers.modified() || modifiers.shift)
                            && this.panels[&active].view_options.view == ViewMode::List =>
                    {
                        this.panel_move_list_horizontally(
                            active,
                            if key == "left" { -1 } else { 1 },
                            modifiers,
                            cx,
                        );
                    }
                    // Details rows have no sideways neighbour, so Right
                    // steps into a highlighted folder.
                    "right"
                        if !modifiers.modified()
                            && this.panels[&active].view_options.view == ViewMode::Details
                            && this.highlighted_single_folder(active) =>
                    {
                        this.panel_open_selected(active, cx);
                    }
                    "home" | "end" if !modifiers.modified() || modifiers.shift => {
                        this.panel_move_selection(active, 0, modifiers, cx);
                        this.panel_move_selection(
                            active,
                            if key == "home" {
                                -1_000_000_000
                            } else {
                                1_000_000_000
                            },
                            modifiers,
                            cx,
                        );
                    }
                    "pageup" | "pagedown" if !modifiers.modified() || modifiers.shift => {
                        let panel = &this.panels[&active];
                        let step = if panel.view_options.view == ViewMode::Grid {
                            let (columns, height, gap) = this.grid_scroll_geometry(active);
                            columns
                                * (panel.content_height / (height + gap)).floor().max(1.0) as usize
                        } else {
                            (panel.content_height / this.panel_row_height(active))
                                .floor()
                                .max(1.0) as usize
                        };
                        this.panel_move_selection(
                            active,
                            if key == "pageup" {
                                -(step as isize)
                            } else {
                                step as isize
                            },
                            modifiers,
                            cx,
                        );
                    }
                    "enter" if !modifiers.modified() => {
                        this.panel_open_selected(active, cx);
                    }
                    _ => {}
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.breadcrumb_press.as_ref().is_some_and(|press| {
                    !press.opened
                        && (f32::from(event.position.x - press.origin.x).abs() > 6.0
                            || f32::from(event.position.y - press.origin.y).abs() > 6.0)
                }) {
                    this.breadcrumb_press = None;
                    this.breadcrumb_hold_task = None;
                }
                if let Some(id) = this.inspector_state.image_minimap_drag {
                    if event.dragging() {
                        this.move_image_from_minimap(id, event.position);
                        cx.notify();
                    } else {
                        this.inspector_state.image_minimap_drag = None;
                    }
                }
                if let Some(drag) = this.gestures.column_resize_drag.clone() {
                    if event.dragging() {
                        let delta = f32::from(event.position.x) - drag.start_x;
                        let width = (drag.start_width + delta).clamp(48.0, 900.0);
                        if let Some(panel) = this.panels.get_mut(&drag.panel_id) {
                            panel
                                .view_options
                                .details_column_widths
                                .insert(drag.column.clone(), width);
                            cx.notify();
                        }
                    } else {
                        this.panel_finish_detail_column_resize(cx);
                    }
                }
                if this.sidebar_state.resize.is_some() {
                    if event.dragging() {
                        if this.update_sidebar_resize(f32::from(event.position.x)) {
                            cx.notify();
                        }
                    } else if this.finish_sidebar_resize() {
                        cx.notify();
                    }
                }
                if let Some(drag) = this.gestures.split_drag.clone() {
                    if event.dragging() {
                        let position = if drag.dir == SplitDir::SideBySide {
                            f32::from(event.position.x)
                        } else {
                            f32::from(event.position.y)
                        };
                        let delta_ratio = (position - drag.start_position) / drag.extent;
                        let ratio = drag.start_ratio + delta_ratio;
                        let changed = match &drag.target {
                            SplitDragTarget::Panel(path) => {
                                this.tree
                                    .set_split_ratio_with_minimum(path, ratio, drag.extent)
                            }
                            SplitDragTarget::Inspector(id) => {
                                if let Some(panel) = this.panels.get_mut(id) {
                                    panel.preview_ratio =
                                        (drag.start_ratio - delta_ratio).clamp(0.15, 0.85);
                                    true
                                } else {
                                    false
                                }
                            }
                        };
                        if changed {
                            cx.notify();
                        }
                    } else {
                        this.gestures.split_drag = None;
                        this.save_layout();
                        this.sync_active_saved_layout_ratios();
                        cx.notify();
                    }
                }
                this.update_rectangle_selection(event, cx);
                this.update_right_drag(event, cx);
                this.settle_spring_target(cx);
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.finish_right_press(event, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.inspector_state.image_minimap_drag = None;
                    this.breadcrumb_hold_task = None;
                    if this.gestures.column_resize_drag.is_some() {
                        this.panel_finish_detail_column_resize(cx);
                    }
                    if this.finish_sidebar_resize() {
                        cx.notify();
                    }
                    if this.gestures.split_drag.take().is_some() {
                        this.save_layout();
                        this.sync_active_saved_layout_ratios();
                        cx.notify();
                    }
                    if this.gestures.selection_sweep.take().is_some() {
                        cx.notify();
                    }
                    if this.gestures.tree_selection_sweep.take().is_some() {
                        cx.notify();
                    }
                    if let Some(rectangle) = this.gestures.rectangle_selection.take() {
                        if !rectangle.moved && !rectangle.additive {
                            if let Some(panel) = this.panels.get_mut(&rectangle.panel_id) {
                                panel.selection.clear();
                                panel.preview = None;
                            }
                        }
                        cx.notify();
                    }
                    this.gestures.selection_row_pressed = None;
                }),
            )
            .child(title_bar)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(sidebar_width))
                            .flex_shrink_0()
                            .bg(bg_sidebar(self.palette))
                            .py_2()
                            .gap_1()
                            .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                            .id("sidebar-scroll-area")
                            .children(side),
                    )
                    .child({
                        let main = div()
                            .id("main-workspace")
                            .test_support()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .mr(px(WORKSPACE_GUTTER))
                            .mb(px(WORKSPACE_GUTTER))
                            .bg(bg_ground(self.palette));
                        if self.overlays.is(Overlay::Options) {
                            main.relative()
                                .child(body)
                                .child(overlay.unwrap_or_else(|| div().into_any_element()))
                        } else if let Some(palette) = palette_popup {
                            main.relative().child(body).child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .when(palette_open, |element| {
                                        element
                                            .child(
                                                overlay::dismiss_layer("palette-dismiss-surface")
                                                    .test_support()
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.overlays
                                                                .close_if(Overlay::CommandPalette);
                                                            this.overlays
                                                                .close_if(Overlay::QuickCommands);
                                                            this.pickers.quick_commands_anchor =
                                                                None;
                                                            this.focus_after_palette(window, cx);
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.close_overlay_if(Overlay::CommandPalette);
                                                    this.close_overlay_if(Overlay::QuickCommands);
                                                    this.pickers.quick_commands_anchor = None;
                                                    this.focus_after_palette(window, cx);
                                                    cx.notify();
                                                }),
                                            )
                                            .on_mouse_down(
                                                MouseButton::Middle,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.close_overlay_if(Overlay::CommandPalette);
                                                    this.close_overlay_if(Overlay::QuickCommands);
                                                    this.pickers.quick_commands_anchor = None;
                                                    this.focus_after_palette(window, cx);
                                                    cx.notify();
                                                }),
                                            )
                                    })
                                    .child(
                                        div()
                                            .absolute()
                                            .top(px(16.0))
                                            .left_0()
                                            .right_0()
                                            .flex()
                                            .justify_center()
                                            .child(
                                                overlay::popup_surface("palette-popup")
                                                    .test_support()
                                                    .w_full()
                                                    .max_w(px(640.0))
                                                    .child(palette),
                                            ),
                                    ),
                            )
                        } else if let Some(quick_commands) = quick_commands_popup {
                            // Quick Commands uses workspace-local coordinates, so keep it out
                            // of the palette's centered, width-limited wrapper.
                            main.relative().child(body).child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .when(self.overlays.is(Overlay::QuickCommands), |element| {
                                        element.child(
                                            overlay::dismiss_layer(
                                                "quick-commands-dismiss-surface",
                                            )
                                            .test_support()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.close_overlay_if(Overlay::QuickCommands);
                                                this.pickers.quick_commands_anchor = None;
                                                window.focus(&this.chrome.focus_handle, cx);
                                                cx.notify();
                                            }))
                                            .on_mouse_up(
                                                MouseButton::Right,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.close_overlay_if(Overlay::QuickCommands);
                                                    this.pickers.quick_commands_anchor = None;
                                                    window.focus(&this.chrome.focus_handle, cx);
                                                    cx.notify();
                                                }),
                                            )
                                            .on_mouse_down(
                                                MouseButton::Middle,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.close_overlay_if(Overlay::QuickCommands);
                                                    this.pickers.quick_commands_anchor = None;
                                                    window.focus(&this.chrome.focus_handle, cx);
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    })
                                    .child(quick_commands),
                            )
                        } else {
                            // Overlays are modal dialogs over the workspace.
                            main.relative()
                                .child(body)
                                .when_some(overlay, |el, overlay| el.child(overlay))
                        }
                    })
                    // After the workspace, so the half of the strip over the
                    // workspace's left edge is on top and takes the pointer.
                    .when_some(sidebar_resize_handle, |element, handle| {
                        element.child(handle)
                    }),
            )
            .when_some(app_menu_click_catcher, |element, catcher| {
                element.child(catcher)
            })
            .when_some(app_menu, |element, menu| element.child(menu))
            .child(self.tab_drag_layer(cx))
            .when_some(context_menu_overlay, |element, menu| element.child(menu))
            .when_some(drop_menu_overlay, |element, menu| element.child(menu))
            .when_some(right_drag_ghost, |element, ghost| element.child(ghost))
            .when_some(goto_popup, |element, popup| element.child(popup))
            .when_some(layout_save_popup, |element, popup| element.child(popup))
            .when_some(clear_confirmation, |element, popup| element.child(popup))
            .when_some(server_dialog, |element, popup| element.child(popup))
            .when_some(server_properties, |element, popup| element.child(popup))
            .when_some(server_remove, |element, popup| element.child(popup))
            .when_some(server_menu, |element, popup| element.child(popup))
            .when_some(operation_pill, |element, pill| element.child(pill))
            .when_some(operation_list, |element, list| element.child(list))
            .when_some(operation_result, |element, popup| element.child(popup))
            .when_some(delete_confirm, |element, popup| element.child(popup))
            .when_some(setup_dialog, |element, popup| element.child(popup))
            .when_some(self.sidebar_group_popup(window, cx), |el, popup| {
                el.child(popup)
            })
            .when_some(self.sidebar_bookmark_popup(window, cx), |el, popup| {
                el.child(popup)
            })
            .when_some(self.bookmark_flight(), |el, flight| el.child(flight))
            .when(self.rename.inline.is_none(), |element| {
                element.child(self.chrome.tooltip_layer.clone())
            })
    }
}
