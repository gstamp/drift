use super::*;
use crate::commands::{keymap_actions, shortcut_aliases, shortcuts_overlap, Command};

impl Drift {
    pub(super) fn action_for_key(&self, name: &str) -> Option<Command> {
        self.keymap
            .iter()
            .find(|(_, binding)| {
                shortcut_aliases(binding).any(|alias| alias.eq_ignore_ascii_case(name))
            })
            .map(|(action, _)| action)
    }

    pub(super) fn has_key_sequence_prefix(&self, prefix: &str) -> bool {
        self.keymap.values().any(|binding| {
            shortcut_aliases(binding).any(|alias| {
                alias
                    .get(..prefix.len())
                    .filter(|candidate| candidate.eq_ignore_ascii_case(prefix))
                    .and_then(|_| alias.get(prefix.len()..))
                    .is_some_and(|remainder| remainder.starts_with(", "))
            })
        })
    }

    pub(super) fn finish_shortcut_capture(
        &mut self,
        action: Command,
        sequence: &[String],
        cx: &mut Context<Self>,
    ) {
        if sequence.is_empty() {
            self.keys.capturing = None;
            self.keys.captured_sequence.clear();
            self.keys.capturing_alias = false;
            cx.notify();
            return;
        }

        let binding = sequence.join(", ");
        let add_alias = self.keys.capturing_alias;
        let current_aliases: Vec<String> = self
            .keymap
            .get(action)
            .map(|existing| shortcut_aliases(existing).map(str::to_string).collect())
            .unwrap_or_default();
        let duplicate_alias = add_alias
            && current_aliases
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&binding));
        let own_prefix_conflict = add_alias
            && current_aliases
                .iter()
                .any(|existing| existing != &binding && shortcuts_overlap(existing, &binding));
        let conflict = self.keymap.iter().find_map(|(other_action, existing)| {
            (other_action != action
                && shortcut_aliases(existing).any(|alias| shortcuts_overlap(alias, &binding)))
            .then_some(other_action)
        });

        self.keys.capturing = None;
        self.keys.captured_sequence.clear();
        self.keys.capturing_alias = false;

        if duplicate_alias {
            self.chrome.status_message = Some(format!("Shortcut {binding} is already assigned"));
        } else if own_prefix_conflict {
            self.chrome.status_message = Some(format!(
                "Shortcut {binding} overlaps another binding for this action"
            ));
        } else if let Some(conflict) = conflict {
            let conflict_label = keymap_actions()
                .iter()
                .find(|(id, _)| *id == conflict)
                .map_or(conflict.id(), |(_, label)| *label);
            self.chrome.status_message = Some(format!(
                "Shortcut {binding} is already assigned to {conflict_label}"
            ));
        } else {
            let stored_binding = if add_alias && !current_aliases.is_empty() {
                let mut aliases = current_aliases;
                aliases.push(binding.clone());
                aliases.join(" | ")
            } else {
                binding.clone()
            };
            self.keymap.insert(action, stored_binding);
            self.settings.keymap = self.keymap.to_saved();
            self.save_settings();
            let label = keymap_actions()
                .iter()
                .find(|(id, _)| *id == action)
                .map_or(action.id(), |(_, label)| *label);
            self.chrome.status_message = Some(format!("Shortcut {binding} assigned to {label}"));
        }
        cx.notify();
    }

    pub(super) fn event_name(e: &KeyDownEvent) -> String {
        let m = &e.keystroke.modifiers;
        let mut s = String::new();
        if m.control {
            s.push_str("ctrl-");
        }
        if m.shift {
            s.push_str("shift-");
        }
        if m.alt {
            s.push_str("alt-");
        }
        if m.platform {
            s.push_str("win-");
        }
        s.push_str(&e.keystroke.key.to_lowercase());
        s
    }
}
