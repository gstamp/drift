use super::*;
use crate::commands::{fuzzy_command_score, palette_actions, palette_description};

impl Drift {
    pub(crate) fn palette_items(&self) -> Vec<(String, String)> {
        let q = self.pickers.palette.text().to_lowercase();
        let mut actions: Vec<(String, String)> = palette_actions()
            .into_iter()
            .map(|(id, label)| (id.id().to_string(), label.to_string()))
            .collect();
        actions.extend(self.settings.shell_actions.iter().map(|action| {
            (
                format!("shell:{}", action.id),
                format!("Run: {}", action.name),
            )
        }));
        let mut leaves = Vec::new();
        self.tree.leaf_ids(&mut leaves);
        for panel_id in leaves {
            if let Some(panel) = self.panels.get(&panel_id) {
                actions.extend(panel.tabs.iter().enumerate().map(|(index, key)| {
                    (
                        format!("tab:{panel_id}:{index}"),
                        format!("Open tab: {} · {key}", self.path_short_label(key)),
                    )
                }));
            }
        }
        actions.extend(
            self.session
                .closed_tabs
                .iter()
                .enumerate()
                .map(|(index, key)| {
                    (
                        format!("reopen:{index}"),
                        format!(
                            "Reopen closed tab: {} · {}",
                            self.path_short_label(&key.path),
                            key.path
                        ),
                    )
                }),
        );
        actions.extend(
            self.settings
                .saved_layouts
                .iter()
                .enumerate()
                .map(|(index, layout)| {
                    (
                        format!("layout:{index}"),
                        format!("Switch layout: {}", layout.name),
                    )
                }),
        );
        let preview_entry = self.panels.get(&self.active).and_then(|panel| {
            panel
                .preview
                .and_then(|index| self.panel_entries(self.active).get(index).cloned())
        });
        let preview_is_image = preview_entry
            .as_ref()
            .is_some_and(|entry| !entry.is_folder && is_image_name(&entry.view.name));
        let preview_is_text = preview_entry
            .as_ref()
            .is_some_and(|entry| has_text_controls(&entry.view.name, entry.is_folder));
        let selected_count = self
            .panels
            .get(&self.active)
            .map_or(0, |panel| panel.selection.len());
        let portable_location = self.panel_portable_location(self.active);
        let in_portable = portable_location.is_some();
        let in_server = portable_location
            .as_ref()
            .is_some_and(|here| crate::webdav::is_server_device(&here.device_id));
        let mut matches = actions
            .into_iter()
            .filter(|(id, _)| {
                if self.rename.inline.is_some() {
                    id.starts_with("rename.insert-")
                        || matches!(id.as_str(), "rename.next" | "rename.previous")
                } else {
                    !id.starts_with("rename.insert-")
                }
            })
            .filter(|(id, _)| match id.as_str() {
                "file.reveal" | "file.terminal" | "file.pin" | "bookmark.toggle" if in_portable => {
                    false
                }
                "file.new-file"
                | "file.duplicate"
                | "rename.batch"
                | "rename.sequential"
                | "file.compress"
                | "file.extract-here"
                | "file.extract-folder"
                | "file.properties"
                    if in_portable && !in_server =>
                {
                    false
                }
                "inspector.word-wrap"
                | "inspector.whitespace"
                | "inspector.line-numbers"
                | "inspector.filter" => preview_is_text,
                "inspector.image-minimap" | "inspector.image-scale" => preview_is_image,
                "inspector.details" => preview_entry.is_some(),
                "file.open"
                | "file.copy"
                | "file.duplicate"
                | "file.extract-here"
                | "file.extract-folder"
                | "file.compress"
                | "file.cut"
                | "file.delete"
                | "file.copy-path"
                | "file.copy-next-panel"
                | "file.copy-previous-panel"
                | "file.move-next-panel"
                | "file.move-previous-panel"
                | "file.properties"
                | "file.reveal" => selected_count > 0,
                _ => true,
            })
            .filter_map(|item| {
                let description = palette_description(&item.0, &item.1);
                let score = [
                    fuzzy_command_score(&item.1, &q),
                    fuzzy_command_score(&description, &q),
                ]
                .into_iter()
                .flatten()
                .min()?;
                Some((score, item))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(score, _)| *score);
        matches.into_iter().map(|(_, item)| item).collect()
    }

    pub(super) fn quick_command_ids(&self) -> Vec<String> {
        let static_actions: HashSet<String> = palette_actions()
            .into_iter()
            .map(|(id, _)| id.id().to_string())
            .collect();
        let shell_actions: HashSet<String> = self
            .settings
            .shell_actions
            .iter()
            .map(|action| format!("shell:{}", action.id))
            .collect();
        self.settings
            .favorite_commands
            .iter()
            .filter(|id| static_actions.contains(*id) || shell_actions.contains(*id))
            .cloned()
            .collect()
    }

    pub(crate) fn run_palette_item(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((panel_id, tab_index)) = id
            .strip_prefix("tab:")
            .and_then(|value| value.split_once(':'))
            .and_then(|(panel, tab)| {
                Some((
                    PanelId::from(panel.parse::<u64>().ok()?),
                    tab.parse::<usize>().ok()?,
                ))
            })
        {
            self.active = panel_id;
            self.panel_activate_tab(panel_id, tab_index, window, cx);
        } else if let Some(index) = id
            .strip_prefix("reopen:")
            .and_then(|value| value.parse::<usize>().ok())
        {
            self.reopen_closed_tab(index, window, cx);
        } else if let Some(index) = id
            .strip_prefix("layout:")
            .and_then(|value| value.parse::<usize>().ok())
        {
            self.switch_saved_layout(index, window, cx);
        } else if let Some(action_id) = id
            .strip_prefix("shell:")
            .and_then(|value| value.parse::<u64>().ok())
        {
            self.run_shell_action(action_id, cx);
        } else {
            self.run_action(id, window, cx);
        }
    }

    pub(super) fn palette_strip(
        &mut self,
        presence: motion::PopupMotion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = self.palette_items();
        let sel = self.pickers.palette_sel.min(items.len().saturating_sub(1));
        let list_height = (items.len() as f32 * 48.0).min(480.0);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (n, (aid, label)) in items.iter().enumerate() {
            let aid = aid.clone();
            let action_id = aid.clone();
            let favorite = self.settings.favorite_commands.contains(&aid);
            let can_favorite = !aid.starts_with("tab:")
                && !aid.starts_with("reopen:")
                && !aid.starts_with("layout:");
            let favorite_id = aid.clone();
            let on = n == sel;
            let bind = self
                .keymap
                .binding_for_id(&aid)
                .map(|binding| format_shortcut_binding(binding))
                .unwrap_or_default();
            rows.push(
                div()
                    .id(SharedString::from(format!("pal-{n}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(5.0))
                    .rounded_md()
                    .mx_1()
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
                    .text_sm()
                    .cursor_pointer()
                    .when(!on, |element| {
                        element.hover(|style| style.bg(bg_hover(self.palette)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_overlay_if(Overlay::CommandPalette);
                        this.run_palette_item(&action_id, window, cx);
                        this.focus_after_palette(window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(label.clone())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if on {
                                        rgb(0xe6f3fb)
                                    } else {
                                        text_faint(self.palette)
                                    })
                                    .child(palette_description(&aid, label)),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pal-favorite-{n}")))
                            .px_1()
                            .text_color(if favorite {
                                rgb(0xf2b84b)
                            } else {
                                text_faint(self.palette)
                            })
                            .when(can_favorite || favorite, |el| el.cursor_pointer())
                            .when(!can_favorite && !favorite, |el| el.cursor_default())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if can_favorite || favorite {
                                        cx.stop_propagation();
                                        if let Some(index) = this
                                            .settings
                                            .favorite_commands
                                            .iter()
                                            .position(|id| id == &favorite_id)
                                        {
                                            this.settings.favorite_commands.remove(index);
                                        } else if can_favorite {
                                            this.settings
                                                .favorite_commands
                                                .push(favorite_id.clone());
                                        }
                                        this.save_settings();
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(if favorite {
                                "★"
                            } else if can_favorite {
                                "☆"
                            } else {
                                ""
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if on {
                                rgb(0xe6f3fb)
                            } else {
                                text_faint(self.palette)
                            })
                            .child(bind),
                    )
                    .into_any_element(),
            );
        }
        div()
            .relative()
            .mx_2()
            .mt_2()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .child(
                div().px_1().pt_1().child(
                    Input::new(&self.pickers.palette.input)
                        .small()
                        .appearance(false)
                        .bordered(false)
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).text_color(text_faint(self.palette))),
                ),
            )
            .child(
                div()
                    .id("palette-list")
                    .h(px(list_height))
                    .max_h(px(480.0))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(self.pickers.palette_scroll.clone())
                    .id("palette-list-scroll")
                    .children(rows),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child("↑↓ to move · Enter to run · Esc to close"),
            )
            .opacity(presence.opacity)
            .top(px(presence.offset))
            .into_any_element()
    }

    pub(super) fn quick_commands_strip(
        &mut self,
        window: &Window,
        presence: motion::PopupMotion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let favorites = self.quick_command_ids();
        let labels = palette_actions()
            .into_iter()
            .map(|(id, label)| (id.id().to_string(), label.to_string()))
            .collect::<HashMap<_, _>>();
        let mut rows = favorites
            .into_iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let label = labels.get(&id).cloned().or_else(|| {
                    let action_id = id.strip_prefix("shell:")?.parse::<u64>().ok()?;
                    self.settings
                        .shell_actions
                        .iter()
                        .find(|action| action.id == action_id)
                        .map(|action| format!("Run: {}", action.name))
                })?;
                let shortcut = self
                    .keymap
                    .binding_for_id(&id)
                    .map(|binding| format_shortcut_binding(binding))
                    .unwrap_or_default();
                let action_id = id.clone();
                let selected = index == self.pickers.quick_commands_sel;
                Some(
                    div()
                        .id(SharedString::from(format!("quick-command-{index}")))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(if selected {
                            bg_hover(self.palette)
                        } else {
                            bg_main(self.palette)
                        })
                        .text_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover(self.palette)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_overlay_if(Overlay::QuickCommands);
                            this.pickers.quick_commands_anchor = None;
                            this.run_palette_item(&action_id, window, cx);
                            window.focus(&this.chrome.focus_handle, cx);
                            cx.notify();
                        }))
                        .child(div().flex_1().child(label))
                        .child(
                            div()
                                .text_xs()
                                .text_color(text_faint(self.palette))
                                .child(shortcut),
                        )
                        .into_any_element(),
                )
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            rows.push(
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(text_faint(self.palette))
                    .child("No favorites yet. Star commands in the command palette.")
                    .into_any_element(),
            );
        }
        let desired_list_height = (rows.len() as f32 * 34.0).min(QUICK_COMMANDS_MAX_HEIGHT);
        let window_width = f32::from(window.bounds().size.width);
        let window_height = f32::from(window.bounds().size.height);
        let main_left = self.sidebar_width();
        let main_width = (window_width - main_left).max(0.0);
        let main_height = (window_height - f32::from(TITLE_BAR_HEIGHT)).max(0.0);
        let popup_width = 280.0;
        let list_height = desired_list_height.min((main_height - 98.0).max(0.0));
        let (left, top) = quick_commands_popup_origin(
            self.pickers
                .quick_commands_anchor
                .map(|(x, y)| (x - main_left, y - f32::from(TITLE_BAR_HEIGHT))),
            (main_width, main_height),
            (popup_width, list_height + 82.0),
        );
        overlay::popup_surface("quick-commands-popup")
            .test_support()
            .absolute()
            .top(px(top))
            .left(px(left))
            .w(px(popup_width))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child("Quick Commands · ↑/↓ navigate · Enter run · Esc close"),
            )
            .child(
                div()
                    .id("quick-commands-list")
                    .h(px(list_height))
                    .max_h(px(QUICK_COMMANDS_MAX_HEIGHT))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(self.pickers.quick_commands_scroll.clone())
                    .children(rows),
            )
            .opacity(presence.opacity)
            .top(px(top + presence.offset))
            .into_any_element()
    }
}
