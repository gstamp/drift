//! Windows file-name rules for names Drift accepts from users or generates.

pub(crate) fn validate_file_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name == "." || name == ".." {
        return Err("Enter a file name");
    }
    if name.chars().any(|character| {
        character <= '\u{1f}'
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
    }) {
        return Err("File names cannot contain Windows-reserved characters");
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err("File names cannot end with a space or period");
    }
    if name.encode_utf16().count() > 255 {
        return Err("File names cannot exceed 255 UTF-16 characters");
    }

    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if reserved {
        return Err("That name is reserved by Windows");
    }
    Ok(())
}
