mod columns;
mod photos;
mod tree;

use super::content_zoom::ZoomStepperModel;
use super::*;
use crate::details_columns::details_column_sort_key;
use crate::details_columns::normalize_details_column_order;
use crate::details_columns::normalize_details_column_widths;
use crate::details_columns::normalize_hidden_details_columns;
use crate::details_columns::this_pc_column_width;
use crate::details_columns::DETAILS_COLUMNS;
use crate::details_columns::DETAILS_COLUMN_OPTIONS;
use crate::details_columns::THIS_PC_COLUMNS;
use crate::drag_cue::drag_effect;
use crate::inline_rename::{grid_name_clamp, NameWrap};
use crate::listing_sort::group_label;

/// The miniature layout drawn beside each view choice. Every option gets its
/// own cue so the menu can be scanned without reading the labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewPreviewKind {
    ExtraLarge,
    Large,
    Medium,
    Small,
    List,
    Tree,
    Details,
    Columns,
    Photos,
}

/// Content zoom bounds, in percent. Panels store the offset from 100%.
pub(crate) const CONTENT_ZOOM_MIN: i32 = 50;
pub(crate) const CONTENT_ZOOM_MAX: i32 = 300;
/// Step used by the footer stepper, Ctrl-wheel and the zoom commands.
pub(crate) const CONTENT_ZOOM_STEP: i32 = 10;
/// Levels offered by the footer zoom menu, in percent.
pub(crate) const CONTENT_ZOOM_PRESETS: [i32; 7] = [50, 75, 100, 125, 150, 200, 300];

/// Key, label, applied view and preview for each footer view option, in menu order.
pub(crate) const VIEW_SELECTOR_CHOICES: [(&str, &str, ViewMode, ViewPreviewKind); 9] = [
    (
        "extra-large",
        "XL Icons",
        ViewMode::Grid,
        ViewPreviewKind::ExtraLarge,
    ),
    ("large", "L Icons", ViewMode::Grid, ViewPreviewKind::Large),
    ("medium", "M Icons", ViewMode::Grid, ViewPreviewKind::Medium),
    ("small", "S Icons", ViewMode::Grid, ViewPreviewKind::Small),
    (
        "photos",
        "Photos",
        ViewMode::Photos,
        ViewPreviewKind::Photos,
    ),
    ("list", "List", ViewMode::List, ViewPreviewKind::List),
    ("tree", "Tree", ViewMode::Tree, ViewPreviewKind::Tree),
    (
        "details",
        "Details",
        ViewMode::Details,
        ViewPreviewKind::Details,
    ),
    (
        "columns",
        "Columns",
        ViewMode::Columns,
        ViewPreviewKind::Columns,
    ),
];

/// Marks a folder whose size is still being calculated: three small dots in
/// the faint text colour that brighten in turn. Kept quiet on purpose, so a
/// listing full of pending folders does not pull the eye.
pub(crate) fn size_pending_dots(key: SharedString, palette: config::Resolved) -> AnyElement {
    const CYCLE_MS: u64 = 1800;
    // Each dot starts 250 ms after the one before it.
    const STAGGER: f32 = 250.0 / CYCLE_MS as f32;
    let color = text_faint(palette);
    div()
        .id(key.clone())
        .test_support()
        .flex()
        .items_center()
        .gap(px(3.0))
        .with_animation(
            key,
            gpui_kit::Animation::new(std::time::Duration::from_millis(CYCLE_MS))
                .repeat()
                .with_max_fps(24.0),
            move |row, progress| {
                row.children((0..3).map(|dot| {
                    div()
                        .size(px(3.0))
                        .rounded_full()
                        .bg(color)
                        .opacity(breathe((progress - dot as f32 * STAGGER).rem_euclid(1.0)))
                }))
            },
        )
        .into_any_element()
}

/// Opacity for one dot at phase `t` (0..1): rests at 0.25, eases up to 0.9 at
/// 35% of the cycle and back down by 70%.
fn breathe(t: f32) -> f32 {
    const REST: f32 = 0.25;
    const PEAK: f32 = 0.9;
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    let lift = if t < 0.35 {
        smooth(t / 0.35)
    } else if t < 0.7 {
        1.0 - smooth((t - 0.35) / 0.35)
    } else {
        0.0
    };
    REST + (PEAK - REST) * lift
}

fn preview_tile(size: f32, color: Rgba) -> AnyElement {
    div()
        .w(px(size))
        .h(px(size))
        .rounded(px(1.5))
        .bg(color)
        .into_any_element()
}

fn preview_bar(width: f32, color: Rgba) -> AnyElement {
    div()
        .w(px(width))
        .h(px(2.0))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

fn view_selector_preview_el(
    id: PanelId,
    key: &str,
    kind: ViewPreviewKind,
    selected: bool,
    palette: config::Resolved,
) -> AnyElement {
    let ink = if selected {
        accent(palette)
    } else {
        text_dim(palette)
    };
    let faint = if selected {
        accent(palette).alpha(0.45)
    } else {
        text_faint(palette)
    };
    let content = match kind {
        ViewPreviewKind::ExtraLarge => div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(preview_tile(12.0, ink))
            .child(preview_bar(10.0, faint))
            .into_any_element(),
        ViewPreviewKind::Large => div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(preview_tile(9.0, ink))
            .child(preview_bar(8.0, faint))
            .into_any_element(),
        ViewPreviewKind::Medium => div()
            .flex()
            .items_center()
            .gap_1()
            .child(preview_tile(6.0, ink))
            .child(preview_tile(6.0, ink))
            .into_any_element(),
        ViewPreviewKind::Small => div()
            .flex()
            .items_center()
            .gap_1()
            .child(preview_tile(4.0, ink))
            .child(preview_tile(4.0, ink))
            .child(preview_tile(4.0, ink))
            .into_any_element(),
        ViewPreviewKind::List => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(preview_tile(2.0, ink))
                    .child(preview_bar(12.0, faint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(preview_tile(2.0, ink))
                    .child(preview_bar(12.0, faint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(preview_tile(2.0, ink))
                    .child(preview_bar(12.0, faint)),
            )
            .into_any_element(),
        ViewPreviewKind::Tree => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(preview_bar(9.0, faint))
            .child(div().pl(px(4.0)).child(preview_bar(11.0, ink)))
            .child(div().pl(px(8.0)).child(preview_bar(8.0, ink)))
            .into_any_element(),
        ViewPreviewKind::Details => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(preview_bar(24.0, ink))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(preview_bar(8.0, faint))
                    .child(preview_bar(6.0, faint))
                    .child(preview_bar(5.0, faint)),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(preview_bar(10.0, faint))
                    .child(preview_bar(4.0, faint))
                    .child(preview_bar(5.0, faint)),
            )
            .into_any_element(),
        ViewPreviewKind::Columns => div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().w(px(7.0)).h(px(16.0)).rounded(px(1.5)).bg(ink))
            .child(div().w(px(7.0)).h(px(11.0)).rounded(px(1.5)).bg(faint))
            .child(div().w(px(7.0)).h(px(16.0)).rounded(px(1.5)).bg(ink))
            .into_any_element(),
        ViewPreviewKind::Photos => div()
            .flex()
            .items_end()
            .gap_1()
            .child(div().w(px(9.0)).h(px(14.0)).rounded(px(1.5)).bg(ink))
            .child(div().w(px(6.0)).h(px(9.0)).rounded(px(1.5)).bg(faint))
            .child(div().w(px(8.0)).h(px(12.0)).rounded(px(1.5)).bg(ink))
            .into_any_element(),
    };
    div()
        .id(SharedString::from(format!("p{id}-view-preview-{key}")))
        .test_support()
        .w(px(32.0))
        .h(px(22.0))
        .flex_shrink_0()
        .rounded_sm()
        .border_1()
        .border_color(if selected {
            accent(palette).alpha(0.7)
        } else {
            border_c(palette)
        })
        .bg(if selected {
            accent(palette).alpha(0.12)
        } else {
            bg_tabbar(palette)
        })
        .flex()
        .items_center()
        .justify_center()
        .child(content)
        .into_any_element()
}

impl Drift {
    pub(crate) fn panel_row_height(&self, id: PanelId) -> f32 {
        self.settings.row_h() * self.panels.get(&id).map_or(1.0, |p| p.content_scale())
    }

    pub(crate) fn panel_zoom(&mut self, id: PanelId, delta: i32, cx: &mut Context<Self>) {
        let Some(percent) = self.panels.get(&id).map(|p| 100 + p.content_zoom) else {
            return;
        };
        self.panel_set_zoom_percent(id, percent + delta, cx);
    }

    /// Sets a panel's content zoom as a percentage, clamped to
    /// `CONTENT_ZOOM_MIN`..=`CONTENT_ZOOM_MAX`. The panel stores the offset
    /// from 100%.
    pub(crate) fn panel_set_zoom_percent(
        &mut self,
        id: PanelId,
        percent: i32,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.panels.get_mut(&id) {
            panel.content_zoom = percent.clamp(CONTENT_ZOOM_MIN, CONTENT_ZOOM_MAX) - 100;
        }
        self.save_layout();
        cx.notify();
    }

    pub(crate) fn panel_toggle_subfolders(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get_mut(&id) {
            if panel
                .current_path
                .as_deref()
                .is_none_or(fs::is_recycle_bin_path)
            {
                return;
            }
            panel.listing.include_subfolders = !panel.listing.include_subfolders;
            panel.listing.descendants = None;
            panel.listing.pending_scope_selection = None;
            panel.selection.clear();
            panel.preview = None;
        }
        self.save_layout();
        cx.notify();
    }

    pub(crate) fn navigate_breadcrumb(&mut self, id: PanelId, key: &str, cx: &mut Context<Self>) {
        if self
            .panels
            .get(&id)
            .is_none_or(|p| p.current == key || self.tab_locked(id, p.active_tab))
        {
            return;
        }
        let child = self.panels.get(&id).and_then(|p| {
            let crumbs = p.crumbs();
            let index = crumbs.iter().position(|crumb| crumb == key)?;
            crumbs.get(index + 1).cloned()
        });
        self.panel_navigate(id, key, cx);
        if let Some(child) = child {
            if key == "This PC" {
                let selected = self.panel_entries(id).iter().position(|entry| {
                    entry
                        .path
                        .as_ref()
                        .is_some_and(|path| path.to_string_lossy().eq_ignore_ascii_case(&child))
                });
                if let Some(index) = selected {
                    self.set_panel_selection(id, &[index], Some(index));
                    if let Some(panel) = self.panels.get_mut(&id) {
                        panel.pending_selection_reveal = true;
                    }
                }
            } else if let Some(name) = child
                .trim_end_matches(['\\', '/'])
                .rsplit(['\\', '/'])
                .next()
            {
                self.select_panel_child(id, Path::new(key), name, false);
            }
        }
    }

    pub(crate) fn open_address_selector(
        &mut self,
        id: PanelId,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = id;
        self.run_action("goto.open", window, cx);
        self.goto_state.inline = Some(id);
        let mut path = target.to_string();
        if (Path::new(&path).is_absolute() || fs::unc_server_path(Path::new(&path)).is_some())
            && !path.ends_with(['\\', '/'])
        {
            path.push(std::path::MAIN_SEPARATOR);
        }
        self.goto_state.query.set_text(path.clone());
        self.goto_state.selection_active = false;
        // Edited in place, so the cursor waits at the end of the path:
        // typing narrows to that folder's children instead of replacing it.
        self.goto_state.query.input.update(cx, |state, cx| {
            state.set_value(path, window, cx);
            let end = state.value().len();
            state.set_selected_range(end..end, cx);
        });
        cx.notify();
    }

    fn begin_breadcrumb_press(
        &mut self,
        id: PanelId,
        target: String,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.breadcrumb_hold_task = None;
        self.breadcrumb_press = Some(BreadcrumbPress {
            panel: id,
            target,
            origin,
            opened: false,
        });
        let identity = self
            .panels
            .get(&id)
            .map(|p| (p.tabs.id(p.active_tab), p.current.clone()));
        self.breadcrumb_hold_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(BREADCRUMB_HOLD_DELAY).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(mut press) = this.breadcrumb_press.take() else {
                    return;
                };
                let unchanged = this
                    .panels
                    .get(&press.panel)
                    .map(|p| (p.tabs.id(p.active_tab), p.current.clone()))
                    == identity;
                if unchanged && window.is_window_active() {
                    this.open_address_selector(press.panel, &press.target, window, cx);
                    press.opened = true;
                    this.breadcrumb_press = Some(press);
                }
                this.breadcrumb_hold_task = None;
            });
        }));
    }

    /// A breadcrumb segment as a drop target for its folder: highlighted
    /// while a file drag is over it, then copy/move/shortcut by modifiers
    /// (see `drag_cue`), or the right-drag menu.
    fn breadcrumb_drop_target(
        &self,
        element: Stateful<Div>,
        id: PanelId,
        folder: PathBuf,
        view: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.palette;
        let internal = folder.clone();
        let external = folder.clone();
        let element = element
            .drag_over::<FileDrag>(move |style, _, _, _| {
                style
                    .bg(accent(palette).alpha(0.18))
                    .text_color(text_main(palette))
            })
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style
                    .bg(accent(palette).alpha(0.18))
                    .text_color(text_main(palette))
            })
            .on_drop({
                let view = view.clone();
                move |payload: &FileDrag, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.queue_drag_drop(
                            crate::portable_ui::drag_sources(payload),
                            internal.clone(),
                            drag_effect(window.modifiers(), fs::TransferMode::Move),
                        );
                        cx.notify();
                    });
                }
            })
            .on_drop(move |paths: &ExternalPaths, window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.queue_drag_drop(
                        paths.paths().to_vec(),
                        external.clone(),
                        drag_effect(window.modifiers(), fs::TransferMode::Copy),
                    );
                    cx.notify();
                });
            });
        self.folder_drop_target(element, id, Some(folder), true, true, cx)
    }

    pub(super) fn crumb_els(&self, id: PanelId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        let crumbs = if self.settings.show_path_breadcrumbs {
            panel.visited_crumbs()
        } else {
            panel.crumbs()
        };
        let current = panel.crumbs();
        let active_index = crumbs
            .iter()
            .position(|key| key == &panel.current)
            .unwrap_or(current.len().saturating_sub(1));
        let first_visible =
            compact_breadcrumb_start(&crumbs, active_index, self.settings.compact_paths);
        let mut elements = Vec::new();
        for (i, key) in crumbs.iter().enumerate().skip(first_visible) {
            let target = key.clone();
            let press_target = key.clone();
            let menu_target = key.clone();
            let middle_target = key.clone();
            let group = SharedString::from(format!("p{id}-crumb-group-{i}"));
            let menu_open = self.breadcrumb_menu_matches(id, key);
            // Drive roots read as `C:` so the path reads like one, `C:\src`.
            let drive_root = key.len() == 3 && key.as_bytes()[1] == b':';
            let shown = if drive_root {
                key[..2].to_ascii_uppercase()
            } else {
                self.path_short_label(key)
            };
            let in_path = Path::new(key.as_str()).is_absolute();
            let segment = div()
                .id(SharedString::from(format!("p{id}-crumb-{i}")))
                .test_support()
                .when(i == active_index, |el| el.font_weight(FontWeight::SEMIBOLD))
                .px(px(3.0))
                .min_w(px(0.0))
                .truncate()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if !event.modifiers.modified() {
                            this.begin_breadcrumb_press(
                                id,
                                press_target.clone(),
                                event.position,
                                window,
                                cx,
                            );
                        }
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.breadcrumb_hold_task = None;
                    if this.breadcrumb_press.take().is_some_and(|press| {
                        press.opened && press.panel == id && press.target == target
                    }) {
                        return;
                    }
                    this.active = id;
                    if event.modifiers().control {
                        this.open_location_tab(id, &target, window, cx);
                    } else if this.panels.get(&id).is_some_and(|p| p.current == target) {
                        // The current folder has nowhere to go, so its
                        // segment opens the address for editing instead.
                        this.open_address_selector(id, &target, window, cx);
                    } else {
                        this.navigate_breadcrumb(id, &target, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_location_tab(id, &middle_target, window, cx);
                    }),
                )
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                        // Ending a right-button file drag here opens the drop
                        // menu (at the root), not the path menu.
                        if this.right_drag_active() {
                            return;
                        }
                        cx.stop_propagation();
                        this.show_breadcrumb_menu(
                            id,
                            menu_target.clone(),
                            false,
                            (event.position.x.into(), event.position.y.into()),
                            window,
                            cx,
                        );
                    }),
                );
            let segment = self
                .info_tip(
                    segment,
                    vec![key.clone()],
                    vec![
                        ("Show Path Options".into(), vec!["MouseRight".into()]),
                        (
                            "Open Folder In Tab".into(),
                            vec!["ctrl-MouseLeft".into(), "MouseMiddle".into()],
                        ),
                    ],
                    true,
                )
                .child(shown);
            let parent = key.clone();
            let separator = self.info_tip(div()
                .id(SharedString::from(format!("p{id}-crumb-dropdown-{i}")))
                .test_support().px_1().flex_shrink_0().cursor_pointer()
                // After the current folder the dropdown only shows on hover,
                // so it keeps its padding tight against the filter prompt.
                .when(i + 1 == crumbs.len() && !menu_open, |el| el.px(px(1.0)).invisible().group_hover(group.clone(), |style| style.visible()))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_breadcrumb_menu(id, parent.clone(), true, (event.position().x.into(), event.position().y.into()), window, cx);
                })), vec![key.clone()], vec![self.tooltip_command("Open Folder Dropdown", "navigation.folder-dropdown")], true)
                .text_color(if menu_open { rgb(0xffffff) } else { text_faint(self.palette) })
                .child(if menu_open {
                    "⌄"
                } else if in_path {
                    "\\"
                } else {
                    "›"
                });
            // Real folders in the path accept file drops, like folder rows.
            // Virtual locations (This PC, the Recycle Bin) do not.
            let drop_folder = Some(PathBuf::from(key.as_str()))
                .filter(|path| path.is_absolute() && !fs::is_recycle_bin_path(path));
            let view_entity = cx.entity();
            let measures = self.layout_cache.measures(id);
            let bounds = measures.breadcrumb_bounds.clone();
            let bounds_key = key.clone();
            let dropdown_anchor = measures.breadcrumb_dropdown_anchor.clone();
            elements.push(
                div()
                    .id(SharedString::from(format!("p{id}-crumb-wrap-{i}")))
                    .group(group)
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .min_w(px(0.0))
                    .rounded(px(5.0))
                    .when(menu_open, |el| el.bg(accent(self.palette)))
                    .text_color(if menu_open {
                        rgb(0xffffff)
                    } else if i > active_index {
                        text_faint(self.palette)
                    } else if i == active_index {
                        text_main(self.palette)
                    } else {
                        text_dim(self.palette)
                    })
                    .when(!menu_open, |el| {
                        el.hover(|style| style.bg(bg_main(self.palette)))
                    })
                    .when_some(drop_folder, |element, folder| {
                        self.breadcrumb_drop_target(element, id, folder, view_entity.clone(), cx)
                    })
                    .child(segment)
                    .child(separator)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |rect, _, _, _| {
                                bounds.borrow_mut().insert(bounds_key.clone(), rect);
                                if i == active_index {
                                    dropdown_anchor.set((rect.left().into(), rect.bottom().into()));
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .into_any_element(),
            );
        }
        elements
    }

    // Row state and drag-selection context are captured independently by the UI callbacks.
    #[allow(clippy::too_many_arguments)]
    fn file_selection_checkbox_el(
        id: PanelId,
        idx: usize,
        hover_group: SharedString,
        is_selected: bool,
        selection_order: Rc<Vec<usize>>,
        show_selection_boxes: bool,
        cx: &mut Context<Self>,
        palette: config::Resolved,
    ) -> AnyElement {
        let sweep_order = selection_order;
        selection_indicator::checkbox(
            SharedString::from(format!("p{id}-check-{idx}")),
            is_selected,
            palette,
        )
        .group(hover_group.clone())
        .when(!is_selected, |el| {
            el.invisible()
                .group_hover(hover_group, |style| style.visible())
        })
        .when(!show_selection_boxes, |el| el.invisible())
        .when(show_selection_boxes, |el| {
            el.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.gestures.selection_sweep = Some(SelectionSweep {
                        panel_id: id,
                        start_idx: idx,
                        last_idx: idx,
                        select: !is_selected,
                        start_x: f32::from(event.position.x),
                        start_y: f32::from(event.position.y),
                        order: sweep_order.as_ref().clone(),
                    });
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if let ClickEvent::Mouse(mouse) = event {
                    let dx = f32::from(mouse.up.position.x) - f32::from(mouse.down.position.x);
                    let dy = f32::from(mouse.up.position.y) - f32::from(mouse.down.position.y);
                    if dx * dx + dy * dy >= 16.0 {
                        return;
                    }
                }
                window.focus(&this.chrome.focus_handle, cx);
                this.panel_toggle_selection(id, idx, cx);
            }))
        })
        .test_support()
        .into_any_element()
    }

    // Tree path identity and sweep state are separate callback inputs for this element.
    #[allow(clippy::too_many_arguments)]
    fn tree_selection_checkbox_el(
        id: PanelId,
        idx: usize,
        path: PathBuf,
        hover_group: SharedString,
        is_selected: bool,
        selection_order: Rc<Vec<PathBuf>>,
        show_selection_boxes: bool,
        cx: &mut Context<Self>,
        palette: config::Resolved,
    ) -> AnyElement {
        let sweep_order = selection_order;
        let click_path = path.clone();
        selection_indicator::checkbox(
            SharedString::from(format!("tree-check-{id}-{idx}")),
            is_selected,
            palette,
        )
        .mr_1()
        .group(hover_group.clone())
        .when(!is_selected, |element| {
            element
                .invisible()
                .group_hover(hover_group, |style| style.visible())
        })
        .when(!show_selection_boxes, |element| element.invisible())
        .when(show_selection_boxes, |element| {
            element
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.gestures.tree_selection_sweep = Some(TreeSelectionSweep {
                            panel_id: id,
                            start_idx: idx,
                            last_idx: idx,
                            select: !is_selected,
                            start_x: f32::from(event.position.x),
                            start_y: f32::from(event.position.y),
                            order: sweep_order.as_ref().clone(),
                        });
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if let ClickEvent::Mouse(mouse) = event {
                        let dx = f32::from(mouse.up.position.x) - f32::from(mouse.down.position.x);
                        let dy = f32::from(mouse.up.position.y) - f32::from(mouse.down.position.y);
                        if dx * dx + dy * dy >= 16.0 {
                            return;
                        }
                    }
                    window.focus(&this.chrome.focus_handle, cx);
                    this.panel_select_tree_path(
                        id,
                        &click_path,
                        Modifiers {
                            control: true,
                            ..Default::default()
                        },
                        cx,
                    );
                }))
        })
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn column_selection_checkbox_el(
        id: PanelId,
        column_idx: usize,
        row_idx: usize,
        parent: PathBuf,
        path: PathBuf,
        hover_group: SharedString,
        is_selected: bool,
        show_selection_boxes: bool,
        cx: &mut Context<Self>,
        palette: config::Resolved,
    ) -> AnyElement {
        let click_parent = parent.clone();
        let click_path = path.clone();
        selection_indicator::checkbox(
            SharedString::from(format!("p{id}-column-check-{column_idx}-{row_idx}")),
            is_selected,
            palette,
        )
        .group(hover_group.clone())
        .when(!is_selected, |element| {
            element
                .invisible()
                .group_hover(hover_group, |style| style.visible())
        })
        .when(!show_selection_boxes, |element| element.invisible())
        .when(show_selection_boxes, |element| {
            element
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.chrome.focus_handle, cx);
                    this.panel_select_column_path(id, &click_parent, &click_path, true, cx);
                }))
        })
        .test_support()
        .into_any_element()
    }

    fn selection_bounds_tracker(&self, id: PanelId, idx: usize) -> AnyElement {
        let tracked_bounds = self.gestures.selection_bounds.clone();
        canvas(
            |_, _, _| (),
            move |item_bounds, _, _, _| {
                tracked_bounds.borrow_mut().insert((id, idx), item_bounds);
            },
        )
        .absolute()
        .inset_0()
        .size_full()
        .into_any_element()
    }

    fn group_header_el(&self, id: PanelId, label: String, cx: &mut Context<Self>) -> AnyElement {
        let collapsed = self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.collapsed_groups.contains(&label));
        let width = if self
            .panels
            .get(&id)
            .is_some_and(|panel| panel.view_options.view == ViewMode::List)
        {
            LIST_VIEW_COLUMN_WIDTH
        } else {
            720.0
        };
        let click_label = label.clone();
        div()
            .id(SharedString::from(format!("group-{id}-{label}")))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w(px(width))
            .when(
                self.panels
                    .get(&id)
                    .is_some_and(|panel| panel.view_options.view == ViewMode::Details),
                |element| element.h(px(self.panel_row_height(id))).flex_shrink_0(),
            )
            .px_2()
            .py_1()
            .mt_1()
            .border_b_1()
            .border_color(border_c(self.palette))
            .text_xs()
            .text_color(text_dim(self.palette))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.gestures.selection_row_pressed = Some(id);
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.panel_toggle_group(id, click_label.clone(), cx)
            }))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .small(),
            )
            .child(label)
            .test_support()
            .into_any_element()
    }

    pub(super) fn content_el(
        &mut self,
        id: PanelId,
        list_content_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view_mode = self
            .panels
            .get(&id)
            .map_or(ViewMode::Details, |panel| panel.view_options.view);
        let content = if view_mode == ViewMode::Columns {
            self.columns_content_el(id, cx)
        } else if view_mode == ViewMode::Photos {
            self.photos_content_el(id, cx)
        } else if view_mode == ViewMode::Tree {
            self.tree_content_el(id, cx)
        } else if view_mode == ViewMode::List {
            self.list_content_el(id, list_content_height, cx)
        } else {
            self.content_el_standard(id, cx)
        };
        let folder = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone());
        let parent_folder = folder.clone();
        let double_click_to_parent = self.settings.double_click_to_parent;
        let list_viewport_bounds = self.list_viewport_bounds.clone();
        let portable_state = self.portable_empty_state(id);
        let empty_state = self.panels.get(&id).and_then(|panel| {
            if panel.has_visible_entries(&self.datasets)
                || view_mode == ViewMode::Columns
                || portable_state.is_some()
            {
                return None;
            }
            if folder
                .as_deref()
                .is_some_and(|path| self.backend.read_dir_error(path).is_some())
            {
                return None;
            }
            let loading = folder
                .as_deref()
                .is_some_and(|path| self.directory_read_pending(path))
                || (panel.listing.include_subfolders
                    && panel
                        .listing
                        .descendants
                        .as_ref()
                        .is_none_or(|scan| scan.scanning));
            let filtered = !panel.listing.file_query.is_empty()
                || panel.listing.filter != FilterMode::All
                || !panel.listing.show_files
                || !panel.listing.show_folders;
            Some((
                if loading {
                    "Reading folder…"
                } else if filtered {
                    "No items match your filters."
                } else {
                    "This folder is empty."
                },
                filtered && !loading,
            ))
        });
        let zoom_view = cx.entity().downgrade();
        let zoom_listener = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let view = zoom_view.clone();
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && event.modifiers.control
                        && bounds.contains(&event.position)
                    {
                        let delta = match event.delta {
                            ScrollDelta::Lines(d) => d.y,
                            ScrollDelta::Pixels(d) => f32::from(d.y),
                        };
                        if delta != 0.0 {
                            let _ = view.update(cx, |this, cx| {
                                this.panel_zoom(
                                    id,
                                    if delta > 0.0 {
                                        CONTENT_ZOOM_STEP
                                    } else {
                                        -CONTENT_ZOOM_STEP
                                    },
                                    cx,
                                )
                            });
                        }
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_full();
        div()
            .id(SharedString::from(format!("p{id}-content-background")))
            .text_size(px(self.settings.rem_size_px()
                * self.panels.get(&id).map_or(1.0, |p| p.content_scale())))
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(content)
            .when_some(portable_state, |element, (message, action)| {
                element.child(
                    div()
                        .absolute()
                        .top(px(72.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(text_faint(self.palette))
                        .child(
                            div()
                                .id(SharedString::from(format!("p{id}-portable-state")))
                                .test_support()
                                .max_w(px(420.0))
                                .px_3()
                                .text_center()
                                .child(message),
                        )
                        .when_some(action, |element, label| {
                            element.child(
                                div()
                                    .id(SharedString::from(format!("p{id}-portable-state-action")))
                                    .test_support()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(border_c(self.palette))
                                    .text_color(text_main(self.palette))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(bg_hover(self.palette)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.portable_empty_state_action(id, window, cx);
                                    }))
                                    .child(label),
                            )
                        })
                        .with_animation(
                            SharedString::from(format!("p{id}-portable-state-enter")),
                            motion::entrance_animation(),
                            |element, progress| {
                                element
                                    .opacity(progress)
                                    .top(px(72.0 + motion::entrance_offset(progress)))
                            },
                        ),
                )
            })
            .when_some(empty_state, |element, (message, clear_filters)| {
                element.child(
                    div()
                        .absolute()
                        .top(px(72.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(text_faint(self.palette))
                        .child(div().px_3().text_center().child(message))
                        .when(clear_filters, |element| {
                            element.child(
                                div()
                                    .id(SharedString::from(format!("p{id}-clear-filters")))
                                    .test_support()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .text_color(accent(self.palette))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(bg_hover(self.palette)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(panel) = this.panels.get_mut(&id) {
                                            panel.listing.file_query.clear();
                                            panel.listing.filter = FilterMode::All;
                                            panel.listing.show_files = true;
                                            panel.listing.show_folders = true;
                                            panel.listing.file_filter.update(cx, |input, cx| {
                                                input.set_value("", window, cx)
                                            });
                                        }
                                        this.save_layout();
                                        window.focus(&this.chrome.focus_handle, cx);
                                        cx.notify();
                                    }))
                                    .child("Clear filters"),
                            )
                        }),
                )
            })
            .child(zoom_listener)
            .child(list_viewport_tracker(list_viewport_bounds, id))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if !double_click_to_parent || !Self::is_double_click(event) {
                    return;
                }
                cx.stop_propagation();
                let Some(current) = parent_folder.as_deref() else {
                    return;
                };
                let Some(parent) = current.parent().filter(|parent| *parent != current) else {
                    return;
                };
                this.panel_navigate_path(id, parent, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(folder) = folder.clone() {
                        this.defer_context_menu(id, Some(folder), cx);
                    }
                }),
            )
            .into_any_element()
    }

    fn directory_error_el(
        &self,
        id: PanelId,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let error = self.backend.read_dir_error(path)?;
        let retry_path = path.to_path_buf();
        let bookmarked = self.is_bookmarked(path);
        let remove_path = path.to_path_buf();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .text_size(px(self.settings.rem_size_px()
                    * 0.875
                    * self.panels.get(&id).map_or(1.0, |p| p.content_scale())))
                .text_color(text_dim(self.palette))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, _| {
                        this.gestures.selection_row_pressed = Some(id);
                    }),
                )
                .child(format!("Could not read this folder: {error}"))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "p{id}-retry-directory-{}",
                            path.display()
                        )))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(border_c(self.palette))
                        .text_color(text_main(self.palette))
                        .cursor_pointer()
                        .hover(|style| style.bg(bg_hover(self.palette)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.panel_retry_directory(id, retry_path.clone(), cx);
                        }))
                        .child("Retry"),
                )
                // A bookmarked folder that can't be read is most often one that
                // was deleted; offer to drop the bookmark right here.
                .when(bookmarked, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!(
                                "p{id}-remove-unreadable-bookmark"
                            )))
                            .test_support()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(border_c(self.palette))
                            .text_color(text_main(self.palette))
                            .cursor_pointer()
                            .hover(|style| style.bg(bg_hover(self.palette)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_bookmark_path(&remove_path, cx);
                                cx.notify();
                            }))
                            .child("Remove bookmark"),
                    )
                })
                .into_any_element(),
        )
    }

    fn tree_directory_error_el(
        &self,
        id: PanelId,
        path: &Path,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let error = self.backend.read_dir_error(path)?;
        let retry_path = path.to_path_buf();
        Some(
            div()
                .id(SharedString::from(format!(
                    "tree-directory-error-{id}-{}",
                    path.display()
                )))
                .flex()
                .flex_row()
                .w_full()
                .items_center()
                .gap_2()
                .h(px(self.panel_row_height(id)))
                .pl(px(8.0 + depth as f32 * 17.0))
                .pr_2()
                .text_xs()
                .text_color(text_dim(self.palette))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .max_w(px(520.0))
                        .truncate()
                        .child(format!("Could not read this folder: {error}")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "tree-retry-directory-{id}-{}",
                            path.display()
                        )))
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(border_c(self.palette))
                        .text_color(text_main(self.palette))
                        .cursor_pointer()
                        .hover(|style| style.bg(bg_hover(self.palette)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.panel_retry_directory(id, retry_path.clone(), cx);
                        }))
                        .child("Retry"),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn panel_file_label(
        &self,
        id: PanelId,
        name: &str,
        folder: bool,
        extensions: bool,
        path: Option<&Path>,
    ) -> String {
        let label = display_file_name(name, folder, extensions);
        let Some(panel) = self
            .panels
            .get(&id)
            .filter(|p| p.listing.include_subfolders)
        else {
            return label;
        };
        let parent = path
            .and_then(Path::parent)
            .and_then(|p| p.strip_prefix(panel.current_path.as_ref()?).ok());
        match parent.filter(|p| !p.as_os_str().is_empty()) {
            Some(parent) => format!("{label}  ›  {}", parent.display()),
            None => label,
        }
    }

    fn list_content_el(
        &mut self,
        id: PanelId,
        list_content_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let devices = self.locations.devices.clone();
        let palette = self.palette;
        let show_file_extensions = self.settings.show_file_extensions;
        let selection_boxes_setting = self.settings.show_selection_boxes;
        let scroll_path = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone());
        let scroll_area_id = scroll_path.as_deref().map_or_else(
            || SharedString::from(format!("p{id}-list-area-scroll-virtual")),
            |path| panel_path_scroll_id(id, "list-area", path),
        );
        let scroll_root_id = scroll_path.as_deref().map_or_else(
            || SharedString::from(format!("p{id}-list-root-scroll-virtual")),
            |path| panel_path_scroll_id(id, "list-root", path),
        );
        // Already in group order (one sort inside `panel_grouped_rows`).
        let rows = self.panel_grouped_rows(id);
        let group_by = self
            .panels
            .get(&id)
            .map_or(GroupBy::None, |panel| panel.view_options.group_by);
        let collapsed = self
            .panels
            .get(&id)
            .map(|panel| panel.collapsed_groups.clone())
            .unwrap_or_default();
        let selection_order: Rc<Vec<usize>> = Rc::new(
            rows.iter()
                .filter(|(_, entry)| match group_label(entry, group_by) {
                    Some(label) => !collapsed.contains(&label),
                    None => true,
                })
                .map(|(idx, _)| *idx)
                .collect(),
        );
        let selected_rows = self.panel_selected_rows(id);
        let selected_folders: Vec<PathBuf> = selected_rows
            .iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(path, _)| path.clone())
            .collect();
        let selected_paths: Vec<PathBuf> =
            selected_rows.into_iter().map(|(path, _)| path).collect();
        let selected_portable = self.panel_selected_portable(id);
        let show_selection_boxes = selection_indicator::should_show_checkbox(
            selection_boxes_setting,
            selected_paths.len(),
        );
        let current_dir = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone());
        let view_entity = cx.entity();
        let row_h = self.panel_row_height(id);
        #[derive(Clone)]
        enum ListItem {
            Group(String),
            File(usize),
            Error,
        }
        let rows_per_column = (list_content_height / row_h).floor().max(1.0) as usize;
        let folder_order = self
            .panels
            .get(&id)
            .map_or(FolderOrder::FoldersFirst, |panel| {
                panel.view_options.folder_order
            });
        let separate_folder_file_columns =
            group_by == GroupBy::None && folder_order != FolderOrder::Mixed;
        let mut grouped = Vec::new();
        let mut folders = Vec::new();
        let mut files = Vec::new();
        let mut last_group = None;
        for (index, (_, entry)) in rows.iter().enumerate() {
            if let Some(label) = group_label(entry, group_by) {
                if last_group.as_ref() != Some(&label) {
                    grouped.push(ListItem::Group(label.clone()));
                    last_group = Some(label.clone());
                }
                if collapsed.contains(&label) {
                    continue;
                }
            }
            if separate_folder_file_columns {
                if entry.is_folder {
                    folders.push(ListItem::File(index));
                } else {
                    files.push(ListItem::File(index));
                }
            } else {
                grouped.push(ListItem::File(index));
            }
        }
        let mut columns: Vec<Vec<ListItem>> = Vec::new();
        if separate_folder_file_columns {
            let sections = if folder_order == FolderOrder::FilesFirst {
                [files, folders]
            } else {
                [folders, files]
            };
            for section in sections {
                columns.extend(section.chunks(rows_per_column).map(|items| items.to_vec()));
            }
        } else {
            columns.extend(grouped.chunks(rows_per_column).map(|items| items.to_vec()));
        }
        let mut error = current_dir
            .as_deref()
            .and_then(|path| self.directory_error_el(id, path, cx));
        if error.is_some() {
            columns.push(vec![ListItem::Error]);
        }
        let column_width = LIST_VIEW_COLUMN_WIDTH + 8.0;
        let list_view = view_entity.clone();
        let row_view = view_entity.clone();
        let virtual_content = virtual_rows::virtual_columns(
            columns.len(),
            column_width,
            list_content_height,
            move |range, window, cx| {
                list_view.update(cx, move |this, cx| {
                    let mut rendered = Vec::with_capacity(range.len());
                    for column in range {
                        let mut elements = Vec::with_capacity(columns[column].len());
                        for item in &columns[column] {
                            let row_index = match item {
                                ListItem::Group(label) => {
                                    elements.push(
                                        div()
                                            .h(px(row_h))
                                            .flex_shrink_0()
                                            .child(this.group_header_el(id, label.clone(), cx))
                                            .into_any_element(),
                                    );
                                    continue;
                                }
                                ListItem::Error => {
                                    elements.extend(error.take());
                                    continue;
                                }
                                ListItem::File(index) => *index,
                            };
                            let (idx, entry) = rows[row_index].clone();
                            let path = row_target_path(current_dir.as_deref(), &entry);
                            let is_selected = this
                                .panels
                                .get(&id)
                                .is_some_and(|panel| panel.is_entry_selected(&entry));
                            let is_folder = entry.is_folder;
                            let name = entry.view.name.clone();
                            let icon_group = SharedString::from(format!("p{id}-list-icon-{idx}"));
                            let is_pending_cut = path
                                .as_deref()
                                .is_some_and(|path| this.is_pending_cut_path(path));
                            let is_recent = path
                                .as_deref()
                                .is_some_and(|path| this.is_recent_item(path));
                            let shell_icon = this.resolved_shell_icon_for(
                                name.as_ref(),
                                is_folder,
                                path.as_deref(),
                                entry.modified_time,
                                entry.size_bytes,
                            );
                            let is_shortcut = !is_folder && Self::is_shortcut_name(name.as_ref());
                            let drag_folders: Vec<PathBuf> = if is_selected {
                                selected_folders.clone()
                            } else if is_folder {
                                path.iter().cloned().collect()
                            } else {
                                Vec::new()
                            };
                            let drag_paths = if is_selected {
                                selected_paths.clone()
                            } else {
                                path.into_iter().collect()
                            };
                            let drag = FileDrag {
                                paths: drag_paths,
                                folders: drag_folders,
                                portable: crate::portable_ui::drag_items(
                                    &entry,
                                    is_selected,
                                    &selected_portable,
                                ),
                            };
                            let target_path = row_target_path(current_dir.as_deref(), &entry);
                            let drop_target = target_path.clone();
                            let drop_is_folder = is_folder;
                            let portable_drop_target = if is_folder {
                                entry.portable_target.clone()
                            } else {
                                None
                            };

                            // Resolve `.lnk` targets on demand. The first frame
                            // shows the ordinary icon; the result arrives via
                            // the backend poll and swaps in the target icon and
                            // its faint path suffix.
                            let (shortcut_label, display_icon) = if is_shortcut {
                                let target = target_path
                                    .as_deref()
                                    .and_then(|path| this.shortcut_target_for(path));
                                let icon = target_path
                                    .as_deref()
                                    .and_then(|path| this.shortcut_icon_for(path));
                                (
                                    target.map(|target| shortcut_target_label(&target)),
                                    icon.or(shell_icon),
                                )
                            } else {
                                (None, shell_icon)
                            };

                            let row = div()
                                .id(SharedString::from(format!("p{id}-list-row-{idx}")))
                                .relative()
                                .flex()
                                .flex_row()
                                .items_center()
                                .w(px(LIST_VIEW_COLUMN_WIDTH))
                                .h(px(row_h))
                                .flex_shrink_0()
                                .px_2()
                                .mx_1()
                                .rounded(px(4.0))
                                .bg(if is_selected {
                                    bg_selection(palette)
                                } else {
                                    bg_main(palette)
                                })
                                .border_1()
                                .border_color(if is_selected {
                                    bg_selection(palette)
                                } else {
                                    bg_main(palette)
                                })
                                .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                                .text_color(text_main(palette))
                                .text_size(px(this.settings.rem_size_px()
                                    * 0.875
                                    * this.panels.get(&id).map_or(1.0, |p| p.content_scale())))
                                .cursor_pointer()
                                .hover(|style| {
                                    if is_selected {
                                        style
                                    } else {
                                        style.bg(bg_hover(palette))
                                    }
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        this.gestures.selection_row_pressed = Some(id);
                                        if this.settings.act_on_press {
                                            this.active = id;
                                            window.focus(&this.chrome.focus_handle, cx);
                                            this.panel_click_row(id, idx, event.modifiers, cx);
                                            if Self::should_open_on_press(
                                                this.settings.single_click_to_open,
                                                event.click_count,
                                            ) {
                                                this.panel_open_selected(id, cx);
                                            }
                                        }
                                    }),
                                )
                                .on_mouse_move(cx.listener(
                                    move |this, event: &MouseMoveEvent, _, cx| {
                                        this.update_selection_sweep(id, idx, event, cx);
                                    },
                                ))
                                .on_click(cx.listener(
                                    move |this, event: &ClickEvent, window, cx| {
                                        if this.settings.act_on_press
                                            && matches!(event, ClickEvent::Mouse(_))
                                        {
                                            cx.stop_propagation();
                                            return;
                                        }
                                        cx.stop_propagation();
                                        this.active = id;
                                        window.focus(&this.chrome.focus_handle, cx);
                                        this.panel_click_row(id, idx, event.modifiers(), cx);
                                        if this.settings.single_click_to_open
                                            || Self::is_double_click(event)
                                        {
                                            this.panel_open_selected(id, cx);
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.panel_context_row(id, idx, cx);
                                    }),
                                )
                                .map(|element| {
                                    this.right_drop_row(
                                        element,
                                        id,
                                        drop_target.clone(),
                                        portable_drop_target.clone(),
                                        drop_is_folder,
                                        cx,
                                    )
                                })
                                .drag_over::<FileDrag>(move |style, _, _, _| {
                                    if is_folder {
                                        style
                                            .bg(accent(palette).alpha(0.12))
                                            .border_color(accent(palette))
                                    } else {
                                        style
                                    }
                                })
                                .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                    if is_folder {
                                        style
                                            .bg(accent(palette).alpha(0.12))
                                            .border_color(accent(palette))
                                    } else {
                                        style
                                    }
                                })
                                .on_drag(drag.clone(), move |payload: &FileDrag, _, _, cx| {
                                    cx.new(|_| drag_cue::FileDragGhost {
                                        items: payload.paths.len() + payload.portable.len(),
                                        palette,
                                    })
                                })
                                .external_drag_payload({
                                    let devices = devices.clone();
                                    move |payload: &FileDrag, _, _| {
                                        crate::portable_ui::external_drag_payload(
                                            devices.as_ref(),
                                            payload,
                                        )
                                    }
                                })
                                .on_drop({
                                    let view = row_view.clone();
                                    let target = drop_target.clone();
                                    let portable_target = portable_drop_target.clone();
                                    move |payload: &FileDrag, window, cx: &mut App| {
                                        view.update(cx, |this, cx| {
                                            this.drop_paths_on_row(
                                                crate::portable_ui::drag_sources(payload),
                                                target.clone(),
                                                portable_target.clone(),
                                                drop_is_folder,
                                                drag_effect(
                                                    window.modifiers(),
                                                    fs::TransferMode::Move,
                                                ),
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .on_drop({
                                    let view = row_view.clone();
                                    let target = drop_target;
                                    let portable_target = portable_drop_target;
                                    move |paths: &ExternalPaths, window, cx: &mut App| {
                                        view.update(cx, |this, cx| {
                                            this.drop_paths_on_row(
                                                paths.paths().to_vec(),
                                                target.clone(),
                                                portable_target.clone(),
                                                drop_is_folder,
                                                drag_effect(
                                                    window.modifiers(),
                                                    fs::TransferMode::Copy,
                                                ),
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .child(
                                    selection_indicator::icon_slot(
                                        SharedString::from(format!("p{id}-file-icon-{idx}")),
                                        selection_indicator::Placement::ReplaceIcon(20.0),
                                        file_shell_icon_el(
                                            name.as_ref(),
                                            is_folder,
                                            display_icon,
                                            18.0,
                                            16.0,
                                            palette,
                                        ),
                                        Self::file_selection_checkbox_el(
                                            id,
                                            idx,
                                            icon_group.clone(),
                                            is_selected,
                                            selection_order.clone(),
                                            show_selection_boxes,
                                            cx,
                                            palette,
                                        ),
                                        icon_group,
                                        is_selected,
                                        show_selection_boxes,
                                    )
                                    .test_support(),
                                )
                                .child(
                                    div()
                                        .ml_2()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(this.file_name_element(
                                            id,
                                            name.as_ref(),
                                            is_folder,
                                            show_file_extensions,
                                            entry.path.as_deref(),
                                            None,
                                            window,
                                            cx,
                                        ))
                                        .when_some(shortcut_label, |element, label| {
                                            element.child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(text_faint(palette))
                                                    .child(label),
                                            )
                                        }),
                                )
                                .child(recent_item_marker(is_recent, palette))
                                .child(
                                    div()
                                        .w(px(12.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(is_folder, |element| {
                                            element.child(Icon::new(IconName::ChevronRight).small())
                                        }),
                                )
                                .child(this.selection_bounds_tracker(id, idx))
                                .into_any_element();

                            elements.push(row);
                        }
                        rendered.push(
                            div()
                                .flex()
                                .flex_col()
                                .w(px(column_width))
                                .h(px(list_content_height))
                                .children(elements)
                                .into_any_element(),
                        );
                    }
                    rendered
                })
            },
        );

        let selection_overlay = self.selection_rectangle_overlay(id);
        let content = div()
            .relative()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.begin_rectangle_selection(id, event);
                }),
            )
            .map(|element| self.right_drop_background(element, id, cx))
            .on_drop({
                let view = view_entity.clone();
                move |paths: &ExternalPaths, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.drop_into_panel(
                            id,
                            paths.paths().to_vec(),
                            drag_effect(window.modifiers(), fs::TransferMode::Copy),
                        );
                        cx.notify();
                    });
                }
            })
            .on_drop({
                let view = view_entity.clone();
                move |payload: &FileDrag, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.drop_into_panel(
                            id,
                            crate::portable_ui::drag_sources(payload),
                            drag_effect(window.modifiers(), fs::TransferMode::Move),
                        );
                        cx.notify();
                    });
                }
            });
        let list_content = content
            .flex_row()
            .flex_none()
            .min_w_full()
            .h(px(list_content_height))
            .id(SharedString::from(format!("p{id}-list-content-root")))
            .relative()
            .child(virtual_content)
            .when_some(selection_overlay, |element, overlay| element.child(overlay))
            .into_any_element();
        let scroll_area = div()
            .id(scroll_area_id.clone())
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .drift_overflow_x_scrollbar(self.settings.reverse_scroll_direction)
            .id(scroll_area_id)
            .with_scroll_handle(self.tab_scroll(id, "list"))
            .child(list_content);
        div()
            .id(scroll_root_id)
            .size_full()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .relative()
            .child(scroll_area)
            .into_any_element()
    }

    fn content_el_standard(&mut self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let devices = self.locations.devices.clone();
        let palette = self.palette;
        let show_file_extensions = self.settings.show_file_extensions;
        let alternating_row_colors = self.settings.alternating_row_colors;
        let selection_boxes_setting = self.settings.show_selection_boxes;
        let mut rows = self.panel_visible(id);
        let view = self
            .panels
            .get(&id)
            .map_or(ViewMode::Details, |p| p.view_options.view);
        let this_pc_details = view == ViewMode::Details
            && self
                .panels
                .get(&id)
                .is_some_and(|panel| panel.current == "This PC");
        let detail_order = if view == ViewMode::Details {
            if this_pc_details {
                THIS_PC_COLUMNS
                    .iter()
                    .map(|(column, _)| (*column).to_string())
                    .collect()
            } else {
                normalize_details_column_order(
                    self.panels
                        .get(&id)
                        .map(|panel| panel.view_options.details_column_order.as_slice()),
                )
            }
        } else {
            vec!["name".to_string()]
        };
        let detail_hidden = if view == ViewMode::Details {
            if this_pc_details {
                HashSet::new()
            } else {
                self.panels
                    .get(&id)
                    .map(|panel| panel.view_options.hidden_details_columns.clone())
                    .unwrap_or_default()
            }
        } else {
            HashSet::new()
        };
        let visible_detail_columns: Vec<String> = detail_order
            .into_iter()
            .filter(|column| !detail_hidden.contains(column))
            .collect();
        let details_min_width = visible_detail_columns
            .iter()
            .map(|column| {
                if this_pc_details {
                    this_pc_column_width(column)
                } else {
                    self.panel_detail_column_width(id, column)
                }
            })
            .sum::<f32>()
            + 18.0; // Padding and borders; indicator is inside Name.
        let group_by = self
            .panels
            .get(&id)
            .map_or(GroupBy::None, |panel| panel.view_options.group_by);
        let collapsed = self
            .panels
            .get(&id)
            .map(|panel| panel.collapsed_groups.clone())
            .unwrap_or_default();
        if group_by != GroupBy::None {
            rows.sort_by_key(|(_, entry)| group_label(entry, group_by).unwrap_or_default());
        }
        let selection_order: Rc<Vec<usize>> = Rc::new(
            rows.iter()
                .filter(|(_, entry)| match group_label(entry, group_by) {
                    Some(label) => !collapsed.contains(&label),
                    None => true,
                })
                .map(|(idx, _)| *idx)
                .collect(),
        );
        let selected = self
            .panels
            .get(&id)
            .map(|p| {
                p.selected_indices(p.entries(&self.datasets))
                    .into_iter()
                    .collect::<HashSet<usize>>()
            })
            .unwrap_or_default();
        let selected_rows = self.panel_selected_rows(id);
        let selected_folders: Vec<PathBuf> = selected_rows
            .iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(path, _)| path.clone())
            .collect();
        let selected_paths: Vec<PathBuf> =
            selected_rows.into_iter().map(|(path, _)| path).collect();
        let selected_portable = self.panel_selected_portable(id);
        let show_selection_boxes = selection_indicator::should_show_checkbox(
            selection_boxes_setting,
            selected_paths.len(),
        );
        let current_dir = self.panels.get(&id).and_then(|p| p.current_path.clone());
        let grid_scroll_id = current_dir.as_deref().map_or_else(
            || SharedString::from(format!("p{id}-grid-scroll-empty")),
            |path| panel_path_scroll_id(id, "grid", path),
        );
        let directory_error = current_dir
            .as_deref()
            .and_then(|path| self.directory_error_el(id, path, cx));
        let view_entity = cx.entity();
        let row_h = self.panel_row_height(id);
        let grid_size = self
            .panels
            .get(&id)
            .map_or("medium", |panel| panel.view_options.grid_size.as_str());
        let thumbnail_scale = self.settings.thumbnail_scale;
        let content_scale = self.panels.get(&id).map_or(1.0, |p| p.content_scale());
        let grid = GridCardLayout::new(grid_size, self.settings.rem_size_px(), content_scale);
        let grid_card_width = grid.card_width;
        let grid_icon_size = grid.glyph;
        let grid_icon_box = grid.icon_box;
        if view == ViewMode::Grid {
            let (columns, grid_card_height, gap) = self.grid_scroll_geometry(id);
            let items = virtual_rows::grid_rows(
                rows.iter().map(|(_, entry)| group_label(entry, group_by)),
                &collapsed,
                columns,
            );
            let heights: Vec<f32> = items
                .iter()
                .map(|item| match item {
                    virtual_rows::GridRow::Group(_) => row_h + 4.0,
                    virtual_rows::GridRow::Files(_) => grid_card_height + gap,
                })
                .collect();
            let grid_view = view_entity.clone();
            let card_view = view_entity.clone();
            let grid_content =
                virtual_rows::virtual_rows(heights, grid_card_width, move |range, window, cx| {
                    grid_view.update(cx, move |this, cx| {
                        let mut rendered = Vec::with_capacity(range.len());
                        for item_index in range {
                            let files = match &items[item_index] {
                                virtual_rows::GridRow::Group(label) => {
                                    rendered.push(this.group_header_el(id, label.clone(), cx));
                                    continue;
                                }
                                virtual_rows::GridRow::Files(files) => files.clone(),
                            };
                            let mut cards: Vec<AnyElement> = Vec::with_capacity(files.len());
                            for (idx, f) in rows[files].iter().cloned() {
                                let is_sel = selected.contains(&idx);
                                let is_folder = f.is_folder;
                                let name = f.view.name.clone();
                                let size = f.view.size.clone();
                                let modified_time = f.modified_time;
                                let size_bytes = f.size_bytes;
                                let icon_group =
                                    SharedString::from(format!("p{id}-card-icon-{idx}"));
                                let path = row_target_path(current_dir.as_deref(), &f);
                                let portable_target = f.portable_target.clone();
                                let size_pending = is_folder
                                    && f.folder_totals.is_none()
                                    && path
                                        .as_deref()
                                        .is_some_and(|path| this.backend.size_pending(path));
                                let is_pending_cut = path
                                    .as_deref()
                                    .is_some_and(|path| this.is_pending_cut_path(path));
                                let is_recent = path
                                    .as_deref()
                                    .is_some_and(|path| this.is_recent_item(path));
                                let shell_icon = this.resolved_shell_icon_for(
                                    name.as_ref(),
                                    is_folder,
                                    path.as_deref(),
                                    modified_time,
                                    size_bytes,
                                );
                                let load_thumbnails = match portable_target.as_ref() {
                                    Some(item) => thumbnail_policy_portable(item, &this.settings),
                                    None => {
                                        thumbnail_policy_optional(path.as_deref(), &this.settings)
                                    }
                                };
                                let listing_thumbnail = if load_thumbnails
                                    && (is_folder || is_image_name(name.as_ref()))
                                {
                                    match portable_target.as_ref() {
                                        Some(item) => this.listing_portable_thumbnail_for(
                                            item,
                                            modified_time,
                                            size_bytes,
                                            is_folder,
                                        ),
                                        None => path.as_deref().and_then(|path| {
                                            this.listing_thumbnail_for(
                                                path,
                                                modified_time,
                                                size_bytes,
                                                is_folder,
                                            )
                                        }),
                                    }
                                } else {
                                    None
                                };
                                let drop_target = path.clone();
                                let drop_is_folder = is_folder;
                                let portable_drop_target = if is_folder {
                                    portable_target.clone()
                                } else {
                                    None
                                };
                                let drag_folders: Vec<PathBuf> = if is_sel {
                                    selected_folders.clone()
                                } else if is_folder {
                                    path.iter().cloned().collect()
                                } else {
                                    Vec::new()
                                };
                                let drag_paths = if is_sel {
                                    selected_paths.clone()
                                } else {
                                    path.clone().into_iter().collect()
                                };
                                let drag = FileDrag {
                                    paths: drag_paths,
                                    folders: drag_folders,
                                    portable: crate::portable_ui::drag_items(
                                        &f,
                                        is_sel,
                                        &selected_portable,
                                    ),
                                };
                                cards.push(
                                    div()
                                        .id(SharedString::from(format!("p{id}-card-{idx}")))
                                        .relative()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(grid.inner_gap))
                                        .w(px(grid_card_width))
                                        .h(px(grid_card_height))
                                        .flex_shrink_0()
                                        .p(px(grid.padding))
                                        .rounded_lg()
                                        .bg(if is_sel {
                                            bg_selection(palette)
                                        } else {
                                            bg_main(palette)
                                        })
                                        .border_1()
                                        .border_color(if is_sel {
                                            accent(palette).alpha(0.35)
                                        } else {
                                            bg_main(palette)
                                        })
                                        .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                                        .cursor_pointer()
                                        .hover(|s| {
                                            if is_sel {
                                                s
                                            } else {
                                                s.bg(bg_hover(palette))
                                                    .border_color(border_c(palette))
                                            }
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                move |this, event: &MouseDownEvent, window, cx| {
                                                    this.gestures.selection_row_pressed = Some(id);
                                                    if this.settings.act_on_press {
                                                        this.active = id;
                                                        window.focus(&this.chrome.focus_handle, cx);
                                                        this.panel_click_row(
                                                            id,
                                                            idx,
                                                            event.modifiers,
                                                            cx,
                                                        );
                                                        if Self::should_open_on_press(
                                                            this.settings.single_click_to_open,
                                                            event.click_count,
                                                        ) {
                                                            this.panel_open_selected(id, cx);
                                                        }
                                                    }
                                                },
                                            ),
                                        )
                                        .on_mouse_move(cx.listener(
                                            move |this, event: &MouseMoveEvent, _, cx| {
                                                this.update_selection_sweep(id, idx, event, cx);
                                            },
                                        ))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if this.settings.act_on_press
                                                    && matches!(event, ClickEvent::Mouse(_))
                                                {
                                                    cx.stop_propagation();
                                                    return;
                                                }
                                                cx.stop_propagation();
                                                this.active = id;
                                                window.focus(&this.chrome.focus_handle, cx);
                                                this.panel_click_row(
                                                    id,
                                                    idx,
                                                    event.modifiers(),
                                                    cx,
                                                );
                                                if this.settings.single_click_to_open
                                                    || Self::is_double_click(event)
                                                {
                                                    this.panel_open_selected(id, cx);
                                                }
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.panel_context_row(id, idx, cx);
                                            }),
                                        )
                                        .map(|element| {
                                            this.right_drop_row(
                                                element,
                                                id,
                                                drop_target.clone(),
                                                portable_drop_target.clone(),
                                                drop_is_folder,
                                                cx,
                                            )
                                        })
                                        .drag_over::<FileDrag>(move |style, _, _, _| {
                                            if is_folder {
                                                style
                                                    .bg(accent(palette).alpha(0.12))
                                                    .border_color(accent(palette))
                                            } else {
                                                style
                                            }
                                        })
                                        .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                            if is_folder {
                                                style
                                                    .bg(accent(palette).alpha(0.12))
                                                    .border_color(accent(palette))
                                            } else {
                                                style
                                            }
                                        })
                                        .on_drag(
                                            drag.clone(),
                                            move |payload: &FileDrag, _, _, cx| {
                                                cx.new(|_| drag_cue::FileDragGhost {
                                                    items: payload.paths.len()
                                                        + payload.portable.len(),
                                                    palette,
                                                })
                                            },
                                        )
                                        .external_drag_payload({
                                            let devices = devices.clone();
                                            move |payload: &FileDrag, _, _| {
                                                crate::portable_ui::external_drag_payload(
                                                    devices.as_ref(),
                                                    payload,
                                                )
                                            }
                                        })
                                        .on_drop({
                                            let view = card_view.clone();
                                            let target = drop_target.clone();
                                            let portable_target = portable_drop_target.clone();
                                            move |payload: &FileDrag, window, cx: &mut App| {
                                                view.update(cx, |this, cx| {
                                                    this.drop_paths_on_row(
                                                        crate::portable_ui::drag_sources(payload),
                                                        target.clone(),
                                                        portable_target.clone(),
                                                        drop_is_folder,
                                                        drag_effect(
                                                            window.modifiers(),
                                                            fs::TransferMode::Move,
                                                        ),
                                                        cx,
                                                    );
                                                });
                                            }
                                        })
                                        .on_drop({
                                            let view = card_view.clone();
                                            let target = drop_target;
                                            let portable_target = portable_drop_target;
                                            move |paths: &ExternalPaths, window, cx: &mut App| {
                                                view.update(cx, |this, cx| {
                                                    this.drop_paths_on_row(
                                                        paths.paths().to_vec(),
                                                        target.clone(),
                                                        portable_target.clone(),
                                                        drop_is_folder,
                                                        drag_effect(
                                                            window.modifiers(),
                                                            fs::TransferMode::Copy,
                                                        ),
                                                        cx,
                                                    );
                                                });
                                            }
                                        })
                                        .child(
                                            selection_indicator::icon_slot(
                                                SharedString::from(format!(
                                                    "p{id}-file-icon-{idx}"
                                                )),
                                                selection_indicator::Placement::ThumbnailCorner(
                                                    grid_icon_box,
                                                ),
                                                listing_file_visual_el(
                                                    name.as_ref(),
                                                    is_folder,
                                                    path.clone(),
                                                    modified_time,
                                                    size_bytes,
                                                    thumbnail_scale,
                                                    load_thumbnails,
                                                    shell_icon,
                                                    listing_thumbnail,
                                                    grid_icon_box,
                                                    grid_icon_size,
                                                    palette,
                                                ),
                                                Self::file_selection_checkbox_el(
                                                    id,
                                                    idx,
                                                    icon_group.clone(),
                                                    is_sel,
                                                    selection_order.clone(),
                                                    show_selection_boxes,
                                                    cx,
                                                    palette,
                                                ),
                                                icon_group,
                                                is_sel,
                                                show_selection_boxes,
                                            )
                                            .test_support(),
                                        )
                                        .child(grid_name_clamp(
                                            div()
                                                .w_full()
                                                .min_w(px(0.0))
                                                .h(px(grid.name_height()))
                                                .text_center()
                                                .text_size(px(grid.name_font))
                                                .line_height(px(grid.name_line))
                                                .text_color(text_main(palette))
                                                .child(this.file_name_element(
                                                    id,
                                                    name.as_ref(),
                                                    is_folder,
                                                    show_file_extensions,
                                                    f.path.as_deref(),
                                                    Some(NameWrap {
                                                        width: grid.card_width
                                                            - 2.0 * (grid.padding + 1.0),
                                                        font_size: grid.name_font,
                                                    }),
                                                    window,
                                                    cx,
                                                )),
                                            GRID_NAME_LINES,
                                        ))
                                        .when(is_recent, |element| {
                                            element.child(
                                                div()
                                                    .absolute()
                                                    .top_1()
                                                    .right_1()
                                                    .child(recent_item_marker(true, palette)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(px(grid.size_font))
                                                .line_height(px(grid.size_line))
                                                .text_color(text_faint(palette))
                                                .when(size_pending, |label| {
                                                    label
                                                        .h(px(grid.size_line))
                                                        .flex()
                                                        .items_center()
                                                        .child(size_pending_dots(
                                                            format!("p{id}-size-pending-{idx}")
                                                                .into(),
                                                            palette,
                                                        ))
                                                })
                                                .when(!size_pending, |label| label.child(size)),
                                        )
                                        .child(this.selection_bounds_tracker(id, idx))
                                        .into_any_element(),
                                );
                            }
                            rendered.push(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(gap))
                                    .children(cards)
                                    .into_any_element(),
                            );
                        }
                        rendered
                    })
                });
            let selection_overlay = self.selection_rectangle_overlay(id);
            return div()
                .id(grid_scroll_id.clone())
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                .id(grid_scroll_id)
                .with_scroll_handle(self.tab_scroll(id, "grid"))
                .p(px(gap * 1.5))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, _| {
                        this.begin_rectangle_selection(id, event);
                    }),
                )
                .map(|element| self.right_drop_background(element, id, cx))
                .on_drop({
                    let view = view_entity.clone();
                    move |paths: &ExternalPaths, window, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            this.drop_into_panel(
                                id,
                                paths.paths().to_vec(),
                                drag_effect(window.modifiers(), fs::TransferMode::Copy),
                            );
                            cx.notify();
                        });
                    }
                })
                .on_drop({
                    let view = view_entity.clone();
                    move |payload: &FileDrag, window, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            this.drop_into_panel(
                                id,
                                crate::portable_ui::drag_sources(payload),
                                drag_effect(window.modifiers(), fs::TransferMode::Move),
                            );
                            cx.notify();
                        });
                    }
                })
                .child(grid_content)
                .children(directory_error)
                .when(self.settings.scroll_beyond_last_item, |element| {
                    element.child(div().w_full().h(px(160.0)))
                })
                .when_some(selection_overlay, |element, overlay| element.child(overlay))
                .into_any_element();
        }
        enum DetailsItem {
            Group(String),
            File(usize),
        }
        let mut items = Vec::with_capacity(rows.len());
        let mut last_group: Option<String> = None;
        for (visual_index, (_, entry)) in rows.iter().enumerate() {
            if let Some(label) = group_label(entry, group_by) {
                if last_group.as_ref() != Some(&label) {
                    items.push(DetailsItem::Group(label.clone()));
                    last_group = Some(label.clone());
                }
                if collapsed.contains(&label) {
                    continue;
                }
            }
            items.push(DetailsItem::File(visual_index));
        }
        let heights: Vec<f32> = items
            .iter()
            .map(|item| match item {
                DetailsItem::Group(_) => row_h + 4.0,
                DetailsItem::File(_) => row_h,
            })
            .collect();
        let content_width = if group_by == GroupBy::None {
            details_min_width + 8.0
        } else {
            (details_min_width + 8.0).max(720.0)
        };
        let row_view = view_entity.clone();
        let row_directory = current_dir.clone();
        let row_els =
            virtual_rows::virtual_rows(heights, content_width, move |range, window, cx| {
                row_view.update(cx, |this, cx| {
                    let current_dir = &row_directory;
                    let mut row_els = Vec::with_capacity(range.len());
                    for item_index in range {
                        let visual_index = match &items[item_index] {
                            DetailsItem::Group(label) => {
                                row_els.push(
                                    div()
                                        .h(px(row_h + 4.0))
                                        .flex_shrink_0()
                                        .child(this.group_header_el(id, label.clone(), cx))
                                        .into_any_element(),
                                );
                                continue;
                            }
                            DetailsItem::File(index) => *index,
                        };
                        let (idx, f) = &rows[visual_index];
                        let idx = *idx;
                        let is_sel = selected.contains(&idx);
                        let is_folder = f.is_folder;
                        let name = f.view.name.clone();
                        let kind = f.view.kind.clone();
                        let created = f.view.created.clone();
                        let modified = f.view.modified.clone();
                        let accessed = f.view.accessed.clone();
                        let deleted = f.view.deleted.clone();
                        let original_location = f.view.original_location.clone();
                        let folders = f.view.folders.clone();
                        let files = f.view.files.clone();
                        let filesystem = f.view.filesystem.clone();
                        let free_space = f.view.free_space.clone();
                        let size = f.view.size.clone();
                        let volume_usage = f.view.volume_usage.clone();
                        let folder_usage = f.view.folder_usage.clone();
                        let icon_group = SharedString::from(format!("p{id}-row-icon-{idx}"));
                        let path = row_target_path(current_dir.as_deref(), f);
                        let size_pending = is_folder
                            && f.folder_totals.is_none()
                            && path
                                .as_deref()
                                .is_some_and(|path| this.backend.size_pending(path));
                        let (folders, files) = if size_pending {
                            (SharedString::default(), SharedString::default())
                        } else {
                            (folders, files)
                        };
                        let cloud_status = path.as_deref().map_or(f.cloud_status, |path| {
                            this.cloud_status_for_path(path, f.cloud_status)
                        });
                        let status_icon = cloud_status_icon(cloud_status, palette);
                        let is_pending_cut = path
                            .as_deref()
                            .is_some_and(|path| this.is_pending_cut_path(path));
                        let is_recent = path
                            .as_deref()
                            .is_some_and(|path| this.is_recent_item(path));
                        let shell_icon = this.resolved_shell_icon_for(
                            name.as_ref(),
                            is_folder,
                            path.as_deref(),
                            f.modified_time,
                            f.size_bytes,
                        );
                        let shell_type_name = this.shell_type_name_for(name.as_ref(), is_folder);
                        let drop_target = path.clone();
                        let drop_is_folder = is_folder;
                        let portable_drop_target = if is_folder {
                            f.portable_target.clone()
                        } else {
                            None
                        };
                        let drag_folders: Vec<PathBuf> = if is_sel {
                            selected_folders.clone()
                        } else if is_folder {
                            path.iter().cloned().collect()
                        } else {
                            Vec::new()
                        };
                        let drag_paths = if is_sel {
                            selected_paths.clone()
                        } else {
                            path.into_iter().collect()
                        };
                        let drag = FileDrag {
                            paths: drag_paths,
                            folders: drag_folders,
                            portable: crate::portable_ui::drag_items(f, is_sel, &selected_portable),
                        };
                        let column_cells: Vec<AnyElement> = visible_detail_columns
                            .iter()
                            .map(|column| {
                                let width = if this_pc_details {
                                    this_pc_column_width(column)
                                } else {
                                    this.panel_detail_column_width(id, column)
                                };
                                let mut cell = div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .h_full()
                                    .text_size(px(this.settings.rem_size_px()
                                        * 0.875
                                        * this.panels.get(&id).map_or(1.0, |p| p.content_scale())));
                                cell = cell.w(px(width)).flex_shrink_0();
                                let cell = match column.as_str() {
                                    "name" => cell
                                        .gap_2()
                                        .child(
                                            selection_indicator::icon_slot(
                                                SharedString::from(format!(
                                                    "p{id}-file-icon-{idx}"
                                                )),
                                                selection_indicator::Placement::ReplaceIcon(18.0),
                                                file_shell_icon_el(
                                                    name.as_ref(),
                                                    is_folder,
                                                    shell_icon.clone(),
                                                    18.0,
                                                    16.0,
                                                    palette,
                                                ),
                                                Self::file_selection_checkbox_el(
                                                    id,
                                                    idx,
                                                    icon_group.clone(),
                                                    is_sel,
                                                    selection_order.clone(),
                                                    show_selection_boxes,
                                                    cx,
                                                    palette,
                                                ),
                                                icon_group.clone(),
                                                is_sel,
                                                show_selection_boxes,
                                            )
                                            .test_support(),
                                        )
                                        .child(div().flex_1().min_w(px(0.0)).truncate().child(
                                            this.file_name_element(
                                                id,
                                                name.as_ref(),
                                                is_folder,
                                                show_file_extensions,
                                                f.path.as_deref(),
                                                None,
                                                window,
                                                cx,
                                            ),
                                        ))
                                        .child(recent_item_marker(is_recent, palette)),
                                    "status" => {
                                        if let Some((icon, color)) = status_icon {
                                            cell.justify_center()
                                                .child(Icon::new(icon).small().text_color(color))
                                        } else {
                                            cell.justify_center()
                                        }
                                    }
                                    "type" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(shell_type_name.clone().unwrap_or(kind.clone())),
                                    "filesystem" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(filesystem.clone()),
                                    "free_space" => cell
                                        .justify_end()
                                        .pr_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(free_space.clone()),
                                    "created" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(created.clone()),
                                    "modified" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(modified.clone()),
                                    "accessed" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(accessed.clone()),
                                    "date_deleted" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(deleted.clone()),
                                    "original_location" => cell
                                        .px_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(original_location.clone()),
                                    "folders" => cell
                                        .justify_center()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(folders.clone()),
                                    "files" => cell
                                        .justify_center()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(files.clone()),
                                    "volume_usage" if this_pc_details => {
                                        let percent = volume_usage
                                            .strip_suffix('%')
                                            .and_then(|value| value.parse::<f32>().ok())
                                            .unwrap_or(0.0)
                                            .clamp(0.0, 100.0);
                                        let fill_width = 160.0 * percent / 100.0;
                                        cell.gap_2()
                                            .px_2()
                                            .child(
                                                div()
                                                    .w(px(160.0))
                                                    .h(px(8.0))
                                                    .rounded(px(4.0))
                                                    .bg(bg_tabbar(palette))
                                                    .child(
                                                        div()
                                                            .w(px(fill_width))
                                                            .h_full()
                                                            .rounded(px(4.0))
                                                            .bg(accent(palette)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w(px(58.0))
                                                    .truncate()
                                                    .text_right()
                                                    .text_color(text_dim(palette))
                                                    .child(volume_usage.clone()),
                                            )
                                    }
                                    "volume_usage" => cell
                                        .justify_center()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(volume_usage.clone()),
                                    "folder_usage" | "size" if size_pending => {
                                        cell.justify_end().pr_2().child(size_pending_dots(
                                            format!("p{id}-size-pending-{idx}-{column}").into(),
                                            palette,
                                        ))
                                    }
                                    "folder_usage" => cell
                                        .justify_end()
                                        .pr_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(folder_usage.clone()),
                                    "size" => cell
                                        .justify_end()
                                        .pr_2()
                                        .truncate()
                                        .text_color(text_dim(palette))
                                        .child(size.clone()),
                                    _ => cell,
                                };
                                if column == "status" {
                                    if let (Some(description), Some(_)) =
                                        (cloud_status.description(), status_icon)
                                    {
                                        this.info_tip(
                                            cell.id(SharedString::from(format!(
                                                "p{id}-status-cell-{idx}"
                                            )))
                                            .on_click(cx.listener(|_, _, _, _| {})),
                                            vec![description],
                                            Vec::new(),
                                            true,
                                        )
                                        .into_any_element()
                                    } else {
                                        cell.into_any_element()
                                    }
                                } else {
                                    cell.into_any_element()
                                }
                            })
                            .collect();
                        row_els.push(
                            div()
                                .id(SharedString::from(format!("p{id}-row-{idx}")))
                                .relative()
                                .flex()
                                .flex_row()
                                .items_center()
                                .h(px(row_h))
                                .flex_shrink_0()
                                .min_w(px(details_min_width))
                                .px_2()
                                .mx_2()
                                .rounded(px(7.0))
                                .bg(if is_sel {
                                    bg_selection(palette)
                                } else if alternating_row_colors && visual_index % 2 != 0 {
                                    bg_alt_row(palette)
                                } else {
                                    bg_main(palette)
                                })
                                .border_1()
                                .border_color(if is_sel {
                                    bg_selection(palette)
                                } else if alternating_row_colors && visual_index % 2 != 0 {
                                    bg_alt_row(palette)
                                } else {
                                    bg_main(palette)
                                })
                                .opacity(if is_pending_cut { 0.48 } else { 1.0 })
                                .group(icon_group.clone())
                                .text_color(text_main(palette))
                                .text_size(px(this.settings.rem_size_px()
                                    * 0.875
                                    * this.panels.get(&id).map_or(1.0, |p| p.content_scale())))
                                .cursor_pointer()
                                .hover(|s| if is_sel { s } else { s.bg(bg_hover(palette)) })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        this.gestures.selection_row_pressed = Some(id);
                                        if this.settings.act_on_press {
                                            this.active = id;
                                            window.focus(&this.chrome.focus_handle, cx);
                                            this.panel_click_row(id, idx, event.modifiers, cx);
                                            if Self::should_open_on_press(
                                                this.settings.single_click_to_open,
                                                event.click_count,
                                            ) {
                                                this.panel_open_selected(id, cx);
                                            }
                                        }
                                    }),
                                )
                                .on_mouse_move(cx.listener(
                                    move |this, event: &MouseMoveEvent, _, cx| {
                                        this.update_selection_sweep(id, idx, event, cx);
                                    },
                                ))
                                .on_click(cx.listener(
                                    move |this, event: &ClickEvent, window, cx| {
                                        if this.settings.act_on_press
                                            && matches!(event, ClickEvent::Mouse(_))
                                        {
                                            cx.stop_propagation();
                                            return;
                                        }
                                        cx.stop_propagation();
                                        this.active = id;
                                        window.focus(&this.chrome.focus_handle, cx);
                                        this.panel_click_row(id, idx, event.modifiers(), cx);
                                        if this.settings.single_click_to_open
                                            || Self::is_double_click(event)
                                        {
                                            this.panel_open_selected(id, cx);
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.panel_context_row(id, idx, cx);
                                    }),
                                )
                                .map(|element| {
                                    this.right_drop_row(
                                        element,
                                        id,
                                        drop_target.clone(),
                                        portable_drop_target.clone(),
                                        drop_is_folder,
                                        cx,
                                    )
                                })
                                .drag_over::<FileDrag>(move |style, _, _, _| {
                                    if is_folder {
                                        style
                                            .bg(accent(palette).alpha(0.12))
                                            .border_color(accent(palette))
                                    } else {
                                        style
                                    }
                                })
                                .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                    if is_folder {
                                        style
                                            .bg(accent(palette).alpha(0.12))
                                            .border_color(accent(palette))
                                    } else {
                                        style
                                    }
                                })
                                .on_drag(drag.clone(), move |payload: &FileDrag, _, _, cx| {
                                    cx.new(|_| drag_cue::FileDragGhost {
                                        items: payload.paths.len() + payload.portable.len(),
                                        palette,
                                    })
                                })
                                .external_drag_payload({
                                    let devices = devices.clone();
                                    move |payload: &FileDrag, _, _| {
                                        crate::portable_ui::external_drag_payload(
                                            devices.as_ref(),
                                            payload,
                                        )
                                    }
                                })
                                .on_drop({
                                    let view = row_view.clone();
                                    let target = drop_target.clone();
                                    let portable_target = portable_drop_target.clone();
                                    move |payload: &FileDrag, window, cx: &mut App| {
                                        view.update(cx, |this, cx| {
                                            this.drop_paths_on_row(
                                                crate::portable_ui::drag_sources(payload),
                                                target.clone(),
                                                portable_target.clone(),
                                                drop_is_folder,
                                                drag_effect(
                                                    window.modifiers(),
                                                    fs::TransferMode::Move,
                                                ),
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .on_drop({
                                    let view = row_view.clone();
                                    let target = drop_target;
                                    let portable_target = portable_drop_target;
                                    move |paths: &ExternalPaths, window, cx: &mut App| {
                                        view.update(cx, |this, cx| {
                                            this.drop_paths_on_row(
                                                paths.paths().to_vec(),
                                                target.clone(),
                                                portable_target.clone(),
                                                drop_is_folder,
                                                drag_effect(
                                                    window.modifiers(),
                                                    fs::TransferMode::Copy,
                                                ),
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .children(column_cells)
                                .child(div().flex_1())
                                .child(this.selection_bounds_tracker(id, idx))
                                .test_support()
                                .into_any_element(),
                        );
                    }
                    row_els
                })
            });
        let selection_overlay = self.selection_rectangle_overlay(id);
        let horizontal_scroll = self.details_horizontal_scroll_handle(id, current_dir.as_deref());
        let details_content_id = current_dir.as_deref().map_or_else(
            || SharedString::from(format!("p{id}-details-content-virtual")),
            |path| panel_path_scroll_id(id, "details-content", path),
        );
        div()
            .id(details_content_id.clone())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .drift_overflow_xy_scrollbar(self.settings.reverse_scroll_direction)
            .with_scroll_handle(horizontal_scroll.clone())
            .scrollbar_axis(ScrollbarAxis::Horizontal)
            .id(details_content_id)
            .py_1()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.begin_rectangle_selection(id, event);
                }),
            )
            .map(|element| self.right_drop_background(element, id, cx))
            .on_drop({
                let view = view_entity.clone();
                move |paths: &ExternalPaths, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.drop_into_panel(
                            id,
                            paths.paths().to_vec(),
                            drag_effect(window.modifiers(), fs::TransferMode::Copy),
                        );
                        cx.notify();
                    });
                }
            })
            .on_drop({
                let view = view_entity.clone();
                move |payload: &FileDrag, window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.drop_into_panel(
                            id,
                            crate::portable_ui::drag_sources(payload),
                            drag_effect(window.modifiers(), fs::TransferMode::Move),
                        );
                        cx.notify();
                    });
                }
            })
            .child(row_els)
            .when_some(directory_error, |element, error| element.child(error))
            .when(self.settings.scroll_beyond_last_item, |element| {
                element.child(div().h(px(160.0)))
            })
            .when_some(selection_overlay, |element, overlay| element.child(overlay))
            .into_any_element()
    }

    // Header alignment and sort state are explicit presentation inputs.
    #[allow(clippy::too_many_arguments)]
    fn tree_sort_header(
        &self,
        id: PanelId,
        key: SortKey,
        label: &'static str,
        width: Option<f32>,
        centered: bool,
        right_aligned: bool,
        current_key: SortKey,
        ascending: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let arrow = if ascending { "↑" } else { "↓" };
        let display = if current_key == key {
            format!("{label}  {arrow}")
        } else {
            label.to_string()
        };
        let mut header = div()
            .id(SharedString::from(format!("p{id}-tree-sort-{key:?}")))
            .flex()
            .items_center()
            .h_full()
            .text_xs()
            .text_color(text_faint(self.palette))
            .cursor_pointer()
            .hover(|style| style.text_color(text_dim(self.palette)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.panel_sort(id, key, cx);
            }));
        if let Some(width) = width {
            header = header.w(px(width)).flex_shrink_0();
        } else {
            header = header.flex_1().min_w(px(0.0));
        }
        if centered {
            header = header.justify_center().text_center();
        } else if right_aligned {
            header = header.justify_end().text_right().pr_2();
        } else if width.is_some() {
            header = header.pl_2();
        }
        header.child(display).into_any_element()
    }

    // Column metadata and sort state are explicit presentation inputs.
    #[allow(clippy::too_many_arguments)]
    fn this_pc_column_header(
        &self,
        id: PanelId,
        column: &'static str,
        label: &'static str,
        width: f32,
        sort_key: SortKey,
        sort_asc: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column_sort_key = details_column_sort_key(column);
        let shown = if column_sort_key == Some(sort_key) {
            format!("{label}  {}", if sort_asc { "↑" } else { "↓" })
        } else {
            label.to_string()
        };
        let mut header = div()
            .id(SharedString::from(format!("p{id}-this-pc-column-{column}")))
            .flex()
            .flex_row()
            .items_center()
            .h_full()
            .w(px(width))
            .flex_shrink_0()
            .pl_2()
            .when(column == "name", |el| el.pl(px(26.0)))
            .text_xs()
            .text_color(text_faint(self.palette));
        if let Some(key) = column_sort_key {
            header = header
                .cursor_pointer()
                .hover(|style| style.text_color(text_dim(self.palette)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_sort(id, key, cx);
                }));
        }
        header.child(shown).test_support().into_any_element()
    }

    // Column metadata and sort state are explicit presentation inputs.
    #[allow(clippy::too_many_arguments)]
    fn detail_column_header(
        &self,
        id: PanelId,
        column: &'static str,
        label: &'static str,
        width: f32,
        sort_key: SortKey,
        sort_asc: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let view = cx.entity();
        let column_sort_key = details_column_sort_key(column);
        let sort_label = if column_sort_key == Some(sort_key) {
            format!("{label}  {}", if sort_asc { "↑" } else { "↓" })
        } else {
            label.to_string()
        };
        let mut header = div()
            .id(SharedString::from(format!("p{id}-detail-column-{column}")))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .h_full()
            .text_xs()
            .text_color(text_faint(self.palette));
        if let Some(key) = column_sort_key {
            header = header
                .cursor_pointer()
                .hover(|style| style.text_color(text_dim(self.palette)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_sort(id, key, cx);
                }));
        }
        header = header
            .on_drop({
                let target = column.to_string();
                move |drag: &DetailsColumnDrag, _, cx: &mut App| {
                    if drag.panel_id == id {
                        view.update(cx, |this, cx| {
                            this.panel_reorder_detail_column(id, &drag.column, &target, cx);
                        });
                    }
                }
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_details_columns_menu(Some(DetailsColumnMenu {
                        panel_id: id,
                        column: column.to_string(),
                    }));
                    this.active = id;
                    cx.notify();
                }),
            );
        header = header.w(px(width)).flex_shrink_0();
        header = self.info_tip(
            header,
            match column {
                "size" => vec![
                    label.to_string(),
                    "Total size of files and folders, including subfolders.".into(),
                ],
                "folders" => vec![label.to_string(), "Number of subfolders.".into()],
                "files" => vec![
                    label.to_string(),
                    "Number of files in this folder and its subfolders.".into(),
                ],
                _ => vec![label.to_string()],
            },
            {
                let mut commands = vec![("Show Column Options".into(), vec!["MouseRight".into()])];
                if column_sort_key.is_some() {
                    commands.insert(0, (format!("Sort By {label}"), Vec::new()));
                }
                commands
            },
            true,
        );
        header
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-drag-column-{column}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_1()
                    .min_w(px(0.0))
                    .when(column != "status", |element| element.pl_2())
                    .when(column == "name", |el| el.pl(px(26.0)))
                    .when(column == "status", |element| element.justify_center())
                    .on_drag(
                        DetailsColumnDrag {
                            panel_id: id,
                            column: column.to_string(),
                        },
                        move |payload: &DetailsColumnDrag, _, _, cx| {
                            cx.new(|_| {
                                TabDragGhost(format!("Move {} column", payload.column), palette)
                            })
                        },
                    )
                    .when(column == "status", |element| {
                        element.child(Icon::new(IconName::Cloud).small())
                    })
                    .when(column != "status", |element| element.child(sort_label))
                    .when(column == "type", |element| {
                        element.child(Icon::new(IconName::Funnel))
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-resize-{column}")))
                    .absolute()
                    .top_0()
                    .right(px(-3.0))
                    .h_full()
                    .w(px(6.0))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.panel_start_detail_column_resize(
                                id,
                                column,
                                f32::from(event.position.x),
                            );
                        }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size_full()
                            .child(div().w(px(1.0)).h_full().bg(border_c(self.palette))),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn detail_column_action_el(
        &self,
        panel_id: PanelId,
        column: &str,
        label: &'static str,
        enabled: bool,
        action: DetailsColumnAction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = column.to_string();
        let mut item = div()
            .id(SharedString::from(format!(
                "p{panel_id}-column-action-{}",
                label.to_lowercase().replace(' ', "-")
            )))
            .flex()
            .flex_row()
            .items_center()
            .h(px(28.0))
            .px_2()
            .rounded_md()
            .text_sm()
            .text_color(if enabled {
                text_main(self.palette)
            } else {
                text_faint(self.palette)
            });
        if enabled {
            item = item
                .cursor_pointer()
                .hover(|style| style.bg(bg_hover(self.palette)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_details_columns_menu(None);
                    this.active = panel_id;
                    this.panel_run_detail_column_action(panel_id, &column, action, cx);
                }));
        }
        item.child(label).into_any_element()
    }

    pub(super) fn detail_column_menu_el(
        &self,
        panel_id: PanelId,
        selected_column: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = self.panels.get(&panel_id);
        let order = normalize_details_column_order(
            panel.map(|panel| panel.view_options.details_column_order.as_slice()),
        );
        let hidden = panel
            .map(|panel| panel.view_options.hidden_details_columns.clone())
            .unwrap_or_default();
        let visible: Vec<&str> = order
            .iter()
            .filter(|column| !hidden.contains(*column))
            .map(String::as_str)
            .collect();
        let position = visible.iter().position(|column| *column == selected_column);
        let default_preferences = &self.settings.default_folder_view;
        let default_order =
            normalize_details_column_order(default_preferences.details_column_order.as_deref());
        let default_widths =
            normalize_details_column_widths(default_preferences.details_column_widths.as_ref());
        let default_hidden =
            normalize_hidden_details_columns(default_preferences.hidden_details_columns.as_deref());
        let can_restore_default = panel.is_some_and(|panel| {
            panel.view_options.details_column_order != default_order
                || panel.view_options.details_column_widths != default_widths
                || panel.view_options.hidden_details_columns != default_hidden
        });
        let factory_order = normalize_details_column_order(None);
        let factory_hidden = normalize_hidden_details_columns(None);
        let can_restore_factory = panel.is_some_and(|panel| {
            panel.view_options.details_column_order != factory_order
                || !panel.view_options.details_column_widths.is_empty()
                || panel.view_options.hidden_details_columns != factory_hidden
        });
        let action_item = |label, enabled, action, cx: &mut Context<Self>| {
            self.detail_column_action_el(panel_id, selected_column, label, enabled, action, cx)
        };
        div()
            .id(SharedString::from(format!(
                "p{panel_id}-detail-column-menu"
            )))
            .absolute()
            .top(px(60.0))
            .right(px(8.0))
            .w(px(238.0))
            .p_1()
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(action_item(
                "Shift Column Left",
                position.is_some_and(|index| index > 0),
                DetailsColumnAction::ShiftLeft,
                cx,
            ))
            .child(action_item(
                "Shift Column Right",
                position.is_some_and(|index| index + 1 < visible.len()),
                DetailsColumnAction::ShiftRight,
                cx,
            ))
            .child(action_item(
                "Size Column To Fit",
                true,
                DetailsColumnAction::SizeColumn,
                cx,
            ))
            .child(action_item(
                "Close Column",
                selected_column != "name",
                DetailsColumnAction::CloseColumn,
                cx,
            ))
            .child(div().mx_2().my_1().h(px(1.0)).bg(border_c(self.palette)))
            .child(action_item(
                "Size All Columns To Fit",
                true,
                DetailsColumnAction::SizeAllColumns,
                cx,
            ))
            .child(action_item(
                "Restore Default Columns",
                can_restore_default,
                DetailsColumnAction::RestoreDefault,
                cx,
            ))
            .child(action_item(
                "Restore Factory Columns",
                can_restore_factory,
                DetailsColumnAction::RestoreFactory,
                cx,
            ))
            .child(div().mx_2().my_1().h(px(1.0)).bg(border_c(self.palette)))
            .children(DETAILS_COLUMN_OPTIONS.into_iter().map(|(column, label)| {
                let visible = if column == "total_items" {
                    !hidden.contains("folders") && !hidden.contains("files")
                } else {
                    !hidden.contains(column)
                };
                self.detail_column_toggle_el(panel_id, column, label, visible, cx)
            }))
            .into_any_element()
    }

    fn detail_column_toggle_el(
        &self,
        panel_id: PanelId,
        column: &'static str,
        label: &'static str,
        visible: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = column != "name";
        let mut row = div()
            .id(SharedString::from(format!(
                "p{panel_id}-toggle-column-{column}"
            )))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(26.0))
            .px_2()
            .rounded_md()
            .text_color(if enabled {
                text_main(self.palette)
            } else {
                text_faint(self.palette)
            });
        if enabled {
            row = row
                .cursor_pointer()
                .hover(|style| style.bg(bg_hover(self.palette)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_details_columns_menu(None);
                    this.panel_toggle_detail_column(panel_id, column, cx);
                }));
        }
        row.child(div().flex_1().text_sm().child(label))
            .child(
                div()
                    .size(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(if visible {
                        accent(self.palette)
                    } else {
                        border_c(self.palette)
                    })
                    .bg(if visible {
                        accent(self.palette)
                    } else {
                        bg_main(self.palette)
                    })
                    .text_color(rgb(0xffffff))
                    .when(visible, |element| {
                        element.child(Icon::new(IconName::Check).small())
                    }),
            )
            .into_any_element()
    }

    pub(super) fn leaf_header(&self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        if self.panels.get(&id).is_some_and(|panel| {
            matches!(
                panel.view_options.view,
                ViewMode::Columns | ViewMode::Photos
            )
        }) {
            return div().h(px(0.0)).flex_shrink_0().into_any_element();
        }
        let rows = self.panel_shown_rows(id);
        let (sort_key, sort_asc, all_sel) = match self.panels.get(&id) {
            Some(p) => {
                let all =
                    !rows.is_empty() && rows.iter().all(|(_, entry)| p.is_entry_selected(entry));
                (p.view_options.sort_key, p.view_options.sort_asc, all)
            }
            None => (SortKey::Name, true, false),
        };
        let sort_arrow = if sort_asc { "↑" } else { "↓" };
        let view = self
            .panels
            .get(&id)
            .map_or(ViewMode::Details, |panel| panel.view_options.view);
        let current_dir = self
            .panels
            .get(&id)
            .and_then(|panel| panel.current_path.clone());
        if view == ViewMode::Tree {
            return div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(28.0))
                .px_2()
                .text_xs()
                .text_color(text_faint(self.palette))
                .border_b_1()
                .border_color(border_c(self.palette))
                .child(self.tree_sort_header(
                    id,
                    SortKey::Name,
                    "Name",
                    None,
                    false,
                    false,
                    sort_key,
                    sort_asc,
                    cx,
                ))
                .child(self.tree_sort_header(
                    id,
                    SortKey::Type,
                    "Type",
                    Some(140.0),
                    false,
                    false,
                    sort_key,
                    sort_asc,
                    cx,
                ))
                .child(self.tree_sort_header(
                    id,
                    SortKey::Modified,
                    "Date Modified",
                    Some(150.0),
                    false,
                    false,
                    sort_key,
                    sort_asc,
                    cx,
                ))
                .child(self.tree_sort_header(
                    id,
                    SortKey::Folders,
                    "Folders",
                    Some(58.0),
                    true,
                    false,
                    sort_key,
                    sort_asc,
                    cx,
                ))
                .child(self.tree_sort_header(
                    id,
                    SortKey::Files,
                    "Files",
                    Some(58.0),
                    true,
                    false,
                    sort_key,
                    sort_asc,
                    cx,
                ))
                .child(self.tree_sort_header(
                    id,
                    SortKey::Size,
                    "Size",
                    Some(90.0),
                    false,
                    true,
                    sort_key,
                    sort_asc,
                    cx,
                ))
                .into_any_element();
        }
        if view == ViewMode::List {
            return div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(28.0))
                .px_2()
                .text_xs()
                .text_color(text_faint(self.palette))
                .border_b_1()
                .border_color(border_c(self.palette))
                .child(
                    div()
                        .id(SharedString::from(format!("p{id}-sel-all")))
                        .w(px(14.0))
                        .h(px(14.0))
                        .mr_2()
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .bg(if all_sel {
                            accent(self.palette)
                        } else {
                            bg_main(self.palette)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(0xffffff))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.panel_select_all(id, cx);
                        }))
                        .child(if all_sel { "✓" } else { "" }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("p{id}-sort-name")))
                        .w(px(250.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .hover(|style| style.text_color(text_dim(self.palette)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.panel_sort(id, SortKey::Name, cx);
                        }))
                        .child(format!("Name  {sort_arrow}"))
                        .child(Icon::new(IconName::ArrowUpDown)),
                )
                .into_any_element();
        }
        if view == ViewMode::Details {
            let panel = self.panels.get(&id);
            let this_pc_details = panel.is_some_and(|panel| panel.current == "This PC");
            let order = if this_pc_details {
                THIS_PC_COLUMNS
                    .iter()
                    .map(|(column, _)| (*column).to_string())
                    .collect()
            } else {
                normalize_details_column_order(
                    panel.map(|panel| panel.view_options.details_column_order.as_slice()),
                )
            };
            let hidden = if this_pc_details {
                HashSet::new()
            } else {
                panel
                    .map(|panel| panel.view_options.hidden_details_columns.clone())
                    .unwrap_or_default()
            };
            let visible: Vec<String> = order
                .into_iter()
                .filter(|column| !hidden.contains(column))
                .collect();
            let headers: Vec<AnyElement> = visible
                .iter()
                .filter_map(|column| {
                    if this_pc_details {
                        let (key, label) =
                            THIS_PC_COLUMNS.iter().find(|(key, _)| *key == column)?;
                        Some(self.this_pc_column_header(
                            id,
                            key,
                            label,
                            this_pc_column_width(key),
                            sort_key,
                            sort_asc,
                            cx,
                        ))
                    } else {
                        let (key, label) =
                            DETAILS_COLUMNS.iter().find(|(key, _)| *key == column)?;
                        Some(self.detail_column_header(
                            id,
                            key,
                            label,
                            self.panel_detail_column_width(id, key),
                            sort_key,
                            sort_asc,
                            cx,
                        ))
                    }
                })
                .collect();
            let horizontal_scroll =
                self.details_horizontal_scroll_handle(id, current_dir.as_deref());
            let name_offset = visible
                .iter()
                .take_while(|column| column.as_str() != "name")
                .map(|column| {
                    if this_pc_details {
                        this_pc_column_width(column)
                    } else {
                        self.panel_detail_column_width(id, column)
                    }
                })
                .sum::<f32>();
            let header_min_width = visible
                .iter()
                .map(|column| {
                    if this_pc_details {
                        this_pc_column_width(column)
                    } else {
                        self.panel_detail_column_width(id, column)
                    }
                })
                .sum::<f32>()
                + 26.0;
            let header_scroll_id = current_dir.as_deref().map_or_else(
                || SharedString::from(format!("p{id}-details-header-virtual")),
                |path| panel_path_scroll_id(id, "details-header", path),
            );
            return div()
                .id(header_scroll_id.clone())
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .h(px(28.0))
                .min_w(px(header_min_width))
                // Rows sit 8px in from the card edge; the header lines up.
                .px(px(17.0))
                .text_xs()
                .text_color(text_faint(self.palette))
                .border_b_1()
                .border_color(border_c(self.palette))
                .drift_overflow_x(self.settings.reverse_scroll_direction)
                .mirror_horizontal_scroll(horizontal_scroll.clone())
                .without_scrollbar()
                .id(header_scroll_id)
                .child(
                    selection_indicator::checkbox(
                        SharedString::from(format!("p{id}-sel-all")),
                        all_sel,
                        self.palette,
                    )
                    .absolute()
                    .left(px(19.0 + name_offset))
                    .top(px(7.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_select_all(id, cx);
                    }))
                    .test_support(),
                )
                .children(headers)
                .child(div().flex_1())
                .into_any_element();
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(28.0))
            .px_2()
            .text_xs()
            .text_color(text_faint(self.palette))
            .border_b_1()
            .border_color(border_c(self.palette))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-sel-all")))
                    .w(px(14.0))
                    .h(px(14.0))
                    .mr_2()
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(border_c(self.palette))
                    .bg(if all_sel {
                        accent(self.palette)
                    } else {
                        bg_main(self.palette)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xffffff))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_select_all(id, cx);
                    }))
                    .child(if all_sel { "✓" } else { "" }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-sort-name")))
                    .w(px(260.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.text_color(text_dim(self.palette)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_sort(id, SortKey::Name, cx);
                    }))
                    .child(format!("Name  {sort_arrow}"))
                    .child(Icon::new(IconName::ArrowUpDown)),
            )
            .child(col_div(self.palette))
            .child(
                div()
                    .w(px(150.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .child("Type")
                    .child(Icon::new(IconName::Funnel)),
            )
            .child(col_div(self.palette))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-sort-date")))
                    .w(px(150.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.text_color(text_dim(self.palette)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_sort(id, SortKey::Modified, cx);
                    }))
                    .child(if sort_key == SortKey::Modified {
                        format!("Date Modified  {sort_arrow}")
                    } else {
                        "Date Modified".to_string()
                    }),
            )
            .child(col_div(self.palette))
            .child(
                div()
                    .w(px(70.0))
                    .flex_shrink_0()
                    .text_center()
                    .child("Folders"),
            )
            .child(col_div(self.palette))
            .child(
                div()
                    .w(px(70.0))
                    .flex_shrink_0()
                    .text_center()
                    .child("Files"),
            )
            .child(col_div(self.palette))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-sort-size")))
                    .flex_1()
                    .text_right()
                    .pr_2()
                    .cursor_pointer()
                    .hover(|s| s.text_color(text_dim(self.palette)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel_sort(id, SortKey::Size, cx);
                    }))
                    .child(if sort_key == SortKey::Size {
                        format!("Size  {sort_arrow}")
                    } else {
                        "Size".to_string()
                    }),
            )
            .into_any_element()
    }

    /// The filter field at the end of the address line, after the `›`
    /// prompt: type to filter, with the subfolder, pin, confirm and clear
    /// controls beside it.
    pub(super) fn leaf_filter_field(
        &self,
        id: PanelId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(panel) = self.panels.get(&id) else {
            return div().into_any_element();
        };
        let focused = panel
            .listing
            .file_filter
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let scope = panel.listing.include_subfolders;
        let pinned = panel.listing.filter_pinned;
        let scope_label = if scope {
            "Files in this folder and its subfolders are listed."
        } else {
            "Only files in the current folder are listed."
        };
        let (width, folded) = filter_field_width(
            focused,
            panel.listing.file_query.is_empty(),
            panel.content_width,
        );
        // An idle, empty filter shows a block cursor after the prompt so the
        // address line reads as somewhere to type.
        let show_block = !folded && !focused && panel.listing.file_query.is_empty();
        let mut input_area = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .when(folded, |element| element.w(px(width)))
            .when(!folded, |element| element.flex_1().min_w(px(width)))
            .overflow_hidden()
            .id(SharedString::from(format!("p{id}-filter-field")))
            .when(folded, |element| {
                element
                    .cursor_text()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.active = id;
                        this.run_action("filter.focus", window, cx);
                    }))
            })
            .pr_1()
            .h_full()
            .child(
                div()
                    .flex_shrink_0()
                    .pr(px(6.0))
                    .font_family(ADDRESS_FONT)
                    .text_color(accent(self.palette))
                    .child("›"),
            )
            .when(show_block, |element| {
                let block = div()
                    .id(SharedString::from(format!("p{id}-filter-block-cursor")))
                    .flex_shrink_0()
                    .w(px(7.0))
                    .h(px(15.0))
                    .mr(px(2.0))
                    .bg(accent(self.palette));
                element.child(block)
            })
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-filter-input-tip")))
                    .flex_1()
                    .min_w(px(0.0))
                    // Same face and size as the path.
                    .font_family(ADDRESS_FONT)
                    .text_size(px(13.0))
                    // The input lays its line out 1 px lower than plain text;
                    // the padding recentres it on the path.
                    .pb(px(2.0))
                    .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        let modifiers = event.keystroke.modifiers;
                        let action = this.action_for_key(&Drift::event_name(event));
                        if let Some(action) = action.filter(|action| {
                            matches!(action, Command::SearchOpen | Command::ListingSubfolders)
                        }) {
                            this.active = id;
                            this.run_action(action.id(), window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if modifiers.alt || modifiers.platform || modifiers.function {
                            return;
                        }
                        // Stepping into the results hands the keyboard to the
                        // listing. With type-to-filter, letters keep extending
                        // the query from there, while Enter and the arrows act
                        // on files. Space stays in the query while it is being
                        // typed so names with spaces can be filtered, and
                        // previews once navigation has moved into the results.
                        let hand_off =
                            |this: &mut Drift, window: &mut Window, cx: &mut Context<Drift>| {
                                if this.settings.character_key_action
                                    == crate::config::CharacterKeyAction::TypeInFilter
                                {
                                    this.clear_filter_typing();
                                    window.focus(&this.chrome.focus_handle, cx);
                                }
                            };
                        let in_columns = this
                            .panels
                            .get(&id)
                            .is_some_and(|panel| panel.view_options.view == ViewMode::Columns);
                        match event.keystroke.key.as_str() {
                            "up" | "down" => {
                                let rows = if this
                                    .panels
                                    .get(&id)
                                    .is_some_and(|p| p.view_options.view == ViewMode::Grid)
                                {
                                    this.grid_scroll_geometry(id).0 as isize
                                } else {
                                    1
                                };
                                let delta = if event.keystroke.key == "up" {
                                    -rows
                                } else {
                                    rows
                                };
                                this.active = id;
                                this.panel_move_selection(id, delta, modifiers, cx);
                                hand_off(this, window, cx);
                                cx.stop_propagation();
                            }
                            // In Columns, Left and Right mean moving between
                            // columns, not moving the text caret.
                            "left" | "right" if in_columns && !modifiers.modified() => {
                                this.active = id;
                                this.panel_move_columns_horizontally(
                                    id,
                                    if event.keystroke.key == "left" { -1 } else { 1 },
                                    cx,
                                );
                                hand_off(this, window, cx);
                                cx.stop_propagation();
                            }
                            // With nothing typed there is no caret to move, so
                            // Left walks up a folder. Focus stays in the box,
                            // so repeated presses keep climbing.
                            "left"
                                if !modifiers.modified()
                                    && this
                                        .panels
                                        .get(&id)
                                        // The input's own text: the panel's copy of
                                        // the query catches up a frame later.
                                        .is_some_and(|panel| {
                                            panel.listing.file_filter.read(cx).value().is_empty()
                                        })
                                    && !this.filter_is_composing(id, window, cx) =>
                            {
                                this.active = id;
                                this.panel_go_parent(id, cx);
                                cx.stop_propagation();
                            }
                            // Right is the way back down: with the caret at
                            // the end of the text (where Right has nothing to
                            // do) and a folder highlighted, it opens it.
                            "right"
                                if !modifiers.modified()
                                    && this.filter_caret_at_end(id, cx)
                                    && this.highlighted_single_folder(id)
                                    && !this.filter_is_composing(id, window, cx) =>
                            {
                                this.active = id;
                                this.panel_open_selected(id, cx);
                                cx.stop_propagation();
                            }
                            // A deliberately focused filter box keeps the
                            // listing's most important key: Enter opens the
                            // highlighted row instead of stranding the user in
                            // the text field. Navigation keys (up/down above)
                            // work the same way.
                            "enter"
                                if !modifiers.modified()
                                    && this.rename.inline.is_none()
                                    && !this.filter_is_composing(id, window, cx) =>
                            {
                                this.active = id;
                                this.panel_open_selected(id, cx);
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    }))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            Vec::new(),
                            vec![
                                self.tooltip_command("Filter", "filter.focus"),
                                self.tooltip_command("Search In Subfolders", "search.open"),
                            ],
                            true,
                        )
                    })
                    .child(
                        Input::new(&panel.listing.file_filter)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(false),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-subfolders")))
                    .test_support()
                    .size(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(if scope {
                        accent(self.palette)
                    } else {
                        text_faint(self.palette)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec![scope_label.into()],
                            vec![self.tooltip_command("Toggle Subfolders", "listing.subfolders")],
                            true,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.panel_toggle_subfolders(id, cx);
                    }))
                    .child(Icon::new(IconName::FolderTree).small()),
            );
        if focused {
            input_area = input_area
                .child(
                    div()
                        .id(SharedString::from(format!("p{id}-filter-pin")))
                        .test_support()
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .text_color(if pinned {
                            accent(self.palette)
                        } else {
                            text_faint(self.palette)
                        })
                        .hover(|s| s.bg(bg_hover(self.palette)))
                        .when(true, |el| {
                            self.info_tip(
                                el,
                                vec![if pinned {
                                    "Keep filter on folder change."
                                } else {
                                    "Reset filter on folder change."
                                }
                                .into()],
                                Vec::new(),
                                true,
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = this.panels.get_mut(&id) {
                                p.listing.filter_pinned = !p.listing.filter_pinned;
                            }
                            this.save_layout();
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Pin).small()),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("p{id}-filter-confirm")))
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(true, |el| self.control_tip(el, "Focus File List", ""))
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.focus(&this.chrome.focus_handle, cx);
                        }))
                        .child(Icon::new(IconName::CornerDownRight).small()),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("p{id}-filter-clear")))
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(true, |el| self.control_tip(el, "Clear Filter", ""))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(p) = this.panels.get(&id) {
                                p.listing
                                    .file_filter
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        }))
                        .child(Icon::new(IconName::X).small()),
                );
        }
        input_area.into_any_element()
    }

    /// The folder's name as a title, with what it holds beside it.
    pub(super) fn leaf_title_row(&self, id: PanelId) -> AnyElement {
        let Some(panel) = self.panels.get(&id) else {
            return div().h(px(TITLE_ROW_HEIGHT)).into_any_element();
        };
        let summary = folder_summary(self.panel_entries(id).iter().map(|entry| {
            (
                entry.is_folder,
                entry
                    .size_bytes
                    .or_else(|| entry.folder_totals.as_ref().map(|totals| totals.bytes)),
            )
        }));
        div()
            .id(SharedString::from(format!("p{id}-title-row")))
            .test_support()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(12.0))
            .h(px(TITLE_ROW_HEIGHT))
            .flex_shrink_0()
            .px(px(18.0))
            .pt(px(6.0))
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(relative(0.7))
                    .truncate()
                    .text_size(px(22.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_main(self.palette))
                    .child(self.path_short_label(&panel.current)),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .child(summary),
            )
            .into_any_element()
    }

    pub(super) fn leaf_footer(
        &self,
        id: PanelId,
        _show_percent: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(panel) = self.panels.get(&id) else {
            return div().into_any_element();
        };
        let rows = self.panel_shown_rows(id);
        let entries = self.panel_entries(id);
        let folders_total = entries.iter().filter(|f| f.is_folder).count();
        let files_total = entries.len() - folders_total;
        let folders_shown = rows.iter().filter(|(_, f)| f.is_folder).count();
        let files_shown = rows.len() - folders_shown;
        let show_files = panel.listing.show_files;
        let show_folders = panel.listing.show_folders;
        let folder_order = panel.view_options.folder_order;
        let zoom_percent = 100 + panel.content_zoom;
        let system = if self.settings.show_system_files {
            "Including system items."
        } else {
            "Excluding system items."
        };
        let scanning = panel
            .listing
            .descendants
            .as_ref()
            .is_some_and(|scan| scan.scanning);
        let incomplete = panel
            .listing
            .descendants
            .as_ref()
            .is_some_and(|scan| !scan.scanning && !scan.complete);
        let view_label = match panel.view_options.view {
            ViewMode::Details => "Details",
            ViewMode::Grid => "Icons",
            ViewMode::Photos => "Photos",
            ViewMode::List => "List",
            ViewMode::Tree => "Tree",
            ViewMode::Columns => "Columns",
        };
        let order_label = match folder_order {
            FolderOrder::FoldersFirst => "Folders first, then files.",
            FolderOrder::FilesFirst => "Files first, then folders.",
            FolderOrder::Mixed => "Folders and files are mixed.",
        };
        let mut right = div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h_full()
            .border_l_1()
            .border_color(border_c(self.palette))
            .text_xs()
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-selection-count")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.panel_clear_selection(id, cx)))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec![format!("{} selected items", panel.selection.len())],
                            vec![("Clear Selection".into(), Vec::new())],
                            true,
                        )
                    })
                    .child(format!("{}", panel.selection.len())),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-folder-count")))
                    .test_support()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .rounded_md()
                    .text_color(if show_folders {
                        text_dim(self.palette)
                    } else {
                        text_faint(self.palette)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec![
                                if show_folders {
                                    "Folders are listed."
                                } else {
                                    "Folders are hidden."
                                }
                                .into(),
                                system.into(),
                            ],
                            vec![
                                self.tooltip_command("Toggle Folders", "visibility.folders.toggle")
                            ],
                            true,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.panel_set_visibility(id, None, Some(!show_folders), cx);
                    }))
                    .child(Icon::new(IconName::Folder).small())
                    .child(format!("{folders_shown}/{folders_total}")),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-file-count")))
                    .test_support()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .rounded_md()
                    .text_color(if show_files {
                        text_dim(self.palette)
                    } else {
                        text_faint(self.palette)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec![
                                if show_files {
                                    "Files are listed."
                                } else {
                                    "Files are hidden."
                                }
                                .into(),
                                system.into(),
                            ],
                            vec![self.tooltip_command("Toggle Files", "visibility.files.toggle")],
                            true,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.panel_set_visibility(id, Some(!show_files), None, cx);
                    }))
                    .child(Icon::new(IconName::File).small())
                    .child(format!("{files_shown}/{files_total}")),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-folder-order")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec![order_label.into()],
                            vec![self.tooltip_command(
                                "Cycle Folders Sort Order",
                                "sort.cycle-folder-order",
                            )],
                            true,
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.active = id;
                        this.run_action("sort.cycle-folder-order", window, cx);
                    }))
                    .child(Icon::new(IconName::Folder).small()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-view-selector")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.view_peek = Some(id);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.view_peek = None;
                        this.open_overlay(Overlay::ViewSelector(id));
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::List).small())
                    .child(view_label),
            )
            .child(self.zoom_stepper(&self.zoom_stepper_model(id, zoom_percent), cx));
        if let Some(branch) = self
            .git
            .snapshots
            .get(&id)
            .and_then(|snapshot| snapshot.branch.as_deref())
        {
            right = right.child(
                div()
                    .id(SharedString::from(format!("p{id}-git-branch")))
                    .px_1()
                    .max_w(px(180.0))
                    .truncate()
                    .text_color(text_dim(self.palette))
                    .child(format!("⎇ {branch}")),
            );
        }
        // While a file drag is over this panel, the status text says what
        // the drop will do and which modifiers change it.
        let drag_hint = self.panel_drag_hint(id, window.modifiers());
        let dragging = drag_hint.is_some();
        div()
            .h(px(30.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .pl_2()
            .border_t_1()
            .border_color(border_c(self.palette))
            .rounded_b(px(CARD_RADIUS))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_xs()
                    .text_color(if drag_hint.is_some() {
                        accent(self.palette)
                    } else {
                        text_dim(self.palette)
                    })
                    .px_2()
                    .child(if let Some(hint) = drag_hint {
                        hint
                    } else if scanning {
                        "Reading subfolders…".into()
                    } else if incomplete {
                        "Some subfolders could not be read.".into()
                    } else {
                        self.chrome.status_message.clone().unwrap_or_default()
                    })
                    // A thin, non-layout-affecting busy indicator. The bar only
                    // exists while an operation runs; the repeating animation is
                    // capped so it does not drive a full frame every vsync, and
                    // reduce motion freezes it at a visible static position.
                    .when_some(self.panel_operation_progress(id), |element, fraction| {
                        element.child(
                            div()
                                .id(SharedString::from(format!("p{id}-operation-progress")))
                                .test_support()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(2.0))
                                .bg(bg_tabbar(self.palette))
                                .child(match fraction {
                                    // Real progress from the Shell: a filling bar.
                                    Some(fraction) => div()
                                        .id(SharedString::from(format!(
                                            "p{id}-operation-progress-fill"
                                        )))
                                        .test_support()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .h_full()
                                        .w(relative(fraction.clamp(0.01, 1.0)))
                                        .bg(accent(self.palette))
                                        .into_any_element(),
                                    None => div()
                                        .absolute()
                                        .top_0()
                                        .h_full()
                                        .w(relative(0.25))
                                        .bg(accent(self.palette))
                                        .with_animation(
                                            SharedString::from(format!(
                                                "p{id}-operation-progress-slide"
                                            )),
                                            gpui_kit::Animation::new(
                                                std::time::Duration::from_millis(900),
                                            )
                                            .repeat()
                                            .with_max_fps(24.0),
                                            |bar, progress| bar.left(relative(progress * 0.75)),
                                        )
                                        .into_any_element(),
                                }),
                        )
                    }),
            )
            .when(
                id == self.active
                    && !dragging
                    && !scanning
                    && !incomplete
                    && self.live_bookmark_undo().is_some(),
                |element| {
                    element.child(
                        div()
                            .id("status-undo")
                            .test_support()
                            .flex_shrink_0()
                            .px_2()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent(self.palette))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child("Undo")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.undo_bookmark_removal();
                                cx.notify();
                            })),
                    )
                },
            )
            .when(
                id == self.active
                    && !dragging
                    && !scanning
                    && !incomplete
                    && self.live_missing_bookmark_prompt().is_some(),
                |element| {
                    element.child(
                        div()
                            .id("status-remove-missing-bookmark")
                            .test_support()
                            .flex_shrink_0()
                            .px_2()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent(self.palette))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child("Remove bookmark")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remove_prompted_bookmark(cx);
                                cx.notify();
                            })),
                    )
                },
            )
            .when(self.operations_hub.details.is_some(), |element| {
                element.child(
                    div()
                        .id(SharedString::from(format!("p{id}-operation-details")))
                        .test_support()
                        .px_2()
                        .text_xs()
                        .text_color(accent(self.palette))
                        .cursor_pointer()
                        .hover(|style| style.bg(bg_hover(self.palette)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_overlays();
                            if let Some(job) = this.operations_hub.details_job {
                                this.operations_hub.jobs.acknowledge(job);
                            }
                            this.open_overlay(Overlay::OperationDetails);
                            window.focus(&this.chrome.focus_handle, cx);
                            cx.notify();
                        }))
                        .child("Details"),
                )
            })
            .child(right)
            .into_any_element()
    }

    /// Footer content zoom control: − / value / +. The value opens the
    /// preset menu, and Ctrl-wheel anywhere over the stepper zooms.
    /// The zoom stepper's model for one panel, with its shortcut labels.
    fn zoom_stepper_model(&self, id: PanelId, percent: i32) -> ZoomStepperModel {
        ZoomStepperModel::new(
            id,
            percent,
            self.tooltip_command("Zoom In Content", "content.zoom-in"),
            self.tooltip_command("Zoom Out Content", "content.zoom-out"),
        )
    }

    fn zoom_stepper(&self, model: &ZoomStepperModel, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, percent) = (model.id, model.percent);
        let zoom_in = model.zoom_in_tip.clone();
        let zoom_out = model.zoom_out_tip.clone();
        let step_button = |key: &str, icon: IconName, enabled: bool, delta: i32| {
            div()
                .id(SharedString::from(format!("p{id}-zoom-{key}")))
                .test_support()
                .w(px(20.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(if enabled {
                    text_dim(self.palette)
                } else {
                    text_faint(self.palette)
                })
                .when(!enabled, |el| el.opacity(0.45))
                .when(enabled, |el| {
                    el.cursor_pointer().hover(|s| {
                        s.bg(bg_hover(self.palette))
                            .text_color(text_main(self.palette))
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if enabled {
                        this.panel_zoom(id, delta, cx);
                    }
                }))
                .child(Icon::new(icon).xsmall())
        };
        let changed = model.is_changed();
        div()
            .id(SharedString::from(format!("p{id}-zoom-stepper")))
            .flex()
            .flex_row()
            .items_center()
            .h(px(22.0))
            .ml_1()
            .rounded_md()
            .border_1()
            .border_color(border_c(self.palette))
            .overflow_hidden()
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                if event.modifiers.control {
                    let delta = match event.delta {
                        ScrollDelta::Lines(d) => d.y,
                        ScrollDelta::Pixels(d) => f32::from(d.y),
                    };
                    let step = if delta > 0.0 {
                        CONTENT_ZOOM_STEP
                    } else {
                        -CONTENT_ZOOM_STEP
                    };
                    this.panel_zoom(id, step, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                step_button(
                    "out",
                    IconName::Minus,
                    model.can_zoom_out(),
                    -CONTENT_ZOOM_STEP,
                )
                .when(true, |el| {
                    self.info_tip(el, Vec::new(), vec![zoom_out.clone()], true)
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-content-zoom")))
                    .test_support()
                    .h_full()
                    .min_w(px(44.0))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_l_1()
                    .border_r_1()
                    .border_color(border_c(self.palette))
                    .cursor_pointer()
                    .text_color(if changed {
                        accent(self.palette)
                    } else {
                        text_main(self.palette)
                    })
                    .when(self.overlays.is(Overlay::ZoomMenu(id)), |el| {
                        el.bg(bg_hover(self.palette))
                    })
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .when(true, |el| {
                        self.info_tip(
                            el,
                            vec![
                                format!("Content zoom {percent}%."),
                                "Click for preset levels and reset.".into(),
                            ],
                            vec![zoom_in.clone(), zoom_out.clone()],
                            true,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.active = id;
                        this.close_view_selector();
                        this.toggle_overlay(Overlay::ZoomMenu(id));
                        cx.notify();
                    }))
                    .child(format!("{percent}%")),
            )
            .child(
                step_button("in", IconName::Plus, model.can_zoom_in(), CONTENT_ZOOM_STEP)
                    .when(true, |el| {
                        self.info_tip(el, Vec::new(), vec![zoom_in], true)
                    }),
            )
    }

    pub(super) fn zoom_menu_popup(&self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let current = self.panels.get(&id).map_or(100, |p| 100 + p.content_zoom);
        let option =
            |key: String, label: String, hint: Option<&str>, percent: i32, checked: bool| {
                div()
                    .id(SharedString::from(format!("p{id}-zoom-option-{key}")))
                    .test_support()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(if checked {
                        accent(self.palette)
                    } else {
                        text_main(self.palette)
                    })
                    .hover(|s| s.bg(bg_hover(self.palette)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.overlays
                            .close_if_matches(|o| matches!(o, Overlay::ZoomMenu(_)));
                        this.panel_set_zoom_percent(id, percent, cx);
                    }))
                    .child(div().w(px(12.0)).when(checked, |el| el.child("✓")))
                    .child(label)
                    .child(div().flex_1())
                    .when_some(hint, |el, hint| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(text_faint(self.palette))
                                .child(hint.to_string()),
                        )
                    })
                    .into_any_element()
            };
        let mut rows = CONTENT_ZOOM_PRESETS
            .into_iter()
            .map(|percent| {
                option(
                    percent.to_string(),
                    format!("{percent}%"),
                    (percent == 100).then_some("default"),
                    percent,
                    percent == current,
                )
            })
            .collect::<Vec<_>>();
        rows.push(
            div()
                .my_1()
                .h(px(1.0))
                .bg(border_c(self.palette))
                .into_any_element(),
        );
        rows.push(option(
            "reset".into(),
            "Reset to 100%".into(),
            None,
            100,
            false,
        ));
        overlay::dismiss_layer(SharedString::from(format!("p{id}-zoom-dismiss")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.overlays
                    .close_if_matches(|o| matches!(o, Overlay::ZoomMenu(_)));
                cx.notify();
            }))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .w(px(160.0))
                    .pb(px(30.0))
                    .child(
                        overlay::popup_surface(SharedString::from(format!("p{id}-zoom-popup")))
                            .test_support()
                            .w_full()
                            .p_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(border_c(self.palette))
                            .bg(bg_main(self.palette))
                            .shadow_lg()
                            .child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .pb_1()
                                    .text_xs()
                                    .text_color(text_faint(self.palette))
                                    .child("CONTENT ZOOM"),
                            )
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn view_selector_popup(&self, id: PanelId, cx: &mut Context<Self>) -> AnyElement {
        let selected = self
            .panels
            .get(&id)
            .map(|p| (p.view_options.view, p.view_options.grid_size.as_str()));
        let rows = VIEW_SELECTOR_CHOICES
            .into_iter()
            .map(|(key, label, mode, preview)| {
                let checked = selected.is_some_and(|(view, size)| {
                    view == mode && (mode != ViewMode::Grid || key == size)
                });
                let check = if checked {
                    div()
                        .id(SharedString::from(format!("p{id}-view-check-{key}")))
                        .test_support()
                        .text_color(accent(self.palette))
                        .child("✓")
                        .into_any_element()
                } else {
                    div().w(px(10.0)).into_any_element()
                };
                div()
                    .id(SharedString::from(format!("p{id}-view-choice-{key}")))
                    .test_support()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if checked {
                        accent(self.palette).alpha(0.75)
                    } else {
                        border_c(self.palette)
                    })
                    .cursor_pointer()
                    .bg(if checked {
                        accent(self.palette).alpha(0.12)
                    } else {
                        bg_main(self.palette)
                    })
                    .text_color(if checked {
                        accent(self.palette)
                    } else {
                        text_main(self.palette)
                    })
                    .hover(|s| {
                        s.bg(bg_hover(self.palette))
                            .border_color(accent(self.palette).alpha(0.4))
                    })
                    .when(true, |el| {
                        self.control_tip(el, label, &format!("view.{key}"))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if mode == ViewMode::Grid {
                            this.panel_set_grid_size(id, key, cx);
                        }
                        this.panel_set_view(id, mode, cx);
                        this.close_view_selector();
                        cx.notify();
                    }))
                    .child(view_selector_preview_el(
                        id,
                        key,
                        preview,
                        checked,
                        self.palette,
                    ))
                    .child(label)
                    .child(div().flex_1())
                    .child(check)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let view = cx.entity().downgrade();
        let leave_listener = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let view = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
                        let _ = view.update(cx, |this, cx| {
                            if this.view_peek == Some(id) {
                                this.view_peek = None;
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full();
        overlay::dismiss_layer(SharedString::from(format!("p{id}-view-dismiss")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_view_selector();
                cx.notify();
            }))
            .child(
                div()
                    .id(SharedString::from(format!("p{id}-view-hover-area")))
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .w(px(180.0))
                    .pb(px(30.0))
                    .child(leave_listener)
                    .child(
                        overlay::popup_surface(SharedString::from(format!("p{id}-view-popup")))
                            .test_support()
                            .w_full()
                            .p_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(border_c(self.palette))
                            .bg(bg_main(self.palette))
                            .shadow_lg()
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn filter_mode_popup(
        &self,
        panel_id: PanelId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self
            .panels
            .get(&panel_id)
            .map_or(FilterMode::All, |panel| panel.listing.filter);
        let (show_files, show_folders) = self.panels.get(&panel_id).map_or((true, true), |panel| {
            (panel.listing.show_files, panel.listing.show_folders)
        });
        let options = [
            ("all", "All items", FilterMode::All),
            ("files", "Files only", FilterMode::FilesOnly),
            ("folders", "Folders only", FilterMode::FoldersOnly),
            ("large", "Large files", FilterMode::LargeOnly),
        ];
        let rows = options.into_iter().map(|(key, label, mode)| {
            let is_selected = selected == mode;
            div()
                .id(SharedString::from(format!("p{panel_id}-filter-{key}")))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(32.0))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.active = panel_id;
                    this.panel_set_filter(panel_id, mode, cx);
                }))
                .child(if is_selected {
                    Icon::new(IconName::Check).small()
                } else {
                    Icon::new(IconName::Check).small().invisible()
                })
                .child(label)
                .into_any_element()
        });

        div()
            .id(SharedString::from(format!("p{panel_id}-filter-menu")))
            .absolute()
            .left(px(8.0))
            .bottom(px(36.0))
            .w(px(196.0))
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
            .child(div().mx_2().my_1().h(px(1.0)).bg(border_c(self.palette)))
            .child(
                div()
                    .id(SharedString::from(format!("p{panel_id}-show-files")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(30.0))
                    .px_2()
                    .cursor_pointer()
                    .hover(|style| style.bg(bg_hover(self.palette)).rounded_md())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.active = panel_id;
                        let visible = this
                            .panels
                            .get(&panel_id)
                            .is_some_and(|panel| panel.listing.show_files);
                        this.panel_set_visibility(panel_id, Some(!visible), None, cx);
                    }))
                    .child(if show_files {
                        Icon::new(IconName::Check).small()
                    } else {
                        Icon::new(IconName::Check).small().invisible()
                    })
                    .child("Show files"),
            )
            .child(
                div()
                    .id(SharedString::from(format!("p{panel_id}-show-folders")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(30.0))
                    .px_2()
                    .cursor_pointer()
                    .hover(|style| style.bg(bg_hover(self.palette)).rounded_md())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.active = panel_id;
                        let visible = this
                            .panels
                            .get(&panel_id)
                            .is_some_and(|panel| panel.listing.show_folders);
                        this.panel_set_visibility(panel_id, None, Some(!visible), cx);
                    }))
                    .child(if show_folders {
                        Icon::new(IconName::Check).small()
                    } else {
                        Icon::new(IconName::Check).small().invisible()
                    })
                    .child("Show folders"),
            )
            .into_any_element()
    }
}

/// Width of the address-line filter, and whether it is folded to its `›`.
/// In a narrow panel an idle, empty filter folds so the path keeps the room;
/// focus or a query opens it again.
pub(crate) fn filter_field_width(
    focused: bool,
    query_empty: bool,
    content_width: f32,
) -> (f32, bool) {
    if !focused && query_empty && content_width < FILTER_FOLD_WIDTH {
        (22.0, true)
    } else if focused {
        ((content_width * 0.4).clamp(160.0, 340.0), false)
    } else {
        ((content_width * 0.25).clamp(140.0, 240.0), false)
    }
}

/// The title row's "N folders · M files · size" from each entry's folder
/// flag and known size. The size is left out until something has one.
pub(crate) fn folder_summary(entries: impl Iterator<Item = (bool, Option<u64>)>) -> String {
    let (mut folders, mut files, mut total) = (0usize, 0usize, 0u64);
    for (is_folder, size) in entries {
        if is_folder {
            folders += 1;
        } else {
            files += 1;
        }
        total += size.unwrap_or(0);
    }
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let mut parts = vec![
        plural(folders, "folder", "folders"),
        plural(files, "file", "files"),
    ];
    if total > 0 {
        parts.push(fs::format_size(total).0);
    }
    parts.join(" · ")
}
