use super::*;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};

#[derive(Clone)]
pub(crate) struct Choice {
    value: String,
    label: SharedString,
}

impl SelectItem for Choice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &String {
        &self.value
    }
}

pub(crate) type ChoiceList = SearchableVec<Choice>;
pub(crate) type ChoiceState = SelectState<ChoiceList>;

pub(crate) struct ChoiceControl {
    state: Entity<ChoiceState>,
    setting_value: String,
}

pub(crate) fn density_value(density: crate::config::Density) -> f32 {
    use crate::config::Density;
    match density {
        Density::Compact => 0.0,
        Density::Spacious => 2.0,
        Density::Comfortable => 1.0,
    }
}

impl Drift {
    pub(crate) fn option_select(
        &mut self,
        id: &'static str,
        current: &str,
        choices: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, &str, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let state = if let Some(control) = self.settings_ui.selects.get(id) {
            control.state.clone()
        } else {
            let mut items: Vec<Choice> = choices
                .into_iter()
                .map(|(value, label)| Choice {
                    value,
                    label: label.into(),
                })
                .collect();
            // Retain custom values loaded from settings in the choice list.
            if !items.iter().any(|item| item.value == current) {
                items.push(Choice {
                    value: current.into(),
                    label: current.to_string().into(),
                });
            }
            let index = items.iter().position(|item| item.value == current);
            let searchable = items.len() > 12;
            let state = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(items),
                    index.map(gpui_kit::component::IndexPath::new),
                    window,
                    cx,
                )
                .searchable(searchable)
            });
            self._subs.push(cx.subscribe_in(
                &state,
                window,
                move |this, _, event: &SelectEvent<ChoiceList>, _, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        if let Some(control) = this.settings_ui.selects.get_mut(id) {
                            control.setting_value = value.clone();
                        }
                        on_select(this, value, cx);
                    }
                },
            ));
            self.settings_ui.selects.insert(
                id,
                ChoiceControl {
                    state: state.clone(),
                    setting_value: current.to_string(),
                },
            );
            state
        };
        if let Some(control) = self.settings_ui.selects.get_mut(id) {
            if control.setting_value != current {
                control.setting_value = current.to_string();
                state.update(cx, |state, cx| {
                    state.set_selected_value(&current.to_string(), window, cx)
                });
            }
        }
        div()
            .w(px(160.0))
            .h(px(32.0))
            .flex_shrink_0()
            .child(
                Select::new(&state)
                    .id(id)
                    .small()
                    .w_full()
                    .h_full()
                    .menu_width(px(240.0)),
            )
            .into_any_element()
    }

    pub(crate) fn font_choices(&mut self, cx: &App) -> Vec<(String, String)> {
        let names = self
            .settings_ui
            .font_names
            .get_or_insert_with(|| cx.text_system().all_font_names());
        std::iter::once(("system".to_string(), "System default".to_string()))
            .chain(names.iter().map(|name| (name.clone(), name.clone())))
            .collect()
    }
}

pub(crate) fn choices(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(value, label)| (value.to_string(), label.to_string()))
        .collect()
}
