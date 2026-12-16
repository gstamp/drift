//! Preserve menu branches while exposing only the rows that are currently visible.
use super::ContextMenuEntry;
use std::collections::HashMap;

pub(super) struct ContextMenuRow<'a> {
    pub entry: &'a ContextMenuEntry,
    pub path: Vec<usize>,
    pub expanded: bool,
    pub separator_before: bool,
}

pub(super) fn visible_rows<'a>(
    entries: &'a [ContextMenuEntry],
    expanded: &HashMap<Vec<usize>, bool>,
    query: &str,
) -> Vec<ContextMenuRow<'a>> {
    let mut rows = Vec::new();
    append_rows(entries, expanded, query, &[], false, &mut rows);
    rows
}

fn append_rows<'a>(
    entries: &'a [ContextMenuEntry],
    expanded: &HashMap<Vec<usize>, bool>,
    query: &str,
    parent: &[usize],
    ancestor_matches: bool,
    rows: &mut Vec<ContextMenuRow<'a>>,
) {
    for (index, entry) in entries.iter().enumerate() {
        // Strip entries render as icons above the list until a search needs them as rows.
        if query.is_empty() && entry.section == super::MenuSection::Strip {
            continue;
        }
        let mut path = parent.to_vec();
        path.push(index);
        let matches = ancestor_matches || (!query.is_empty() && entry.matches_query(query));
        let children = entry.children();
        let mut child_rows = Vec::new();
        let open = children.is_some() && expanded.get(&path).copied().unwrap_or(!query.is_empty());
        if let Some(children) = children.filter(|_| open || !query.is_empty()) {
            append_rows(children, expanded, query, &path, matches, &mut child_rows);
        }
        if !query.is_empty() && !matches && child_rows.is_empty() {
            continue;
        }
        // Shell separators only survive inside submenus. At the top level the fixed
        // sections decide where lines go.
        let separator_before = query.is_empty()
            && index > 0
            && if parent.is_empty() {
                entries[index - 1].section != entry.section
                    && entries[index - 1].section != super::MenuSection::Strip
            } else {
                entry.separator_before
            };
        rows.push(ContextMenuRow {
            entry,
            path,
            expanded: open,
            separator_before,
        });
        if open {
            rows.extend(child_rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ContextMenuAction;
    use super::*;

    fn action(label: &str) -> ContextMenuEntry {
        ContextMenuEntry::new(
            label,
            String::new(),
            super::super::MenuSection::Builtin,
            ContextMenuAction::Drift(label.into()),
        )
    }

    fn branch(label: &str, children: Vec<ContextMenuEntry>) -> ContextMenuEntry {
        ContextMenuEntry::submenu(label, super::super::MenuSection::Builtin, children)
    }

    fn menu() -> Vec<ContextMenuEntry> {
        vec![
            action("Open"),
            branch(
                "7-Zip",
                vec![
                    action("Extract here"),
                    branch("Open archive", vec![action("zip"), action("7z")]),
                ],
            ),
            action("Copy"),
        ]
    }

    #[test]
    fn children_stay_hidden_until_each_parent_opens() {
        let entries = menu();
        let mut expanded = HashMap::new();
        assert_eq!(visible_rows(&entries, &expanded, "").len(), 3);
        expanded.insert(vec![1], true);
        let rows = visible_rows(&entries, &expanded, "");
        assert_eq!(
            rows.iter()
                .map(|r| r.entry.label.as_str())
                .collect::<Vec<_>>(),
            ["Open", "7-Zip", "Extract here", "Open archive", "Copy"]
        );
        expanded.insert(vec![1, 1], true);
        assert_eq!(visible_rows(&entries, &expanded, "")[4].path, vec![1, 1, 0]);
        expanded.clear();
        assert_eq!(visible_rows(&entries, &expanded, "").len(), 3);
    }

    #[test]
    fn search_reveals_matching_descendants_with_their_parents() {
        let entries = menu();
        let rows = visible_rows(&entries, &HashMap::new(), "7z");
        assert_eq!(
            rows.iter()
                .map(|r| r.entry.label.as_str())
                .collect::<Vec<_>>(),
            ["7-Zip", "Open archive", "7z"]
        );
        assert_eq!(rows[2].path, vec![1, 1, 1]);
        assert!(rows[0].expanded && rows[1].expanded);
        assert_eq!(visible_rows(&menu(), &HashMap::new(), "").len(), 3);
    }

    #[test]
    fn searching_a_parent_shows_its_available_commands() {
        let entries = menu();
        let rows = visible_rows(&entries, &HashMap::new(), "7-zip");
        assert_eq!(rows.len(), 5);
        assert_eq!(rows.last().unwrap().entry.label, "7z");
    }

    #[test]
    fn a_matching_branch_can_still_be_collapsed_during_search() {
        let expanded = HashMap::from([(vec![1], false)]);
        let entries = menu();
        let rows = visible_rows(&entries, &expanded, "7z");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].entry.label, "7-Zip");
        assert!(!rows[0].expanded);
    }
}
