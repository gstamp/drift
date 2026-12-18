//! Server paths and their URLs.
//!
//! Object IDs below a server's storage are decoded paths relative to the
//! account's DAV root, always starting with `/` (`/Photos/a b.jpg`). URLs are
//! built by percent-encoding each segment, and hrefs in responses are decoded
//! back to the same form, so an ID never depends on how a server spelled its
//! escapes.

/// Percent-encode one path segment. Only RFC 3986 unreserved characters are
/// left as they are, so `#`, `%`, `+`, `&`, `?`, spaces and non-ASCII
/// characters never change the meaning of a URL.
pub fn encode_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(hex_digit(byte >> 4));
            encoded.push(hex_digit(byte & 0x0f));
        }
    }
    encoded
}

fn hex_digit(nibble: u8) -> char {
    char::from(b"0123456789ABCDEF"[usize::from(nibble & 0x0f)])
}

/// Decode `%XX` escapes. Invalid escapes are kept as written; bytes that are
/// not UTF-8 are replaced rather than dropped.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push(((high << 4) | low) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The URL of `path` below `root_url`, which ends with `/`.
pub fn url_for(root_url: &str, path: &str) -> String {
    let mut url = String::with_capacity(root_url.len() + path.len() * 2);
    url.push_str(root_url.trim_end_matches('/'));
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if segments.is_empty() {
        url.push('/');
        return url;
    }
    for segment in segments {
        url.push('/');
        url.push_str(&encode_segment(segment));
    }
    url
}

/// The path part of a URL (`https://host/a/b` gives `/a/b`). A bare path is
/// returned unchanged. Query and fragment are dropped.
pub fn url_path(url: &str) -> &str {
    let without_scheme = match url.find("://") {
        Some(index) => {
            let rest = &url[index + 3..];
            match rest.find('/') {
                Some(slash) => &rest[slash..],
                None => "/",
            }
        }
        None => url,
    };
    let end = without_scheme
        .find(['?', '#'])
        .unwrap_or(without_scheme.len());
    &without_scheme[..end]
}

/// The host of a URL, for messages such as "Could not reach cloud.example.com".
pub fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.starts_with('[') {
        return host.split_inclusive(']').next().unwrap_or(host);
    }
    host.split(':').next().unwrap_or(host)
}

/// A decoded path with repeated, leading and trailing slashes made regular:
/// `/` or `/a/b`.
pub fn normalize(path: &str) -> String {
    let mut normalized = String::with_capacity(path.len() + 1);
    for segment in path.split('/').filter(|part| !part.is_empty()) {
        normalized.push('/');
        normalized.push_str(segment);
    }
    if normalized.is_empty() {
        normalized.push('/');
    }
    normalized
}

/// Turn a response href into an object ID below `root_url`. Hrefs may be
/// absolute URLs or absolute paths, encoded either way; both are decoded
/// before comparing. `None` when the href is outside the root.
pub fn href_to_path(href: &str, root_url: &str) -> Option<String> {
    let href_path = normalize(&percent_decode(url_path(href.trim())));
    let root_path = normalize(&percent_decode(url_path(root_url)));
    if root_path == "/" {
        return Some(href_path);
    }
    if href_path == root_path {
        return Some("/".into());
    }
    if let Some(rest) = href_path
        .strip_prefix(&root_path)
        .filter(|rest| rest.starts_with('/'))
    {
        return Some(rest.to_string());
    }
    // Case-insensitive servers may spell the root differently from the
    // configured URL. Compare the prefix ignoring case and keep the rest as
    // the server wrote it.
    let prefix_len = href_path
        .char_indices()
        .nth(root_path.chars().count())
        .map_or(href_path.len(), |(index, _)| index);
    let (prefix, rest) = href_path.split_at(prefix_len);
    if prefix.to_lowercase() != root_path.to_lowercase() {
        return None;
    }
    match rest {
        "" => Some("/".into()),
        rest if rest.starts_with('/') => Some(rest.to_string()),
        _ => None,
    }
}

/// `name` inside the folder `parent`.
pub fn join(parent: &str, name: &str) -> String {
    let parent = normalize(parent);
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// The last segment of a path; empty for `/`.
pub fn name_of(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// The folder holding `path`; `/` for top-level items and for `/` itself.
pub fn parent_of(path: &str) -> String {
    let normalized = normalize(path);
    match normalized.rsplit_once('/') {
        Some(("", _)) | None => "/".into(),
        Some((parent, _)) => parent.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "https://cloud.example.com/remote.php/dav/files/jane%20doe/";

    #[test]
    fn awkward_names_round_trip_through_urls_and_hrefs() {
        for name in [
            "a b.jpg",
            "100% #1 + more & less?.txt",
            "相片 📷.heic",
            "semi;colon=equals,comma",
            "tilde~dash-under_score.dot",
            "quote'\"<>",
        ] {
            let path = join("/Photos", name);
            let url = url_for(ROOT, &path);
            assert!(!url[8..].contains([' ', '#', '?', '+', '&']), "{url}");
            assert_eq!(href_to_path(&url, ROOT).as_deref(), Some(path.as_str()));
            // Servers usually answer with an absolute path, not a URL.
            assert_eq!(
                href_to_path(url_path(&url), ROOT).as_deref(),
                Some(path.as_str())
            );
        }
    }

    #[test]
    fn segments_are_encoded_but_separators_are_not() {
        assert_eq!(
            url_for(ROOT, "/a b/c#d"),
            "https://cloud.example.com/remote.php/dav/files/jane%20doe/a%20b/c%23d"
        );
        assert_eq!(url_for(ROOT, "/"), ROOT);
        assert_eq!(encode_segment("é+%"), "%C3%A9%2B%25");
    }

    #[test]
    fn hrefs_spelled_differently_map_to_one_path() {
        // Lower-case escapes, an encoded root, a trailing slash for folders
        // and an unencoded root all give the same ID.
        for href in [
            "/remote.php/dav/files/jane%20doe/Photos/a%20b/",
            "/remote.php/dav/files/jane doe/Photos/a b",
            "https://cloud.example.com/remote.php/dav/files/jane%20doe/Photos/a%20b",
            "/remote.php/dav/files/jane%20doe//Photos/a%20b",
        ] {
            assert_eq!(
                href_to_path(href, ROOT).as_deref(),
                Some("/Photos/a b"),
                "{href}"
            );
        }
        assert_eq!(
            href_to_path("/remote.php/dav/files/jane%20doe/", ROOT).as_deref(),
            Some("/")
        );
        assert_eq!(href_to_path("/remote.php/dav/files/other/x", ROOT), None);
        assert_eq!(
            href_to_path("/remote.php/dav/files/jane%20doex/y", ROOT),
            None
        );
    }

    #[test]
    fn invalid_escapes_are_kept() {
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("%zz%41"), "%zzA");
    }

    #[test]
    fn names_parents_and_hosts() {
        assert_eq!(name_of("/a/b c"), "b c");
        assert_eq!(name_of("/"), "");
        assert_eq!(parent_of("/a/b"), "/a");
        assert_eq!(parent_of("/a"), "/");
        assert_eq!(parent_of("/"), "/");
        assert_eq!(join("/", "x"), "/x");
        assert_eq!(url_host(ROOT), "cloud.example.com");
        assert_eq!(url_host("http://user@host:8080/x"), "host");
        assert_eq!(url_host("https://[::1]:443/"), "[::1]");
    }
}
