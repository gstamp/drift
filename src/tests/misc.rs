use super::*;
use crate::panels::PanelId;

#[gpui_kit::test]
fn clicking_the_current_folder_segment_edits_the_address_in_place(cx: &mut TestAppContext) {
    let _config = isolated_config("current-crumb-edits");
    let dir = fixture_dir("current-crumb-edits");
    let child = dir.join("Current");
    std::fs::create_dir_all(&child).unwrap();
    let (window, view) = tab_test_window(cx, Box::new(fs::MockBackend::seeded(&dir, Vec::new())));
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| {
            this.panel_navigate_path(PanelId::from(0), &child, cx)
        });
        window.render_frame(cx);
        let current = view.read(cx).panels[&PanelId::from(0)].crumbs().len() - 1;
        window.click(format!("p0-crumb-{current}"), cx);
        let app = view.read(cx);
        assert!(
            app.overlays.is(Overlay::GoTo),
            "the current segment opens the address editor"
        );
        assert_eq!(app.goto_state.inline, Some(PanelId::from(0)));
        assert_eq!(
            app.panels[&PanelId::from(0)].current_path.as_deref(),
            Some(child.as_path())
        );
        // The cursor waits after the path so typing continues it.
        let value = app.goto_state.query.input.read(cx).value().to_string();
        assert!(value.ends_with(std::path::MAIN_SEPARATOR));
        assert_eq!(
            app.goto_state.query.input.read(cx).selected_range(),
            value.len()..value.len()
        );
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}
