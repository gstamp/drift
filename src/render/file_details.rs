use super::*;

pub(crate) fn file_detail_rows(
    entry: &FileEntry,
    displayed_type: &str,
    path: Option<&Path>,
    dimensions: Option<(u32, u32)>,
) -> Vec<(String, String)> {
    let mut rows = vec![
        ("Type".to_string(), displayed_type.to_string()),
        ("Size".to_string(), entry.view.size.to_string()),
    ];
    if entry.is_folder {
        rows.push(("Folders".to_string(), entry.view.folders.to_string()));
        rows.push(("Files".to_string(), entry.view.files.to_string()));
    }
    if let Some((width, height)) = dimensions {
        rows.push(("Dimensions".to_string(), format!("{width} × {height}")));
    }
    for (label, value) in [
        ("Created", &entry.view.created),
        ("Modified", &entry.view.modified),
        ("Accessed", &entry.view.accessed),
    ] {
        if value.as_ref() != "--" {
            rows.push((label.to_string(), value.to_string()));
        }
    }
    if let Some(path) = path {
        let location = path.parent().unwrap_or(path);
        rows.push((
            "Location".to_string(),
            location.to_string_lossy().into_owned(),
        ));
    }
    rows
}

pub(super) fn file_details_el(
    id: PanelId,
    entry: &FileEntry,
    displayed_type: &str,
    path: Option<&Path>,
    dimensions: Option<(u32, u32)>,
    reverse_scroll_direction: bool,
    palette: config::Resolved,
) -> AnyElement {
    let (icon, icon_color) = file_icon_for(entry.view.name.as_ref(), entry.is_folder, palette);
    let rows = file_detail_rows(entry, displayed_type, path, dimensions);
    let icon = div()
        .size(px(38.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(bg_hover(palette))
        .text_color(icon_color)
        .child(Icon::new(icon));
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(icon)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    div()
                        .max_w(px(300.0))
                        .truncate()
                        .text_sm()
                        .text_color(text_main(palette))
                        .child(entry.view.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child(format!("{} · {}", displayed_type, entry.view.size)),
                ),
        );
    let rows = div()
        .flex()
        .flex_col()
        .gap_2()
        .children(rows.into_iter().map(|(label, value)| {
            let right_align = label != "Location";
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .w(px(68.0))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(text_faint(palette))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(text_dim(palette))
                        .when(right_align, |element| element.text_right())
                        .child(value),
                )
        }));

    div()
        .id(SharedString::from(format!("p{id}-file-details")))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap_3()
        .p_3()
        .rounded_lg()
        .bg(bg_main(palette))
        .border_1()
        .border_color(border_c(palette))
        .drift_overflow_y_scrollbar(reverse_scroll_direction)
        .child(
            div()
                .text_xs()
                .text_color(text_faint(palette))
                .child("File details"),
        )
        .child(header)
        .child(div().h(px(1.0)).bg(border_c(palette)))
        .child(rows)
        .into_any_element()
}
