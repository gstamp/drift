use super::*;
use crate::panels::PanelId;
use crate::EntryView;

#[test]
fn windows_name_validation_rejects_reserved_and_unrepresentable_leaf_names() {
    for invalid in [
        "",
        ".",
        "..",
        "CON",
        "LPT9.log",
        "bad?.txt",
        "trailing.",
        "trailing ",
    ] {
        assert!(validate_file_name(invalid).is_err(), "accepted {invalid:?}");
    }
    assert!(validate_file_name(" leading space.txt").is_ok());
    assert!(validate_file_name("résumé.txt").is_ok());
    assert!(validate_file_name(&"😀".repeat(128)).is_err());
}

#[test]
fn recycle_bin_item_ids_never_become_filesystem_row_targets() {
    let entry = FileEntry {
        view: EntryView {
            name: "deleted.txt".into(),
            kind: "Deleted File".into(),
            created: "--".into(),
            modified: "--".into(),
            accessed: "--".into(),
            deleted: "--".into(),
            original_location: "C:\\Users\\me\\deleted.txt".into(),
            folders: "--".into(),
            files: "--".into(),
            filesystem: "--".into(),
            free_space: "--".into(),
            size: "--".into(),
            volume_usage: "--".into(),
            folder_usage: "--".into(),
        },
        path: Some(PathBuf::from("C:\\$Recycle.Bin\\S-1-5\\$R123")),
        portable_target: None,
        created_secs: None,
        accessed_secs: None,
        deleted_secs: None,
        mord: 0,
        modified_time: None,
        size_bytes: None,
        size_mb: -1.0,
        folder_totals: None,
        volume_bytes: None,
        is_folder: false,
        cloud_status: crate::cloud_sync::CloudFileStatus::default(),
    };
    assert!(row_target_path(Some(std::path::Path::new(fs::RECYCLE_BIN_PATH)), &entry).is_none());
    assert_eq!(
        row_target_path(Some(std::path::Path::new("C:\\safe")), &entry),
        entry.path
    );
}

#[test]
fn recycle_bin_allows_ui_navigation_but_blocks_file_operations() {
    for id in [
        "palette.open",
        "options.open",
        "fullscreen.toggle",
        "view.details",
        "view.grid",
        "navigation.back",
        "navigation.forward",
        "file.restore-trash",
        "file.restore-trash-all",
        "file.copy-path",
    ] {
        assert!(
            recycle_bin_allows_action(id),
            "{id} should remain available"
        );
    }
    for id in [
        "file.open",
        "file.new-file",
        "file.paste",
        "file.delete",
        "file.properties",
        "rename.open",
        "rename.sequential",
        "preview.toggle",
    ] {
        assert!(!recycle_bin_allows_action(id), "{id} must be blocked");
    }
    assert!(is_recycle_bin_input("$Recycle.Bin"));
    assert!(is_recycle_bin_input(fs::RECYCLE_BIN_PATH));
}

#[test]
fn real_backend_lists_and_filters_hidden() {
    let dir = fixture_dir("backend");
    let mut backend = crate::fs::RealBackend::new();
    let rows = backend.read_dir(&dir, crate::fs::ListingOptions::default());
    let names: Vec<String> = rows.iter().map(|e| e.view.name.to_string()).collect();
    assert!(
        names.contains(&"a.txt".to_string()),
        "reads files: {names:?}"
    );
    assert!(
        names.contains(&"sub".to_string()),
        "reads folders: {names:?}"
    );
    assert!(
        !names.contains(&".hidden".to_string()),
        "hides dotfiles: {names:?}"
    );
    let names: Vec<String> = backend
        .read_dir(
            &dir,
            crate::fs::ListingOptions {
                show_hidden: true,
                ..Default::default()
            },
        )
        .iter()
        .map(|e| e.view.name.to_string())
        .collect();
    assert!(
        names.contains(&".hidden".to_string()),
        "toggle reveals hidden: {names:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn recents_capture_is_independent_of_highlighting_and_never_preserves_history(
    cx: &mut TestAppContext,
) {
    let _config = isolated_config("recents-retention");
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::default()));
    cx.update_window(window, |_, _, cx| {
        view.update(cx, |this, _| {
            this.settings.highlight_recents = false;
            let folder = PathBuf::from("C:/folders/one");
            let file = PathBuf::from("C:/files/one.txt");
            this.record_recent(&folder);
            this.record_recent_item(&file);

            assert_eq!(this.settings.recents, vec!["C:/folders/one".to_string()]);
            assert_eq!(
                this.settings.recent_items,
                vec!["C:/files/one.txt".to_string(), "C:/folders/one".to_string(),]
            );
            assert!(!this.is_recent_item(&file));
            this.record_recent(&PathBuf::from("C:/folders/two"));
            assert_eq!(
                this.recent_location_paths(8),
                vec![
                    "C:/folders/two".to_string(),
                    "C:/files/one.txt".to_string(),
                    "C:/folders/one".to_string(),
                ]
            );
            assert!(this.is_recent_file(&file));
            assert!(!this.is_recent_file(&folder));

            this.settings
                .set_recent_storage(config::RecentStorage::Never);
            let previous_folders = this.settings.recents.clone();
            let previous_items = this.settings.recent_items.clone();
            this.record_recent(&PathBuf::from("C:/folders/three"));
            this.record_recent_item(&PathBuf::from("C:/files/two.txt"));

            assert_eq!(this.settings.recents, previous_folders);
            assert_eq!(this.settings.recent_items, previous_items);
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn unc_server_completions_open_shares_and_navigate_back_to_the_server(cx: &mut TestAppContext) {
    let _config = isolated_config("unc-server-navigation");
    let server = Path::new(r"\\archlinux");
    let rows = ["homeshare", "hugeshare", "shared"]
        .into_iter()
        .map(|name| {
            let mut row = fs::network_share_entry(&format!(r"\\archlinux\{name}")).unwrap();
            row.view.name = name.into();
            row
        })
        .collect();
    let backend = fs::MockBackend::seeded(server, rows)
        .with_directory(Path::new(r"\\archlinux\homeshare"), Vec::new());
    let (window, view) = tab_test_window(cx, Box::new(backend));
    cx.update_window(window, |_, window, cx| {
        window.replace_root(cx, |window, cx| {
            gpui_kit::base::Root::new(view.clone(), window, cx)
        });
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.goto_state.query.set_text(r"\\archlinux\ho".into());
            assert_eq!(this.goto_completions(), vec![r"\\archlinux\homeshare"]);
            this.goto_state
                .query
                .set_text(r"\\archlinux\homeshare".into());
            assert_eq!(this.goto_completions(), vec![r"\\archlinux\homeshare"]);
            this.goto_state.query.set_text(r"\\archlinux\".into());
            assert_eq!(this.goto_completions().len(), 3);
            this.goto_state.query.set_text(r"\\archlinux".into());
            assert!(
                this.goto_completions().is_empty(),
                "Enter on a bare server must open that server"
            );

            this.panel_navigate(PanelId::from(0), r"\\archlinux\", cx);
            assert_eq!(this.panels[&PanelId::from(0)].current, r"\\archlinux");
            assert_eq!(
                this.panels[&PanelId::from(0)].current_path.as_deref(),
                Some(server)
            );
            assert_eq!(
                this.panels[&PanelId::from(0)].crumbs(),
                vec!["This PC", r"\\archlinux"]
            );
            assert_eq!(this.path_short_label(r"\\archlinux"), "archlinux");
            assert_eq!(this.panel_entries(PanelId::from(0)).len(), 3);
            this.set_panel_selection(PanelId::from(0), &[0], None);
            this.panel_open_selected(PanelId::from(0), cx);
            assert_eq!(
                this.panels[&PanelId::from(0)].current,
                r"\\archlinux\homeshare"
            );
            this.panel_go_parent(PanelId::from(0), cx);
            assert_eq!(this.panels[&PanelId::from(0)].current, r"\\archlinux");
            this.goto_reveal_path(PanelId::from(0), Path::new(r"\\archlinux\homeshare"), cx);
            assert_eq!(this.panels[&PanelId::from(0)].current, r"\\archlinux");
            assert_eq!(this.panel_selected_indices(PanelId::from(0)), vec![0]);
            assert!(this.panels[&PanelId::from(0)]
                .visited_crumbs()
                .iter()
                .any(|crumb| crumb.starts_with(r"\\archlinux\homeshare")));
            this.open_address_selector(PanelId::from(0), r"\\archlinux", window, cx);
            assert_eq!(this.goto_state.query.text(), r"\\archlinux\");
            for action in [
                "file.delete",
                "file.permanent-delete",
                "file.cut",
                "file.paste",
                "rename.open",
                "file.new-folder",
            ] {
                assert!(!crate::server_location_allows_action(action), "{action}");
            }
        });
        window.render_frame(cx);
        // The address editor opens with the cursor after the path, so
        // typing continues it.
        window.input("ho", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press("tab", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        let app = view.read(cx);
        assert_eq!(app.goto_state.query.text(), r"\\archlinux\homeshare\");
        assert!(
            !app.goto_state.selection_active,
            "Expanding a folder must leave its children unselected so Enter opens the typed folder"
        );
        assert!(
            app.goto_state
                .query
                .input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "Tab completion must keep the address field focused"
        );
    })
    .unwrap();
}
