//! PROPFIND requests and their 207 Multi-Status answers.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::path;

/// The properties Drift reads. Listing them explicitly (rather than
/// `allprop`) keeps responses small and gets the ownCloud extras.
pub const PROPFIND_BODY: &str = concat!(
    r#"<?xml version="1.0" encoding="utf-8"?>"#,
    r#"<d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:prop>"#,
    "<d:getlastmodified/><d:getcontentlength/><d:getcontenttype/><d:resourcetype/>",
    "<d:getetag/><oc:fileid/><oc:permissions/><oc:size/>",
    "<d:quota-available-bytes/><d:quota-used-bytes/>",
    "</d:prop></d:propfind>"
);

const DAV_NS: &str = "DAV:";
const OC_NS: &str = "http://owncloud.org/ns";

/// One `<d:response>`: the properties the server returned with a 2xx status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DavItem {
    /// Decoded path below the account root, such as `/Photos/a b.jpg`.
    pub path: String,
    pub is_folder: bool,
    pub content_length: Option<u64>,
    pub content_type: Option<String>,
    pub modified: Option<SystemTime>,
    pub etag: Option<String>,
    pub file_id: Option<String>,
    pub permissions: Option<String>,
    /// Nextcloud's recursive size, present on folders too.
    pub oc_size: Option<u64>,
    /// Negative values mean unknown or unlimited.
    pub quota_available: Option<i64>,
    pub quota_used: Option<u64>,
}

impl DavItem {
    pub fn size(&self) -> Option<u64> {
        if self.is_folder {
            self.oc_size
        } else {
            self.content_length.or(self.oc_size)
        }
    }
}

/// Parse a Multi-Status body. Responses outside `root_url` are dropped.
pub fn parse_multistatus(xml: &str, root_url: &str) -> Result<Vec<DavItem>, String> {
    let document = roxmltree::Document::parse(xml)
        .map_err(|error| format!("The server sent a listing Drift could not read: {error}"))?;
    let root = document.root_element();
    if !is(root, DAV_NS, "multistatus") {
        return Err("The server's answer was not a WebDAV listing".into());
    }
    let mut items = Vec::new();
    for response in root.children().filter(|node| is(*node, DAV_NS, "response")) {
        let Some(href) = response
            .children()
            .find(|node| is(*node, DAV_NS, "href"))
            .and_then(|node| node.text())
        else {
            continue;
        };
        let Some(item_path) = path::href_to_path(href, root_url) else {
            continue;
        };
        let mut item = DavItem {
            path: item_path,
            ..DavItem::default()
        };
        // A trailing slash marks a collection on servers that omit
        // resourcetype for it.
        let mut has_resourcetype = false;
        for propstat in response
            .children()
            .filter(|node| is(*node, DAV_NS, "propstat"))
        {
            let ok = propstat
                .children()
                .find(|node| is(*node, DAV_NS, "status"))
                .and_then(|node| node.text())
                .and_then(status_code)
                .is_some_and(|code| (200..300).contains(&code));
            if !ok {
                continue;
            }
            let Some(prop) = propstat.children().find(|node| is(*node, DAV_NS, "prop")) else {
                continue;
            };
            for value in prop.children().filter(roxmltree::Node::is_element) {
                let text = || value.text().map(str::trim).filter(|text| !text.is_empty());
                let name = value.tag_name().name();
                match value.tag_name().namespace() {
                    Some(DAV_NS) => match name {
                        "resourcetype" => {
                            has_resourcetype = true;
                            item.is_folder =
                                value.children().any(|node| is(node, DAV_NS, "collection"));
                        }
                        "getcontentlength" => item.content_length = text().and_then(parse_u64),
                        "getcontenttype" => item.content_type = text().map(str::to_string),
                        "getlastmodified" => item.modified = text().and_then(parse_http_date),
                        "getetag" => item.etag = text().map(str::to_string),
                        "quota-available-bytes" => {
                            item.quota_available = text().and_then(|text| text.parse().ok());
                        }
                        "quota-used-bytes" => item.quota_used = text().and_then(parse_u64),
                        _ => {}
                    },
                    Some(OC_NS) => match name {
                        "fileid" => item.file_id = text().map(str::to_string),
                        "permissions" => item.permissions = text().map(str::to_string),
                        "size" => item.oc_size = text().and_then(parse_u64),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        if !has_resourcetype && href.trim_end().ends_with('/') {
            item.is_folder = true;
        }
        items.push(item);
    }
    Ok(items)
}

fn is(node: roxmltree::Node<'_, '_>, namespace: &str, name: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == name
        && node.tag_name().namespace() == Some(namespace)
}

/// `HTTP/1.1 200 OK` gives 200.
fn status_code(line: &str) -> Option<u16> {
    line.split_whitespace().nth(1)?.parse().ok()
}

fn parse_u64(text: &str) -> Option<u64> {
    // Some servers write sizes as floats ("1.0E+10") for large files.
    text.parse::<u64>().ok().or_else(|| {
        text.parse::<f64>()
            .ok()
            .filter(|value| *value >= 0.0)
            .map(|value| value as u64)
    })
}

/// Parse an RFC 1123 date such as `Wed, 16 Dec 2026 09:05:33 GMT`.
pub fn parse_http_date(text: &str) -> Option<SystemTime> {
    let rest = text.split_once(',').map_or(text, |(_, rest)| rest);
    let mut parts = rest.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month = match parts.next()?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut clock = parts.next()?.split(':');
    let hour: u64 = clock.next()?.parse().ok()?;
    let minute: u64 = clock.next()?.parse().ok()?;
    let second: u64 = clock.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days.checked_mul(86_400)? + (hour * 3600 + minute * 60 + second) as i64;
    let seconds = u64::try_from(seconds).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The kind text for a row, matching what the phone backend shows.
pub fn kind_for(name: &str, content_type: Option<&str>, is_folder: bool) -> &'static str {
    if is_folder {
        return "Folder";
    }
    let major = content_type.and_then(|value| value.split('/').next());
    match major {
        Some("image") => return "Image File",
        Some("audio") => return "Audio File",
        Some("video") => return "Video File",
        _ => {}
    }
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "heif" | "tif" | "tiff"
        | "svg" | "ico" | "raw" | "dng" | "cr2" | "nef" | "arw" | "avif" => "Image File",
        "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "wma" | "aiff" => {
            "Audio File"
        }
        "mp4" | "m4v" | "mov" | "mkv" | "avi" | "webm" | "wmv" | "3gp" | "mpg" | "mpeg" => {
            "Video File"
        }
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods" | "csv"
        | "ppt" | "pptx" | "odp" | "epub" => "Document",
        _ => "File",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "https://cloud.example.com/remote.php/dav/files/jane/";

    const FOLDER: &str = include_str!("../../fixtures/webdav/propfind_folder.xml");
    const ROOT_QUOTA: &str = include_str!("../../fixtures/webdav/propfind_root_quota.xml");
    const APACHE: &str = include_str!("../../fixtures/webdav/propfind_apache.xml");

    #[test]
    fn parses_a_nextcloud_folder_listing() {
        let items = parse_multistatus(FOLDER, ROOT).unwrap();
        let paths: Vec<&str> = items.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/Photos",
                "/Photos/Holiday 2024",
                "/Photos/a b.jpg",
                "/Photos/100% #1 + more & less?.txt",
                "/Photos/相片 📷.heic",
                "/Photos/no-props.bin",
            ]
        );
        let folder = &items[0];
        assert!(folder.is_folder);
        assert_eq!(folder.quota_available, Some(5_000_000_000));
        assert_eq!(folder.quota_used, Some(1_234_567));
        let holiday = &items[1];
        assert!(holiday.is_folder);
        assert_eq!(holiday.size(), Some(987_654));
        assert_eq!(holiday.file_id.as_deref(), Some("00000123ocabc"));
        assert_eq!(holiday.permissions.as_deref(), Some("RGDNVCK"));
        let photo = &items[2];
        assert!(!photo.is_folder);
        assert_eq!(photo.size(), Some(2048));
        assert_eq!(photo.content_type.as_deref(), Some("image/jpeg"));
        assert_eq!(photo.etag.as_deref(), Some("\"5f2b7c\""));
        assert_eq!(
            photo.modified,
            Some(UNIX_EPOCH + Duration::from_secs(1_797_411_933))
        );
        // Properties in a 404 propstat are missing, not errors.
        let bare = &items[5];
        assert!(!bare.is_folder);
        assert_eq!(bare.size(), None);
        assert_eq!(bare.modified, None);
        assert_eq!(bare.content_type, None);
    }

    #[test]
    fn parses_quota_with_unknown_available_space() {
        let items = parse_multistatus(ROOT_QUOTA, ROOT).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, "/");
        assert!(items[0].is_folder);
        assert_eq!(items[0].quota_available, Some(-3));
        assert_eq!(items[0].quota_used, Some(42));
    }

    #[test]
    fn plain_webdav_listings_with_default_prefixes_parse() {
        // Apache mod_dav: default namespace, lp1 prefixes, absolute URL
        // hrefs, and a folder with no resourcetype but a trailing slash.
        let items = parse_multistatus(APACHE, "https://nas.example.com/dav/").unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].path, "/");
        assert!(items[1].is_folder);
        assert_eq!(items[1].path, "/Music");
        assert_eq!(items[2].path, "/notes.txt");
        assert_eq!(items[2].size(), Some(11));
    }

    #[test]
    fn rejects_documents_that_are_not_listings() {
        assert!(parse_multistatus("<html><body>Login</body></html>", ROOT).is_err());
        assert!(parse_multistatus("not xml", ROOT).is_err());
    }

    #[test]
    fn http_dates_parse() {
        assert_eq!(
            parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"),
            Some(UNIX_EPOCH)
        );
        assert_eq!(
            parse_http_date("Tue, 29 Feb 2000 12:34:56 GMT"),
            Some(UNIX_EPOCH + Duration::from_secs(951_827_696))
        );
        assert_eq!(parse_http_date("garbage"), None);
        assert_eq!(parse_http_date("Wed, 32 Dec 2026 00:00:00 GMT"), None);
    }

    #[test]
    fn kinds_follow_content_type_then_extension() {
        assert_eq!(kind_for("x", None, true), "Folder");
        assert_eq!(kind_for("a.bin", Some("image/png"), false), "Image File");
        assert_eq!(kind_for("a.MP4", None, false), "Video File");
        assert_eq!(
            kind_for("a.pdf", Some("application/pdf"), false),
            "Document"
        );
        assert_eq!(kind_for("README", None, false), "File");
    }
}
