//! Layout popup in two modes.
//!
//! Save opens a "Save layout" window: an empty field ("Type a
//! new or existing layout name to update..."), the saved layouts listed
//! underneath, and a confirmation before an existing layout is overwritten
//! or deleted. Load is a "Select a layout..." picker: type to
//! filter, Enter loads the highlighted layout.
use super::*;
use crate::config::SavedLayout;

pub(crate) const LAYOUT_NAME_MAX_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LayoutConfirm {
    Overwrite(String),
    Delete(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LayoutPopupMode {
    #[default]
    Save,
    Load,
}

#[derive(Default)]
pub(crate) struct LayoutSaveState {
    pub mode: LayoutPopupMode,
    pub text: String,
    /// Explicit highlight from the arrow keys or a click. `None` follows the
    /// typed text (see [`LayoutSaveView::highlighted`]).
    pub sel: Option<usize>,
    pub confirm: Option<LayoutConfirm>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LayoutSaveItem {
    /// Save the typed text as a new layout.
    Create(String),
    /// Index into `settings.saved_layouts`.
    Existing(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LayoutSaveView {
    pub items: Vec<LayoutSaveItem>,
    /// Position in `items` that Enter acts on.
    pub highlighted: Option<usize>,
}

/// Lists what the popup shows for `query`: a "save new" entry when the typed
/// name is new, then the saved layouts whose names contain the query (an
/// exact match first). With no explicit selection, a new name highlights the
/// "save new" entry and an existing name highlights that layout.
pub(crate) fn layout_save_view(
    layouts: &[SavedLayout],
    query: &str,
    sel: Option<usize>,
) -> LayoutSaveView {
    let name = query.trim();
    let needle = name.to_lowercase();
    let exact = layouts
        .iter()
        .position(|layout| layout.name.eq_ignore_ascii_case(name));
    let mut items = Vec::with_capacity(layouts.len() + 1);
    if !name.is_empty() && exact.is_none() {
        items.push(LayoutSaveItem::Create(name.to_string()));
    }
    items.extend(exact.map(LayoutSaveItem::Existing));
    items.extend(
        layouts
            .iter()
            .enumerate()
            .filter(|(index, layout)| {
                Some(*index) != exact && layout.name.to_lowercase().contains(&needle)
            })
            .map(|(index, _)| LayoutSaveItem::Existing(index)),
    );
    let highlighted = match sel {
        Some(sel) if !items.is_empty() => Some(sel.min(items.len() - 1)),
        _ if !name.is_empty() => Some(0),
        _ => None,
    };
    LayoutSaveView { items, highlighted }
}

/// Lists what the Load picker shows for `query`: saved layouts whose names
/// contain it, those starting with it first. The first row is highlighted
/// unless the arrows picked another.
pub(crate) fn layout_load_view(
    layouts: &[SavedLayout],
    query: &str,
    sel: Option<usize>,
) -> LayoutSaveView {
    let needle = query.trim().to_lowercase();
    let mut matches: Vec<(bool, usize)> = layouts
        .iter()
        .enumerate()
        .filter_map(|(index, layout)| {
            let name = layout.name.to_lowercase();
            name.contains(&needle)
                .then(|| (!name.starts_with(&needle), index))
        })
        .collect();
    matches.sort_by_key(|(later, _)| *later);
    let items: Vec<LayoutSaveItem> = matches
        .into_iter()
        .map(|(_, index)| LayoutSaveItem::Existing(index))
        .collect();
    let highlighted = (!items.is_empty()).then(|| sel.unwrap_or(0).min(items.len() - 1));
    LayoutSaveView { items, highlighted }
}

/// What Enter does for the current view.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LayoutSaveIntent {
    Create(String),
    Overwrite(String),
    Invalid(&'static str),
}

pub(crate) fn layout_save_intent(
    layouts: &[SavedLayout],
    view: &LayoutSaveView,
) -> LayoutSaveIntent {
    match view.highlighted.and_then(|index| view.items.get(index)) {
        Some(LayoutSaveItem::Create(name)) if name.chars().count() > LAYOUT_NAME_MAX_CHARS => {
            LayoutSaveIntent::Invalid("Layout names can be up to 80 characters.")
        }
        Some(LayoutSaveItem::Create(name)) => LayoutSaveIntent::Create(name.clone()),
        Some(LayoutSaveItem::Existing(index)) => layouts.get(*index).map_or(
            LayoutSaveIntent::Invalid("That layout no longer exists."),
            |layout| LayoutSaveIntent::Overwrite(layout.name.clone()),
        ),
        None => LayoutSaveIntent::Invalid("Type a name for the new layout."),
    }
}

/// Arrow-key movement. Moving up from the first item returns to following the
/// typed text.
pub(crate) fn layout_save_move(
    view: &LayoutSaveView,
    sel: Option<usize>,
    down: bool,
) -> Option<usize> {
    let len = view.items.len();
    if len == 0 {
        return None;
    }
    let current = sel.or(view.highlighted);
    if down {
        Some(current.map_or(0, |index| (index + 1).min(len - 1)))
    } else {
        current.and_then(|index| index.checked_sub(1))
    }
}

impl Drift {
    pub(super) fn open_layout_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_layout_popup(LayoutPopupMode::Save, window, cx);
    }

    pub(super) fn open_layout_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_layout_popup(LayoutPopupMode::Load, window, cx);
    }

    fn open_layout_popup(
        &mut self,
        mode: LayoutPopupMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays();
        self.session.layout_save = LayoutSaveState {
            mode,
            ..LayoutSaveState::default()
        };
        self.open_overlay(Overlay::LayoutSave);
        let input = self.layout_popup_input().clone();
        input.update(cx, |state, cx| state.set_value("", window, cx));
        // set_value emits a change event; reset again after it lands.
        self.session.layout_save.text.clear();
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The text field for the popup's current mode.
    pub(super) fn layout_popup_input(&self) -> &Entity<InputState> {
        match self.session.layout_save.mode {
            LayoutPopupMode::Save => &self.session.layout_save_input,
            LayoutPopupMode::Load => &self.session.layout_load_input,
        }
    }

    pub(super) fn layout_save_view(&self) -> LayoutSaveView {
        match self.session.layout_save.mode {
            LayoutPopupMode::Save => layout_save_view(
                &self.settings.saved_layouts,
                &self.session.layout_save.text,
                self.session.layout_save.sel,
            ),
            LayoutPopupMode::Load => layout_load_view(
                &self.settings.saved_layouts,
                &self.session.layout_save.text,
                self.session.layout_save.sel,
            ),
        }
    }

    pub(super) fn layout_save_text_changed(&mut self, text: String) {
        self.session.layout_save.text = text;
        self.session.layout_save.sel = None;
        self.session.layout_save.confirm = None;
        self.session.layout_save.error = None;
    }

    pub(super) fn layout_save_move(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.session.layout_save.confirm.is_some() {
            return;
        }
        let view = self.layout_save_view();
        self.session.layout_save.sel = layout_save_move(&view, self.session.layout_save.sel, down);
        self.session.layout_save.error = None;
        if let Some(index) = self.session.layout_save.sel {
            self.session.layout_save_scroll.scroll_to_item(index);
        }
        cx.notify();
    }

    /// Enter: confirm a pending question, or act on the highlighted item.
    pub(super) fn layout_save_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.layout_save.confirm.is_some() {
            self.layout_save_apply_confirm(window, cx);
            return;
        }
        let view = self.layout_save_view();
        if self.session.layout_save.mode == LayoutPopupMode::Load {
            match view.highlighted.and_then(|index| view.items.get(index)) {
                Some(LayoutSaveItem::Existing(index)) => {
                    let index = *index;
                    self.close_layout_save(window, cx);
                    self.switch_saved_layout(index, window, cx);
                }
                _ => {
                    self.session.layout_save.error =
                        Some(if self.settings.saved_layouts.is_empty() {
                            "No layouts saved yet.".to_string()
                        } else {
                            "No layout matches that name.".to_string()
                        });
                }
            }
            cx.notify();
            return;
        }
        match layout_save_intent(&self.settings.saved_layouts, &view) {
            LayoutSaveIntent::Create(name) => {
                let window_state = Some(Self::capture_layout_window(window, cx));
                self.save_named_layout(name, false, window_state);
                self.close_layout_save(window, cx);
            }
            LayoutSaveIntent::Overwrite(name) => {
                self.session.layout_save.confirm = Some(LayoutConfirm::Overwrite(name));
                self.session.layout_save.error = None;
            }
            LayoutSaveIntent::Invalid(reason) => {
                self.session.layout_save.error = Some(reason.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn layout_save_activate(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session.layout_save.sel = Some(index);
        self.session.layout_save.confirm = None;
        self.layout_save_submit(window, cx);
    }

    pub(super) fn layout_save_request_delete(&mut self, name: String, cx: &mut Context<Self>) {
        self.session.layout_save.confirm = Some(LayoutConfirm::Delete(name));
        self.session.layout_save.error = None;
        cx.notify();
    }

    pub(super) fn layout_save_apply_confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.session.layout_save.confirm.take() {
            Some(LayoutConfirm::Overwrite(name)) => {
                let window_state = Some(Self::capture_layout_window(window, cx));
                self.save_named_layout(name, true, window_state);
                self.close_layout_save(window, cx);
            }
            Some(LayoutConfirm::Delete(name)) => {
                self.delete_saved_layout(&name);
                self.session.layout_save.sel = None;
                let handle = self.layout_popup_input().read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            None => {}
        }
        cx.notify();
    }

    /// Esc steps back out of a confirmation before it closes the popup.
    pub(super) fn layout_save_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.layout_save.confirm.take().is_some() {
            let handle = self.layout_popup_input().read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        } else {
            self.close_layout_save(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_layout_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay_if(Overlay::LayoutSave);
        self.session.layout_save = LayoutSaveState::default();
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn delete_saved_layout(&mut self, name: &str) {
        let before = self.settings.saved_layouts.len();
        self.settings
            .saved_layouts
            .retain(|layout| !layout.name.eq_ignore_ascii_case(name));
        if self.settings.saved_layouts.len() == before {
            return;
        }
        if self
            .session
            .active_saved_layout
            .as_deref()
            .is_some_and(|active| active.eq_ignore_ascii_case(name))
        {
            self.session.active_saved_layout = None;
            self.settings.active_saved_layout = None;
        }
        self.save_settings();
        self.chrome.status_message = Some(format!("Deleted layout: {name}"));
    }
}

#[cfg(test)]
mod unit_tests {
    use super::{
        layout_save_intent, layout_save_move, layout_save_view, LayoutSaveIntent, LayoutSaveItem,
        SavedLayout,
    };

    fn layouts(names: &[&str]) -> Vec<SavedLayout> {
        names
            .iter()
            .map(|name| SavedLayout {
                name: (*name).to_string(),
                tree: crate::config::SerNode::Leaf {
                    path: None,
                    tabs: Vec::new(),
                    active_tab: 0,
                    preview_ratio: 0.5,
                    tab_states: Vec::new(),
                },
                active_panel: None,
                window: None,
                sidebar: None,
            })
            .collect()
    }

    #[test]
    fn load_view_filters_by_name_and_ranks_prefix_matches_first() {
        use super::layout_load_view;
        let saved = layouts(&["Homework", "Work", "Photos"]);
        let view = layout_load_view(&saved, "", None);
        assert_eq!(
            view.items,
            vec![
                LayoutSaveItem::Existing(0),
                LayoutSaveItem::Existing(1),
                LayoutSaveItem::Existing(2)
            ]
        );
        assert_eq!(view.highlighted, Some(0));
        let view = layout_load_view(&saved, " WOR", None);
        assert_eq!(
            view.items,
            vec![LayoutSaveItem::Existing(1), LayoutSaveItem::Existing(0)]
        );
        assert_eq!(view.highlighted, Some(0));
        let view = layout_load_view(&saved, "wor", Some(5));
        assert_eq!(view.highlighted, Some(1));
        let view = layout_load_view(&saved, "zzz", None);
        assert!(view.items.is_empty());
        assert_eq!(view.highlighted, None);
    }

    #[test]
    fn empty_query_lists_layouts_without_a_highlight() {
        let saved = layouts(&["Work", "Photos"]);
        let view = layout_save_view(&saved, "  ", None);
        assert_eq!(
            view.items,
            vec![LayoutSaveItem::Existing(0), LayoutSaveItem::Existing(1)]
        );
        assert_eq!(view.highlighted, None);
        assert_eq!(
            layout_save_intent(&saved, &view),
            LayoutSaveIntent::Invalid("Type a name for the new layout.")
        );
    }

    #[test]
    fn new_name_offers_create_first_and_filters_layouts() {
        let saved = layouts(&["Work", "Photos", "Homework"]);
        let view = layout_save_view(&saved, " work 2 ", None);
        assert_eq!(view.items, vec![LayoutSaveItem::Create("work 2".into())]);
        let view = layout_save_view(&saved, "work", None);
        // Exact (case-insensitive) match is highlighted instead of a create row.
        assert_eq!(
            view.items,
            vec![LayoutSaveItem::Existing(0), LayoutSaveItem::Existing(2)]
        );
        assert_eq!(view.highlighted, Some(0));
        assert_eq!(
            layout_save_intent(&saved, &view),
            LayoutSaveIntent::Overwrite("Work".into())
        );
        let view = layout_save_view(&saved, "wor", None);
        assert_eq!(
            view.items,
            vec![
                LayoutSaveItem::Create("wor".into()),
                LayoutSaveItem::Existing(0),
                LayoutSaveItem::Existing(2)
            ]
        );
        assert_eq!(
            layout_save_intent(&saved, &view),
            LayoutSaveIntent::Create("wor".into())
        );
    }

    #[test]
    fn arrows_pick_an_existing_layout_and_up_returns_to_typed_name() {
        let saved = layouts(&["Work", "Photos"]);
        let view = layout_save_view(&saved, "", None);
        let sel = layout_save_move(&view, None, true);
        assert_eq!(sel, Some(0));
        let sel = layout_save_move(&view, sel, true);
        assert_eq!(sel, Some(1));
        assert_eq!(layout_save_move(&view, sel, true), Some(1));
        let view = layout_save_view(&saved, "", sel);
        assert_eq!(
            layout_save_intent(&saved, &view),
            LayoutSaveIntent::Overwrite("Photos".into())
        );
        assert_eq!(layout_save_move(&view, Some(0), false), None);
    }

    #[test]
    fn over_long_names_are_rejected() {
        let saved = layouts(&[]);
        let view = layout_save_view(&saved, &"x".repeat(81), None);
        assert_eq!(
            layout_save_intent(&saved, &view),
            LayoutSaveIntent::Invalid("Layout names can be up to 80 characters.")
        );
    }
}
