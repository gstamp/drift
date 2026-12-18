//! GPUI Kit defaults plus the file-type and sidebar icons used by Drift.

use gpui_kit::{assets, AssetSource, Result, SharedString};
use std::borrow::Cow;

gpui_kit::assets::icon_assets!(
    DriftExtraIcons,
    [
        AppWindow,
        ArchiveRestore,
        ArrowUpDown,
        Bookmark,
        Clapperboard,
        ClipboardPaste,
        Cloud,
        CloudCheck,
        CloudSync,
        CloudUpload,
        Clock,
        CircleQuestionMark,
        Columns2,
        Computer,
        Copy,
        CopyPlus,
        CornerDownRight,
        Disc3,
        Download,
        ExternalLink,
        FileArchive,
        FileCode,
        FileCog,
        FileImage,
        FilePlus,
        FileSpreadsheet,
        FileTerminal,
        FileText,
        FileType,
        FolderPlus,
        FolderTree,
        Fullscreen,
        Funnel,
        Image,
        Info,
        Layers,
        LayoutGrid,
        Link,
        List,
        ListOrdered,
        Lock,
        Map,
        Maximize2,
        Minimize2,
        Monitor,
        Music,
        Package,
        Pilcrow,
        Pin,
        Presentation,
        RefreshCw,
        Rows2,
        Scissors,
        SlidersHorizontal,
        Smartphone,
        Star,
        StarFill,
        SquareTerminal,
        TextCursorInput,
        TextSearch,
        TextWrap,
        Trash,
        X,
    ]
);

/// Asset path of the filled bookmark, lucide's bookmark with a solid body. The
/// upstream bundle has no filled variant, so Drift serves its own.
pub(crate) const BOOKMARK_FILL_PATH: &str = "icons/bookmark-fill.svg";
const BOOKMARK_FILL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17 3a2 2 0 0 1 2 2v15a1 1 0 0 1-1.496.868l-4.512-2.578a2 2 0 0 0-1.984 0l-4.512 2.578A1 1 0 0 1 5 20V5a2 2 0 0 1 2-2z"/></svg>"#;

pub struct DriftAssets;

impl AssetSource for DriftAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == BOOKMARK_FILL_PATH {
            return Ok(Some(Cow::Borrowed(BOOKMARK_FILL_SVG)));
        }
        if let Some(asset) = DriftExtraIcons.load(path)? {
            return Ok(Some(asset));
        }

        assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = DriftExtraIcons.list(path)?;
        if BOOKMARK_FILL_PATH.starts_with(path) {
            names.push(BOOKMARK_FILL_PATH.into());
        }
        names.extend(assets::Assets.list(path)?);
        names.sort();
        names.dedup();
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filled_bookmark_icon_is_bundled() {
        let bytes = DriftAssets
            .load(BOOKMARK_FILL_PATH)
            .unwrap()
            .expect("filled bookmark asset");
        assert!(std::str::from_utf8(&bytes).unwrap().contains("<svg"));
    }

    #[test]
    fn every_referenced_icon_is_bundled() {
        let icons: &[(&str, assets::IconName)] =
            include!(concat!(env!("OUT_DIR"), "/used_icons.rs"));
        assert!(!icons.is_empty(), "source scan must find icon references");
        for (name, icon) in icons {
            let path = icon.path();
            let bytes = DriftAssets
                .load(path.as_ref())
                .unwrap_or_else(|error| panic!("{name}: {error}"))
                .unwrap_or_else(|| panic!("{name}: missing bundled asset at {path}"));
            assert!(
                std::str::from_utf8(&bytes).unwrap().contains("<svg"),
                "{name}: asset is not SVG"
            );
        }
    }
}
