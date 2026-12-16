//! Pure tab placement, source collapse, and preview geometry.
use crate::panels::{PanelId, PanelNode, SplitDir};
use crate::tabs::TabId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const DIVIDER: f32 = 8.0;
pub const MIN_WIDTH: f32 = 260.0;
pub const MIN_HEIGHT: f32 = 160.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitEdge {
    Left,
    Right,
    Top,
    Bottom,
}
impl SplitEdge {
    pub fn direction(self) -> SplitDir {
        match self {
            Self::Left | Self::Right => SplitDir::SideBySide,
            _ => SplitDir::Stacked,
        }
    }
    pub fn fresh_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Placement {
    Insert {
        panel: PanelId,
        before: Option<TabId>,
    },
    Split {
        panel: PanelId,
        edge: SplitEdge,
    },
}
impl Placement {
    pub fn panel(self) -> PanelId {
        match self {
            Self::Insert { panel, .. } | Self::Split { panel, .. } => panel,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Rect {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelFocusDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub workspace: Rect,
    pub panels: HashMap<PanelId, Rect>,
    pub strips: HashMap<PanelId, Rect>,
    pub tabs: HashMap<(PanelId, TabId), Rect>,
}
impl Geometry {
    /// Return the nearest panel whose center lies in the requested direction.
    pub fn neighbor(&self, source: PanelId, direction: PanelFocusDirection) -> Option<PanelId> {
        let current = self.panels.get(&source)?;
        let (source_x, source_y) = (
            current.x + current.width / 2.0,
            current.y + current.height / 2.0,
        );
        self.panels
            .iter()
            .filter_map(|(&panel, rect)| {
                if panel == source {
                    return None;
                }
                let (x, y) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
                let (primary, secondary) = match direction {
                    PanelFocusDirection::Left if x < source_x => {
                        (source_x - x, (source_y - y).abs())
                    }
                    PanelFocusDirection::Right if x > source_x => {
                        (x - source_x, (source_y - y).abs())
                    }
                    PanelFocusDirection::Up if y < source_y => (source_y - y, (source_x - x).abs()),
                    PanelFocusDirection::Down if y > source_y => {
                        (y - source_y, (source_x - x).abs())
                    }
                    _ => return None,
                };
                Some((panel, primary, secondary))
            })
            .min_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then_with(|| a.2.total_cmp(&b.2))
                    .then_with(|| a.0.cmp(&b.0))
            })
            .map(|(panel, _, _)| panel)
    }

    pub fn local_target(
        &self,
        x: f32,
        y: f32,
        previous: Option<Placement>,
        source: (PanelId, TabId),
        copy: bool,
    ) -> Option<Placement> {
        let placement = self.target(x, y, previous)?;
        if !copy
            && matches!(placement, Placement::Insert { panel, .. } if panel == source.0)
            && !self.strips.get(&source.0).is_some_and(|r| r.contains(x, y))
        {
            // Dropping onto the source body keeps its tab order unchanged.
            Some(Placement::Insert {
                panel: source.0,
                before: Some(source.1),
            })
        } else {
            Some(placement)
        }
    }
    pub fn target(&self, x: f32, y: f32, previous: Option<Placement>) -> Option<Placement> {
        for (&panel, &rect) in &self.strips {
            if !rect.contains(x, y) {
                continue;
            }
            let mut tabs: Vec<_> = self
                .tabs
                .iter()
                .filter(|((p, _), r)| {
                    *p == panel && r.x + r.width > rect.x && r.x < rect.x + rect.width
                })
                .collect();
            tabs.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            let before = tabs
                .iter()
                .find(|(_, r)| x < r.x + r.width * 0.5)
                .map(|((_, id), _)| *id);
            return Some(Placement::Insert { panel, before });
        }
        let (&panel, &rect) = self.panels.iter().find(|(_, r)| r.contains(x, y))?;
        // Keep targets proportional so wide panels don't require an edge-hugging drop.
        // The middle half of each axis remains available for moving into the panel.
        let bx = rect.width * 0.25;
        let by = rect.height * 0.25;
        let scores = [
            (SplitEdge::Left, (x - rect.x) / bx),
            (SplitEdge::Right, (rect.x + rect.width - x) / bx),
            (SplitEdge::Top, (y - rect.y) / by),
            (SplitEdge::Bottom, (rect.y + rect.height - y) / by),
        ];
        let best = scores
            .iter()
            .filter(|(_, score)| *score <= 1.0)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some(&(mut edge, score)) = best {
            if let Some(Placement::Split {
                panel: old_panel,
                edge: old_edge,
            }) = previous
            {
                if old_panel == panel {
                    if let Some((_, old_score)) = scores.iter().find(|(e, _)| *e == old_edge) {
                        if *old_score <= 1.0 && *old_score - score < 0.08 {
                            edge = old_edge;
                        }
                    }
                }
            }
            Some(Placement::Split { panel, edge })
        } else {
            Some(Placement::Insert {
                panel,
                before: None,
            })
        }
    }
    pub fn caret(&self, placement: Placement) -> Option<Rect> {
        let Placement::Insert { panel, before } = placement else {
            return None;
        };
        let strip = *self.strips.get(&panel)?;
        let x = before
            .and_then(|id| self.tabs.get(&(panel, id)).map(|r| r.x))
            .unwrap_or_else(|| {
                self.tabs
                    .iter()
                    .filter(|((p, _), _)| *p == panel)
                    .map(|(_, r)| r.x + r.width)
                    .fold(strip.x, f32::max)
            });
        Some(Rect {
            x: x.clamp(strip.x, strip.x + strip.width - 2.0),
            y: strip.y + 3.0,
            width: 2.0,
            height: strip.height - 6.0,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub tree: PanelNode,
    pub tabs: HashMap<PanelId, Vec<TabId>>,
    pub next_panel: PanelId,
}

#[derive(Clone, Debug)]
pub struct DropPlan {
    before: Workspace,
    pub tree: PanelNode,
    pub source: Option<(PanelId, usize)>,
    pub target_panel: PanelId,
    pub target_index: usize,
    pub new_panel: bool,
    pub remove_panel: Option<PanelId>,
    pub copy: bool,
    pub preview: Rect,
}
impl DropPlan {
    pub fn is_current(&self, workspace: &Workspace) -> bool {
        self.before == *workspace
    }
}

pub fn plan_drop(
    workspace: &Workspace,
    source: Option<(PanelId, TabId)>,
    placement: Placement,
    mut copy: bool,
    bounds: Rect,
) -> Result<DropPlan, &'static str> {
    let target = placement.panel();
    let target_tabs = workspace
        .tabs
        .get(&target)
        .ok_or("Destination panel is gone")?;
    let source = source
        .map(|(panel, tab)| {
            workspace
                .tabs
                .get(&panel)
                .and_then(|tabs| tabs.iter().position(|t| *t == tab))
                .map(|i| (panel, i))
                .ok_or("Source tab is gone")
        })
        .transpose()?;
    if matches!(placement, Placement::Split { .. })
        && source.is_some_and(|(p, _)| p == target && target_tabs.len() == 1)
    {
        copy = true;
    }
    let mut tree = workspace.tree.clone();
    let remove_panel = source
        .filter(|(panel, _)| !copy && *panel != target && workspace.tabs[panel].len() == 1)
        .map(|(p, _)| p);
    if let Some(panel) = remove_panel {
        if !tree.remove_leaf(panel) {
            return Err("Cannot remove the last panel");
        }
    }
    let (target_panel, target_index, new_panel) = match placement {
        Placement::Insert { before, .. } => {
            let mut index = match before {
                Some(id) => target_tabs
                    .iter()
                    .position(|t| *t == id)
                    .ok_or("Destination tab is gone")?,
                None => target_tabs.len(),
            };
            if let Some((panel, source_index)) = source {
                if !copy && panel == target && source_index < index {
                    index -= 1;
                }
            }
            (target, index, false)
        }
        Placement::Split { edge, .. } => {
            if !tree.split_leaf_ordered(
                target,
                workspace.next_panel,
                edge.direction(),
                edge.fresh_first(),
            ) {
                return Err("Destination panel is gone");
            }
            (workspace.next_panel, 0, true)
        }
    };
    let mut rectangles = HashMap::new();
    layout(&tree, bounds, &mut rectangles);
    if new_panel
        && rectangles
            .values()
            .any(|r| r.width < MIN_WIDTH || r.height < MIN_HEIGHT)
    {
        return Err("Not enough room for another split");
    }
    let preview = *rectangles
        .get(&target_panel)
        .ok_or("Invalid destination layout")?;
    Ok(DropPlan {
        before: workspace.clone(),
        tree,
        source,
        target_panel,
        target_index,
        new_panel,
        remove_panel,
        copy,
        preview,
    })
}

pub fn layout(tree: &PanelNode, bounds: Rect, out: &mut HashMap<PanelId, Rect>) {
    match tree {
        PanelNode::Leaf(id) => {
            out.insert(*id, bounds);
        }
        PanelNode::Split {
            dir,
            ratio,
            first,
            second,
        } => {
            let mut a = bounds;
            let mut b = bounds;
            if *dir == SplitDir::SideBySide {
                let available = (bounds.width - DIVIDER).max(0.0);
                a.width = available * ratio;
                b.x = a.x + a.width + DIVIDER;
                b.width = available - a.width;
            } else {
                let available = (bounds.height - DIVIDER).max(0.0);
                a.height = available * ratio;
                b.y = a.y + a.height + DIVIDER;
                b.height = available - a.height;
            }
            layout(first, a, out);
            layout(second, b, out);
        }
    }
}
pub fn minimum_size(tree: &PanelNode) -> (f32, f32) {
    match tree {
        PanelNode::Leaf(_) => (MIN_WIDTH, MIN_HEIGHT),
        PanelNode::Split {
            dir, first, second, ..
        } => {
            let a = minimum_size(first);
            let b = minimum_size(second);
            match dir {
                SplitDir::SideBySide => (a.0 + b.0 + DIVIDER, a.1.max(b.1)),
                SplitDir::Stacked => (a.0.max(b.0), a.1 + b.1 + DIVIDER),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workspace() -> Workspace {
        Workspace {
            tree: PanelNode::Leaf(PanelId::from(0)),
            tabs: HashMap::from([(PanelId::from(0), vec![TabId::from(10), TabId::from(11)])]),
            next_panel: PanelId::from(1),
        }
    }
    fn bounds() -> Rect {
        Rect {
            width: 1200.0,
            height: 800.0,
            ..Rect::default()
        }
    }
    #[test]
    fn focus_neighbor_uses_direction_and_nearest_geometry() {
        let g = Geometry {
            panels: HashMap::from([
                (
                    PanelId::from(0),
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 400.0,
                        height: 400.0,
                    },
                ),
                (
                    PanelId::from(1),
                    Rect {
                        x: 400.0,
                        y: 0.0,
                        width: 400.0,
                        height: 400.0,
                    },
                ),
                (
                    PanelId::from(2),
                    Rect {
                        x: 800.0,
                        y: 0.0,
                        width: 400.0,
                        height: 400.0,
                    },
                ),
                (
                    PanelId::from(3),
                    Rect {
                        x: 0.0,
                        y: 400.0,
                        width: 400.0,
                        height: 400.0,
                    },
                ),
            ]),
            ..Geometry::default()
        };
        assert_eq!(
            g.neighbor(PanelId::from(1), PanelFocusDirection::Left),
            Some(PanelId::from(0))
        );
        assert_eq!(
            g.neighbor(PanelId::from(0), PanelFocusDirection::Right),
            Some(PanelId::from(1))
        );
        assert_eq!(
            g.neighbor(PanelId::from(0), PanelFocusDirection::Down),
            Some(PanelId::from(3))
        );
        assert_eq!(g.neighbor(PanelId::from(0), PanelFocusDirection::Up), None);
    }
    #[test]
    fn split_order_preview_and_identity_are_consistent() {
        for edge in [
            SplitEdge::Left,
            SplitEdge::Right,
            SplitEdge::Top,
            SplitEdge::Bottom,
        ] {
            let w = workspace();
            let plan = plan_drop(
                &w,
                Some((PanelId::from(0), crate::tabs::TabId::from(11))),
                Placement::Split {
                    panel: PanelId::from(0),
                    edge,
                },
                false,
                bounds(),
            )
            .unwrap();
            let mut ids = Vec::new();
            plan.tree.leaf_ids(&mut ids);
            assert_eq!(
                ids,
                if edge.fresh_first() {
                    vec![PanelId::from(1), PanelId::from(0)]
                } else {
                    vec![PanelId::from(0), PanelId::from(1)]
                }
            );
            assert!(plan.is_current(&w));
            assert!(!plan.copy);
            assert_eq!(
                plan.preview.width,
                if edge.direction() == SplitDir::SideBySide {
                    596.0
                } else {
                    1200.0
                }
            );
        }
    }
    #[test]
    fn source_collapse_is_included_in_the_preview() {
        let mut w = workspace();
        w.tree
            .split_leaf(PanelId::from(0), PanelId::from(1), SplitDir::SideBySide);
        w.tabs
            .insert(PanelId::from(1), vec![crate::tabs::TabId::from(12)]);
        w.tabs
            .insert(PanelId::from(0), vec![crate::tabs::TabId::from(10)]);
        w.next_panel = PanelId::from(2);
        let plan = plan_drop(
            &w,
            Some((PanelId::from(0), crate::tabs::TabId::from(10))),
            Placement::Split {
                panel: PanelId::from(1),
                edge: SplitEdge::Right,
            },
            false,
            bounds(),
        )
        .unwrap();
        assert_eq!(plan.remove_panel, Some(PanelId::from(0)));
        assert_eq!(plan.preview.width, 596.0);
        w.tabs
            .get_mut(&PanelId::from(1))
            .unwrap()
            .push(crate::tabs::TabId::from(13));
        assert!(!plan.is_current(&w));
    }
    #[test]
    fn last_tab_self_split_copies_and_small_splits_reject() {
        let mut w = workspace();
        w.tabs
            .insert(PanelId::from(0), vec![crate::tabs::TabId::from(10)]);
        let p = Placement::Split {
            panel: PanelId::from(0),
            edge: SplitEdge::Right,
        };
        assert!(
            plan_drop(
                &w,
                Some((PanelId::from(0), crate::tabs::TabId::from(10))),
                p,
                false,
                bounds()
            )
            .unwrap()
            .copy
        );
        assert!(plan_drop(
            &w,
            Some((PanelId::from(0), crate::tabs::TabId::from(10))),
            p,
            false,
            Rect {
                width: 400.0,
                ..bounds()
            }
        )
        .is_err());
    }
    #[test]
    fn strip_anchor_and_same_strip_removal_are_resolved_once() {
        let w = workspace();
        let p = Placement::Insert {
            panel: PanelId::from(0),
            before: None,
        };
        assert_eq!(
            plan_drop(
                &w,
                Some((PanelId::from(0), crate::tabs::TabId::from(10))),
                p,
                false,
                bounds()
            )
            .unwrap()
            .target_index,
            1
        );
        assert_eq!(
            plan_drop(
                &w,
                Some((PanelId::from(0), crate::tabs::TabId::from(10))),
                p,
                true,
                bounds()
            )
            .unwrap()
            .target_index,
            2
        );
        assert!(plan_drop(
            &w,
            Some((PanelId::from(0), crate::tabs::TabId::from(99))),
            p,
            false,
            bounds()
        )
        .is_err());
    }
    #[test]
    fn strip_precedence_corner_ties_and_hysteresis() {
        let g = Geometry {
            workspace: bounds(),
            panels: HashMap::from([(PanelId::from(0), bounds())]),
            strips: HashMap::from([(
                PanelId::from(0),
                Rect {
                    height: 32.0,
                    ..bounds()
                },
            )]),
            tabs: HashMap::from([(
                (PanelId::from(0), TabId::from(10)),
                Rect {
                    width: 100.0,
                    height: 32.0,
                    ..Rect::default()
                },
            )]),
        };
        assert_eq!(
            g.target(25.0, 10.0, None),
            Some(Placement::Insert {
                panel: PanelId::from(0),
                before: Some(crate::tabs::TabId::from(10))
            })
        );
        assert_eq!(
            g.target(10.0, 40.0, None),
            Some(Placement::Split {
                panel: PanelId::from(0),
                edge: SplitEdge::Left
            })
        );
        assert_eq!(
            g.target(600.0, 400.0, None),
            Some(Placement::Insert {
                panel: PanelId::from(0),
                before: None
            })
        );
        for (x, y, edge) in [
            (240.0, 400.0, SplitEdge::Left),
            (960.0, 400.0, SplitEdge::Right),
            (600.0, 160.0, SplitEdge::Top),
            (600.0, 640.0, SplitEdge::Bottom),
        ] {
            assert_eq!(
                g.target(x, y, None),
                Some(Placement::Split {
                    panel: PanelId::from(0),
                    edge
                })
            );
        }
        assert_eq!(
            g.local_target(
                600.0,
                400.0,
                None,
                (PanelId::from(0), crate::tabs::TabId::from(10)),
                false
            ),
            Some(Placement::Insert {
                panel: PanelId::from(0),
                before: Some(crate::tabs::TabId::from(10))
            })
        );
        assert_eq!(
            g.local_target(
                600.0,
                400.0,
                None,
                (PanelId::from(0), crate::tabs::TabId::from(10)),
                true
            ),
            Some(Placement::Insert {
                panel: PanelId::from(0),
                before: None
            })
        );
        assert_eq!(
            g.local_target(
                200.0,
                10.0,
                None,
                (PanelId::from(0), crate::tabs::TabId::from(10)),
                false
            ),
            Some(Placement::Insert {
                panel: PanelId::from(0),
                before: None
            })
        );
    }
}
