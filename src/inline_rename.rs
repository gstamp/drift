//! Filename editing stays in the listing; editors are allocated only for visible rows.
use crate::overlay::Overlay;
use crate::rename_commands::{self, FileDates, Insertion};
use crate::rename_session::{
    Direction, Draft, EditorTransition, FinishIntent, Origin, Source, View,
};
use crate::rename_text::{Deletion, Movement, Selection};
use crate::{
    accent, new_input, row_target_path, BatchRenameContext, Drift, FileEntry, PanelId, ViewMode,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::Focusable;
use gpui_kit::{
    canvas, div, fill, px, AnyElement, App, Bounds, ContentMask, Context, Entity,
    EntityInputHandler, MouseButton, SharedString, Subscription, TestSupportExt, TextAlign, Window,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[path = "rename_selection.rs"]
mod selection;

const RENAME_HINT: &str = "Rename selected filenames · Enter apply · Tab apply + next · Esc cancel";

// Standard inputs deliberately hide their marks when unfocused. These are
// linked editors, so paint the secondary marks using the input's actual shaped
// geometry after it paints. Repaint selected glyphs over the highlight rather
// than tinting the text with a translucent foreground overlay.
/// Text box for a wrapping file name: its width and font size in pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NameWrap {
    pub width: f32,
    pub font_size: f32,
}

/// Label text for a file name. A truncated label stays on one line. A wrapping
/// label (icon view) is broken into lines by `wrap_name_lines`, and the parent's
/// line clamp adds the ellipsis.
fn name_text(label: String, wrap: Option<NameWrap>, window: &Window) -> gpui_kit::Div {
    match wrap {
        Some(wrap) => div()
            .min_w(px(0.0))
            .child(wrap_name_lines(&label, wrap, window)),
        None => div().truncate().child(label),
    }
}

/// Breaks a name after `-`, `_`, `.` or a space, filling each line greedily
/// with the label's own font. A single piece wider than the box is split by
/// character. Breaks are explicit newlines, so GPUI lays them out as-is.
fn wrap_name_lines(label: &str, wrap: NameWrap, window: &Window) -> String {
    let style = window.text_style();
    let font_size = px(wrap.font_size);
    let fits = |text: &str| -> bool {
        let line = window.text_system().shape_line(
            SharedString::from(text.to_string()),
            font_size,
            &[style.to_run(text.len())],
            None,
        );
        f32::from(line.width) <= wrap.width
    };

    let mut pieces = Vec::new();
    let mut start = 0;
    for (ix, c) in label.char_indices() {
        if matches!(c, '-' | '_' | '.' | ' ') {
            let end = ix + c.len_utf8();
            pieces.push(&label[start..end]);
            start = end;
        }
    }
    if start < label.len() {
        pieces.push(&label[start..]);
    }

    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for piece in pieces {
        let mut rest = piece;
        while !rest.is_empty() {
            let candidate = format!("{line}{rest}");
            if fits(&candidate) {
                line = candidate;
                break;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                continue;
            }
            // The piece alone is wider than the box: split it by character.
            let mut cut = rest.chars().next().map_or(0, char::len_utf8);
            for (ix, c) in rest.char_indices().skip(1) {
                if !fits(&rest[..ix + c.len_utf8()]) {
                    break;
                }
                cut = ix + c.len_utf8();
            }
            lines.push(rest[..cut].to_string());
            rest = &rest[cut..];
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines.join("\n")
}

/// Limits a wrapping name to `lines` lines, ending the last one with an
/// ellipsis. Sets the style directly: `Styled::line_clamp` in the pinned gpui
/// drops its value and only applies overflow-hidden.
pub(crate) fn grid_name_clamp<E: Styled>(mut element: E, lines: usize) -> E {
    element.style().text.line_clamp = Some(lines);
    element.overflow_hidden().text_ellipsis()
}

fn linked_marks(input: Entity<InputState>, selection: Selection, align: TextAlign) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let state = input.read(cx);
            if state.focus_handle(cx).is_focused(window) || !window.is_window_active() {
                return;
            }
            let range = selection.range();
            let caret = selection.cursor;
            let selected_bounds = state.range_to_bounds(&range);
            let caret_bounds = state
                .range_to_bounds(&(caret..caret))
                .zip(state.cursor_layout())
                .map(|(position, (native, _))| {
                    Bounds::new(
                        gpui_kit::point(
                            position
                                .origin
                                .x
                                .min(state.input_bounds().right() - native.size.width),
                            native.origin.y,
                        ),
                        native.size,
                    )
                });
            let text_bounds = state.text_bounds();
            let text = state.value();
            let selection = cx.theme().selection;
            let caret_color = cx.theme().caret;
            let mut style = window.text_style();
            style.color = cx.theme().foreground;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if let Some(selected) = selected_bounds.filter(|_| !range.is_empty()) {
                    window.paint_quad(fill(selected, selection));
                    if let Some(text_bounds) = text_bounds {
                        let line = window.text_system().shape_line(
                            text.clone(),
                            style.font_size.to_pixels(window.rem_size()),
                            &[style.to_run(text.len())],
                            None,
                        );
                        window.with_content_mask(
                            Some(ContentMask { bounds: selected }),
                            |window| {
                                let _ = line.paint(
                                    text_bounds.origin,
                                    selected.size.height,
                                    align,
                                    Some(text_bounds.size.width),
                                    window,
                                    cx,
                                );
                            },
                        );
                    }
                }
                if let Some(caret) = caret_bounds {
                    window.paint_quad(fill(caret, caret_color));
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

pub(crate) struct Session {
    pub model: Draft,
    pub ui: Editors,
}

pub(crate) struct Editors {
    pub editors: HashMap<PathBuf, Entity<InputState>>,
    primary: Option<PathBuf>,
    mouse_selection: bool,
    replay_selection: usize,
    replay_input: Option<Entity<InputState>>,
    replay_generation: u64,
    pub subscriptions: Vec<Subscription>,
    pub current: usize,
}

impl Drift {
    pub(crate) fn remember_inline_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.rename.inline.as_ref().and_then(|session| {
            session
                .model
                .sources()
                .iter()
                .enumerate()
                .find_map(|(index, (path, _))| {
                    let input = session.ui.editors.get(path)?;
                    input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                        .then_some((index, path.clone(), input.clone()))
                })
        });
        if let Some((index, path, input)) = focused {
            let Some(session) = self.rename.inline.as_mut() else {
                return;
            };
            session.ui.current = index;
            self.broadcast_inline_edit(
                &path,
                input.read(cx).value().to_string(),
                window,
                cx,
                false,
            );
            self.capture_inline_selection(window, cx);
            self.sync_inline_selection(&input, window, cx);
        }
    }

    pub(crate) fn focus_after_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.inline.is_some() {
            self.focus_inline_rename(window, cx);
        } else if self.overlays.is(Overlay::Search) {
            window.focus(&self.search.input.read(cx).focus_handle(cx), cx);
        } else if self.panels.values().any(|panel| {
            panel
                .listing
                .file_filter
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        }) {
            // A command such as Search In Subfolders owns the new focus.
        } else {
            window.focus(&self.chrome.focus_handle, cx);
        }
    }

    pub(crate) fn finish_inline_palette(
        &mut self,
        apply: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = apply
            .then(|| {
                self.palette_items()
                    .get(self.pickers.palette_sel)
                    .map(|(id, _)| id.clone())
            })
            .flatten();
        self.close_overlay_if(Overlay::CommandPalette);
        if let Some(action) = action {
            self.run_palette_item(&action, window, cx);
        }
        self.focus_after_palette(window, cx);
        cx.notify();
    }

    pub(crate) fn inline_rename_rows(&self, panel: PanelId) -> Vec<(PathBuf, FileEntry)> {
        let Some(view) = self.panels.get(&panel) else {
            return Vec::new();
        };
        if view.view_options.view == ViewMode::Tree {
            return self
                .panel_tree_rows(panel)
                .into_iter()
                .map(|(path, entry, _)| (path, entry))
                .collect();
        }
        if view.view_options.view == ViewMode::Columns {
            let Some(parent) = view
                .column_selection_parent
                .as_ref()
                .or(view.current_path.as_ref())
            else {
                return Vec::new();
            };
            return self
                .panel_column_rows(panel, parent)
                .into_iter()
                .map(|entry| (parent.join(entry.view.name.as_ref()), entry))
                .collect();
        }
        let mut rows = self.panel_visible(panel);
        if view.view_options.view == ViewMode::Photos {
            crate::photo_layout::sort_photo_rows(&mut rows);
        }
        rows.into_iter()
            .filter_map(|(_, entry)| {
                row_target_path(view.current_path.as_deref(), &entry).map(|path| (path, entry))
            })
            .collect()
    }

    pub(crate) fn cancel_stale_inline_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stale = self.rename.inline.as_ref().is_some_and(|session| {
            self.active != session.model.origin().panel
                || !self
                    .panels
                    .get(&session.model.origin().panel)
                    .is_some_and(|panel| {
                        panel.tabs.id(panel.active_tab) == session.model.origin().tab
                            && panel.current_path.as_ref()
                                == Some(&session.model.origin().directory)
                    })
        });
        if stale {
            let Some(session) = self.rename.inline.take() else {
                return;
            };
            self.rename.session.cancel();
            if session
                .ui
                .editors
                .values()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
            {
                window.focus(&self.chrome.focus_handle, cx);
            }
            self.rename.error = None;
        }
    }

    pub(crate) fn start_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operations_hub.pending {
            self.chrome.status_message =
                Some("Wait for the current file operation to finish".into());
            cx.notify();
            return;
        }
        if self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(crate::archives::is_location)
        {
            self.chrome.status_message = Some(crate::archives::READ_ONLY_MESSAGE.into());
            cx.notify();
            return;
        }
        let selected = self
            .panel_selected_rows(self.active)
            .into_iter()
            .map(|(path, _)| path)
            .collect::<HashSet<_>>();
        let rows = self
            .inline_rename_rows(self.active)
            .into_iter()
            .filter(|(path, _)| selected.contains(path))
            .collect::<Vec<_>>();
        let sources = rows
            .iter()
            .map(|(path, entry)| (path.clone(), entry.is_folder))
            .collect::<Vec<_>>();
        let dates = rows
            .into_iter()
            .map(|(path, entry)| {
                (
                    path,
                    FileDates {
                        created: entry.created_secs.map(|seconds| {
                            std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
                        }),
                        modified: entry.modified_time,
                    },
                )
            })
            .collect();
        self.start_inline_sources(sources, dates, window, cx);
    }

    pub(crate) fn start_inline_sources(
        &mut self,
        sources: Vec<(PathBuf, bool)>,
        dates: HashMap<PathBuf, FileDates>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.panel_directory(self.active) else {
            return;
        };
        if sources.is_empty() {
            return;
        }
        self.close_overlays();
        let origin = Origin {
            panel: self.active,
            tab: self.panels[&self.active]
                .tabs
                .id(self.panels[&self.active].active_tab),
            directory,
        };
        let model = self.rename.session.start(origin, sources, dates);
        self.rename.inline = Some(Session {
            model,
            ui: Editors {
                editors: HashMap::new(),
                primary: None,
                mouse_selection: false,
                replay_selection: 0,
                replay_input: None,
                replay_generation: 0,
                subscriptions: Vec::new(),
                current: 0,
            },
        });
        self.chrome.status_message = Some(RENAME_HINT.into());
        self.focus_inline_rename(window, cx);
        cx.notify();
    }

    pub(crate) fn insert_inline_value(
        &mut self,
        insertion: Insertion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.rename.inline.as_ref() else {
            return;
        };
        let current = session
            .ui
            .editors
            .iter()
            .find(|(_, input)| input.read(cx).focus_handle(cx).is_focused(window))
            .map(|(path, input)| (path.clone(), input.clone()))
            .or_else(|| {
                session
                    .model
                    .sources()
                    .get(session.ui.current)
                    .and_then(|(path, _)| {
                        session
                            .ui
                            .editors
                            .get(path)
                            .map(|input| (path.clone(), input.clone()))
                    })
            });
        let Some((path, input)) = current else { return };
        self.broadcast_inline_edit(&path, input.read(cx).value().to_string(), window, cx, false);
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.sync_inline_selection(&input, window, cx);
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        if let Err(error) = session
            .model
            .insert_token(insertion, std::time::SystemTime::now())
        {
            self.rename.error = Some(error.message().to_string());
            self.chrome.status_message = Some(error.message().to_string());
            cx.notify();
            return;
        }
        session.ui.mouse_selection = false;
        self.update_inline_views(true, window, cx);
        self.rename.error = None;
        self.chrome.status_message = Some(RENAME_HINT.into());
        cx.notify();
    }

    fn inline_editor(
        &mut self,
        path: &Path,
        _folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(editor) = self
            .rename
            .inline
            .as_ref()
            .and_then(|session| session.ui.editors.get(path))
        {
            return editor.clone();
        }
        let original = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let name = self
            .rename
            .inline
            .as_ref()
            .and_then(|session| session.model.names().get(path))
            .cloned()
            .unwrap_or(original);
        // Read while the session exists. Without one, the new editor is left unselected.
        let selection = self.rename.inline.as_ref().map(|session| {
            let current = session
                .model
                .sources()
                .get(session.ui.current)
                .is_some_and(|(source, _)| source.as_path() == path);
            (session.model.selection(path), current)
        });
        let editor = new_input(window, cx, "Filename");
        editor.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            if let Some((selection, current)) = selection {
                let range = if current {
                    selection.range()
                } else {
                    selection.cursor..selection.cursor
                };
                input.set_selected_range(range, cx);
            }
        });
        let changed_path = path.to_path_buf();
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.broadcast_inline_edit(
                        &changed_path,
                        input.read(cx).value().to_string(),
                        window,
                        cx,
                        false,
                    );
                    this.sync_inline_selection(input, window, cx);
                    if this.rename.inline.is_some() && this.rename.error.take().is_some() {
                        this.chrome.status_message = Some(RENAME_HINT.into());
                    }
                    cx.notify();
                } else if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                    this.sync_inline_selection(input, window, cx);
                    cx.notify();
                }
            },
        );
        let selection_observer = cx.observe_in(&editor, window, |this, input, window, cx| {
            this.sync_inline_selection(&input, window, cx);
        });
        if let Some(session) = self.rename.inline.as_mut() {
            session
                .ui
                .editors
                .insert(path.to_path_buf(), editor.clone());
            session.ui.subscriptions.push(subscription);
            session.ui.subscriptions.push(selection_observer);
        }
        editor
    }

    fn reconcile_inline_selection(session: &mut Session, path: &Path, actual: Selection) {
        let linked = session.ui.mouse_selection
            || session
                .ui
                .primary
                .as_deref()
                .is_some_and(|primary| primary != path);
        session.model.reconcile_selection(path, actual, linked);
        session.ui.primary = Some(path.to_path_buf());
    }

    fn sync_inline_selection(
        &mut self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (focused, value, selected, cursor) = {
            let state = input.read(cx);
            (
                state.focus_handle(cx).is_focused(window),
                state.value().to_string(),
                state.selected_range(),
                state.cursor(),
            )
        };
        if !focused {
            return;
        }
        let path = self
            .rename
            .inline
            .as_ref()
            .and_then(|session| {
                session
                    .ui
                    .editors
                    .iter()
                    .find_map(|(path, editor)| (editor == input).then(|| path.clone()))
            })
            .unwrap_or_default();
        let Some(session) = self.rename.inline.as_ref() else {
            return;
        };
        if session.ui.replay_selection > 0 {
            return;
        }
        if !session.ui.editors.contains_key(&path) {
            return;
        }
        // Native IME preedit updates the value and notifies observers without
        // emitting InputEvent::Change. Mirror it into the batch model so every
        // filename tracks composition; the later Change commit then no-ops.
        if session
            .model
            .names()
            .get(&path)
            .is_none_or(|draft| draft != &value)
        {
            self.broadcast_inline_edit(&path, value, window, cx, false);
            return;
        }
        let actual = Selection::from_range(selected, cursor);
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        Self::reconcile_inline_selection(session, &path, actual);
        self.update_inline_views(false, window, cx);
    }

    fn update_inline_views(
        &mut self,
        include_primary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.entity().downgrade();
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        let updates = session
            .ui
            .editors
            .iter()
            .filter_map(|(path, input)| {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                (include_primary || !focused).then(|| {
                    (
                        input.clone(),
                        session.model.names()[path].clone(),
                        session.model.selection(path),
                        focused,
                    )
                })
            })
            .collect::<Vec<_>>();
        for (input, name, selection, focused) in updates {
            let reversed = focused && selection.cursor < selection.anchor;
            input.update(cx, |state, cx| {
                if state.value().as_ref() != name {
                    state.set_value(name.clone(), window, cx);
                }
                let range = if reversed {
                    selection.anchor..selection.anchor
                } else if focused {
                    selection.range()
                } else {
                    selection.cursor..selection.cursor
                };
                if state.selected_range() != range {
                    state.set_selected_range(range, cx);
                }
            });
            if reversed {
                let mut cursor = selection.anchor;
                let mut count = 0;
                while cursor > selection.cursor {
                    cursor = crate::rename_text::previous_character(&name, cursor);
                    count += 1;
                }
                session.ui.replay_selection = count;
                session.ui.replay_input = Some(input.clone());
                session.ui.replay_generation = session.ui.replay_generation.wrapping_add(1);
                let generation = session.ui.replay_generation;
                let owner = owner.clone();
                window.defer(cx, move |window, cx| {
                    let Some(owner) = owner.upgrade() else {
                        return;
                    };
                    // Check ownership before dispatch, rather than allowing
                    // deferred actions to reach a replacement editing session.
                    let valid = owner
                        .read(cx)
                        .rename
                        .inline
                        .as_ref()
                        .is_some_and(|session| {
                            session.ui.replay_generation == generation
                                && session.ui.replay_input.as_ref() == Some(&input)
                                && session.ui.editors.iter().any(|(path, editor)| {
                                    editor == &input
                                        && session.model.selection(path) == selection
                                        && session.model.names()[path] == name
                                })
                                && input.read(cx).focus_handle(cx).is_focused(window)
                        });
                    if valid {
                        let focus = input.read(cx).focus_handle(cx);
                        for _ in 0..count {
                            // Dispatch synchronously with no Drift borrow held:
                            // the root action handler re-enters the entity.
                            focus.dispatch_action(&gpui_kit::base::actions::SelectLeft, window, cx);
                        }
                    }
                    owner.update(cx, |app, _| {
                        if let Some(session) = app.rename.inline.as_mut() {
                            if session.ui.replay_generation == generation
                                && session.ui.replay_input.as_ref() == Some(&input)
                            {
                                session.ui.replay_selection = 0;
                                session.ui.replay_input = None;
                            }
                        }
                    });
                });
            }
        }
        cx.notify();
    }

    fn broadcast_inline_edit(
        &mut self,
        path: &Path,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        force: bool,
    ) {
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        if session
            .model
            .names()
            .get(path)
            .is_none_or(|old| old == &value)
            && !force
        {
            return;
        }
        let after = if force {
            Selection::at(session.model.selection(path).range().end)
        } else if let Some(input) = session.ui.editors.get(path) {
            Selection::from_range(input.read(cx).selected_range(), input.read(cx).cursor())
        } else {
            return;
        };
        session.model.accept_native(path, value, after, force);
        session.ui.mouse_selection = false;
        self.update_inline_views(false, window, cx);
    }

    pub(crate) fn capture_inline_selection(&mut self, window: &Window, cx: &App) {
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        let focused = session.ui.editors.iter().find_map(|(path, input)| {
            let state = input.read(cx);
            state.focus_handle(cx).is_focused(window).then(|| {
                (
                    path.clone(),
                    state.value().to_string(),
                    Selection::from_range(state.selected_range(), state.cursor()),
                )
            })
        });
        if let Some((path, name, actual)) = focused {
            if session.model.names()[&path] == name {
                Self::reconcile_inline_selection(session, &path, actual);
            }
        }
        session.ui.mouse_selection = false;
    }

    pub(crate) fn move_inline_cursors(
        &mut self,
        movement: Movement,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.rename.inline.as_mut() {
            if session.ui.replay_selection > 0 && movement == Movement::Left && extend {
                // Restoration replays target the input they were queued for; a
                // queued action reaching a later session must not be swallowed
                // as if it belonged to that session.
                let focused = session
                    .ui
                    .editors
                    .values()
                    .find(|input| input.read(cx).focus_handle(cx).is_focused(window))
                    .cloned();
                let expected = session.ui.replay_input.clone();
                if focused.is_some() && focused == expected {
                    session.ui.replay_selection -= 1;
                    if session.ui.replay_selection == 0 {
                        session.ui.replay_input = None;
                    }
                    return;
                }
            }
        } else {
            return;
        }
        if self.overlays.is(Overlay::CommandPalette) || !self.inline_input_focused(window, cx) {
            return;
        }
        if self.inline_is_composing(window, cx) {
            return;
        }
        self.remember_inline_focus(window, cx);
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        session.model.navigate(movement, extend);
        session.ui.mouse_selection = false;
        self.update_inline_views(false, window, cx);
    }

    pub(crate) fn delete_inline_text(
        &mut self,
        deletion: Deletion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlays.is(Overlay::CommandPalette) || !self.inline_input_focused(window, cx) {
            return false;
        }
        if self.inline_is_composing(window, cx) {
            return false;
        }
        self.remember_inline_focus(window, cx);
        let Some(session) = self.rename.inline.as_mut() else {
            return false;
        };
        session.model.delete(deletion);
        self.rename.error = None;
        self.chrome.status_message = Some(RENAME_HINT.into());
        self.update_inline_views(true, window, cx);
        true
    }

    pub(crate) fn inline_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.rename.inline.as_ref().is_some_and(|session| {
            session
                .ui
                .editors
                .values()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    fn prepare_inline_context_menu(
        &mut self,
        path: &Path,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.rename.inline.as_mut() else {
            return;
        };
        // Stale rendered inputs from a previous session must not reindex the
        // current session's selections.
        if session.ui.editors.get(path) != Some(input) {
            return;
        };
        // Secondary inputs carry only their caret for horizontal scrolling.
        // Restore the highlighted ranges before native right-click hit testing,
        // so clicking inside a highlighted word does not discard that selection.
        session.model.normalize_selection_edges();
        session.ui.primary = Some(path.to_path_buf());
        session.ui.mouse_selection = true;
        if let Some(index) = session
            .model
            .sources()
            .iter()
            .position(|(source, _)| source == path)
        {
            session.ui.current = index;
        }
        let range = session.model.selection(path).range();
        input.update(cx, |state, cx| state.set_selected_range(range, cx));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.update_inline_views(false, window, cx);
    }

    pub(crate) fn inline_is_composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let input = self
            .rename
            .inline
            .as_ref()
            .and_then(|session| {
                session
                    .ui
                    .editors
                    .values()
                    .find(|input| input.read(cx).focus_handle(cx).is_focused(window))
            })
            .cloned();
        input.is_some_and(|input| {
            input.update(cx, |input, cx| {
                input.marked_text_range(window, cx).is_some()
            })
        })
    }

    pub(crate) fn cut_inline_text(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.overlays.is(Overlay::CommandPalette) || !self.inline_input_focused(window, cx) {
            return false;
        }
        if self.inline_is_composing(window, cx) {
            return false;
        }
        self.remember_inline_focus(window, cx);
        let Some(session) = self.rename.inline.as_ref() else {
            return false;
        };
        if let Some(path) = session.ui.primary.as_ref() {
            let selected = &session.model.names()[path][session.model.selection(path).range()];
            if !selected.is_empty() {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(selected.to_string()));
            }
        }
        self.delete_inline_text(Deletion::Selection, window, cx)
    }

    pub(crate) fn undo_inline_text(
        &mut self,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlays.is(Overlay::CommandPalette) || !self.inline_input_focused(window, cx) {
            return false;
        }
        self.remember_inline_focus(window, cx);
        let Some(session) = self.rename.inline.as_mut() else {
            return false;
        };
        session.model.history(redo);
        self.rename.error = None;
        self.chrome.status_message = Some(RENAME_HINT.into());
        self.update_inline_views(true, window, cx);
        true
    }

    pub(crate) fn mirror_unchanged_inline_text(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.rename.inline.as_ref().and_then(|session| {
            session
                .ui
                .editors
                .iter()
                .find(|(_, input)| input.read(cx).focus_handle(cx).is_focused(window))
                .map(|(path, input)| {
                    (
                        path.clone(),
                        input.read(cx).value().to_string(),
                        input.read(cx).selected_range(),
                    )
                })
        });
        if let Some((path, value, range)) = focused {
            // Replacing the primary name with identical text still changes the
            // other names. It cannot be inferred from a before/after diff.
            if !range.is_empty() && value.get(range) == Some(text) {
                self.broadcast_inline_edit(&path, value, window, cx, true);
            }
        }
    }

    pub(crate) fn paste_inline_names(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlays.is(Overlay::CommandPalette) || !self.inline_input_focused(window, cx) {
            return false;
        }
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|clipboard| clipboard.text())
        else {
            return false;
        };
        if !text.contains('\n') && self.inline_is_composing(window, cx) {
            return false;
        }
        self.remember_inline_focus(window, cx);
        let Some(session) = self.rename.inline.as_mut() else {
            return false;
        };
        let whole_names = text.contains('\n');
        let names = if whole_names {
            text.lines().map(str::to_string).collect::<Vec<_>>()
        } else {
            vec![text; session.model.sources().len()]
        };
        if names.len() != session.model.sources().len() {
            self.chrome.status_message = Some(format!(
                "Paste {} lines, one filename per selected item",
                session.model.sources().len()
            ));
            cx.notify();
            return true;
        }
        session.model.insert(names, whole_names);
        session.ui.mouse_selection = false;
        self.update_inline_views(true, window, cx);
        self.rename.error = None;
        self.chrome.status_message = Some(RENAME_HINT.into());
        cx.notify();
        true
    }

    pub(crate) fn focus_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, folder)) = self
            .rename
            .inline
            .as_ref()
            .and_then(|session| session.model.sources().get(session.ui.current))
            .cloned()
        else {
            return;
        };
        let input = self.inline_editor(&path, folder, window, cx);
        let Some((panel_id, origin_directory)) = self.rename.inline.as_ref().map(|session| {
            (
                session.model.origin().panel,
                session.model.origin().directory.clone(),
            )
        }) else {
            return;
        };
        let row = self
            .panel_visible(panel_id)
            .into_iter()
            .find_map(|(index, entry)| {
                (row_target_path(Some(&origin_directory), &entry).as_ref() == Some(&path))
                    .then_some(index)
            });
        // Range-selection reveal intentionally shows the edge opposite its
        // anchor. Reveal this editor as a single item, then restore the entire
        // selection without copying a potentially large set of paths.
        let editing = row
            .and_then(|row| self.panel_location_at(panel_id, row))
            .unwrap_or_else(|| crate::model::Location::Native(path.clone()));
        let saved = self.panels.get_mut(&panel_id).map(|panel| {
            let mut single = crate::model::Selection::new();
            single.select_only(editing);
            std::mem::replace(&mut panel.selection, single)
        });
        self.reveal_panel_selection(panel_id);
        if let (Some(panel), Some(selection)) = (self.panels.get_mut(&panel_id), saved) {
            panel.selection = selection;
        }
        window.focus(&input.read(cx).focus_handle(cx), cx);
    }

    /// `wrap` breaks the label across lines inside a box (icon view) instead of
    /// truncating it to one line.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn file_name_element(
        &mut self,
        panel: PanelId,
        name: &str,
        folder: bool,
        extensions: bool,
        explicit_path: Option<&Path>,
        wrap: Option<NameWrap>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = explicit_path.map(Path::to_path_buf).or_else(|| {
            self.panels
                .get(&panel)?
                .current_path
                .as_ref()
                .map(|dir| dir.join(name))
        });
        let editing = path.as_ref().is_some_and(|path| {
            self.rename.inline.as_ref().is_some_and(|session| {
                session.model.origin().panel == panel
                    && self.panels.get(&panel).is_some_and(|view| {
                        view.tabs.id(view.active_tab) == session.model.origin().tab
                    })
                    && session.model.contains(path)
            })
        });
        let editing_path = path.as_ref().filter(|_| editing).cloned();
        // The session is read before the editor is created, so a missing session skips the edit box.
        let editing_state = editing_path.as_ref().and_then(|path| {
            let session = self.rename.inline.as_ref()?;
            let show_marks = session
                .ui
                .editors
                .values()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window));
            Some((path.clone(), session.model.selection(path), show_marks))
        });
        if let Some((editing_path, selection, show_marks)) = editing_state {
            let input = self.inline_editor(&editing_path, folder, window, cx);
            let font_size = px(self.settings.rem_size_px()
                * 0.875
                * self
                    .panels
                    .get(&panel)
                    .map_or(1.0, |panel| panel.content_scale()));
            let centered = self
                .panels
                .get(&panel)
                .is_some_and(|panel| panel.view_options.view == ViewMode::Grid);
            let line_height = window.text_style().line_height;
            let height = line_height.to_pixels(font_size.into(), window.rem_size());
            let menu_input = input.clone();
            let menu_path = editing_path;
            return div()
                .id(SharedString::from(format!(
                    "inline-rename-{}",
                    input.entity_id().as_u64()
                )))
                .test_support()
                .relative()
                .w_full()
                .min_w(px(0.0))
                .text_size(font_size)
                .line_height(line_height)
                .overflow_hidden()
                .capture_any_mouse_down(cx.listener(
                    move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                        if event.button == MouseButton::Right {
                            this.prepare_inline_context_menu(&menu_path, &menu_input, window, cx);
                        }
                    },
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if let Some(session) = this.rename.inline.as_mut() {
                            session.ui.mouse_selection = true;
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input)
                        .small()
                        .h(height)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .p_0()
                        .text_size(font_size)
                        .line_height(line_height)
                        .context_menu(|_, _, _| rename_commands::text_menu())
                        .when(centered, |input| input.text_center()),
                )
                .when(show_marks, |element| {
                    element.child(linked_marks(
                        input,
                        selection,
                        if centered {
                            TextAlign::Center
                        } else {
                            TextAlign::Left
                        },
                    ))
                })
                .into_any_element();
        }
        let label = self.panel_file_label(panel, name, folder, extensions, explicit_path);
        let git_marker = path.as_deref().and_then(|path| {
            self.git
                .snapshots
                .get(&panel)?
                .entry_status_for(path, folder)
                .map(|status| match status {
                    crate::git::EntryStatus::Changed(change) => (
                        change.marker().to_string(),
                        change.description().to_string(),
                    ),
                    crate::git::EntryStatus::ContainsChanges(count) => {
                        let marker = if count > 99 {
                            "99+".to_string()
                        } else {
                            count.to_string()
                        };
                        let description = if count == 1 {
                            "Contains 1 changed item".to_string()
                        } else {
                            format!("Contains {count} changed items")
                        };
                        (marker, description)
                    }
                })
        });
        if let Some((marker, description)) = git_marker {
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w(px(0.0))
                .child(
                    self.control_tip(
                        div()
                            .id(SharedString::from(format!(
                                "p{panel}-git-marker-{}",
                                path.as_deref().unwrap_or_else(|| Path::new(name)).display()
                            )))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .min_w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(accent(self.palette).alpha(0.36))
                            .bg(accent(self.palette).alpha(0.16))
                            .px_1()
                            .text_xs()
                            .text_color(accent(self.palette))
                            .child(marker),
                        &description,
                        "",
                    ),
                )
                .child(name_text(label, wrap, window))
                .into_any_element()
        } else {
            name_text(label, wrap, window).into_any_element()
        }
    }

    fn rename_view(&self, window: &Window) -> View {
        View {
            origin: self.panels.get(&self.active).and_then(|panel| {
                Some(Origin {
                    panel: self.active,
                    tab: panel.tabs.id(panel.active_tab),
                    directory: panel.current_path.clone()?,
                })
            }),
            listing_focused: self.chrome.focus_handle.is_focused(window),
        }
    }

    pub(crate) fn cancel_inline_rename(&mut self) {
        self.rename.inline = None;
        self.rename.session.cancel();
    }

    pub(crate) fn commit_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_inline_rename_with_advance(None, window, cx);
    }

    pub(crate) fn advance_inline_rename(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_inline_rename_with_advance(Some(delta), window, cx);
    }

    fn commit_inline_rename_with_advance(
        &mut self,
        delta: Option<isize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.rename.inline.as_ref().and_then(|session| {
            session
                .ui
                .editors
                .iter()
                .find(|(_, input)| input.read(cx).focus_handle(cx).is_focused(window))
                .map(|(path, input)| (path.clone(), input.read(cx).value().to_string()))
        });
        if let Some((path, value)) = focused {
            self.broadcast_inline_edit(&path, value, window, cx, false);
        }
        if self.operations_hub.pending {
            // A job may have started while the editor was open. Keep the
            // drafts; the user can commit again once it finishes.
            self.chrome.status_message =
                Some("Wait for the current file operation to finish".into());
            cx.notify();
            return;
        }
        let Some(session) = self.rename.inline.take() else {
            return;
        };
        let rows = if delta.is_some() {
            self.inline_rename_rows(session.model.origin().panel)
                .into_iter()
                .map(|(path, entry)| Source {
                    path,
                    folder: entry.is_folder,
                    dates: FileDates {
                        created: entry.created_secs.map(|seconds| {
                            std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
                        }),
                        modified: entry.modified_time,
                    },
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let view = self.rename_view(window);
        let Session { model, ui } = session;
        let intent = delta.map_or(FinishIntent::Commit, |delta| {
            FinishIntent::CommitAndAdvance(if delta < 0 {
                Direction::Previous
            } else {
                Direction::Next
            })
        });
        let Some(job) = self.rename.session.request(model, intent, &view, &rows) else {
            window.focus(&self.chrome.focus_handle, cx);
            return;
        };
        self.begin_file_operation();
        self.chrome.status_message = Some("Renaming selected items…".into());
        window.focus(&self.chrome.focus_handle, cx);
        cx.spawn_in(window, async move |this, cx| {
            let completed = cx
                .background_executor()
                .spawn(async move { job.run() })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let view = this.rename_view(window);
                let Some(completion) = this.rename.session.complete(completed, &view) else {
                    // The session was reset while the rename ran. The work is
                    // done either way, so queued operations may start.
                    this.end_file_operation();
                    return;
                };
                if let Some(batch) = completion.batch {
                    this.complete_batch_rename(
                        BatchRenameContext {
                            panel: batch.origin.panel,
                            tab: batch.origin.tab,
                            directory: batch.origin.directory,
                            operations: batch.operations,
                            unchanged: batch.unchanged,
                            select_completed: batch.select_completed,
                        },
                        batch.report,
                        cx,
                    );
                }
                if let Some(error) = completion.error {
                    this.end_file_operation();
                    if matches!(&completion.editor, EditorTransition::Retry(_)) {
                        this.rename.error = Some(error.clone());
                    }
                    this.chrome.status_message = Some(error);
                }
                match completion.editor {
                    EditorTransition::None => {}
                    EditorTransition::Retry(model) => {
                        this.rename.inline = Some(Session { model: *model, ui });
                        this.focus_inline_rename(window, cx);
                    }
                    EditorTransition::Start(source) => {
                        this.resume_inline_rename(source, window, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
