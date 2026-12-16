use super::*;

pub(super) fn preview_bitmap_el(
    id: PanelId,
    label: &str,
    image: Arc<Image>,
    image_size: Option<(u32, u32)>,
    palette: config::Resolved,
) -> AnyElement {
    // A rendered page fills the pane. A small bitmap (a file icon) keeps its
    // own size rather than being blown up and blurred.
    let fit = if image_size.is_some_and(|(width, height)| width.max(height) >= 512) {
        ObjectFit::Contain
    } else {
        ObjectFit::ScaleDown
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap_1()
        .child(
            div()
                .px_1()
                .pb_1()
                .text_xs()
                .text_color(text_faint(palette))
                .child(label.to_string()),
        )
        .child(
            div()
                .id(SharedString::from(format!("p{id}-preview-bitmap")))
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .items_center()
                .justify_center()
                .overflow_hidden()
                .bg(rgb(0xffffff))
                .child(img(image).object_fit(fit).size_full().into_any_element()),
        )
        .into_any_element()
}

fn preview_code_line_el(
    line: &str,
    spans: &[syntax_highlight::TokenSpan],
    code_font_family: &str,
    whitespace: bool,
    palette: config::Resolved,
) -> StyledText {
    let mut text = String::with_capacity(line.len());
    let mut runs = Vec::with_capacity(spans.len().saturating_mul(2).saturating_add(1));
    let mut cursor = 0;

    for span in spans {
        if cursor < span.range.start {
            push_code_run(
                &mut text,
                &mut runs,
                &line[cursor..span.range.start],
                text_main(palette),
                whitespace,
            );
        }
        push_code_run(
            &mut text,
            &mut runs,
            &line[span.range.clone()],
            syntax_token_color(span.kind, palette),
            whitespace,
        );
        cursor = span.range.end;
    }
    if cursor < line.len() {
        push_code_run(
            &mut text,
            &mut runs,
            &line[cursor..],
            text_main(palette),
            whitespace,
        );
    }
    if text.is_empty() {
        text.push(' ');
        runs.push(TextRun {
            len: 1,
            color: text_main(palette).into(),
            ..Default::default()
        });
    }

    let text_len = text.len();
    StyledText::new(text)
        .with_runs(runs)
        .with_font_family_overrides([(
            0..text_len,
            SharedString::from(code_font_family.to_string()),
        )])
}

fn push_code_run(
    text: &mut String,
    runs: &mut Vec<TextRun>,
    source: &str,
    color: Rgba,
    whitespace: bool,
) {
    if source.is_empty() {
        return;
    }
    let displayed = if whitespace {
        std::borrow::Cow::Owned(source.replace(' ', "·").replace('\t', "→   "))
    } else {
        std::borrow::Cow::Borrowed(source)
    };
    runs.push(TextRun {
        len: displayed.len(),
        color: color.into(),
        ..Default::default()
    });
    text.push_str(&displayed);
}

fn syntax_token_color(kind: syntax_highlight::TokenKind, palette: config::Resolved) -> Rgba {
    let light = bg_main(palette).r > 0.5;
    match (kind, light) {
        (syntax_highlight::TokenKind::Keyword, true) => rgb(0x8250df),
        (syntax_highlight::TokenKind::Keyword, false) => rgb(0xd2a8ff),
        (syntax_highlight::TokenKind::String, true) => rgb(0x18794e),
        (syntax_highlight::TokenKind::String, false) => rgb(0xa5d6ff),
        (syntax_highlight::TokenKind::Comment, true) => rgb(0x7f848e),
        (syntax_highlight::TokenKind::Comment, false) => rgb(0x8b949e),
        (syntax_highlight::TokenKind::Number, true) => rgb(0xb45309),
        (syntax_highlight::TokenKind::Number, false) => rgb(0x79c0ff),
        (syntax_highlight::TokenKind::Type, true) => rgb(0x0550ae),
        (syntax_highlight::TokenKind::Type, false) => rgb(0xffa657),
        (syntax_highlight::TokenKind::Operator, true) => rgb(0x57606a),
        (syntax_highlight::TokenKind::Operator, false) => rgb(0xb1bac4),
        (syntax_highlight::TokenKind::Heading, true) => rgb(0x6f42c1),
        (syntax_highlight::TokenKind::Heading, false) => rgb(0xd2a8ff),
        (syntax_highlight::TokenKind::Added, true) => rgb(0x1a7f37),
        (syntax_highlight::TokenKind::Added, false) => rgb(0x3fb950),
        (syntax_highlight::TokenKind::Removed, true) => rgb(0xcf222e),
        (syntax_highlight::TokenKind::Removed, false) => rgb(0xff7b72),
    }
}

// Preview typography and filtering are independent document-rendering controls.
#[allow(clippy::too_many_arguments)]
pub(super) fn preview_document_el(
    id: PanelId,
    content: preview::PreviewContent,
    text_font_family: &str,
    code_font_family: &str,
    reverse_scroll_direction: bool,
    word_wrap: bool,
    whitespace: bool,
    line_numbers: bool,
    filter: &str,
    palette: config::Resolved,
) -> AnyElement {
    let filter = filter.to_lowercase();
    let syntax_lines = content.syntax_lines.as_deref();
    let rows: Vec<AnyElement> = content
        .text
        .lines()
        .enumerate()
        .filter(|(_, line)| filter.is_empty() || line.to_lowercase().contains(&filter))
        .map(|(index, line)| {
            let syntax_spans = syntax_lines
                .and_then(|lines| lines.get(index))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if content.is_code {
                let mut row = div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .when(word_wrap, |el| el.w_full().min_w(px(0.0)))
                    .when(!word_wrap, |el| el.flex_shrink_0());
                if line_numbers {
                    row = row.child(
                        div()
                            .w(px(36.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .font_family(code_font_family)
                            .text_color(text_faint(palette))
                            .child(format!("{}", index + 1)),
                    );
                }
                row.child(
                    div()
                        .when(word_wrap, |el| el.flex_1().min_w(px(0.0)))
                        .when(!word_wrap, |el| el.flex_shrink_0().whitespace_nowrap())
                        .text_xs()
                        .font_family(code_font_family)
                        .text_color(text_main(palette))
                        .child(preview_code_line_el(
                            line,
                            syntax_spans,
                            code_font_family,
                            whitespace,
                            palette,
                        )),
                )
                .into_any_element()
            } else {
                let shown_line = if whitespace {
                    line.replace(' ', "·").replace('\t', "→   ")
                } else {
                    line.to_string()
                };
                let mut row = div().flex().flex_row().items_start().gap_2().w_full();
                if line_numbers {
                    row = row.child(
                        div()
                            .w(px(36.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(text_faint(palette))
                            .child(format!("{}", index + 1)),
                    );
                }
                row.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .when(!word_wrap, |el| el.whitespace_nowrap())
                        .text_sm()
                        .when(text_font_family != "system", |element| {
                            element.font_family(text_font_family.to_string())
                        })
                        .text_color(text_main(palette))
                        .child(
                            if line.is_empty() {
                                " "
                            } else {
                                shown_line.as_str()
                            }
                            .to_string(),
                        ),
                )
                .into_any_element()
            }
        })
        .collect();

    let content_el: AnyElement = if word_wrap {
        div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap_2()
            .children(rows)
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .drift_overflow_x_scrollbar(reverse_scroll_direction)
            .id(SharedString::from(format!("p{id}-preview-code-scroll")))
            .children(rows)
            .into_any_element()
    };
    let label = if content.truncated {
        format!("{} · limited preview", content.label)
    } else {
        content.label.clone()
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap_1()
        .child(
            div()
                .px_1()
                .pb_1()
                .text_xs()
                .text_color(text_faint(palette))
                .child(label),
        )
        .child(
            div()
                .id(SharedString::from(format!("p{id}-preview-document-scroll")))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .drift_overflow_y_scrollbar(reverse_scroll_direction)
                .id(SharedString::from(format!(
                    "p{id}-preview-document-scroll-area"
                )))
                .child(content_el),
        )
        .into_any_element()
}

fn git_diff_line_rows(
    lines: &[git_diff::DiffLine],
    code_font_family: &str,
    palette: config::Resolved,
) -> Vec<AnyElement> {
    lines
        .iter()
        .map(|line| {
            let (marker, token_kind) = match line.kind {
                git_diff::DiffLineKind::Added => ("+", Some(syntax_highlight::TokenKind::Added)),
                git_diff::DiffLineKind::Removed => {
                    ("−", Some(syntax_highlight::TokenKind::Removed))
                }
                git_diff::DiffLineKind::Context => (" ", None),
            };
            let text = line.text.clone();
            let spans: Vec<_> = token_kind
                .map(|kind| {
                    vec![syntax_highlight::TokenSpan {
                        range: 0..text.len(),
                        kind,
                    }]
                })
                .unwrap_or_default();
            let line_color = token_kind.map_or_else(
                || text_faint(palette),
                |kind| syntax_token_color(kind, palette),
            );
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap_1()
                .w_full()
                .px_2()
                .child(
                    div()
                        .w(px(30.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .font_family(code_font_family.to_string())
                        .text_color(text_faint(palette))
                        .child(
                            line.old_line
                                .map_or_else(String::new, |line| line.to_string()),
                        ),
                )
                .child(
                    div()
                        .w(px(30.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .font_family(code_font_family.to_string())
                        .text_color(text_faint(palette))
                        .child(
                            line.new_line
                                .map_or_else(String::new, |line| line.to_string()),
                        ),
                )
                .child(
                    div()
                        .w(px(12.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .font_family(code_font_family.to_string())
                        .text_color(line_color)
                        .child(marker),
                )
                .child(div().flex_shrink_0().whitespace_nowrap().text_xs().child(
                    preview_code_line_el(&text, &spans, code_font_family, false, palette),
                ))
                .into_any_element()
        })
        .collect()
}

pub(crate) fn git_diff_paths_match(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(windows)]
    {
        fn key(path: &Path) -> String {
            let path = fs::long_path_for(path);
            let path = path.to_string_lossy().replace('/', "\\");
            let path = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{unc}")
            } else {
                path.strip_prefix(r"\\?\").unwrap_or(&path).to_string()
            };
            path.trim_end_matches('\\').to_lowercase()
        }
        key(left) == key(right)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(super) struct ProjectDiffFileRow<'a> {
    pub(super) id: PanelId,
    pub(super) index: usize,
    pub(super) root: &'a Path,
    pub(super) file: &'a git_diff::ProjectDiffFile,
    pub(super) side: &'a str,
    pub(super) section: Option<&'a git_diff::DiffSection>,
    pub(super) selected: bool,
    pub(super) scroll_anchor: Option<ScrollAnchor>,
}

pub(super) fn git_project_diff_file_el(
    row: ProjectDiffFileRow<'_>,
    code_font_family: &str,
    expanded_contexts: &HashSet<(PanelId, PathBuf, bool, usize)>,
    cx: &mut Context<Drift>,
    palette: config::Resolved,
) -> AnyElement {
    let ProjectDiffFileRow {
        id,
        index,
        root,
        file,
        side,
        section,
        selected,
        scroll_anchor,
    } = row;
    let relative = file.path.strip_prefix(root).unwrap_or(&file.path);
    let relative = relative.to_string_lossy().replace('\\', "/");
    let label_color = if selected {
        accent(palette)
    } else {
        text_main(palette)
    };
    let mut card = div()
        .id(SharedString::from(format!("p{id}-git-diff-file-{index}")))
        .test_support()
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .min_w(px(0.0))
        .px_2()
        .py_2()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(label_color)
                .child(relative),
        )
        .anchor_scroll(scroll_anchor);

    if file.content.is_conflict {
        card = card.child(
            div()
                .px_2()
                .text_xs()
                .text_color(text_dim(palette))
                .child("This file has unresolved merge conflicts."),
        );
    } else if let Some(section) = section {
        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .text_xs()
                .text_color(text_faint(palette))
                .child(side.to_string())
                .child(div().flex_1())
                .child(section.summary.clone()),
        );
        let staged = side == "Staged";
        for (chunk_index, chunk) in section.chunks.iter().enumerate() {
            match chunk {
                git_diff::DiffChunk::Hunk { lines } => {
                    card = card.children(git_diff_line_rows(lines, code_font_family, palette));
                }
                git_diff::DiffChunk::Fold { lines } => {
                    let key = (id, file.path.clone(), staged, chunk_index);
                    let expanded = expanded_contexts.contains(&key);
                    let path = file.path.clone();
                    card = card.child(
                        div()
                            .id(SharedString::from(format!(
                                "p{id}-git-diff-fold-{index}-{chunk_index}"
                            )))
                            .test_support()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(text_faint(palette))
                            .hover(|style| {
                                style.bg(bg_hover(palette)).text_color(text_main(palette))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let key = (id, path.clone(), staged, chunk_index);
                                if !this.git.diff_expanded_contexts.remove(&key) {
                                    this.git.diff_expanded_contexts.insert(key);
                                }
                                cx.notify();
                            }))
                            .child(if expanded { "⌃" } else { "⌄" })
                            .child(format!("{} unmodified lines", lines.len())),
                    );
                    if expanded {
                        card = card.children(git_diff_line_rows(lines, code_font_family, palette));
                    }
                }
            }
        }
    }
    card.into_any_element()
}
