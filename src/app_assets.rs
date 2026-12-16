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

pub struct DriftAssets;

impl AssetSource for DriftAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(asset) = DriftExtraIcons.load(path)? {
            return Ok(Some(asset));
        }

        assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = DriftExtraIcons.list(path)?;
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
