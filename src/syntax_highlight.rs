use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Operator,
    Heading,
    Added,
    Removed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

#[derive(Default)]
struct LexerState {
    block_comment_end: Option<&'static str>,
}

pub fn highlight_text(text: &str, language: &str) -> Vec<Vec<TokenSpan>> {
    let mut state = LexerState::default();
    text.lines()
        .map(|line| highlight_line(line, language, &mut state))
        .collect()
}

fn highlight_line(line: &str, language: &str, state: &mut LexerState) -> Vec<TokenSpan> {
    if language == "Diff" {
        if line.starts_with('+') && !line.starts_with("+++") {
            return vec![span(0..line.len(), TokenKind::Added)];
        }
        if line.starts_with('-') && !line.starts_with("---") {
            return vec![span(0..line.len(), TokenKind::Removed)];
        }
    }

    if language == "Markdown" {
        let heading = line.trim_start();
        if heading.starts_with('#') && heading.chars().take_while(|ch| *ch == '#').count() <= 6 {
            return vec![span(0..line.len(), TokenKind::Heading)];
        }
    }

    let mut spans = Vec::new();
    let mut cursor = 0;
    while cursor < line.len() {
        if let Some(end_marker) = state.block_comment_end {
            if let Some(end) = line[cursor..].find(end_marker) {
                let end = cursor + end + end_marker.len();
                push_span(&mut spans, cursor..end, TokenKind::Comment);
                cursor = end;
                state.block_comment_end = None;
            } else {
                push_span(&mut spans, cursor..line.len(), TokenKind::Comment);
                break;
            }
            continue;
        }

        if let Some((start_marker, end_marker)) = block_comment_start(&line[cursor..], language) {
            let comment_start = cursor;
            cursor += start_marker.len();
            state.block_comment_end = Some(end_marker);
            if let Some(end) = line[cursor..].find(end_marker) {
                cursor += end + end_marker.len();
                push_span(&mut spans, comment_start..cursor, TokenKind::Comment);
                state.block_comment_end = None;
            } else {
                push_span(&mut spans, comment_start..line.len(), TokenKind::Comment);
                break;
            }
            continue;
        }

        if is_line_comment_start(&line[cursor..], language) {
            push_span(&mut spans, cursor..line.len(), TokenKind::Comment);
            break;
        }

        let Some(ch) = line[cursor..].chars().next() else {
            break;
        };
        if ch == '\'' && language == "Rust" && is_rust_lifetime(line, cursor) {
            cursor += ch.len_utf8();
            continue;
        }
        if is_quote(ch) {
            let end = quoted_end(line, cursor, ch);
            let kind = if language == "JSON" && followed_by_colon(&line[end..]) {
                TokenKind::Type
            } else {
                TokenKind::String
            };
            push_span(&mut spans, cursor..end, kind);
            cursor = end;
            continue;
        }

        if ch.is_ascii_digit() {
            let end = number_end(line, cursor);
            push_span(&mut spans, cursor..end, TokenKind::Number);
            cursor = end;
            continue;
        }

        if is_word_start(ch) {
            let end = word_end(line, cursor);
            let word = &line[cursor..end];
            let kind = if is_literal(language, word)
                || is_type_name(word)
                || is_key_or_attribute(language, line, cursor, end)
            {
                Some(TokenKind::Type)
            } else if is_keyword(language, word) {
                Some(TokenKind::Keyword)
            } else {
                None
            };
            if let Some(kind) = kind {
                push_span(&mut spans, cursor..end, kind);
            }
            cursor = end;
            continue;
        }

        if let Some(kind) = punctuation_kind(ch) {
            let end = cursor + ch.len_utf8();
            push_span(&mut spans, cursor..end, kind);
        }
        cursor += ch.len_utf8();
    }
    spans
}

fn span(range: Range<usize>, kind: TokenKind) -> TokenSpan {
    TokenSpan { range, kind }
}

fn push_span(spans: &mut Vec<TokenSpan>, range: Range<usize>, kind: TokenKind) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind && last.range.end == range.start {
            last.range.end = range.end;
            return;
        }
    }
    spans.push(span(range, kind));
}

fn block_comment_start(rest: &str, language: &str) -> Option<(&'static str, &'static str)> {
    if matches!(
        language,
        "HTML" | "XML" | "Markdown" | "Vue" | "Svelte" | "Astro"
    ) && rest.starts_with("<!--")
    {
        return Some(("<!--", "-->"));
    }
    if matches!(language, "Haskell" | "Literate Haskell") && rest.starts_with("{-") {
        return Some(("{-", "-}"));
    }
    if matches!(language, "OCaml") && rest.starts_with("(*") {
        return Some(("(*", "*)"));
    }
    if rest.starts_with("/*")
        && !matches!(
            language,
            "Python"
                | "Shell"
                | "PowerShell"
                | "Ruby"
                | "YAML"
                | "TOML"
                | "Configuration"
                | "Dockerfile"
                | "Makefile"
                | "Nix"
        )
    {
        return Some(("/*", "*/"));
    }
    None
}

fn is_line_comment_start(rest: &str, language: &str) -> bool {
    if rest.starts_with("//")
        && matches!(
            language,
            "Rust"
                | "JSON"
                | "JavaScript"
                | "TypeScript"
                | "Go"
                | "Java"
                | "Kotlin"
                | "Scala"
                | "Swift"
                | "C"
                | "C++"
                | "C#"
                | "F#"
                | "PHP"
                | "Groovy"
                | "Dart"
                | "Zig"
                | "Solidity"
                | "Protocol Buffers"
                | "Pascal"
                | "Vue"
                | "Svelte"
                | "Astro"
        )
    {
        return true;
    }
    if rest.starts_with("--") && matches!(language, "SQL" | "Lua" | "Haskell" | "Elm") {
        return true;
    }
    if rest.starts_with('#')
        && matches!(
            language,
            "Python"
                | "Shell"
                | "PowerShell"
                | "Ruby"
                | "YAML"
                | "TOML"
                | "Configuration"
                | "Dockerfile"
                | "Makefile"
                | "Nix"
                | "R"
                | "Nim"
                | "Julia"
                | "Perl"
        )
    {
        return true;
    }
    if language == "Configuration" && rest.starts_with(';') {
        return true;
    }
    language == "Visual Basic" && rest.starts_with('\'')
}

fn is_quote(ch: char) -> bool {
    matches!(ch, '\'' | '"' | '`')
}

fn is_rust_lifetime(line: &str, start: usize) -> bool {
    let Some(next) = line[start + 1..].chars().next() else {
        return false;
    };
    if !is_word_start(next) {
        return false;
    }
    let end = word_end(line, start + 1);
    !line[end..].starts_with('\'')
}

fn quoted_end(line: &str, start: usize, quote: char) -> usize {
    let mut escaped = false;
    for (offset, ch) in line[start + quote.len_utf8()..].char_indices() {
        let end = start + quote.len_utf8() + offset + ch.len_utf8();
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return end;
        }
    }
    line.len()
}

fn followed_by_colon(rest: &str) -> bool {
    rest.trim_start().starts_with(':')
}

fn is_key_or_attribute(language: &str, line: &str, start: usize, end: usize) -> bool {
    let before = &line[..start];
    let after = &line[end..];
    match language {
        "YAML" => followed_by_colon(after),
        "TOML" | "Configuration" => followed_by_colon(after) || after.trim_start().starts_with('='),
        "HTML" | "XML" | "Vue" | "Svelte" | "Astro" => {
            before.ends_with('<') || before.ends_with("</") || after.trim_start().starts_with('=')
        }
        "CSS" => followed_by_colon(after),
        _ => false,
    }
}

fn number_end(line: &str, start: usize) -> usize {
    let mut end = start;
    let mut saw_dot = false;
    for (offset, ch) in line[start..].char_indices() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            end = start + offset + ch.len_utf8();
        } else if ch == '.' && !saw_dot && line.as_bytes().get(start + offset + 1) != Some(&b'.') {
            saw_dot = true;
            end = start + offset + 1;
        } else {
            break;
        }
    }
    end.max(start + 1)
}

fn is_word_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn word_end(line: &str, start: usize) -> usize {
    for (offset, ch) in line[start..].char_indices() {
        if !(ch == '_' || ch == '$' || ch.is_alphanumeric()) {
            return start + offset;
        }
    }
    line.len()
}

fn is_literal(language: &str, word: &str) -> bool {
    match language {
        "JSON" => matches!(word, "true" | "false" | "null"),
        "Python" => matches!(word, "True" | "False" | "None"),
        "Rust" => matches!(word, "true" | "false" | "Some" | "None" | "Ok" | "Err"),
        _ => matches!(
            word,
            "true" | "false" | "null" | "nil" | "None" | "undefined"
        ),
    }
}

fn is_type_name(word: &str) -> bool {
    matches!(
        word,
        "bool"
            | "char"
            | "str"
            | "String"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
            | "int"
            | "float"
            | "double"
            | "long"
            | "short"
            | "byte"
            | "void"
            | "any"
            | "Any"
            | "Object"
            | "object"
            | "List"
            | "Vec"
            | "Option"
            | "Result"
            | "HashMap"
            | "Map"
            | "Set"
            | "Promise"
            | "Self"
    )
}

fn is_keyword(language: &str, word: &str) -> bool {
    if language == "SQL" {
        const SQL_KEYWORDS: &str = "all alter and as asc begin between by case cast check column commit constraint create cross current_date current_time database default delete desc distinct drop else end except exists fetch for foreign from full grant group having in index inner insert intersect into is join key left like limit not null offset on or order outer primary references rollback right row select set table then transaction union unique update using values view when where with";
        return SQL_KEYWORDS
            .split_ascii_whitespace()
            .any(|keyword| keyword.eq_ignore_ascii_case(word));
    }
    if matches!(
        language,
        "JSON" | "TOML" | "YAML" | "Configuration" | "Markdown"
    ) {
        return false;
    }
    const KEYWORDS: &str = "abstract as async await break case catch class const continue crate def defer do else enum export extends extern false finally fn for from func fun function go if implements import in interface let loop match mod mut namespace new not of operator or package pass private protected pub public raise return select self static struct super switch then this throw trait try type typeof use using val var void where while with yield end begin and assert del elif except exec global lambda nonlocal";
    KEYWORDS
        .split_ascii_whitespace()
        .any(|keyword| keyword.eq_ignore_ascii_case(word))
}

fn punctuation_kind(ch: char) -> Option<TokenKind> {
    matches!(
        ch,
        '(' | ')'
            | '{'
            | '}'
            | '['
            | ']'
            | ','
            | '.'
            | ';'
            | ':'
            | '='
            | '+'
            | '-'
            | '*'
            | '/'
            | '%'
            | '!'
            | '<'
            | '>'
            | '&'
            | '|'
            | '^'
            | '?'
            | '~'
    )
    .then_some(TokenKind::Operator)
}

#[cfg(test)]
mod tests {
    use super::{highlight_text, TokenKind};

    fn kind_at(line: &[super::TokenSpan], byte: usize) -> Option<TokenKind> {
        line.iter()
            .find(|span| span.range.contains(&byte))
            .map(|span| span.kind)
    }

    #[test]
    fn highlights_code_tokens_and_ignores_comment_markers_inside_strings() {
        let lines = highlight_text(
            r#"fn main() { let url = "https://example.test"; // note"#,
            "Rust",
        );
        let line = &lines[0];
        assert_eq!(kind_at(line, 0), Some(TokenKind::Keyword));
        assert_eq!(kind_at(line, 22), Some(TokenKind::String));
        assert_eq!(kind_at(line, 46), Some(TokenKind::Comment));
        assert_eq!(kind_at(line, 2), None);
    }

    #[test]
    fn carries_block_comments_across_lines_and_handles_unicode_boundaries() {
        let lines = highlight_text("/* café\nstill comment */ let value = 42;", "Rust");
        assert_eq!(kind_at(&lines[0], 3), Some(TokenKind::Comment));
        assert_eq!(kind_at(&lines[1], 0), Some(TokenKind::Comment));
        assert_eq!(kind_at(&lines[1], 17), Some(TokenKind::Keyword));
        assert_eq!(kind_at(&lines[1], 29), Some(TokenKind::Number));
    }

    #[test]
    fn highlights_json_keys_and_diff_lines() {
        let json = highlight_text(r#"{"enabled": true}"#, "JSON");
        assert_eq!(kind_at(&json[0], 2), Some(TokenKind::Type));
        assert_eq!(kind_at(&json[0], 12), Some(TokenKind::Type));

        let diff = highlight_text("+added\n-removed\n context", "Diff");
        assert_eq!(diff[0][0].kind, TokenKind::Added);
        assert_eq!(diff[1][0].kind, TokenKind::Removed);
        assert!(diff[2].is_empty());
    }

    #[test]
    fn recognizes_double_slash_comments_only_in_languages_that_support_them() {
        let python = highlight_text("result = 9 // 2", "Python");
        assert_eq!(kind_at(&python[0], 11), Some(TokenKind::Operator));
        assert!(!python[0].iter().any(|span| span.kind == TokenKind::Comment));

        let yaml = highlight_text("url: https://example.test/path", "YAML");
        assert_eq!(kind_at(&yaml[0], 11), Some(TokenKind::Operator));
        assert!(!yaml[0].iter().any(|span| span.kind == TokenKind::Comment));

        let javascript = highlight_text("const answer = 42; // note", "JavaScript");
        assert_eq!(kind_at(&javascript[0], 19), Some(TokenKind::Comment));
    }
}
