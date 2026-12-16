use super::*;
use crate::commands::Command;

impl Drift {
    pub(super) fn overlay_strip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        width: f32,
        height: f32,
    ) -> Option<AnyElement> {
        if self.overlays.is(Overlay::ContextMenu) {
            return None;
        }
        // The address selector is rendered above the workspace as a popup.
        if self.overlays.is(Overlay::Search) {
            return Some(self.search_strip(cx));
        }
        if self.overlays.is(Overlay::NamePrompt) {
            return Some(self.name_prompt_strip(cx));
        }
        if self.overlays.is(Overlay::Rename) {
            return Some(self.rename_strip(cx));
        }
        if self.overlays.is(Overlay::Options) {
            return Some(self.options_strip(window, cx, width, height));
        }
        None
    }

    fn title_bar_control_el(
        &self,
        id: &'static str,
        icon: IconName,
        area: WindowControlArea,
        action: fn(&mut Window),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_close = id == "window-close";
        let hover_bg = if is_close {
            rgb(0xc42b1c)
        } else {
            window_control_hover(self.palette)
        };
        motion::animated_hover(
            div().id(id),
            id,
            motion::transparent(),
            hover_bg,
            window,
            cx,
        )
        .w(TITLE_BAR_HEIGHT)
        .h_full()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .text_color(text_dim(self.palette))
        .hover(|style| {
            if is_close {
                style.text_color(rgb(0xffffff))
            } else {
                style.text_color(text_main(self.palette))
            }
        })
        .when(cfg!(target_os = "windows"), |element| {
            element.window_control_area(area)
        })
        .titlebar_control()
        .on_click(cx.listener(move |_, _, window, cx| {
            cx.stop_propagation();
            action(window);
        }))
        .child(Icon::new(icon).small())
        .into_any_element()
    }

    pub(super) fn title_bar_el(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let titlebar_left_padding = if cfg!(target_os = "macos") { 80.0 } else { 4.0 };
        let sidebar_header_width = (self.sidebar_width() - titlebar_left_padding - 36.0).max(28.0);
        let supported_controls = window.window_controls();
        let mut control_buttons = Vec::new();
        if supported_controls.minimize {
            control_buttons.push(self.title_bar_control_el(
                "window-minimize",
                IconName::WindowMinimize,
                WindowControlArea::Min,
                |window| window.minimize_window(),
                window,
                cx,
            ));
        }
        if supported_controls.maximize {
            control_buttons.push(self.title_bar_control_el(
                if window.is_maximized() {
                    "window-restore"
                } else {
                    "window-maximize"
                },
                if window.is_maximized() {
                    IconName::WindowRestore
                } else {
                    IconName::WindowMaximize
                },
                WindowControlArea::Max,
                toggle_window_zoom,
                window,
                cx,
            ));
        }
        control_buttons.push(self.title_bar_control_el(
            "window-close",
            IconName::WindowClose,
            WindowControlArea::Close,
            |window| window.remove_window(),
            window,
            cx,
        ));

        let controls_width = if !cfg!(target_os = "macos") && !cfg!(target_family = "wasm") {
            control_buttons.len() as f32 * f32::from(TITLE_BAR_HEIGHT)
        } else {
            0.0
        };
        // Tab strips line up with the panel cards below, which stop short of
        // the window edge by the workspace gutter.
        let tab_width =
            (f32::from(window.viewport_size().width) - self.sidebar_width() - WORKSPACE_GUTTER)
                .max(0.0);
        let tree = self.tree.clone();
        let titlebar_tabs = div()
            .id("titlebar-tab-strip")
            .flex()
            .h_full()
            .min_w(px(0.0))
            .flex_1()
            .child(self.titlebar_tabs_for_node(&tree, tab_width, controls_width, cx));

        div()
            .id("drift-titlebar")
            .flex()
            .flex_row()
            .items_center()
            .h(TITLE_BAR_HEIGHT)
            .flex_shrink_0()
            .pl(px(titlebar_left_padding))
            .bg(bg_ground(self.palette))
            .child(
                motion::animated_hover(
                    div().id("app-menu-button"),
                    "app-menu-button",
                    bg_tabbar(self.palette),
                    bg_hover(self.palette),
                    window,
                    cx,
                )
                .w(px(36.0))
                .h(px(28.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_color(text_dim(self.palette))
                .cursor_pointer()
                .when(self.settings.tooltips_enabled, |element| {
                    tooltip::attach(element, self.chrome.tooltip_layer.clone(), |window, cx| {
                        tooltip::command_tooltip("Menu", ["F10".to_string()]).build(window, cx)
                    })
                })
                .hover(|style| style.text_color(text_main(self.palette)))
                .titlebar_control()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.overlays
                        .set(Overlay::AppMenu, !this.overlays.is(Overlay::AppMenu));
                    cx.notify();
                }))
                .child(Icon::new(IconName::Menu).small()),
            )
            .child(
                div()
                    .id("titlebar-sidebar-region")
                    .w(px(sidebar_header_width))
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(window_chrome::drag_region("titlebar-sidebar-drag-space").min_w(px(0.0)))
                    .child(
                        motion::animated_hover(
                            div().id("titlebar-sidebar-toggle"),
                            "titlebar-sidebar-toggle",
                            motion::transparent(),
                            bg_hover(self.palette),
                            window,
                            cx,
                        )
                        .size(px(28.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .text_color(text_dim(self.palette))
                        .cursor_pointer()
                        .hover(|style| style.text_color(text_main(self.palette)))
                        .when(true, |el| {
                            self.control_tip(
                                el,
                                "Toggle Quick Access",
                                "sidebar.quick-access.toggle",
                            )
                        })
                        .titlebar_control()
                        .on_click(cx.listener(|this, _, _, cx| {
                            // This control is the "Toggle Quick Access" command:
                            // hide or restore the whole navigation section.
                            this.settings.quick_access_visible =
                                !this.settings.quick_access_visible;
                            this.save_settings();
                            cx.notify();
                        }))
                        .child(Icon::new(
                            if self.settings.quick_access_visible {
                                IconName::PanelLeftClose
                            } else {
                                IconName::PanelLeftOpen
                            },
                        )),
                    ),
            )
            .child(titlebar_tabs)
            .when(
                !cfg!(target_os = "macos") && !cfg!(target_family = "wasm"),
                |element| {
                    element.child(
                        div()
                            .id("window-controls")
                            .flex()
                            .flex_row()
                            .items_center()
                            .h_full()
                            .flex_shrink_0()
                            .children(control_buttons),
                    )
                },
            )
            .into_any_element()
    }

    fn app_menu_action_el(
        &mut self,
        id: &'static str,
        label: &'static str,
        shortcut: String,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu_id = SharedString::from(format!("app-menu-{id}"));
        motion::animated_hover(
            div().id(menu_id.clone()).test_support(),
            menu_id.clone(),
            motion::transparent(),
            bg_hover(self.palette),
            window,
            cx,
        )
        .flex()
        .flex_row()
        .items_center()
        .gap_4()
        .px_2()
        .py(px(5.0))
        .rounded_md()
        .text_sm()
        .text_color(text_main(self.palette))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.close_overlays();
            this.run_action(action, window, cx);
        }))
        .child(div().flex_1().child(label))
        .when(!shortcut.is_empty(), |element| {
            element.child(
                div()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child(shortcut),
            )
        })
        .into_any_element()
    }

    pub(super) fn app_menu_el(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let goto_shortcut = self
            .keymap
            .get(Command::GotoOpen)
            .map(|binding| format_shortcut_binding(binding))
            .unwrap_or_default();
        let command_shortcut = self
            .keymap
            .get(Command::PaletteOpen)
            .map(|binding| format_shortcut_binding(binding))
            .unwrap_or_default();
        let has_saved_layouts = !self.settings.saved_layouts.is_empty();
        let load_layout = motion::animated_hover(
            div().id("app-menu-load-layout").test_support(),
            "app-menu-load-layout",
            motion::transparent(),
            bg_hover(self.palette),
            window,
            cx,
        )
        .flex()
        .flex_row()
        .items_center()
        .gap_4()
        .px_2()
        .py(px(5.0))
        .rounded_md()
        .text_sm()
        .text_color(if has_saved_layouts {
            text_main(self.palette)
        } else {
            text_faint(self.palette)
        })
        .when(has_saved_layouts, |element| {
            element
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_overlays();
                    this.run_action("layout.load", window, cx);
                }))
        })
        .child(div().flex_1().child("Load Layout"))
        .when(!has_saved_layouts, |element| {
            element.child(div().text_xs().child("No saved layouts"))
        });

        // The popup surface occludes, so hovering the menu cannot reach the
        // sidebar or title-bar controls underneath (and their tooltips).
        overlay::popup_surface("app-menu")
            .absolute()
            .top(px(f32::from(TITLE_BAR_HEIGHT)))
            .left(px(6.0))
            .w(px(244.0))
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .child(self.app_menu_action_el("goto", "Go To", goto_shortcut, "goto.open", window, cx))
            .child(self.app_menu_action_el(
                "commands",
                "Commands",
                command_shortcut,
                "palette.open",
                window,
                cx,
            ))
            .child(div().h(px(1.0)).mx_2().my_1().bg(border_c(self.palette)))
            .child(load_layout)
            .child(self.app_menu_action_el(
                "save-layout",
                "Save Layout",
                String::new(),
                "layout.save",
                window,
                cx,
            ))
            .child(div().h(px(1.0)).mx_2().my_1().bg(border_c(self.palette)))
            .child(self.app_menu_action_el(
                "options",
                "Options",
                String::new(),
                "options.open",
                window,
                cx,
            ))
            .child(self.app_menu_action_el(
                "drift-setup",
                "Drift Setup...",
                String::new(),
                "setup.open",
                window,
                cx,
            ))
            .into_any_element()
    }
}
