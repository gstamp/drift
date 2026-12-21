use super::*;
use crate::commands::keymap_actions;
use crate::commands::Command;

impl Drift {
    pub(super) fn options_strip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        width: f32,
        height: f32,
    ) -> AnyElement {
        let palette = self.palette;
        let dialog_width = (width - 48.0).clamp(200.0, 816.0);
        let dialog_height = (height - 48.0).clamp(160.0, 780.0);
        let round_corners = self.settings.round_corners;
        let inactive_panel_opacity = self.settings.inactive_panel_opacity;
        let scheme = self.settings.scheme.clone();
        let density = self.settings.density;
        let font_size = self.settings.font_size;
        let app_font_family = self.settings.app_font_family.clone();
        let animations_enabled = self.settings.animations_enabled;
        let tooltips_enabled = self.settings.tooltips_enabled;
        let highlight_recents = self.settings.highlight_recents;
        let sort_recents_on_top = self.settings.sort_recents_on_top;
        let character_key_action = self.settings.character_key_action;
        let recent_storage = self.settings.recent_storage();
        let calculate_ssd_folder_sizes = self.settings.calculate_ssd_folder_sizes;
        let calculate_hdd_folder_sizes = self.settings.calculate_hdd_folder_sizes;
        let calculate_network_folder_sizes = self.settings.calculate_network_folder_sizes;
        let asset_cache_mb = self.settings.asset_cache_mb.clamp(16, 256);
        let thumbnail_scale = self.settings.thumbnail_scale;
        let load_thumbnails_local_disks = self.settings.load_thumbnails_local_disks;
        let load_thumbnails_removable = self.settings.load_thumbnails_removable;
        let load_thumbnails_network = self.settings.load_thumbnails_network;
        let inspector_text_font = self.settings.inspector_text_font.clone();
        let inspector_code_font = self.settings.inspector_code_font.clone();
        let grid_size = self.panels.get(&self.active).map_or_else(
            || "medium".to_string(),
            |panel| panel.view_options.grid_size.clone(),
        );
        let hidden = self.settings.show_hidden;
        let show_system_files = self.settings.show_system_files;
        let show_git_status = self.settings.show_git_status;
        let show_file_extensions = self.settings.show_file_extensions;
        let alternating_row_colors = self.settings.alternating_row_colors;
        let show_selection_boxes = self.settings.show_selection_boxes;
        let single_click_to_open = self.settings.single_click_to_open;
        let act_on_press = self.settings.act_on_press;
        let double_click_to_parent = self.settings.double_click_to_parent;
        let open_archives_in_drift = self.settings.open_archives_in_drift;
        let reverse_scroll_direction = self.settings.reverse_scroll_direction;
        let scroll_beyond_last_item = self.settings.scroll_beyond_last_item;
        let show_path_breadcrumbs = self.settings.show_path_breadcrumbs;
        let compact_paths = self.settings.compact_paths;
        let terminal_profile = self.settings.terminal_profile;
        let custom_terminal = self.settings.terminal_profile == config::TerminalProfile::Custom;
        let terminal_profiles = [
            (config::TerminalProfile::WindowsTerminal, "Windows Terminal"),
            (config::TerminalProfile::PowerShell, "PowerShell"),
            (config::TerminalProfile::Cmd, "Command Prompt"),
            (config::TerminalProfile::Custom, "Custom program"),
        ];
        let mut terminal_profile_rows = Vec::new();
        for (profile, label) in terminal_profiles {
            let selected = terminal_profile == profile;
            terminal_profile_rows.push(
                div()
                    .id(SharedString::from(format!(
                        "terminal-profile-{}",
                        profile.key()
                    )))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if selected {
                        accent(palette)
                    } else {
                        border_c(palette)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.terminal_profile = profile;
                        this.save_settings();
                        cx.notify();
                    }))
                    .child(label.to_string())
                    .into_any_element(),
            );
        }

        let new_tab_show = self.settings.new_tab_show;
        let new_tab_targets = [
            (config::NewTabShow::Root, "Root"),
            (config::NewTabShow::Home, "Home"),
            (config::NewTabShow::Current, "Current"),
        ]
        .into_iter()
        .map(|(mode, label)| {
            let selected = new_tab_show == mode;
            div()
                .id(SharedString::from(format!("opt-new-tab-{}", mode.key())))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if selected {
                    accent(palette)
                } else {
                    border_c(palette)
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.new_tab_show = mode;
                    this.save_settings();
                    cx.notify();
                }))
                .child(label.to_string())
                .into_any_element()
        })
        .collect::<Vec<_>>();

        let startup_mode = self.settings.startup_mode;
        let startup_folder = self.settings.startup_folder.clone();
        let startup_layout = self.settings.startup_layout.clone();
        let has_saved_layouts = !self.settings.saved_layouts.is_empty();
        let startup_targets = [
            (config::StartupMode::LastSession, "Last session"),
            (config::StartupMode::Folder, "Folder"),
            (config::StartupMode::SavedLayout, "Saved layout"),
        ]
        .into_iter()
        .map(|(mode, label)| {
            let selected = startup_mode == mode;
            div()
                .id(SharedString::from(format!("opt-startup-{}", mode.key())))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if selected {
                    accent(palette)
                } else {
                    border_c(palette)
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.startup_mode = mode;
                    this.save_settings();
                    cx.notify();
                }))
                .child(label.to_string())
                .into_any_element()
        })
        .collect::<Vec<_>>();
        let active_startup_folder = self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_ref())
            .map(|path| path.to_string_lossy().into_owned());
        let startup_folder_picker = if active_startup_folder.is_some() {
            div()
                .id("opt-startup-use-active-folder")
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border_c(palette))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(path) = this
                        .panels
                        .get(&this.active)
                        .and_then(|panel| panel.current_path.clone())
                    {
                        this.settings.startup_folder = path.to_string_lossy().into_owned();
                        this.save_settings();
                    }
                    cx.notify();
                }))
                .child("Use active folder")
                .into_any_element()
        } else {
            div()
                .text_color(text_faint(palette))
                .child("Open a folder first to choose its path")
                .into_any_element()
        };
        let startup_layout_names: Vec<String> = self
            .settings
            .saved_layouts
            .iter()
            .map(|layout| layout.name.clone())
            .collect();
        let startup_layout_rows = startup_layout_names
            .into_iter()
            .map(|name| {
                let selected = startup_layout == name;
                let saved_layout_name = name.clone();
                div()
                    .id(SharedString::from(format!("opt-startup-layout-{name}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if selected {
                        accent(palette)
                    } else {
                        border_c(palette)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.startup_mode = config::StartupMode::SavedLayout;
                        this.settings.startup_layout = saved_layout_name.clone();
                        this.save_settings();
                        cx.notify();
                    }))
                    .child(name)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let startup_layout_picker = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_2()
            .px_3()
            .pb_2()
            .text_sm()
            .children(startup_layout_rows);

        let hooks = [
            (
                shell_integration::Hook::WinE,
                "Use Drift for Win+E and File Explorer",
                self.settings.windows_shell.win_e,
            ),
            (
                shell_integration::Hook::OpenFolders,
                "Open folders in Drift instead of File Explorer",
                self.settings.windows_shell.open_folders,
            ),
            (
                shell_integration::Hook::ContextMenu,
                "Add 'Open in Drift' to folder right-click menus",
                self.settings.windows_shell.context_menu,
            ),
            (
                shell_integration::Hook::AddToPath,
                "Add Drift to PATH",
                self.settings.windows_shell.add_to_path,
            ),
        ];
        let hook_rows: Vec<_> = hooks
            .into_iter()
            .map(|(hook, label, enabled)| {
                div()
                    .id(SharedString::from(format!("shell-hook-{}", label)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(4.0))
                    .rounded_md()
                    .mx_1()
                    .text_sm()
                    .text_color(text_main(palette))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(palette)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_windows_hook(hook, !enabled, cx);
                    }))
                    .child(option_checkbox_el(enabled, palette))
                    .child(label.to_string())
                    .into_any_element()
            })
            .collect();

        // Server accounts, each with a sign-out button. Adding one opens the
        // same dialog as the sidebar.
        let server_rows: Vec<AnyElement> = self
            .servers
            .manager
            .accounts()
            .into_iter()
            .map(|account| {
                let device_id = account.device_id();
                let kind = match account.kind {
                    crate::webdav::accounts::AccountKind::Nextcloud => {
                        portable_devices::DeviceKind::Nextcloud
                    }
                    crate::webdav::accounts::AccountKind::Webdav => {
                        portable_devices::DeviceKind::WebDav
                    }
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(4.0))
                    .mx_1()
                    .rounded_md()
                    .hover(|style| style.bg(bg_hover(palette)))
                    .child(super::server_ui::server_icon(kind).small())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(text_main(palette))
                                    .child(account.display_name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(text_faint(palette))
                                    .child(format!(
                                        "{}  ·  {}",
                                        account.server_url, account.login_name
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "options-server-remove-{}",
                                account.id
                            )))
                            .test_support()
                            .px_2()
                            .py(px(2.0))
                            .rounded_md()
                            .text_xs()
                            .text_color(danger())
                            .cursor_pointer()
                            .hover(|style| style.bg(bg_hover(palette)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_remove_server(&device_id, cx);
                            }))
                            .child("Sign out"),
                    )
                    .into_any_element()
            })
            .collect();
        let no_servers = server_rows.is_empty();

        let mut shell_action_rows = Vec::new();
        for action in &self.settings.shell_actions {
            let action_id = action.id;
            let description = format!("{}  ·  {}", action.name, action.program);
            shell_action_rows.push(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(3.0))
                    .child(div().flex_1().truncate().child(description))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "remove-shell-action-{action_id}"
                            )))
                            .px_2()
                            .py(px(2.0))
                            .rounded_md()
                            .text_xs()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover(palette)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_shell_action(action_id, cx);
                            }))
                            .child("Remove"),
                    )
                    .into_any_element(),
            );
        }
        let keys: Vec<(Command, &str, String)> = keymap_actions()
            .iter()
            .map(|(id, label)| {
                (
                    *id,
                    *label,
                    self.keymap.get(*id).cloned().unwrap_or_default(),
                )
            })
            .collect();
        // Saved IDs that no command has. They are kept in settings.json and
        // are not applied, so the user can see why a binding does nothing.
        let unknown_keys: Vec<String> = self
            .keymap
            .unknown()
            .map(|(action, binding)| format!("{action} ({binding})"))
            .collect();
        let unknown_notice = (!unknown_keys.is_empty()).then(|| {
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(text_dim(palette))
                .child(format!(
                    "Not applied, unknown command IDs in settings.json: {}",
                    unknown_keys.join(", ")
                ))
                .into_any_element()
        });
        let mut keyrows: Vec<AnyElement> = Vec::new();
        for (aid, label, bind) in keys {
            let capturing = self.keys.capturing == Some(aid);
            let capturing_alias = capturing && self.keys.capturing_alias;
            let capture_prefix = self.keys.captured_sequence.join(", ");
            keyrows.push(
                div()
                    .id(SharedString::from(format!("key-{aid}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(4.0))
                    .rounded_md()
                    .mx_1()
                    .text_sm()
                    .text_color(text_main(palette))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(palette)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.keys.capturing = Some(aid);
                        this.keys.capturing_alias = false;
                        this.keys.captured_sequence.clear();
                        cx.notify();
                    }))
                    .child(div().flex_1().child(label.to_string()))
                    .child(
                        div()
                            .max_w(px(300.0))
                            .px_2()
                            .py(px(1.0))
                            .rounded_md()
                            .border_1()
                            .border_color(if capturing {
                                accent(palette)
                            } else {
                                border_c(palette)
                            })
                            .text_xs()
                            .text_color(text_dim(palette))
                            .truncate()
                            .child(if capturing && capture_prefix.is_empty() {
                                if capturing_alias {
                                    "press alias…".to_string()
                                } else {
                                    "press shortcut…".to_string()
                                }
                            } else if capturing {
                                format!("{capture_prefix}, …  Enter to save")
                            } else {
                                bind
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("key-alias-{aid}")))
                            .px_2()
                            .py(px(1.0))
                            .rounded_md()
                            .text_xs()
                            .text_color(text_faint(palette))
                            .cursor_pointer()
                            .hover(|style| {
                                style.bg(bg_hover(palette)).text_color(text_main(palette))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.keys.capturing = Some(aid);
                                this.keys.capturing_alias = true;
                                this.keys.captured_sequence.clear();
                                cx.notify();
                            }))
                            .child("Add alias"),
                    )
                    .into_any_element(),
            );
        }
        let advanced_dialog = overlay::popup_surface("options-scroll-area").test_support()
            .w(px(dialog_width))
            .h(px(dialog_height))
            .max_w(px((width - 24.0).max(120.0)))
            .max_h(px((height - 24.0).max(120.0)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
            .rounded_lg()
            .bg(bg_main(palette))
            .border_1()
            .border_color(border_c(palette))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(text_main(palette))
                    .child("Options")
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("options-quick-view")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .hover(|style| style.bg(bg_hover(palette)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_ui.advanced_open = false;
                                cx.notify();
                            }))
                            .child("Quick options"),
                    )
                    .child(
                        div()
                            .id("opts-close")
                    .when(true, |el| self.control_tip(el, "Close Options", ""))
                            .text_color(text_faint(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_overlay_if(Overlay::Options);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::X)),
                    ),
            )
            .child(options_section("Startup", palette))
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("New tabs open in"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .children(new_tab_targets),
            )
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("Load on startup"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .children(startup_targets),
            )
            .when(startup_mode == config::StartupMode::Folder, |el| {
                el.child(
                    div()
                        .px_3()
                        .pb_1()
                        .text_xs()
                        .text_color(text_dim(palette))
                        .truncate()
                        .child(if startup_folder.trim().is_empty() {
                            "No startup folder selected".to_string()
                        } else {
                            startup_folder.clone()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .pb_2()
                        .text_sm()
                        .child(startup_folder_picker),
                )
            })
            .when(startup_mode == config::StartupMode::SavedLayout, |el| {
                el.child(if has_saved_layouts {
                    startup_layout_picker
                } else {
                    div()
                        .px_3()
                        .pb_2()
                        .text_sm()
                        .text_color(text_faint(palette))
                        .child("Save a named layout first")
                })
            })
            .child(options_section("Appearance", palette))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .children(
                        [
                            ("system", "System"),
                            ("tidewater", "Tidewater"),
                            ("tidewater-dark", "Tidewater Dark"),
                            ("sirius", "Sirius"),
                            ("altair", "Altair"),
                        ]
                        .into_iter()
                        .map(|(key, label)| {
                            div()
                                .id(SharedString::from(format!("opt-{key}")))
                                .px_3()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(if scheme == key { accent(palette) } else { border_c(palette) })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.scheme = key.into();
                                    this.apply_settings(cx);
                                }))
                                .child(label)
                        }),
                    )
                    .child(
                        div()
                            .id("opt-hidden")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.show_hidden = !this.settings.show_hidden;
                                this.apply_settings(cx);
                                this.reset_search_index();
                            }))
                            .child(option_checkbox_el(hidden, palette))
                            .child("Hidden files"),
                    )
                    .child(
                        div()
                            .id("opt-system-files")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.show_system_files =
                                    !this.settings.show_system_files;
                                this.apply_settings(cx);
                                this.reset_search_index();
                            }))
                            .child(option_checkbox_el(show_system_files, palette))
                            .child("System files"),
                    )
                    .child(
                        div()
                            .id("opt-file-extensions")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.show_file_extensions =
                                    !this.settings.show_file_extensions;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(show_file_extensions, palette))
                            .child("Show File Extension"),
                    )
                    .child(
                        div()
                            .id("opt-alternating-row-colors")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.alternating_row_colors =
                                    !this.settings.alternating_row_colors;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(alternating_row_colors, palette))
                            .child("Alternating Row Colors"),
                    ),
            )
            .child(options_section("Interaction", palette))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(
                        div()
                            .id("opt-selection-boxes")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.show_selection_boxes =
                                    !this.settings.show_selection_boxes;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(show_selection_boxes, palette))
                            .child("Show Selection Boxes"),
                    )
                    .child(
                        div()
                            .id("opt-single-click-to-open")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.single_click_to_open =
                                    !this.settings.single_click_to_open;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(single_click_to_open, palette))
                            .child("Single-click to open"),
                    )
                    .child(
                        div()
                            .id("opt-double-click-to-parent")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.double_click_to_parent =
                                    !this.settings.double_click_to_parent;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(double_click_to_parent, palette))
                            .child("Double-click background to go to parent"),
                    )
                    .child(
                        div()
                            .id("opt-open-archives-in-drift")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.open_archives_in_drift =
                                    !this.settings.open_archives_in_drift;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(open_archives_in_drift, palette))
                            .child("Open zip archives in Drift"),
                    )
                    .child(
                        div()
                            .id("opt-act-on-press")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.act_on_press = !this.settings.act_on_press;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(act_on_press, palette))
                            .child("Act On Press"),
                    )
                    .child(
                        div()
                            .id("opt-reverse-scroll-direction")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.reverse_scroll_direction =
                                    !this.settings.reverse_scroll_direction;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(reverse_scroll_direction, palette))
                            .child("Reverse Scroll Direction"),
                    )
                    .child(
                        div()
                            .id("opt-scroll-beyond-last-item")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.scroll_beyond_last_item =
                                    !this.settings.scroll_beyond_last_item;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(scroll_beyond_last_item, palette))
                            .child("Scroll Beyond Last Item"),
                    )
                    .child(
                        div()
                            .id("opt-show-path-breadcrumbs")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.show_path_breadcrumbs =
                                    !this.settings.show_path_breadcrumbs;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(show_path_breadcrumbs, palette))
                            .child("Display Path Breadcrumbs"),
                    )
                    .child(
                        div()
                            .id("opt-compact-paths")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.compact_paths = !this.settings.compact_paths;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(compact_paths, palette))
                            .child("Compact Paths"),
                    ),
            )
            .child(options_section("Layout and typography", palette))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Spacing:"))
                    .children([config::Density::Compact, config::Density::Comfortable, config::Density::Spacious].into_iter().map(|d| {
                        div()
                            .id(SharedString::from(format!("opt-den-{}", d.key())))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if density == d { accent(palette) } else { border_c(palette) })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.density = d;
                                this.apply_settings(cx);
                            }))
                            .child(d.key())
                            .into_any_element()
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Load thumbnails:"))
                    .child(
                        div()
                            .id("opt-thumbnails-local-disks")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.load_thumbnails_local_disks =
                                    !this.settings.load_thumbnails_local_disks;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(load_thumbnails_local_disks, palette))
                            .child("Local Disks"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("App font:"))
                    .children(["system", "Segoe UI", "Arial", "Consolas"].into_iter().map(
                        |family| {
                            let selected = app_font_family == family;
                            let id = format!(
                                "opt-app-font-{}",
                                family.to_lowercase().replace(' ', "-")
                            );
                            div()
                                .id(SharedString::from(id))
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(if selected { accent(palette) } else { border_c(palette) })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.app_font_family = family.to_string();
                                    this.save_settings();
                                    cx.notify();
                                }))
                                .child(if family == "system" { "System" } else { family })
                                .into_any_element()
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Inspector text font:"))
                    .children(["system", "Segoe UI", "Arial", "Consolas"].into_iter().map(
                        |family| {
                            let selected = inspector_text_font == family;
                            let id = format!(
                                "opt-inspector-text-{}",
                                family.to_lowercase().replace(' ', "-")
                            );
                            div()
                                .id(SharedString::from(id))
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(if selected { accent(palette) } else { border_c(palette) })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.inspector_text_font = family.to_string();
                                    this.save_settings();
                                    cx.notify();
                                }))
                                .child(if family == "system" {
                                    "System"
                                } else {
                                    family
                                })
                                .into_any_element()
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Inspector code font:"))
                    .children(["Consolas", "Cascadia Mono", "Courier New"] .into_iter().map(
                        |family| {
                            let selected = inspector_code_font == family;
                            let id = format!(
                                "opt-inspector-code-{}",
                                family.to_lowercase().replace(' ', "-")
                            );
                            div()
                                .id(SharedString::from(id))
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(if selected { accent(palette) } else { border_c(palette) })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.inspector_code_font = family.to_string();
                                    this.save_settings();
                                    cx.notify();
                                }))
                                .child(family)
                                .into_any_element()
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Text size:"))
                    .children([config::FontSize::Small, config::FontSize::Normal, config::FontSize::Large].into_iter().map(|size| {
                        div()
                            .id(SharedString::from(format!("opt-font-{}", size.key())))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if font_size == size {
                                accent(palette)
                            } else {
                                border_c(palette)
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.font_size = size;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(match size {
                                config::FontSize::Small => "Small",
                                config::FontSize::Large => "Large",
                                config::FontSize::Normal => "Normal",
                            })
                            .into_any_element()
                    })),
            )
            .child(options_section("Recents and motion", palette))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(
                        div()
                            .id("opt-animations")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.animations_enabled =
                                    !this.settings.animations_enabled;
                                let enabled = this.settings.animations_enabled;
                                apply_motion_setting(cx, enabled);
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(animations_enabled, palette))
                            .child("Animations"),
                    )
                    .child(
                        div()
                            .id("opt-tooltips")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.tooltips_enabled = !this.settings.tooltips_enabled;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(tooltips_enabled, palette))
                            .child("Tooltips"),
                    )
                    .child(
                        div()
                            .id("opt-recents-storage")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child("Store Recents")
                            .children([
                                config::RecentStorage::Persistent,
                                config::RecentStorage::Session,
                                config::RecentStorage::Never,
                            ]
                            .into_iter()
                            .map(|storage| {
                                let selected = recent_storage == storage;
                                div()
                                    .id(SharedString::from(format!(
                                        "opt-recents-storage-{}",
                                        storage.key()
                                    )))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(if selected { accent(palette) } else { border_c(palette) })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_recent_storage(storage, cx);
                                    }))
                                    .child(storage.label())
                                    .into_any_element()
                            })),
                    )
                    .child(
                        div()
                            .id("opt-highlight-recents")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.highlight_recents = !this.settings.highlight_recents;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(option_checkbox_el(highlight_recents, palette))
                            .child("Highlight Recents"),
                    )
                    .when(highlight_recents, |row| {
                        row.child(
                            div()
                                .id("opt-sort-recents-on-top")
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.sort_recents_on_top =
                                        !this.settings.sort_recents_on_top;
                                    this.save_settings();
                                    cx.notify();
                                }))
                                .child(option_checkbox_el(sort_recents_on_top, palette))
                                .child("Sort Recents On Top"),
                        )
                    })
                    .child(character_key_action_control(character_key_action, cx))
            )
            .child(options_section("Folder size calculation", palette))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Folder sizes:"))
                    .child(
                        div()
                            .id("opt-ssd-folder-sizes")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.calculate_ssd_folder_sizes =
                                    !this.settings.calculate_ssd_folder_sizes;
                                this.apply_settings(cx);
                            }))
                            .child(option_checkbox_el(calculate_ssd_folder_sizes, palette))
                            .child("SSDs"),
                    )
                    .child(
                        div()
                            .id("opt-hdd-folder-sizes")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.calculate_hdd_folder_sizes =
                                    !this.settings.calculate_hdd_folder_sizes;
                                this.apply_settings(cx);
                            }))
                            .child(option_checkbox_el(calculate_hdd_folder_sizes, palette))
                            .child("HDDs"),
                    )
                    .child(
                        div()
                            .id("opt-network-folder-sizes")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.calculate_network_folder_sizes =
                                    !this.settings.calculate_network_folder_sizes;
                                this.apply_settings(cx);
                            }))
                            .child(option_checkbox_el(calculate_network_folder_sizes, palette))
                            .child("Network Locations"),
                    ),
            )
            .child(options_section("Thumbnails and previews", palette))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Asset cache:"))
                    .children([16u32, 32, 64, 128, 256].into_iter().map(|size| {
                        div()
                            .id(SharedString::from(format!("opt-cache-{size}")))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if asset_cache_mb == size {
                                accent(palette)
                            } else {
                                border_c(palette)
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.asset_cache_mb = size;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(format!("{size} MB"))
                            .into_any_element()
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Thumbnail scaling:"))
                    .children([config::ThumbnailScale::Fit, config::ThumbnailScale::Fill].into_iter().map(|mode| {
                        let selected = thumbnail_scale == mode;
                        div()
                            .id(SharedString::from(format!("opt-thumbnail-{}", mode.key())))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if selected { accent(palette) } else { border_c(palette) })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.thumbnail_scale = mode;
                                this.save_settings();
                                cx.notify();
                            }))
                            .child(match mode {
                                config::ThumbnailScale::Fill => "Fill",
                                config::ThumbnailScale::Fit => "Fit",
                            })
                            .into_any_element()
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .text_sm()
                    .child(div().text_color(text_faint(palette)).child("Grid icon size:"))
                    .children(["small", "medium", "large"].into_iter().map(|size| {
                        let selected = grid_size == size;
                        div()
                            .id(SharedString::from(format!("opt-grid-{size}")))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if selected { accent(palette) } else { border_c(palette) })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let active = this.active;
                                this.panel_set_grid_size(active, size, cx);
                            }))
                            .child(match size {
                                "small" => "Small",
                                "large" => "Large",
                                _ => "Medium",
                            })
                            .into_any_element()
                    })),
            )
            .child(options_section("Servers", palette))
            .when(no_servers, |element| {
                element.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child("No servers yet. Nextcloud and WebDAV servers show under Cloud Storage."),
                )
            })
            .children(server_rows)
            .child(
                div().flex().flex_row().px_3().py_1().child(
                    div()
                        .id("options-server-add")
                        .test_support()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(accent(palette))
                        .text_xs()
                        .text_color(rgb(0xffffff))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_add_server(None, window, cx);
                        }))
                        .child("Add server…"),
                ),
            )
            .child(options_section("Windows integration", palette))
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("Terminal shell"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .children(terminal_profile_rows),
            )
            .when(custom_terminal, |el| {
                el.child(
                    div()
                        .mx_2()
                        .mb_2()
                        .rounded_md()
                        .border_1()
                        .border_color(border_c(palette))
                        .child(
                            Input::new(&self.terminal_program.input)
                                .small()
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true),
                        ),
                )
            })
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("Windows shell integrations · this user only"),
            )
            .children(hook_rows)
            .child(
                div()
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("The Win+E option also makes the File Explorer button open Drift."),
            )
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("Saved commands in the file menu"),
            )
            .child(
                div()
                    .mx_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border_c(palette))
                    .child(
                        Input::new(&self.shell_action_name.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true),
                    ),
            )
            .child(
                div()
                    .mx_2()
                    .mt_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border_c(palette))
                    .child(
                        Input::new(&self.shell_action_program.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true),
                    ),
            )
            .child(
                div()
                    .mx_2()
                    .mt_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border_c(palette))
                    .child(
                        Input::new(&self.shell_action_args.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .id("saved-command-add")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(accent(palette))
                            .text_xs()
                            .text_color(rgb(0xffffff))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_shell_action(window, cx);
                            }))
                            .child("Add command"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_faint(palette))
                            .child("Double-quote multi-word args; {paths} adds each selection."),
                    ),
            )
            .children(shell_action_rows)
            .child(options_section("Keyboard shortcuts", palette))
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("Click to replace a shortcut or add an alias. Press Enter to finish; up to three strokes."),
            )
            .children(unknown_notice)
            .children(keyrows)
            .into_any_element();

        let query = self.options.text().trim().to_lowercase();
        let mut option_rows = Vec::<AnyElement>::new();
        let add_option_row = |rows: &mut Vec<AnyElement>, label, description, control| {
            if option_matches_query(&query, label, description) {
                rows.push(option_setting_row(label, description, control, palette));
            }
        };
        macro_rules! toggle_option {
            ($id:literal, $label:literal, $description:literal, $enabled:expr, $action:expr) => {{
                let enabled = $enabled;
                let action = $action;
                let control = div()
                    .id($id)
                    .flex_shrink_0()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
                    .child(option_switch_el(enabled, palette))
                    .into_any_element();
                add_option_row(&mut option_rows, $label, $description, control);
            }};
        }

        let fonts = if self.settings_ui.selects.contains_key("quick-option-font") {
            Vec::new()
        } else {
            self.font_choices(cx)
        };
        let font_control = self.option_select(
            "quick-option-font",
            &app_font_family,
            fonts.clone(),
            window,
            cx,
            |this, value, cx| {
                this.settings.app_font_family = value.to_string();
                this.save_settings();
                cx.notify();
            },
        );
        add_option_row(
            &mut option_rows,
            "Font",
            "The system-installed font name applied to the entire interface.",
            font_control,
        );

        let font_size_value = match font_size {
            config::FontSize::Small => "8",
            config::FontSize::Large => "10",
            config::FontSize::Normal => "9",
        };
        let font_size_control = div()
            .id("quick-option-font-size")
            .test_support()
            .w(px(160.0))
            .h(px(32.0))
            .flex_shrink_0()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .rounded_md()
            .border_1()
            .border_color(border_c(palette))
            .text_sm()
            .child(
                div()
                    .id("quick-option-font-size-decrease")
                    .w(px(28.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(bg_hover(palette)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.font_size = match this.settings.font_size {
                            config::FontSize::Large => config::FontSize::Normal,
                            _ => config::FontSize::Small,
                        };
                        this.save_settings();
                        cx.notify();
                    }))
                    .child("−"),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .py_1()
                    .text_color(text_main(palette))
                    .child(font_size_value),
            )
            .child(
                div()
                    .id("quick-option-font-size-increase")
                    .w(px(28.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(bg_hover(palette)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.font_size = match this.settings.font_size {
                            config::FontSize::Small => config::FontSize::Normal,
                            _ => config::FontSize::Large,
                        };
                        this.save_settings();
                        cx.notify();
                    }))
                    .child("+"),
            )
            .into_any_element();
        add_option_row(
            &mut option_rows,
            "Font Size",
            "Determines the scale of the whole interface.",
            font_size_control,
        );

        let inspector_font_control = self.option_select(
            "quick-option-inspector-font",
            &inspector_text_font,
            fonts.clone(),
            window,
            cx,
            |this, value, cx| {
                this.settings.inspector_text_font = value.to_string();
                this.save_settings();
                cx.notify();
            },
        );
        add_option_row(
            &mut option_rows,
            "Inspector Font",
            "The system-installed font used when previewing text contents.",
            inspector_font_control,
        );

        let code_font_control = self.option_select(
            "quick-option-inspector-code-font",
            &inspector_code_font,
            fonts,
            window,
            cx,
            |this, value, cx| {
                this.settings.inspector_code_font = value.to_string();
                this.save_settings();
                cx.notify();
            },
        );
        add_option_row(
            &mut option_rows,
            "Inspector Code Font",
            "The font used for code previews in the inspector.",
            code_font_control,
        );

        let density_value = option_controls::density_value(density);
        if self.settings_ui.spacing_setting_value != density_value {
            self.settings_ui.spacing_setting_value = density_value;
            self.settings_ui
                .spacing_slider
                .update(cx, |state, cx| state.set_value(density_value, window, cx));
        }
        let density_control = div()
            .id("quick-option-spacing")
            .test_support()
            .w(px(160.0))
            .h(px(28.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px(px(7.0))
            .child(
                gpui_kit::component::slider::Slider::new(&self.settings_ui.spacing_slider)
                    .bg(accent(palette))
                    .text_color(accent(palette)),
            )
            .into_any_element();
        add_option_row(
            &mut option_rows,
            "Spacing",
            "Sets the spacing between items in file lists and Quick Access.",
            density_control,
        );

        toggle_option!(
            "quick-option-animations",
            "Animations",
            "Applies animations to new popups, scrolling, text cursors and other transitions.",
            animations_enabled,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.animations_enabled = !this.settings.animations_enabled;
                apply_motion_setting(cx, this.settings.animations_enabled);
                this.save_settings();
                cx.notify();
            }
        );

        let scheme_control = self.option_select(
            "quick-option-color-scheme",
            &scheme,
            option_controls::choices(&[
                ("system", "System (Tidewater light/dark)"),
                ("tidewater", "Tidewater"),
                ("tidewater-dark", "Tidewater Dark"),
                ("sirius", "Sirius"),
                ("altair", "Altair"),
            ]),
            window,
            cx,
            |this, value, cx| {
                this.settings.scheme = value.to_string();
                this.apply_settings(cx);
            },
        );
        add_option_row(
            &mut option_rows,
            "Color Scheme",
            "Tidewater, Sirius or Altair. System follows the Windows light/dark preference with Tidewater.",
            scheme_control,
        );

        let round_control = div()
            .id("quick-option-round-corners")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings.round_corners = !this.settings.round_corners;
                apply_window_round_corners(window, this.settings.round_corners);
                this.save_settings();
                cx.notify();
            }))
            .child(option_checkbox_el(round_corners, palette))
            .into_any_element();
        add_option_row(
            &mut option_rows,
            "Round Corners",
            "Use rounded native window corners where Windows supports them.",
            round_control,
        );

        let opacity_value = (inactive_panel_opacity.clamp(0.25, 1.0) * 100.0).round() as u32;
        let mut opacity_choices = vec![25, 40, 55, 70, 85, 100, opacity_value];
        opacity_choices.sort_unstable();
        opacity_choices.dedup();
        let opacity_control = self.option_select(
            "quick-option-inactive-opacity",
            &opacity_value.to_string(),
            opacity_choices
                .into_iter()
                .map(|value| (value.to_string(), format!("{value}%")))
                .collect(),
            window,
            cx,
            |this, value, cx| {
                if let Ok(value) = value.parse::<f32>() {
                    this.settings.inactive_panel_opacity = value / 100.0;
                    this.save_settings();
                    cx.notify();
                }
            },
        );
        add_option_row(
            &mut option_rows,
            "Inactive Panel Contents Opacity",
            "Choose the content opacity of inactive panels.",
            opacity_control,
        );

        toggle_option!(
            "quick-option-alternating-rows",
            "Alternating Row Colors",
            "Applies alternating row colors to make adjacent rows easier to distinguish.",
            alternating_row_colors,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.alternating_row_colors = !this.settings.alternating_row_colors;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-file-extensions",
            "Show File Extension",
            "Toggles the visibility of file extensions.",
            show_file_extensions,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.show_file_extensions = !this.settings.show_file_extensions;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-git-status",
            "Show Git status",
            "Shows the current branch and change markers for files in open panels.",
            show_git_status,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.show_git_status = !this.settings.show_git_status;
                if this.settings.show_git_status {
                    this.request_git_statuses(true);
                } else {
                    this.git.snapshots.clear();
                    this.git.latest_requests.clear();
                }
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-compact-paths",
            "Display Compact Paths",
            "Trims paths from the first recognized folder.",
            compact_paths,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.compact_paths = !this.settings.compact_paths;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-path-breadcrumbs",
            "Display Path Breadcrumbs",
            "Shows previously visited subfolders in the address bar.",
            show_path_breadcrumbs,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.show_path_breadcrumbs = !this.settings.show_path_breadcrumbs;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-hidden-files",
            "Show Hidden Files",
            "Toggles the visibility of hidden and dot files.",
            hidden,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.show_hidden = !this.settings.show_hidden;
                this.apply_settings(cx);
                this.reset_search_index();
            }
        );
        toggle_option!(
            "quick-option-system-files",
            "Show System Files",
            "Toggles the visibility of Windows system files.",
            show_system_files,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.show_system_files = !this.settings.show_system_files;
                this.apply_settings(cx);
                this.reset_search_index();
            }
        );
        toggle_option!(
            "quick-option-selection-boxes",
            "Show Selection Boxes",
            "Shows a selection checkbox beside each file and folder.",
            show_selection_boxes,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.show_selection_boxes = !this.settings.show_selection_boxes;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-single-click",
            "Single-click to Open",
            "Opens files and folders with one click.",
            single_click_to_open,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.single_click_to_open = !this.settings.single_click_to_open;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-breadcrumbs",
            "Double-click Background to Go to Parent",
            "Navigates to the parent folder when empty space is double-clicked.",
            double_click_to_parent,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.double_click_to_parent = !this.settings.double_click_to_parent;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-open-archives",
            "Open Zip Archives in Drift",
            "Browses zip files as read-only folders instead of opening them with Windows.",
            open_archives_in_drift,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.open_archives_in_drift = !this.settings.open_archives_in_drift;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-act-on-press",
            "Act On Press",
            "Runs file-list actions when the mouse button is pressed.",
            act_on_press,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.act_on_press = !this.settings.act_on_press;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-reverse-scroll",
            "Reverse Scroll Direction",
            "Reverses mouse-wheel scrolling in Drift scroll areas.",
            reverse_scroll_direction,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.reverse_scroll_direction = !this.settings.reverse_scroll_direction;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-scroll-beyond",
            "Scroll Beyond Last Item",
            "Allows vertical scrolling beyond the last row in a listing.",
            scroll_beyond_last_item,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.scroll_beyond_last_item = !this.settings.scroll_beyond_last_item;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-tooltips",
            "Tooltips",
            "Shows descriptive tooltips when hovering over controls.",
            tooltips_enabled,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.tooltips_enabled = !this.settings.tooltips_enabled;
                this.save_settings();
                cx.notify();
            }
        );
        let recent_storage_control = self.option_select(
            "quick-option-recents-storage",
            recent_storage.key(),
            option_controls::choices(&[
                ("persistent", "Persistent"),
                ("session", "Session"),
                ("never", "Never"),
            ]),
            window,
            cx,
            |this, value, cx| {
                this.set_recent_storage(
                    match value {
                        "session" => config::RecentStorage::Session,
                        "never" => config::RecentStorage::Never,
                        _ => config::RecentStorage::Persistent,
                    },
                    cx,
                );
            },
        );
        add_option_row(
            &mut option_rows,
            "Store Recents",
            "Determines how recently accessed files are stored.",
            recent_storage_control,
        );
        toggle_option!(
            "quick-option-highlight-recents",
            "Highlight Recents",
            "Marks recently opened files and folders in the listing.",
            highlight_recents,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.highlight_recents = !this.settings.highlight_recents;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-sort-recents",
            "Sort Recents On Top",
            "Places recently accessed files and folders before other entries.",
            sort_recents_on_top,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.sort_recents_on_top = !this.settings.sort_recents_on_top;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-load-thumbnails",
            "Load Thumbnails on Local Disks",
            "Loads image thumbnails for files on local fixed disks.",
            load_thumbnails_local_disks,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.load_thumbnails_local_disks =
                    !this.settings.load_thumbnails_local_disks;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-load-thumbnails-removable",
            "Load Thumbnails on Removable Drives",
            "Loads listing thumbnails from removable disks and other non-fixed local volumes.",
            load_thumbnails_removable,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.load_thumbnails_removable = !this.settings.load_thumbnails_removable;
                this.save_settings();
                cx.notify();
            }
        );
        toggle_option!(
            "quick-option-load-thumbnails-network",
            "Load Thumbnails on Network Locations",
            "Loads listing thumbnails from network shares.",
            load_thumbnails_network,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.load_thumbnails_network = !this.settings.load_thumbnails_network;
                this.save_settings();
                cx.notify();
            }
        );
        let thumbnail_scale_control = self.option_select(
            "quick-option-thumbnail-scale",
            thumbnail_scale.key(),
            option_controls::choices(&[("fit", "Fit"), ("fill", "Fill")]),
            window,
            cx,
            |this, value, cx| {
                this.settings.thumbnail_scale = if value == "fill" {
                    config::ThumbnailScale::Fill
                } else {
                    config::ThumbnailScale::Fit
                };
                this.save_settings();
                cx.notify();
            },
        );
        add_option_row(
            &mut option_rows,
            "Thumbnail Scale",
            "Chooses whether image thumbnails fit or fill their cells.",
            thumbnail_scale_control,
        );
        toggle_option!(
            "quick-option-folder-sizes-ssd",
            "Calculate Folder Sizes on SSDs",
            "Calculates recursive folder sizes on solid-state drives.",
            calculate_ssd_folder_sizes,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.calculate_ssd_folder_sizes =
                    !this.settings.calculate_ssd_folder_sizes;
                this.apply_settings(cx);
            }
        );
        toggle_option!(
            "quick-option-folder-sizes-hdd",
            "Calculate Folder Sizes on HDDs",
            "Calculates recursive folder sizes on hard disk drives.",
            calculate_hdd_folder_sizes,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.calculate_hdd_folder_sizes =
                    !this.settings.calculate_hdd_folder_sizes;
                this.apply_settings(cx);
            }
        );
        toggle_option!(
            "quick-option-folder-sizes-network",
            "Calculate Folder Sizes on Network Locations",
            "Calculates recursive folder sizes on network locations.",
            calculate_network_folder_sizes,
            |this: &mut Drift, cx: &mut Context<Drift>| {
                this.settings.calculate_network_folder_sizes =
                    !this.settings.calculate_network_folder_sizes;
                this.apply_settings(cx);
            }
        );

        let quick_header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .child(
                div()
                    .flex_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border_c(palette))
                    .child(
                        Input::new(&self.options.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).text_color(text_faint(palette))),
                    ),
            )
            .child(
                div()
                    .id("options-advanced-open")
                    .when(true, |el| self.control_tip(el, "All Settings", ""))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_xs()
                    .text_color(text_dim(palette))
                    .cursor_pointer()
                    .hover(|style| style.bg(bg_hover(palette)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_ui.advanced_open = true;
                        cx.notify();
                    }))
                    .child("All settings"),
            )
            .child(
                div()
                    .id("quick-options-close")
                    .when(true, |el| self.control_tip(el, "Close Options", ""))
                    .p_1()
                    .text_color(text_faint(palette))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_overlay_if(Overlay::Options);
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::X)),
            );
        let quick_body = if option_rows.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(text_faint(palette))
                .child("No matching options")
                .into_any_element()
        } else {
            div()
                .id("quick-options-list")
                .flex_1()
                .min_h(px(0.0))
                .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                .children(option_rows)
                .into_any_element()
        };
        let quick_dialog = overlay::popup_surface("quick-options-dialog")
            .test_support()
            .w(px(dialog_width))
            .h(px(dialog_height))
            .max_w(px((width - 48.0).max(200.0)))
            .max_h(px((height - 48.0).max(160.0)))
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .rounded_lg()
            .bg(bg_main(palette))
            .border_1()
            .border_color(border_c(palette))
            .shadow_lg()
            .child(quick_header)
            .child(quick_body)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(border_c(palette))
                    .text_xs()
                    .text_color(text_faint(palette))
                    .child("Type to filter options")
                    .child("Esc to close"),
            )
            .into_any_element();
        let dialog = if self.settings_ui.advanced_open {
            advanced_dialog
        } else {
            quick_dialog
        };

        overlay::dismiss_layer("options-backdrop")
            .test_support()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x000000).alpha(0.16))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                window.focus(&this.chrome.focus_handle, cx);
                this.close_overlay_if(Overlay::Options);
                cx.notify();
            }))
            .child(dialog)
            .into_any_element()
    }
}

fn options_section(title: &str, palette: config::Resolved) -> AnyElement {
    div()
        .mx_3()
        .mt_3()
        .mb_1()
        .pt_2()
        .border_t_1()
        .border_color(border_c(palette))
        .text_xs()
        .text_color(text_faint(palette))
        .child(title.to_uppercase())
        .into_any_element()
}

pub(crate) fn option_checkbox_el(checked: bool, palette: config::Resolved) -> AnyElement {
    div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .border_1()
        .border_color(if checked {
            accent(palette)
        } else {
            border_c(palette)
        })
        .bg(if checked {
            accent(palette)
        } else {
            bg_main(palette)
        })
        .text_color(rgb(0xffffff))
        .when(checked, |element| {
            element.child(Icon::new(IconName::Check).small())
        })
        .into_any_element()
}

fn option_setting_row(
    label: &str,
    description: &str,
    control: AnyElement,
    palette: config::Resolved,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .px_3()
        .py(px(5.0))
        .mx_1()
        .rounded_md()
        .hover(|style| style.bg(bg_hover(palette)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(text_main(palette))
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child(description.to_string()),
                ),
        )
        .child(control)
        .into_any_element()
}

fn option_switch_el(enabled: bool, palette: config::Resolved) -> AnyElement {
    div()
        .w(px(42.0))
        .h(px(22.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .px(px(3.0))
        .rounded_full()
        .bg(if enabled {
            accent(palette)
        } else {
            border_c(palette)
        })
        .child(
            div()
                .when(enabled, |element| element.ml(px(18.0)))
                .when(!enabled, |element| element.mr(px(18.0)))
                .w(px(16.0))
                .h(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(0xffffff))
                .text_color(if enabled {
                    accent(palette)
                } else {
                    text_faint(palette)
                })
                .child(
                    Icon::new(if enabled {
                        IconName::Check
                    } else {
                        IconName::X
                    })
                    .small(),
                ),
        )
        .into_any_element()
}

fn option_matches_query(query: &str, label: &str, description: &str) -> bool {
    query.is_empty()
        || label.to_lowercase().contains(query)
        || description.to_lowercase().contains(query)
}
