use super::*;

pub(super) fn parse_search_query(raw: &str) -> (String, Option<String>) {
    let mut terms = Vec::new();
    let mut extension = None;
    for part in raw.split_whitespace() {
        if let Some(value) = part
            .strip_prefix("ext:")
            .or_else(|| part.strip_prefix("type:"))
        {
            if !value.is_empty() {
                extension = Some(value.trim_start_matches('.').to_string());
            }
        } else {
            terms.push(part);
        }
    }
    (terms.join(" "), extension)
}

pub(super) fn strip_surrounding_quotes(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && (bytes[0] == b'"' || bytes[0] == b'\'')
        && bytes[bytes.len() - 1] == bytes[0]
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

/// Trimmed GoTo input with one layer of surrounding quotes removed and
/// `%VAR%` entries expanded. Inner spaces (e.g. `Program Files`) are kept.
/// Navigation targets stay absolute full paths; only the expansion changes.
pub(super) fn normalize_goto_input(raw: &str) -> String {
    expand_percent_variables(strip_surrounding_quotes(raw.trim()).trim())
}

pub(super) fn goto_input_is_path(query: &str) -> bool {
    let bytes = query.as_bytes();
    Path::new(query).is_absolute()
        || query.starts_with("\\\\")
        || query.contains(['\\', '/'])
        || bytes.get(1) == Some(&b':')
}

pub(super) fn goto_search_root(path: &Path) -> Option<PathBuf> {
    let normalized = path.to_string_lossy().replace('/', "\\");
    if let Some((root, _)) = fs::network_share_target(&normalized) {
        return Some(root);
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        let letter = (bytes[0] as char).to_ascii_uppercase();
        return Some(PathBuf::from(format!("{letter}:\\")));
    }
    #[cfg(not(windows))]
    {
        return path.ancestors().last().map(Path::to_path_buf);
    }
    #[cfg(windows)]
    {
        None
    }
}

pub(super) fn goto_paths_equal(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        left.eq_ignore_ascii_case(right)
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

pub(super) fn deduplicate_goto_suggestions(
    suggestions: Vec<GoToSuggestion>,
) -> Vec<GoToSuggestion> {
    let mut unique: Vec<GoToSuggestion> = Vec::with_capacity(suggestions.len());
    for suggestion in suggestions {
        // This PC is a virtual Place, not a recent filesystem location.
        if suggestion.path.eq_ignore_ascii_case("This PC")
            && suggestion.section != Some(GoToSection::Places)
        {
            continue;
        }
        if unique
            .iter()
            .any(|existing| goto_paths_equal(&existing.path, &suggestion.path))
        {
            continue;
        }
        unique.push(suggestion);
    }
    unique
}

pub(super) fn goto_match_rank(query: &str, label: &str, path: &str) -> Option<u8> {
    fuzzy_text_rank(query, label).or_else(|| fuzzy_text_rank(query, path).map(|rank| rank + 3))
}

pub(super) fn goto_cached_search_results<'a>(
    cached: &'a Option<(String, u64, search::SearchResults)>,
    query: &str,
) -> Option<&'a search::SearchResults> {
    cached
        .as_ref()
        .filter(|(cached_query, _, _)| cached_query == query)
        .map(|(_, _, results)| results)
}

pub(super) fn goto_highlighted_text(
    value: &str,
    query: &str,
    ordinary: Rgba,
    highlighted: Rgba,
) -> AnyElement {
    if query.is_empty() {
        return div()
            .text_color(ordinary)
            .child(value.to_string())
            .into_any_element();
    }
    let query: Vec<_> = query.to_lowercase().chars().collect();
    let mut query_index = 0;
    let mut runs: Vec<(String, bool)> = Vec::new();
    for character in value.chars() {
        let matches = query
            .get(query_index)
            .is_some_and(|query_char| character.to_lowercase().next() == Some(*query_char));
        if matches {
            query_index += 1;
        }
        if let Some((text, highlighted_run)) = runs.last_mut() {
            if *highlighted_run == matches {
                text.push(character);
                continue;
            }
        }
        runs.push((character.to_string(), matches));
    }
    let children = runs.into_iter().map(|(text, is_match)| {
        div()
            .text_color(if is_match { highlighted } else { ordinary })
            .child(text)
    });
    div().flex().children(children).into_any_element()
}

pub(super) fn fuzzy_text_rank(query: &str, candidate: &str) -> Option<u8> {
    let query = query.to_lowercase();
    let candidate = candidate.to_lowercase();
    if query.is_empty() {
        return None;
    }
    if candidate.starts_with(&query) {
        return Some(0);
    }
    if candidate.contains(&query) {
        return Some(1);
    }
    let mut candidate_chars = candidate.chars();
    query
        .chars()
        .all(|query_char| {
            candidate_chars
                .by_ref()
                .any(|candidate| candidate == query_char)
        })
        .then_some(2)
}

pub(super) fn goto_completion_parent(query: &str) -> Option<(PathBuf, String)> {
    let path = PathBuf::from(query);
    if let Some(server) = fs::unc_server_path(&path) {
        return query
            .ends_with(['\\', '/'])
            .then_some((server, String::new()));
    }
    if !query.ends_with(['\\', '/']) {
        if let Some((root, _)) = fs::network_share_target(query) {
            let normalized = query.replace('/', "\\");
            if normalized.eq_ignore_ascii_case(&root.to_string_lossy()) {
                let (server, share) = normalized.rsplit_once('\\')?;
                return Some((PathBuf::from(server), share.to_string()));
            }
        }
    }
    if !path.is_absolute() {
        return None;
    }
    if query.ends_with(['\\', '/']) {
        Some((path, String::new()))
    } else {
        Some((
            path.parent()?.to_path_buf(),
            path.file_name()?.to_string_lossy().into_owned(),
        ))
    }
}

/// Compact paths begin at the deepest recognized strict ancestor, not at
/// arbitrary path components or the current recognized folder itself.
pub(super) fn compact_breadcrumb_start(crumbs: &[String], active: usize, compact: bool) -> usize {
    static ROOTS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    let roots = ROOTS.get_or_init(|| {
        let mut roots: Vec<_> = panels::profile_home().into_iter().collect();
        roots.extend(
            [
                "Desktop",
                "Downloads",
                "Documents",
                "Music",
                "Pictures",
                "Videos",
                "Favorites",
                "Start Menu",
            ]
            .into_iter()
            .filter_map(fs::resolve_place),
        );
        roots
    });
    compact_breadcrumb_start_with_roots(crumbs, active, compact, roots)
}

pub(super) fn compact_breadcrumb_start_with_roots(
    crumbs: &[String],
    active: usize,
    compact: bool,
    roots: &[PathBuf],
) -> usize {
    if !compact {
        return 0;
    }
    crumbs
        .iter()
        .take(active)
        .enumerate()
        .rev()
        .find_map(|(index, key)| {
            roots
                .iter()
                .any(|root| root.to_string_lossy().eq_ignore_ascii_case(key))
                .then_some(index)
        })
        .unwrap_or(0)
}

pub(super) fn expand_percent_variables(path: &str) -> String {
    let mut expanded = String::new();
    let mut remaining = path;
    while let Some(start) = remaining.find('%') {
        expanded.push_str(&remaining[..start]);
        let after = &remaining[start + 1..];
        let Some(end) = after.find('%') else {
            expanded.push_str(&remaining[start..]);
            return expanded;
        };
        let name = &after[..end];
        if name.is_empty() {
            expanded.push_str("%%");
        } else if let Some(value) = std::env::var(name).ok().or_else(|| {
            std::env::vars()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        }) {
            expanded.push_str(&value);
        } else {
            expanded.push_str(&remaining[start..start + end + 2]);
        }
        remaining = &after[end + 1..];
    }
    expanded.push_str(remaining);
    expanded
}
