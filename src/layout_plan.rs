//! The window-free plan for rebuilding a saved layout. Planning decides where
//! each leaf starts, which saved tabs still exist, and how splits are shaped.
//! It never touches the window or the disk: the caller supplies the path
//! resolver. The window applies a plan by creating panels.

use crate::config::{self, ClosedTab, SerNode};
use crate::panels::SplitDir;
use std::path::PathBuf;

/// Where a saved leaf starts when it has no path of its own.
const DEFAULT_START: &str = "Primary Disk (C:)";

/// A saved layout tree with every decision about it made.
pub(crate) enum PlannedNode {
    Leaf(PlannedLeaf),
    Split {
        dir: SplitDir,
        ratio: f32,
        first: Box<PlannedNode>,
        second: Box<PlannedNode>,
    },
}

pub(crate) struct PlannedLeaf {
    /// The folder the leaf opens at, moved up to a surviving ancestor if needed.
    pub(crate) start: String,
    pub(crate) preview_ratio: f32,
    /// The saved tabs, when the leaf had any.
    pub(crate) tabs: Option<PlannedTabs>,
}

pub(crate) struct PlannedTabs {
    pub(crate) paths: Vec<String>,
    pub(crate) states: Vec<Option<ClosedTab>>,
    pub(crate) active: usize,
}

/// Plan a saved layout. `resolve` returns the surviving folder for a path that
/// no longer exists, and `None` when the path is still there.
pub(crate) fn plan_layout(
    node: &SerNode,
    resolve: &dyn Fn(&str) -> Option<PathBuf>,
) -> PlannedNode {
    match node {
        SerNode::Leaf {
            path,
            tabs,
            active_tab,
            preview_ratio,
            tab_states,
        } => {
            let start = path.clone().unwrap_or_else(|| DEFAULT_START.to_string());
            PlannedNode::Leaf(PlannedLeaf {
                start: resolved_or(start, resolve),
                preview_ratio: config::restore_preview_ratio(*preview_ratio),
                tabs: (!tabs.is_empty()).then(|| plan_tabs(tabs, tab_states, *active_tab, resolve)),
            })
        }
        SerNode::Split {
            dir,
            ratio,
            first,
            second,
        } => PlannedNode::Split {
            dir: if dir == "stacked" {
                SplitDir::Stacked
            } else {
                SplitDir::SideBySide
            },
            ratio: ratio.clamp(0.15, 0.85),
            first: Box::new(plan_layout(first, resolve)),
            second: Box::new(plan_layout(second, resolve)),
        },
    }
}

/// A saved tab whose folder was deleted reopens at the nearest surviving
/// ancestor, and its old view state is dropped.
fn plan_tabs(
    saved_paths: &[String],
    saved_states: &[Option<ClosedTab>],
    active: usize,
    resolve: &dyn Fn(&str) -> Option<PathBuf>,
) -> PlannedTabs {
    let mut paths = saved_paths.to_vec();
    let mut states = saved_states.to_vec();
    states.resize(paths.len(), None);
    for (tab, state) in paths.iter_mut().zip(states.iter_mut()) {
        if let Some(fallback) = resolve(tab) {
            *tab = fallback.to_string_lossy().into_owned();
            *state = None;
        } else if let Some(snapshot) = state.as_mut() {
            if snapshot
                .breadcrumb_path
                .as_deref()
                .is_some_and(|path| resolve(path).is_some())
            {
                snapshot.breadcrumb_path = None;
            }
        }
    }
    PlannedTabs {
        active: active.min(paths.len() - 1),
        paths,
        states,
    }
}

fn resolved_or(path: String, resolve: &dyn Fn(&str) -> Option<PathBuf>) -> String {
    resolve(&path).map_or(path, |resolved| resolved.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only folders under `C:\Keep` survive. Anything else falls back there.
    fn keep_only(key: &str) -> Option<PathBuf> {
        if key.starts_with(r"C:\Keep") {
            None
        } else {
            Some(PathBuf::from(r"C:\Keep"))
        }
    }

    fn leaf(path: Option<&str>, tabs: &[&str]) -> SerNode {
        SerNode::Leaf {
            path: path.map(str::to_string),
            tabs: tabs.iter().map(|tab| tab.to_string()).collect(),
            active_tab: 0,
            preview_ratio: config::DEFAULT_PREVIEW_RATIO,
            tab_states: Vec::new(),
        }
    }

    fn leaf_plan(node: PlannedNode) -> PlannedLeaf {
        match node {
            PlannedNode::Leaf(leaf) => leaf,
            PlannedNode::Split { .. } => panic!("expected a leaf"),
        }
    }

    #[test]
    fn a_leaf_without_a_path_starts_at_the_primary_disk() {
        let plan = leaf_plan(plan_layout(&leaf(None, &[]), &|_| None));
        assert_eq!(plan.start, DEFAULT_START);
        assert!(plan.tabs.is_none());
    }

    #[test]
    fn a_missing_start_folder_moves_to_a_surviving_ancestor() {
        let plan = leaf_plan(plan_layout(&leaf(Some(r"C:\Gone"), &[]), &keep_only));
        assert_eq!(plan.start, r"C:\Keep");
    }

    #[test]
    fn missing_tabs_fall_back_and_lose_their_view_state() {
        let mut node = leaf(None, &[r"C:\Keep\a", r"C:\Gone"]);
        if let SerNode::Leaf { tab_states, .. } = &mut node {
            let state = crate::Drift::empty_tab_snapshot(r"C:\Keep\a".into());
            *tab_states = vec![Some(state.clone()), Some(state)];
        }
        let tabs = leaf_plan(plan_layout(&node, &keep_only)).tabs.unwrap();
        assert_eq!(tabs.paths, vec![r"C:\Keep\a", r"C:\Keep"]);
        assert!(tabs.states[0].is_some());
        assert!(tabs.states[1].is_none());
    }

    #[test]
    fn a_surviving_tab_loses_only_a_breadcrumb_that_no_longer_exists() {
        let mut snapshot = crate::Drift::empty_tab_snapshot(r"C:\Keep\a".into());
        snapshot.breadcrumb_path = Some(r"C:\Gone\deeper".into());
        let node = SerNode::Leaf {
            path: None,
            tabs: vec![r"C:\Keep\a".into()],
            active_tab: 0,
            preview_ratio: config::DEFAULT_PREVIEW_RATIO,
            tab_states: vec![Some(snapshot)],
        };
        let tabs = leaf_plan(plan_layout(&node, &keep_only)).tabs.unwrap();
        assert_eq!(tabs.paths, vec![r"C:\Keep\a"]);
        let state = tabs.states[0].as_ref().unwrap();
        assert!(state.breadcrumb_path.is_none());
    }

    #[test]
    fn the_active_tab_stays_inside_the_surviving_tabs() {
        let node = SerNode::Leaf {
            path: None,
            tabs: vec![r"C:\Keep\a".into(), r"C:\Keep\b".into()],
            active_tab: 9,
            preview_ratio: config::DEFAULT_PREVIEW_RATIO,
            tab_states: Vec::new(),
        };
        let tabs = leaf_plan(plan_layout(&node, &keep_only)).tabs.unwrap();
        assert_eq!(tabs.active, 1);
    }

    #[test]
    fn a_nested_split_plans_each_leaf_with_its_own_fallback() {
        // Outer split (side by side) holds a leaf and an inner stacked split.
        // The inner split's first leaf has a missing start and must fall back,
        // and the inner split's ratio must be clamped on its own.
        let inner = SerNode::Split {
            dir: "stacked".into(),
            ratio: 0.05,
            first: Box::new(leaf(Some(r"C:\Gone"), &[])),
            second: Box::new(leaf(Some(r"C:\Keep\b"), &[r"C:\Keep\b", r"C:\Gone\c"])),
        };
        let node = SerNode::Split {
            dir: "side".into(),
            ratio: 0.5,
            first: Box::new(leaf(Some(r"C:\Keep\a"), &[])),
            second: Box::new(inner),
        };
        let PlannedNode::Split {
            dir,
            ratio,
            first,
            second,
        } = plan_layout(&node, &keep_only)
        else {
            panic!("expected the outer split");
        };
        assert_eq!(dir, SplitDir::SideBySide);
        assert_eq!(ratio, 0.5);
        assert_eq!(leaf_plan(*first).start, r"C:\Keep\a");
        let PlannedNode::Split {
            dir,
            ratio,
            first,
            second,
        } = *second
        else {
            panic!("expected the inner split");
        };
        assert_eq!(dir, SplitDir::Stacked);
        assert_eq!(ratio, 0.15);
        assert_eq!(leaf_plan(*first).start, r"C:\Keep");
        let second = leaf_plan(*second);
        assert_eq!(second.start, r"C:\Keep\b");
        let tabs = second.tabs.unwrap();
        assert_eq!(tabs.paths, vec![r"C:\Keep\b", r"C:\Keep"]);
    }

    #[test]
    fn splits_clamp_their_ratio_and_read_their_direction() {
        let split = |dir: &str, ratio: f32| SerNode::Split {
            dir: dir.into(),
            ratio,
            first: Box::new(leaf(None, &[])),
            second: Box::new(leaf(None, &[])),
        };
        match plan_layout(&split("stacked", 0.99), &|_| None) {
            PlannedNode::Split { dir, ratio, .. } => {
                assert_eq!(dir, SplitDir::Stacked);
                assert_eq!(ratio, 0.85);
            }
            PlannedNode::Leaf(_) => panic!("expected a split"),
        }
        match plan_layout(&split("anything else", 0.0), &|_| None) {
            PlannedNode::Split { dir, ratio, .. } => {
                assert_eq!(dir, SplitDir::SideBySide);
                assert_eq!(ratio, 0.15);
            }
            PlannedNode::Leaf(_) => panic!("expected a split"),
        }
    }
}
