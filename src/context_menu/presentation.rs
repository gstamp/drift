//! Expandable command rows. Breadcrumb menus have their own layout.
use super::*;

const ROW_HEIGHT: f32 = 25.0;
const SEPARATOR_PADDING: f32 = 4.0;
const SEPARATOR_HEIGHT: f32 = 1.0 + 2.0 * SEPARATOR_PADDING;
const STRIP_BUTTON: f32 = 30.0;
/// Button plus the divider below it.
const STRIP_HEIGHT: f32 = STRIP_BUTTON + 2.0 + SEPARATOR_HEIGHT;

struct MenuLayout {
    x: f32,
    y: f32,
    width: f32,
    list_height: f32,
}

impl MenuLayout {
    fn new(
        menu: &SearchableContextMenu,
        size: Size<Pixels>,
        content_height: f32,
        strip_height: f32,
    ) -> Self {
        const WINDOW_MARGIN: f32 = 8.0;
        let chrome_and_bottom_margin = 48.0 + strip_height;
        let width = 340.0_f32.min((f32::from(size.width) - 2.0 * WINDOW_MARGIN).max(160.0));
        let initial_height = content_height.min((f32::from(size.height) - 64.0).max(ROW_HEIGHT));
        let x = menu.anchor_x.clamp(
            WINDOW_MARGIN,
            (f32::from(size.width) - width - WINDOW_MARGIN).max(WINDOW_MARGIN),
        );
        let y = menu
            .popup_top
            .unwrap_or_else(|| {
                menu.anchor_y.clamp(
                    WINDOW_MARGIN,
                    (f32::from(size.height) - initial_height - chrome_and_bottom_margin)
                        .max(WINDOW_MARGIN),
                )
            })
            .min(
                (f32::from(size.height) - ROW_HEIGHT - chrome_and_bottom_margin).max(WINDOW_MARGIN),
            );
        let list_height = content_height
            .min((f32::from(size.height) - y - chrome_and_bottom_margin).max(ROW_HEIGHT));
        Self {
            x,
            y,
            width,
            list_height,
        }
    }
}

impl Drift {
    pub(crate) fn file_context_menu_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .context_menus
            .menu
            .as_ref()
            .is_some_and(|menu| menu.breadcrumb.is_none())
        {
            return false;
        }
        let rows = self.context_menu_rows();
        let index = self.context_menus.sel.min(rows.len().saturating_sub(1));
        match key {
            "escape" => self.dismiss_context_menu(window, cx),
            "enter" => self.run_context_menu_item(index, window, cx),
            "right" if self.context.text().is_empty() => {
                if let Some(row) = rows
                    .get(index)
                    .filter(|row| row.entry.enabled && row.entry.children().is_some())
                {
                    if row.expanded {
                        self.context_menus.sel = (index + 1).min(rows.len() - 1);
                    } else {
                        let path = row.path.clone();
                        if let Some(menu) = self.context_menus.menu.as_mut() {
                            menu.expanded.insert(path, true);
                        }
                    }
                }
            }
            "left" if self.context.text().is_empty() => {
                if let Some(row) = rows.get(index) {
                    let target = if row.expanded {
                        Some(index)
                    } else {
                        rows.iter().position(|candidate| {
                            candidate.path == row.path[..row.path.len().saturating_sub(1)]
                        })
                    };
                    if let Some(target) = target {
                        let path = rows[target].path.clone();
                        if let Some(menu) = self.context_menus.menu.as_mut() {
                            menu.expanded.insert(path, false);
                        }
                        self.context_menus.sel = target;
                    }
                }
            }
            "up" | "down" | "home" | "end" | "pageup" | "pagedown" => {
                let last = rows.len().saturating_sub(1);
                let target = match key {
                    "up" => index.saturating_sub(1),
                    "down" => (index + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    "pageup" => index.saturating_sub(10),
                    _ => (index + 10).min(last),
                };
                let backwards = matches!(key, "up" | "home" | "pageup");
                let next = if backwards {
                    (0..=target)
                        .rev()
                        .find(|&i| rows.get(i).is_some_and(|row| row.entry.enabled))
                } else {
                    (target..rows.len()).find(|&i| rows[i].entry.enabled)
                };
                if let Some(next) = next {
                    self.context_menus.sel = next;
                }
            }
            _ => return false,
        }
        self.context_menus
            .scroll
            .scroll_to_item(self.context_menus.sel);
        cx.notify();
        true
    }

    fn file_context_menu_row(
        &self,
        index: usize,
        item: &ContextMenuRow<'_>,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = item.entry;
        let enabled = entry.enabled;
        let on = index == selected && enabled;
        let branch = entry.children().is_some();
        let (icon, tint) = context_menu_appearance(entry, self.palette);
        let command_for_pin = entry.pin_command().cloned();
        let pinned = command_for_pin
            .as_ref()
            .and_then(|command| command.verb.as_ref())
            .is_some_and(|verb| {
                self.settings
                    .pinned_shell_actions
                    .iter()
                    .any(|pin| pin.verb.eq_ignore_ascii_case(verb))
            });
        let show_pin = command_for_pin.is_some() && (on || pinned);
        let foreground = if !enabled {
            text_faint(self.palette)
        } else if on {
            rgb(0xffffff)
        } else {
            text_main(self.palette)
        };
        let row =
            div()
                .id(SharedString::from(format!("ctx-action-{index}")))
                .test_support()
                .flex()
                .items_center()
                .gap_2()
                .h(px(ROW_HEIGHT))
                .px_2()
                .mx_1()
                .rounded_sm()
                .bg(if on {
                    accent(self.palette)
                } else {
                    bg_main(self.palette)
                })
                .text_color(foreground)
                .when(enabled, |el| el.cursor_pointer())
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    let Some(menu) = this.context_menus.menu.as_mut() else {
                        return;
                    };
                    // Windows may repeat a move at the same position after keyboard input.
                    if menu.pointer_position == event.position {
                        return;
                    }
                    menu.pointer_position = event.position;
                    if this.context_menus.sel != index {
                        this.context_menus.sel = index;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_context_menu_item(index, window, cx)
                }))
                .child(
                    div()
                        .w(px(18.0))
                        .ml(px((item.path.len() - 1) as f32 * 24.0))
                        .flex()
                        .justify_center()
                        .text_color(if on {
                            rgb(0xffffff)
                        } else if enabled {
                            tint
                        } else {
                            text_faint(self.palette)
                        })
                        .child(match entry.icon.clone() {
                            Some(shell_icon) => img(shell_icon)
                                .size(px(16.0))
                                .object_fit(ObjectFit::ScaleDown)
                                .when(!enabled, |el| el.opacity(0.45))
                                .into_any_element(),
                            None => Icon::new(icon).small().into_any_element(),
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .child(entry.label.clone()),
                )
                .when(!entry.shortcut.is_empty(), |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(if on {
                                rgb(0xe6f3fb)
                            } else {
                                text_faint(self.palette)
                            })
                            .child(entry.shortcut.clone()),
                    )
                })
                .when(entry.checked, |el| {
                    el.child(Icon::new(IconName::Check).small())
                })
                .when(show_pin, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("ctx-pin-{index}")))
                            .test_support()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(command) = &command_for_pin {
                                    this.toggle_shell_action_pin(command);
                                }
                                window.focus(&this.context.input.read(cx).focus_handle(cx), cx);
                                cx.notify();
                            }))
                            .text_color(rgb(0xf5b400))
                            .child(Icon::new(IconName::StarFill).small()),
                    )
                })
                .when(branch, |el| {
                    el.child(
                        Icon::new(if item.expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .small(),
                    )
                });
        div()
            .when(item.separator_before, |el| {
                el.child(
                    div()
                        .h(px(1.0))
                        .my(px(SEPARATOR_PADDING))
                        .bg(border_c(self.palette)),
                )
            })
            .child(row)
            .into_any_element()
    }

    /// Clipboard and edit actions as one row of icons. Each keeps its label and shortcut
    /// in a tooltip, and search still finds them by name.
    fn file_context_menu_icon_strip(
        &self,
        entries: Vec<ContextMenuEntry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let buttons = entries.into_iter().enumerate().map(|(index, entry)| {
            let (icon, tint) = context_menu_appearance(&entry, self.palette);
            let tip = if entry.shortcut.is_empty() {
                entry.label.clone()
            } else {
                format!("{}  ({})", entry.label, entry.shortcut)
            };
            div()
                .id(SharedString::from(format!("ctx-strip-{index}")))
                .test_support()
                .flex()
                .items_center()
                .justify_center()
                .size(px(STRIP_BUTTON))
                .rounded_md()
                .cursor_pointer()
                .text_color(if tint == text_dim(self.palette) {
                    text_main(self.palette)
                } else {
                    tint
                })
                .hover(|style| style.bg(crate::bg_hover(self.palette)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.invoke_context_menu_entry(entry.clone(), window, cx)
                }))
                .child(Icon::new(icon).small())
        });
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .px(px(6.0))
                    .pb(px(2.0))
                    .children(buttons),
            )
            .child(
                div()
                    .h(px(1.0))
                    .my(px(SEPARATOR_PADDING))
                    .bg(border_c(self.palette)),
            )
            .into_any_element()
    }

    pub(super) fn file_context_menu_strip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visible = self.context_menu_rows();
        let Some(menu) = self.context_menus.menu.as_ref() else {
            return div().into_any_element();
        };
        let loading = matches!(menu.shell_actions, ShellActions::Loading(_));
        let error = match &menu.shell_actions {
            ShellActions::Failed(error) => Some(error.clone()),
            _ => None,
        };
        let selected = self.context_menus.sel.min(visible.len().saturating_sub(1));
        let strip: Vec<_> = if self.context.text().trim().is_empty() {
            menu.file_entries
                .iter()
                .filter(|entry| entry.section == MenuSection::Strip)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let strip_height = if strip.is_empty() { 0.0 } else { STRIP_HEIGHT };
        let strip = (!strip.is_empty()).then(|| self.file_context_menu_icon_strip(strip, cx));
        let mut rows = Vec::new();
        let mut content_height: f32 = 0.0;
        for (index, item) in visible.iter().enumerate() {
            content_height += ROW_HEIGHT
                + if item.separator_before {
                    SEPARATOR_HEIGHT
                } else {
                    0.0
                };
            rows.push(self.file_context_menu_row(index, item, selected, cx));
        }
        for message in [
            loading.then_some("Loading Windows shell actions...".to_string()),
            error,
            (visible.is_empty() && !loading).then_some("No matching actions".into()),
        ]
        .into_iter()
        .flatten()
        {
            content_height += 28.0;
            rows.push(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child(message)
                    .into_any_element(),
            );
        }
        drop(visible);
        let Some(menu) = self.context_menus.menu.as_ref() else {
            return div().into_any_element();
        };
        let layout = MenuLayout::new(menu, window.bounds().size, content_height, strip_height);
        if !loading {
            if let Some(menu) = self.context_menus.menu.as_mut() {
                menu.popup_top = Some(layout.y);
            }
        }
        crate::overlay::popup_surface("context-menu-popup")
            .test_support()
            .absolute()
            .left(px(layout.x))
            .top(px(layout.y))
            .w(px(layout.width))
            .rounded_lg()
            .text_sm()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .pb_1()
            .child(
                div().px_1().pt_1().pb(px(3.0)).child(
                    Input::new(&self.context.input)
                        .small()
                        .appearance(false)
                        .bordered(false)
                        .prefix(Icon::new(IconName::Search).text_color(text_faint(self.palette)))
                        .suffix(
                            div()
                                .id("context-menu-close")
                                .cursor_pointer()
                                .text_color(text_faint(self.palette))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dismiss_context_menu(window, cx)
                                }))
                                .child(Icon::new(IconName::X).small()),
                        ),
                ),
            )
            .children(strip)
            .child(
                div()
                    .id("context-menu-list")
                    .h(px(layout.list_height))
                    .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                    .with_scroll_handle(self.context_menus.scroll.clone())
                    .id("context-menu-list-scroll")
                    .children(rows),
            )
            .into_any_element()
    }
}
