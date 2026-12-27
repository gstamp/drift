use super::*;
use gpui_kit::base::text::{TextView as BaseTextView, TextViewStyle as BaseTextViewStyle};
use std::cell::RefCell;
use std::ops::Range;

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
    highlights: &[Range<usize>],
    palette: config::Resolved,
) -> StyledText {
    let (mut text, offsets) = displayed_line(line, whitespace);
    let highlight_bg = find_highlight_bg(palette);

    // Colour segments in source coordinates: syntax spans, with the gaps
    // between them in the plain text colour.
    let mut segments: Vec<(Range<usize>, Rgba)> =
        Vec::with_capacity(spans.len().saturating_mul(2).saturating_add(1));
    let mut cursor = 0;
    for span in spans {
        let start = span.range.start.max(cursor);
        let end = span.range.end.min(line.len());
        if end <= start {
            continue;
        }
        if cursor < start {
            segments.push((cursor..start, text_main(palette)));
        }
        segments.push((start..end, syntax_token_color(span.kind, palette)));
        cursor = end;
    }
    if cursor < line.len() {
        segments.push((cursor..line.len(), text_main(palette)));
    }

    // Each segment is cut again wherever a find match starts or ends, so a
    // match keeps its syntax colour and gains the highlight behind it.
    let mut runs = Vec::with_capacity(segments.len() + highlights.len() * 2);
    for (range, color) in segments {
        let mut at = range.start;
        while at < range.end {
            let (next, lit) = next_highlight_cut(at, range.end, highlights);
            let len = offsets[next] - offsets[at];
            if len > 0 {
                runs.push(TextRun {
                    len,
                    color: color.into(),
                    background_color: lit.then_some(highlight_bg),
                    ..Default::default()
                });
            }
            at = next;
        }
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

/// The line as shown, with visible whitespace when that toggle is on, plus
/// the shown byte offset of every source byte offset (`line.len() + 1`
/// entries) so ranges in the source can be moved onto the shown text.
fn displayed_line(line: &str, whitespace: bool) -> (String, Vec<usize>) {
    let mut offsets = Vec::with_capacity(line.len() + 1);
    if !whitespace {
        offsets.extend(0..=line.len());
        return (line.to_string(), offsets);
    }
    let mut text = String::with_capacity(line.len() + line.len() / 2);
    for (index, ch) in line.char_indices() {
        let shown_at = text.len();
        offsets.extend(std::iter::repeat_n(shown_at, ch.len_utf8()));
        debug_assert_eq!(offsets.len(), index + ch.len_utf8());
        match ch {
            ' ' => text.push('·'),
            '\t' => text.push_str("→   "),
            other => text.push(other),
        }
    }
    offsets.push(text.len());
    (text, offsets)
}

/// Where the run starting at `at` ends, and whether it lies inside a match.
/// `highlights` are sorted and do not overlap.
fn next_highlight_cut(at: usize, end: usize, highlights: &[Range<usize>]) -> (usize, bool) {
    for highlight in highlights {
        if highlight.start <= at && at < highlight.end {
            return (highlight.end.min(end), true);
        }
        if highlight.start > at {
            return (highlight.start.min(end), false);
        }
    }
    (end, false)
}

/// Byte ranges of every case-insensitive occurrence of `needle` in `line`.
/// `lower` is `line` lowercased and `needle` is already lowercase. When
/// lowercasing changed the line's length the offsets no longer line up, so
/// the line still matches but nothing is highlighted.
fn find_match_ranges(line: &str, lower: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() || lower.len() != line.len() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(position) = lower[from..].find(needle) {
        let start = from + position;
        let end = start + needle.len();
        if line.is_char_boundary(start) && line.is_char_boundary(end) {
            ranges.push(start..end);
        }
        from = end;
    }
    ranges
}

fn find_highlight_bg(palette: config::Resolved) -> Hsla {
    if bg_main(palette).r > 0.5 {
        rgb(0xffe08a).into()
    } else {
        Rgba {
            r: 0.85,
            g: 0.62,
            b: 0.12,
            a: 0.45,
        }
        .into()
    }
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

fn markdown_text_view_style(
    code_font_family: &str,
    palette: config::Resolved,
) -> BaseTextViewStyle {
    let radius = px(6.0);
    let rounded = || {
        let mut style = StyleRefinement::default();
        style.corner_radii.top_left = Some(radius.into());
        style.corner_radii.top_right = Some(radius.into());
        style.corner_radii.bottom_left = Some(radius.into());
        style.corner_radii.bottom_right = Some(radius.into());
        style
    };
    let code_block = rounded()
        .p_3()
        .font_family(SharedString::from(code_font_family.to_string()))
        .text_size(rems(0.8125));
    let mut table = rounded();
    // Wide tables scroll sideways instead of squeezing columns into narrow strips.
    table.overflow.x = Some(Overflow::Scroll);
    let table_head = StyleRefinement::default()
        .bg(bg_hover(palette))
        .text_color(text_main(palette));
    let accent_color: Hsla = accent(palette).into();
    let code_background: Hsla = bg_hover(palette).into();
    BaseTextViewStyle::default()
        .with_foreground(text_main(palette).into())
        .with_muted_foreground(text_dim(palette).into())
        .with_link(accent_color)
        .with_selection(accent_color.opacity(0.3))
        .with_code_background(code_background)
        .with_border(border_c(palette).into())
        .with_paragraph_gap(rems(0.75))
        .with_heading(|level| {
            let size = match level {
                1 => 1.75,
                2 => 1.40,
                3 => 1.20,
                4 => 1.05,
                5 => 0.95,
                _ => 0.875,
            };
            StyleRefinement::default().text_size(rems(size))
        })
        .with_code_block(code_block)
        .with_table(table)
        .with_table_head(table_head)
        .with_inline_code(HighlightStyle {
            background_color: Some(code_background),
            ..Default::default()
        })
        .with_dark(bg_main(palette).r < 0.5)
}

fn url_scheme(value: &str) -> Option<&str> {
    let colon = value.find(':')?;
    let scheme = &value[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return None;
    }
    // A single letter before a colon is a Windows drive, not a URL scheme.
    (scheme.len() > 1).then_some(scheme)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] == b'%' && cursor + 2 < bytes.len() {
            let high = (bytes[cursor + 1] as char).to_digit(16);
            let low = (bytes[cursor + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push((high * 16 + low) as u8);
                cursor += 3;
                continue;
            }
        }
        decoded.push(bytes[cursor]);
        cursor += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn has_scheme(value: &str, expected: &str) -> bool {
    url_scheme(value).is_some_and(|scheme| scheme.eq_ignore_ascii_case(expected))
}

fn without_query_or_fragment(value: &str) -> &str {
    value.split(['#', '?']).next().unwrap_or(value)
}

fn file_url_path(raw: &str) -> Option<PathBuf> {
    if !has_scheme(raw, "file") {
        return None;
    }
    let path = if let Some(after) = raw[5..].strip_prefix("///") {
        percent_decode(without_query_or_fragment(after))
    } else if let Some(after) = raw[5..].strip_prefix("//") {
        let decoded = percent_decode(without_query_or_fragment(after));
        let lower = decoded.to_ascii_lowercase();
        if lower.starts_with("localhost/") {
            decoded["localhost/".len()..].to_string()
        } else if is_drive_path(&decoded) {
            decoded
        } else {
            format!(r"\\{}", decoded.replace('/', r"\"))
        }
    } else {
        let after = raw[5..].strip_prefix('/').unwrap_or(&raw[5..]);
        percent_decode(without_query_or_fragment(after))
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn is_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn local_markdown_path(raw: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let raw = raw.trim();
    if has_scheme(raw, "file") {
        return file_url_path(raw);
    }
    if url_scheme(raw).is_some() {
        return None;
    }
    // A protocol-relative URL is remote, not a local UNC share.
    if raw.starts_with("//") {
        return None;
    }
    // A fragment or query does not belong to the file name.
    let raw = without_query_or_fragment(raw);
    if raw.is_empty() {
        return None;
    }
    let decoded = percent_decode(raw);
    if decoded.starts_with("//") {
        return None;
    }
    let path = PathBuf::from(&decoded);
    if path.is_absolute() || decoded.starts_with("\\\\") {
        return Some(path);
    }
    base_dir.map(|directory| directory.join(path))
}

thread_local! {
    static MARKDOWN_DATA_IMAGES: RefCell<Vec<(String, Arc<Image>)>> = const { RefCell::new(Vec::new()) };
}

fn markdown_data_url_image(url: &str) -> Option<Arc<Image>> {
    if let Some(cached) = MARKDOWN_DATA_IMAGES.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(cached_url, _)| cached_url == url)
            .map(|(_, image)| image.clone())
    }) {
        return Some(cached);
    }
    let data = data_url::DataUrl::process(url).ok()?;
    let mime = data.mime_type();
    let format = ImageFormat::from_mime_type(&format!("{}/{}", mime.type_, mime.subtype))?;
    let (bytes, _) = data.decode_to_vec().ok()?;
    let image = Arc::new(Image::from_bytes(format, bytes));
    MARKDOWN_DATA_IMAGES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 8 {
            cache.remove(0);
        }
        cache.push((url.to_string(), image.clone()));
    });
    Some(image)
}

fn resolve_markdown_image(uri: &SharedUri, base_dir: Option<&Path>) -> ImageSource {
    let raw = uri.as_ref();
    if has_scheme(raw, "data") {
        return markdown_data_url_image(raw).map_or_else(
            || SharedUri::from(raw.to_string()).into(),
            ImageSource::Image,
        );
    }
    if raw.starts_with("//") {
        return SharedUri::from(format!("https:{raw}")).into();
    }
    if let Some(path) = local_markdown_path(raw, base_dir) {
        return ImageSource::from(path);
    }
    SharedUri::from(raw.to_string()).into()
}

fn open_markdown_link(url: &SharedString, base_dir: Option<&Path>, cx: &mut App) {
    let raw = url.as_ref().trim();
    if raw.is_empty() || raw.starts_with('#') {
        return;
    }
    if raw.starts_with("//") {
        cx.open_url(&format!("https:{raw}"));
        return;
    }
    match url_scheme(raw) {
        Some(scheme) if scheme.eq_ignore_ascii_case("file") => {
            if let Some(path) = local_markdown_path(raw, base_dir) {
                let _ = fs::open_with_default_app(&path);
            }
        }
        Some(_) => cx.open_url(raw),
        None => {
            if let Some(path) = local_markdown_path(raw, base_dir) {
                let _ = fs::open_with_default_app(&path);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn preview_markdown_el(
    id: PanelId,
    content: preview::PreviewContent,
    state: Entity<gpui_kit::base::text::TextViewState>,
    text_font_family: &str,
    code_font_family: &str,
    reverse_scroll_direction: bool,
    base_dir: Option<PathBuf>,
    palette: config::Resolved,
) -> AnyElement {
    let label = if content.truncated {
        format!("{} · limited preview", content.label)
    } else {
        content.label.clone()
    };
    let style = markdown_text_view_style(code_font_family, palette);
    let image_base_dir = base_dir.clone();
    let link_base_dir = base_dir;
    let markdown_view = BaseTextView::new(&state)
        .style(style)
        .selectable(true)
        .image_source(move |uri| resolve_markdown_image(uri, image_base_dir.as_deref()))
        .on_link_click(move |url, _, _, cx| {
            open_markdown_link(url, link_base_dir.as_deref(), cx);
        });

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
                .id(SharedString::from(format!("p{id}-markdown-scroll")))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .drift_overflow_y_scrollbar(reverse_scroll_direction)
                .id(SharedString::from(format!("p{id}-markdown-scroll-area")))
                .child(
                    div()
                        .id(SharedString::from(format!("p{id}-markdown-preview-body")))
                        .test_support()
                        .w_full()
                        .min_w(px(0.0))
                        .px_3()
                        .py_2()
                        .text_sm()
                        .text_color(text_main(palette))
                        .when(text_font_family != "system", |element| {
                            element.font_family(text_font_family.to_string())
                        })
                        .child(markdown_view),
                ),
        )
        .into_any_element()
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
        .filter_map(|(index, line)| {
            if filter.is_empty() {
                return Some((index, line, Vec::new()));
            }
            let lower = line.to_lowercase();
            lower
                .contains(&filter)
                .then(|| (index, line, find_match_ranges(line, &lower, &filter)))
        })
        .map(|(index, line, highlights)| {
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
                            &highlights,
                            palette,
                        )),
                )
                .into_any_element()
            } else {
                let shown: AnyElement = if line.is_empty() {
                    " ".into_any_element()
                } else if highlights.is_empty() {
                    if whitespace {
                        line.replace(' ', "·").replace('\t', "→   ")
                    } else {
                        line.to_string()
                    }
                    .into_any_element()
                } else {
                    let (text, offsets) = displayed_line(line, whitespace);
                    let style = HighlightStyle {
                        background_color: Some(find_highlight_bg(palette)),
                        ..Default::default()
                    };
                    StyledText::new(text)
                        .with_highlights(
                            highlights
                                .iter()
                                .map(|range| (offsets[range.start]..offsets[range.end], style)),
                        )
                        .into_any_element()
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
                        .child(shown),
                )
                .into_any_element()
            }
        })
        .collect();
    let matched = rows.len();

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
    let label = if !filter.is_empty() {
        let total = content.text.lines().count();
        let noun = if total == 1 { "line" } else { "lines" };
        format!("{matched} of {total} {noun} match")
    } else if content.truncated {
        format!("{} · limited preview", content.label)
    } else {
        content.label.clone()
    };
    let no_matches = !filter.is_empty() && matched == 0;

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
                .text_color(if filter.is_empty() {
                    text_faint(palette)
                } else {
                    accent(palette)
                })
                .child(label),
        )
        .when(no_matches, |el| {
            el.child(
                div()
                    .px_1()
                    .py_4()
                    .text_sm()
                    .text_color(text_dim(palette))
                    .child("No lines match."),
            )
        })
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
                    preview_code_line_el(&text, &spans, code_font_family, false, &[], palette),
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

#[cfg(test)]
mod markdown_tests {
    use super::{
        local_markdown_path, markdown_data_url_image, percent_decode, resolve_markdown_image,
        url_scheme,
    };
    use gpui_kit::{ImageSource, SharedUri};
    use std::path::{Path, PathBuf};

    #[test]
    fn percent_decodes_local_markdown_paths() {
        assert_eq!(percent_decode("my%20image%E2%9C%93.png"), "my image✓.png");
        assert_eq!(percent_decode("100%25.png"), "100%.png");
        assert_eq!(percent_decode("broken%zz.png"), "broken%zz.png");
    }

    #[test]
    fn local_paths_resolve_against_the_markdown_folder() {
        let base = Path::new("C:/docs");
        assert_eq!(
            local_markdown_path("images/pic.png", Some(base)),
            Some(PathBuf::from("C:/docs/images/pic.png"))
        );
        assert_eq!(
            local_markdown_path("images/my%20pic.png#frag", Some(base)),
            Some(PathBuf::from("C:/docs/images/my pic.png"))
        );
        assert_eq!(
            local_markdown_path("file:///C:/docs/pic.png", Some(base)),
            Some(PathBuf::from("C:/docs/pic.png"))
        );
        assert_eq!(
            local_markdown_path("FILE:///C:/docs/pic.png#frag?query", Some(base)),
            Some(PathBuf::from("C:/docs/pic.png"))
        );
        assert_eq!(
            local_markdown_path("file://server/share/pic.png", Some(base)),
            Some(PathBuf::from(r"\\server\share\pic.png"))
        );
        assert_eq!(
            local_markdown_path("file://localhost/C:/docs/pic.png", Some(base)),
            Some(PathBuf::from("C:/docs/pic.png"))
        );
        assert_eq!(
            local_markdown_path("file://C:/docs/pic.png", Some(base)),
            Some(PathBuf::from("C:/docs/pic.png"))
        );
        assert_eq!(
            local_markdown_path("https://example.com/pic.png", Some(base)),
            None
        );
        assert_eq!(
            local_markdown_path("//cdn.example.com/pic.png", Some(base)),
            None
        );
        assert_eq!(
            local_markdown_path(r"\\server\share\pic.png", None),
            Some(PathBuf::from(r"\\server\share\pic.png"))
        );
        assert_eq!(local_markdown_path("images/pic.png", None), None);
    }

    #[test]
    fn url_schemes_ignore_windows_drive_letters() {
        assert_eq!(url_scheme("https://example.com"), Some("https"));
        assert_eq!(url_scheme("mailto:a@b.c"), Some("mailto"));
        assert_eq!(url_scheme("C:/docs/readme.md"), None);
        assert_eq!(url_scheme("/relative/path"), None);
    }

    #[test]
    fn data_urls_and_local_images_use_image_sources() {
        let embedded = SharedUri::from(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Z0ZkAAAAASUVORK5CYII=",
        );
        let first = markdown_data_url_image(embedded.as_ref()).unwrap();
        let second = markdown_data_url_image(embedded.as_ref()).unwrap();
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "data URL images decode once and reuse the cached image"
        );
        assert!(markdown_data_url_image("DATA:image/png;base64,iVBORw0KGgo=").is_some());
        assert!(matches!(
            resolve_markdown_image(&embedded, None),
            ImageSource::Image(_)
        ));
        let local = SharedUri::from("images/pic.png");
        assert!(matches!(
            resolve_markdown_image(&local, Some(Path::new("C:/docs"))),
            ImageSource::Resource(_)
        ));
        let remote = SharedUri::from("https://example.com/pic.png");
        assert!(matches!(
            resolve_markdown_image(&remote, Some(Path::new("C:/docs"))),
            ImageSource::Resource(_)
        ));
        let protocol_relative = SharedUri::from("//cdn.example.com/pic.png");
        assert!(matches!(
            resolve_markdown_image(&protocol_relative, Some(Path::new("C:/docs"))),
            ImageSource::Resource(_)
        ));
    }
}

#[cfg(test)]
mod find_highlight_tests {
    use super::{displayed_line, find_match_ranges, next_highlight_cut};

    fn ranges(line: &str, needle: &str) -> Vec<std::ops::Range<usize>> {
        find_match_ranges(line, &line.to_lowercase(), needle)
    }

    #[test]
    fn finds_every_match_case_insensitively() {
        assert_eq!(
            ranges("Serde serde SERDE", "serde"),
            vec![0..5, 6..11, 12..17]
        );
        assert_eq!(
            ranges("aaaa", "aa"),
            vec![0..2, 2..4],
            "matches do not overlap"
        );
        assert!(ranges("nothing here", "serde").is_empty());
    }

    #[test]
    fn skips_highlighting_when_lowercasing_changes_length() {
        // 'İ' lowercases to two chars, so source offsets would drift.
        assert!(ranges("İstanbul serde", "serde").is_empty());
    }

    #[test]
    fn whitespace_display_moves_ranges_onto_shown_text() {
        let line = "a b\tserde";
        let (shown, offsets) = displayed_line(line, true);
        assert_eq!(shown, "a·b→   serde");
        let range = ranges(line, "serde")[0].clone();
        assert_eq!(&shown[offsets[range.start]..offsets[range.end]], "serde");

        let (plain, offsets) = displayed_line(line, false);
        assert_eq!(plain, line);
        assert_eq!(offsets, (0..=line.len()).collect::<Vec<_>>());
    }

    #[test]
    fn cuts_runs_at_match_edges() {
        let highlights = [2..4, 6..8];
        assert_eq!(next_highlight_cut(0, 10, &highlights), (2, false));
        assert_eq!(next_highlight_cut(2, 10, &highlights), (4, true));
        assert_eq!(next_highlight_cut(3, 10, &highlights), (4, true));
        assert_eq!(next_highlight_cut(4, 10, &highlights), (6, false));
        assert_eq!(
            next_highlight_cut(6, 7, &highlights),
            (7, true),
            "clamped to the segment"
        );
        assert_eq!(next_highlight_cut(8, 10, &highlights), (10, false));
    }
}
