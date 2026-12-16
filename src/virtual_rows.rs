//! Lazy row content for an existing scroll container. The container keeps its
//! normal scroll handle; only the children intersecting its clip are constructed.

use gpui_kit::{
    canvas, div, point, px, size, AnyElement, App, AvailableSpace, IntoElement, ParentElement,
    Pixels, Styled, Window,
};
use std::ops::Range;

pub enum GridRow {
    Group(String),
    Files(Range<usize>),
}

/// Keep row identity and group boundaries while packing cards into columns.
pub fn grid_rows(
    groups: impl IntoIterator<Item = Option<String>>,
    collapsed: &std::collections::HashSet<String>,
    columns: usize,
) -> Vec<GridRow> {
    let columns = columns.max(1);
    let mut rows = Vec::new();
    let mut previous = None;
    let mut pending: Option<Range<usize>> = None;
    for (index, group) in groups.into_iter().enumerate() {
        if previous.as_ref() != Some(&group) {
            if let Some(range) = pending.take() {
                rows.push(GridRow::Files(range));
            }
            if let Some(label) = group.as_ref() {
                rows.push(GridRow::Group(label.clone()));
            }
            previous = Some(group.clone());
        }
        if group
            .as_ref()
            .is_some_and(|label| collapsed.contains(label))
        {
            continue;
        }
        let range = pending.get_or_insert(index..index);
        range.end = index + 1;
        if range.len() == columns {
            if let Some(range) = pending.take() {
                rows.push(GridRow::Files(range));
            }
        }
    }
    if let Some(range) = pending {
        rows.push(GridRow::Files(range));
    }
    rows
}

pub fn virtual_rows(
    heights: impl IntoIterator<Item = f32>,
    min_width: f32,
    render: impl 'static + FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>,
) -> AnyElement {
    let mut offsets = vec![px(0.0)];
    let mut total = px(0.0);
    for height in heights {
        total += px(height);
        offsets.push(total);
    }
    let height = total;
    canvas(
        move |bounds, window, cx| {
            let clip = bounds.intersect(&window.content_mask().bounds);
            if clip.size.width <= px(0.0) || clip.size.height <= px(0.0) {
                return Vec::new();
            }
            let top = clip.top() - bounds.top();
            let bottom = clip.bottom() - bounds.top();
            let count = offsets.len() - 1;
            let start = offsets
                .partition_point(|offset| *offset <= top)
                .saturating_sub(1);
            let end = offsets
                .partition_point(|offset| *offset < bottom)
                .min(count);
            let range = start.min(end)..end;
            let mut items = Vec::with_capacity(range.len());
            for (index, item) in range.clone().zip(render(range, window, cx)) {
                let row_height = offsets[index + 1] - offsets[index];
                let mut item = div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .h(row_height)
                    .child(item)
                    .into_any_element();
                item.layout_as_root(
                    size(
                        AvailableSpace::Definite(bounds.size.width),
                        AvailableSpace::Definite(row_height),
                    ),
                    window,
                    cx,
                );
                item.prepaint_at(
                    bounds.origin + point(Pixels::ZERO, offsets[index]),
                    window,
                    cx,
                );
                items.push(item);
            }
            items
        },
        |_, mut items, window, cx| {
            for item in &mut items {
                item.paint(window, cx);
            }
        },
    )
    .w_full()
    .min_w(px(min_width))
    .h(height)
    .flex_shrink_0()
    .into_any_element()
}

pub fn virtual_columns(
    count: usize,
    column_width: f32,
    height: f32,
    render: impl 'static + FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>,
) -> AnyElement {
    canvas(
        move |bounds, window, cx| {
            let clip = bounds.intersect(&window.content_mask().bounds);
            if clip.size.width <= px(0.0) || clip.size.height <= px(0.0) {
                return Vec::new();
            }
            let left = f32::from(clip.left() - bounds.left()).max(0.0);
            let right = f32::from(clip.right() - bounds.left()).max(0.0);
            let start = (left / column_width).floor() as usize;
            let end = ((right / column_width).ceil() as usize).min(count);
            let range = start.min(end)..end;
            let mut columns = Vec::with_capacity(range.len());
            for (index, content) in range.clone().zip(render(range, window, cx)) {
                let mut column = div()
                    .flex()
                    .flex_col()
                    .w(px(column_width))
                    .h(px(height))
                    .child(content)
                    .into_any_element();
                column.layout_as_root(
                    size(
                        AvailableSpace::Definite(px(column_width)),
                        AvailableSpace::Definite(px(height)),
                    ),
                    window,
                    cx,
                );
                column.prepaint_at(
                    bounds.origin + point(px(index as f32 * column_width), Pixels::ZERO),
                    window,
                    cx,
                );
                columns.push(column);
            }
            columns
        },
        |_, mut columns, window, cx| {
            for column in &mut columns {
                column.paint(window, cx);
            }
        },
    )
    .w(px(count as f32 * column_width))
    .min_w_full()
    .h(px(height))
    .flex_shrink_0()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_packing_preserves_group_headers_and_skips_collapsed_cards() {
        let rows = grid_rows(
            [
                Some("A".into()),
                Some("A".into()),
                Some("A".into()),
                Some("B".into()),
                Some("C".into()),
            ],
            &std::collections::HashSet::from(["B".into()]),
            2,
        );
        assert_eq!(rows.len(), 6);
        assert!(matches!(&rows[0], GridRow::Group(label) if label == "A"));
        assert!(matches!(&rows[1], GridRow::Files(range) if *range == (0..2)));
        assert!(matches!(&rows[2], GridRow::Files(range) if *range == (2..3)));
        assert!(matches!(&rows[3], GridRow::Group(label) if label == "B"));
        assert!(matches!(&rows[4], GridRow::Group(label) if label == "C"));
        assert!(matches!(&rows[5], GridRow::Files(range) if *range == (4..5)));
        let ungrouped = grid_rows([None, None, None], &Default::default(), 2);
        assert_eq!(ungrouped.len(), 2);
        assert!(matches!(&ungrouped[1], GridRow::Files(range) if *range == (2..3)));
    }
}
