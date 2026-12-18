use super::*;
use crate::commands::shortcut_aliases;
use crate::commands::Command;

impl Drift {
    pub(crate) fn tab_els(&self, id: PanelId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = self.palette;
        let mut tab_els: Vec<AnyElement> = Vec::new();
        let view = cx.entity();
        let (tabs, active_tab) = match self.panels.get(&id) {
            Some(p) => (p.tabs.paths(), p.active_tab),
            None => return tab_els,
        };
        for (i, t) in tabs.iter().enumerate() {
            let active = i == active_tab;
            let Some(tab_id) = self.panels.get(&id).and_then(|panel| panel.tabs.id(i)) else {
                continue;
            };
            let drag_view = view.clone();
            let label = self.path_short_label(t);
            let is_disk = label.contains("Disk") || label.contains("(C:)");
            tab_els.push(
                div()
                    .id(SharedString::from(format!("p{id}-tab-{tab_id}")))
                    .titlebar_control()
                    .when(true, |el| {
                        let mut commands = Vec::new();
                        if i < 9 {
                            commands.push(self.tooltip_command(
                                &format!("Select Tab {}", i + 1),
                                &format!("tab.select-{}", i + 1),
                            ));
                        }
                        commands.push(("Tab Menu".into(), vec!["MouseRight".into()]));
                        let mut close = self.tooltip_command("Close Tab", "tab.close");
                        close.1.push("MouseMiddle".into());
                        commands.push(close);
                        self.info_tip(el, vec![t.clone()], commands, true)
                    })
                    .relative()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    // The active tab grows out of its panel card: full height,
                    // card colored, with concave feet where it meets the card.
                    // Inactive tabs are quiet pills on the ground.
                    .max_w(px(240.0))
                    .px_3()
                    .bg(if active {
                        bg_tab_active(palette)
                    } else {
                        bg_ground(palette)
                    })
                    .when(active, |element| {
                        element
                            .h_full()
                            .rounded_t(px(8.0))
                            .when(i > 0, |element| element.child(tab_foot(true, palette)))
                            .child(tab_foot(false, palette))
                    })
                    .when(!active, |element| {
                        element
                            .h(px(28.0))
                            .rounded(px(8.0))
                            .hover(|style| style.bg(bg_sidebar_active(palette)))
                    })
                    .text_sm()
                    .text_color(if active {
                        text_main(palette)
                    } else {
                        text_dim(palette)
                    })
                    .cursor_pointer()
                    .when(self.tab_locked(id, i), |el| el.opacity(0.45))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.tabs_busy() {
                            return;
                        }
                        this.active = id;
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
                        this.panel_activate_tab(id, i, window, cx);
                    }))
                    // Middle-click closes the tab, matching the tooltip's
                    // `MouseMiddle` hint. Mouse-up matches the sidebar's
                    // middle-button handlers.
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if this.tabs_busy() {
                                return;
                            }
                            this.active = id;
                            let Some(index) =
                                this.panels.get(&id).and_then(|p| p.tabs.index_of(tab_id))
                            else {
                                return;
                            };
                            this.panel_close_tab(id, index, window, cx);
                        }),
                    )
                    .on_drag(
                        TabDrag {
                            from: id,
                            tab: tab_id,
                            label: label.clone(),
                        },
                        move |drag, _, window, cx| {
                            drag_view.update(cx, |this, cx| {
                                this.begin_tab_drag(drag.clone(), window, cx)
                            });
                            cx.new(|_| tab_ui::TabDragPreview {
                                label: drag.label.clone(),
                                view: drag_view.downgrade(),
                                palette,
                            })
                        },
                    )
                    .child(
                        div()
                            .text_color(if active {
                                accent(palette)
                            } else {
                                text_faint(palette)
                            })
                            .child(Icon::new(if is_disk {
                                IconName::HardDrive
                            } else {
                                IconName::Folder
                            })),
                    )
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(label))
                    .child(self.tab_geometry_tracker(id, "tab", Some(tab_id)))
                    .child(
                        div()
                            .id(SharedString::from(format!("p{id}-tabx-{i}")))
                            .size(px(22.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_color(text_dim(palette))
                            .cursor_pointer()
                            .when(self.settings.tooltips_enabled, |element| {
                                let layer = self.chrome.tooltip_layer.clone();
                                let mut shortcuts: Vec<String> = self
                                    .keymap
                                    .get(Command::TabClose)
                                    .map(|binding| {
                                        shortcut_aliases(binding).map(str::to_string).collect()
                                    })
                                    .unwrap_or_default();
                                shortcuts.push("MouseMiddle".to_string());
                                tooltip::attach(element, layer, move |window, cx| {
                                    tooltip::command_tooltip("Close Tab", shortcuts.clone())
                                        .build(window, cx)
                                })
                            })
                            .hover(|style| {
                                style.bg(bg_hover(palette)).text_color(text_main(palette))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.tabs_busy() {
                                    return;
                                }
                                this.active = id;
                                let Some(index) =
                                    this.panels.get(&id).and_then(|p| p.tabs.index_of(tab_id))
                                else {
                                    return;
                                };
                                this.panel_close_tab(id, index, window, cx);
                            }))
                            .child(Icon::new(IconName::X)),
                    )
                    .test_support()
                    .with_animation(
                        SharedString::from(format!("p{id}-tab-{tab_id}-active-{active}")),
                        gpui_kit::Animation::new(motion::DURATION_NORMAL),
                        move |tab, progress| {
                            let (from, to) = if active {
                                (bg_ground(palette), bg_tab_active(palette))
                            } else {
                                (bg_tab_active(palette), bg_ground(palette))
                            };
                            tab.bg(motion::lerp_color(from, to, progress))
                        },
                    )
                    .into_any_element(),
            );
        }
        tab_els
    }

    pub(crate) fn tab_switcher_matches(&self, _panel_id: PanelId) -> Vec<(PanelId, usize)> {
        let query = self.pickers.tab_switcher.text().trim().to_lowercase();
        self.panel_leaf_ids()
            .into_iter()
            .flat_map(|panel_id| {
                let Some(panel) = self.panels.get(&panel_id) else {
                    return Vec::new();
                };
                let query = query.clone();
                panel
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, key)| {
                        let label = self.path_short_label(key);
                        (query.is_empty()
                            || label.to_lowercase().contains(&query)
                            || key.to_lowercase().contains(&query))
                        .then_some((panel_id, index))
                    })
                    .collect()
            })
            .collect()
    }

    pub(super) fn tab_switcher_popup(
        &self,
        panel_id: PanelId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.panels.contains_key(&panel_id) {
            return div().into_any_element();
        }
        let matching_tabs = self.tab_switcher_matches(panel_id);
        let selected_row = self
            .pickers
            .tab_switcher_sel
            .min(matching_tabs.len().saturating_sub(1));
        let mut rows = Vec::new();

        for (row_index, (result_panel, tab_index)) in matching_tabs.iter().copied().enumerate() {
            let Some(result) = self.panels.get(&result_panel) else {
                continue;
            };
            let Some(key) = result.tabs.get(tab_index) else {
                continue;
            };
            let label = self.path_short_label(key);
            let path = if key == "This PC" {
                "Computer".to_string()
            } else if key.len() == 3
                && key.as_bytes().get(1) == Some(&b':')
                && matches!(key.as_bytes().get(2), Some(&b'\\') | Some(&b'/'))
            {
                key.get(..2).unwrap_or(key).to_string()
            } else {
                key.clone()
            };
            let is_disk = label.contains("Disk") || label.contains("(C:)");
            let is_selected = row_index == selected_row;
            rows.push(
                div()
                    .id(SharedString::from(format!(
                        "p{result_panel}-tab-switcher-row-{tab_index}"
                    )))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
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
                    .hover(|style| style.bg(accent(self.palette)).text_color(rgb(0xffffff)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
                        this.active = result_panel;
                        this.panel_activate_tab(result_panel, tab_index, window, cx);
                        window.focus(&this.chrome.focus_handle, cx);
                    }))
                    .child(
                        Icon::new(if is_disk {
                            IconName::HardDrive
                        } else {
                            IconName::Folder
                        })
                        .small(),
                    )
                    .child(
                        div()
                            .w(px(48.0))
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(text_faint(self.palette))
                            .child(format!(
                                "Panel {}",
                                self.panel_leaf_ids()
                                    .iter()
                                    .position(|id| *id == result_panel)
                                    .map_or(1, |ordinal| ordinal + 1)
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_sm()
                                    .truncate()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .max_w(px(72.0))
                                    .min_w(px(0.0))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(if is_selected {
                                        rgb(0xe6f3fb)
                                    } else {
                                        text_faint(self.palette)
                                    })
                                    .truncate()
                                    .child(path),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if rows.is_empty() {
            rows.push(
                div()
                    .px_2()
                    .py_3()
                    .text_sm()
                    .text_color(text_faint(self.palette))
                    .child("No matching tabs")
                    .into_any_element(),
            );
        }

        div()
            .id(SharedString::from(format!("p{panel_id}-tab-switcher")))
            .absolute()
            .top(px(0.0))
            .right(px(6.0))
            .w(px(252.0))
            .flex()
            .flex_col()
            .p_2()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "p{panel_id}-tab-switcher-search"
                    )))
                    .px_1()
                    .pt_1()
                    .pb_1()
                    .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .child(
                        Input::new(&self.pickers.tab_switcher.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search).text_color(text_faint(self.palette)),
                            ),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{panel_id}-tab-switcher-list")))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .h(px(if matching_tabs.is_empty() {
                        40.0
                    } else {
                        (rows.len() as f32 * 40.0 - 4.0).min(300.0)
                    }))
                    .max_h(px(300.0))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(self.pickers.tab_switcher_scroll.clone())
                    .children(rows),
            )
            .into_any_element()
    }

    pub(crate) fn title_bar_tabs_el(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let closed_tab_history_open = self.overlays.is(Overlay::ClosedTabHistory(id));
        let tab_switcher_open = self.overlays.is(Overlay::TabSwitcher(id));
        div()
            .id(SharedString::from(format!("p{id}-tab-strip")))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .h_full()
            .flex_1()
            .min_w(px(0.0))
            .gap_1()
            .child(self.tab_strip_contents(id, false, cx))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-new-tab")))
                    .titlebar_control()
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(text_dim(self.palette))
                    .cursor_pointer()
                    .when(self.settings.tooltips_enabled, |element| {
                        let layer = self.chrome.tooltip_layer.clone();
                        let shortcuts: Vec<String> = self
                            .keymap
                            .get(Command::TabNew)
                            .map(|binding| shortcut_aliases(binding).map(str::to_string).collect())
                            .unwrap_or_default();
                        tooltip::attach(element, layer, move |window, cx| {
                            tooltip::command_tooltip("Open New Tab", shortcuts.clone())
                                .build(window, cx)
                        })
                    })
                    .hover(|style| {
                        style
                            .bg(bg_hover(self.palette))
                            .text_color(text_main(self.palette))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active = id;
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
                        this.panel_new_tab(id, window, cx);
                    }))
                    .child(Icon::new(IconName::Plus))
                    .test_support(),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-closed-tabs")))
                    .titlebar_control()
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(if closed_tab_history_open {
                        accent(self.palette)
                    } else {
                        text_dim(self.palette)
                    })
                    .cursor_pointer()
                    .when(self.settings.tooltips_enabled, |element| {
                        let layer = self.chrome.tooltip_layer.clone();
                        let shortcuts: Vec<String> = self
                            .keymap
                            .get(Command::TabReopen)
                            .map(|binding| shortcut_aliases(binding).map(str::to_string).collect())
                            .unwrap_or_default();
                        tooltip::attach(element, layer, move |window, cx| {
                            tooltip::command_tooltip(
                                "Reopen Recently Closed Tab",
                                shortcuts.clone(),
                            )
                            .build(window, cx)
                        })
                    })
                    .hover(|style| {
                        style
                            .bg(bg_hover(self.palette))
                            .text_color(text_main(self.palette))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.active = id;
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
                        this.toggle_overlay(Overlay::ClosedTabHistory(id));
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::Clock).small())
                    .test_support(),
            )
            .child(self.title_bar_tab_drag_space(id, cx))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-tab-switcher-button")))
                    .titlebar_control()
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(if tab_switcher_open {
                        accent(self.palette)
                    } else {
                        bg_tabbar(self.palette)
                    })
                    .text_color(if tab_switcher_open {
                        rgb(0xffffff)
                    } else {
                        text_dim(self.palette)
                    })
                    .cursor_pointer()
                    .when(self.settings.tooltips_enabled, |element| {
                        let layer = self.chrome.tooltip_layer.clone();
                        let shortcuts: Vec<String> = self
                            .keymap
                            .get(Command::TabSearch)
                            .map(|binding| shortcut_aliases(binding).map(str::to_string).collect())
                            .unwrap_or_default();
                        tooltip::attach(element, layer, move |window, cx| {
                            tooltip::command_tooltip("Switch Tabs", shortcuts.clone())
                                .build(window, cx)
                        })
                    })
                    .hover(|style| style.bg(accent(self.palette)).text_color(rgb(0xffffff)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.active = id;
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::FolderViewMenu(_)));
                        if this.overlays.is(Overlay::TabSwitcher(id)) {
                            this.overlays
                                .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
                            window.focus(&this.chrome.focus_handle, cx);
                        } else {
                            let matching_tabs = this.tab_switcher_matches(id);
                            let tab_count = matching_tabs.len();
                            let active_tab =
                                this.panels.get(&id).map_or(0, |panel| panel.active_tab);
                            this.open_overlay(Overlay::TabSwitcher(id));
                            this.pickers.tab_switcher.reset_text();
                            this.pickers.tab_switcher.input.update(cx, |state, cx| {
                                state.set_value("", window, cx);
                                state.set_placeholder(
                                    format!("Search {tab_count} tabs..."),
                                    window,
                                    cx,
                                );
                            });
                            this.pickers.tab_switcher_sel = matching_tabs
                                .iter()
                                .position(|(panel, tab)| *panel == id && *tab == active_tab)
                                .unwrap_or(0);
                            this.pickers
                                .tab_switcher_scroll
                                .scroll_to_item(this.pickers.tab_switcher_sel);
                            let focus = this.pickers.tab_switcher.input.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::ChevronDown).small())
                    .test_support(),
            )
            .test_support()
            .into_any_element()
    }

    fn title_bar_tab_drag_space(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        window_chrome::drag_region(SharedString::from(format!("p{id}-tab-options-zone")))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.active = id;
                    this.overlays
                        .close_if_matches(|o| matches!(o, Overlay::TabSwitcher(_)));
                    this.open_overlay(Overlay::TabOptions(id));
                    cx.notify();
                }),
            )
            .test_support()
            .into_any_element()
    }
}

impl Drift {
    pub(super) fn closed_tab_history_popup(
        &self,
        panel_id: PanelId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<AnyElement> = self
            .session
            .closed_tabs
            .iter()
            .take(20)
            .enumerate()
            .map(|(index, snapshot)| {
                let label = self.path_short_label(&snapshot.path);
                let path = snapshot.path.clone();
                div()
                    .id(SharedString::from(format!(
                        "p{panel_id}-closed-tab-{index}"
                    )))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(42.0))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(bg_hover(self.palette)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::ClosedTabHistory(_)));
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
                        this.active = panel_id;
                        this.reopen_closed_tab(index, window, cx);
                    }))
                    .child(Icon::new(IconName::Clock).small())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(text_main(self.palette))
                                    .truncate()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(text_faint(self.palette))
                                    .truncate()
                                    .child(path),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .id(SharedString::from(format!(
                "p{panel_id}-closed-tab-history"
            )))
            .absolute()
            .top(px(0.0))
            .left(px(35.0))
            .w(px(360.0))
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(text_main(self.palette))
                    .child("Recently closed tabs"),
            )
            .child(
                div()
                    .h(px((rows.len().max(1) as f32 * 36.0).min(360.0)))
                    .max_h(px(360.0))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .id("recently-closed-tabs-scroll")
                    .children(if rows.is_empty() {
                        vec![div()
                            .px_2()
                            .py_2()
                            .text_sm()
                            .text_color(text_faint(self.palette))
                            .child("No recently closed tabs")
                            .into_any_element()]
                    } else {
                        rows
                    }),
            )
            .into_any_element()
    }

    pub(super) fn tab_options_popup(
        &self,
        panel_id: PanelId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(panel) = self.panels.get(&panel_id) else {
            return div().into_any_element();
        };
        let active = panel.active_tab;
        let tab_count = panel.tabs.len();
        let options = [
            ("new", "New tab", "tab.new", true),
            (
                "reopen",
                "Reopen recently closed tab",
                "tab.reopen",
                !self.session.closed_tabs.is_empty(),
            ),
            (
                "close-left",
                "Close tabs to the left",
                "tab.close-left",
                active > 0,
            ),
            (
                "close-right",
                "Close tabs to the right",
                "tab.close-right",
                active + 1 < tab_count,
            ),
            (
                "close-others",
                "Close other tabs",
                "tab.close-others",
                tab_count > 1,
            ),
            ("close-all", "Close all tabs", "tab.close-all", true),
        ];
        let rows = options
            .into_iter()
            .filter(|&(_id, _label, _action, visible)| visible)
            .map(|(id, label, action, _visible)| {
                div()
                    .id(SharedString::from(format!("p{panel_id}-tab-option-{id}")))
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(text_main(self.palette))
                    .hover(|style| style.bg(bg_hover(self.palette)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::TabOptions(_)));
                        this.active = panel_id;
                        this.run_action(action, window, cx);
                    }))
                    .child(label)
                    .into_any_element()
            });

        div()
            .id(SharedString::from(format!("p{panel_id}-tab-options")))
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w(px(244.0))
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .children(rows)
            .into_any_element()
    }

    pub(super) fn folder_view_scope_row(
        &self,
        panel_id: PanelId,
        scope: &'static str,
        label: &'static str,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!("p{panel_id}-scope-{scope}")))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(32.0))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(bg_hover(self.palette)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.active = panel_id;
                this.panel_set_folder_view_scope(panel_id, scope, cx);
            }))
            .child(
                div()
                    .size(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(if selected {
                        accent(self.palette)
                    } else {
                        text_faint(self.palette)
                    })
                    .when(selected, |el| {
                        el.child(div().size(px(6.0)).rounded_full().bg(accent(self.palette)))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .text_color(text_main(self.palette))
                    .child(label),
            )
            .into_any_element()
    }
}

impl Drift {
    pub(crate) fn open_location_tab(
        &mut self,
        id: PanelId,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = PathBuf::from(key);
        let file = self.is_recent_file(&path);
        let target = if file {
            path.parent()
                .map_or_else(|| key.into(), |p| p.to_string_lossy().into_owned())
        } else {
            PanelView::canonical_key(key).0
        };
        if let Some(index) = self.panel_add_tab(id, target, false, cx) {
            self.panel_activate_tab(id, index, window, cx);
            if file {
                if let Some(name) = path.file_name() {
                    self.select_panel_child(
                        id,
                        path.parent().unwrap_or(Path::new(key)),
                        &name.to_string_lossy(),
                        true,
                    );
                }
            }
        }
    }
}

/// Size of the concave corner joining the active tab to its card.
const TAB_FOOT: f32 = 8.0;

/// A concave corner at the bottom of the active tab, so the tab flows into
/// the card below it: a card-colored square with a ground-colored quarter
/// circle cut out of it.
fn tab_foot(left: bool, palette: config::Resolved) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .when(left, |element| element.left(px(-TAB_FOOT)))
        .when(!left, |element| element.right(px(-TAB_FOOT)))
        .size(px(TAB_FOOT))
        .bg(bg_tab_active(palette))
        .child(
            div()
                .size_full()
                .bg(bg_ground(palette))
                .when(left, |element| element.rounded_br(px(TAB_FOOT)))
                .when(!left, |element| element.rounded_bl(px(TAB_FOOT))),
        )
        .into_any_element()
}
