//! Drawing Drift Setup: one dialog with a checkbox per item Drift can add for
//! the user. The state and the work are in `setup_controller.rs`.
use super::*;
use crate::setup::SetupChoices;

impl Drift {
    pub(super) fn setup_dialog_el(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.overlays.is(Overlay::Setup);
        let presence = motion::popup_motion("setup-dialog", open, window, cx);
        if !presence.should_render {
            return None;
        }
        let draft = self.chrome.setup.clone()?;
        let palette = self.palette;
        let running = self.chrome.setup_running;
        let choices = draft.choices;
        let changes = setup_change_summary(choices.plan_from(draft.initial));
        let can_apply = !running && choices != draft.initial;

        let desktop_detail = setup_shortcut_detail("Desktop");
        let start_detail = setup_shortcut_detail("Start Menu");

        let body = div()
            .px_4()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(section_label("Shortcuts", palette))
                    .child(setup_row(
                        "setup-desktop",
                        "Desktop shortcut",
                        desktop_detail,
                        choices.desktop,
                        |choices| choices.desktop = !choices.desktop,
                        running,
                        palette,
                        cx,
                    ))
                    .child(setup_row(
                        "setup-start-menu",
                        "Start menu shortcut",
                        start_detail,
                        choices.start_menu,
                        |choices| choices.start_menu = !choices.start_menu,
                        running,
                        palette,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(section_label("Integration", palette))
                    .child(setup_row(
                        "setup-win-e",
                        "Use Drift for Win+E and File Explorer",
                        "Makes Win+E and the File Explorer button open Drift".into(),
                        choices.win_e,
                        |choices| choices.win_e = !choices.win_e,
                        running,
                        palette,
                        cx,
                    ))
                    .child(setup_row(
                        "setup-open-folders",
                        "Open folders in Drift",
                        "Opens folders in Drift when opened from File Explorer".into(),
                        choices.open_folders,
                        |choices| choices.open_folders = !choices.open_folders,
                        running,
                        palette,
                        cx,
                    ))
                    .child(setup_row(
                        "setup-context-menu",
                        "Add 'Open in Drift' to folder menus",
                        "Adds Open in Drift to folder right-click menus".into(),
                        choices.context_menu,
                        |choices| choices.context_menu = !choices.context_menu,
                        running,
                        palette,
                        cx,
                    ))
                    .child(setup_row(
                        "setup-path",
                        "Add Drift to PATH",
                        "Lets you run drift from any terminal".into(),
                        choices.add_to_path,
                        |choices| choices.add_to_path = !choices.add_to_path,
                        running,
                        palette,
                        cx,
                    )),
            )
            .when_some(draft.error.clone(), |element, error| {
                element.child(
                    div()
                        .id("setup-error")
                        .text_sm()
                        .text_color(danger())
                        .child(error),
                )
            });

        let apply_label = if running { "Applying…" } else { "Apply" };
        let footer = modal_dialog::footer(palette)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_xs()
                    .text_color(text_dim(palette))
                    .truncate()
                    .child(changes),
            )
            .child(
                modal_dialog::button(
                    "setup-cancel",
                    "Cancel",
                    false,
                    !running,
                    |this, window, cx| this.cancel_setup(window, cx),
                    cx,
                    palette,
                )
                .test_support(),
            )
            .child(
                modal_dialog::button(
                    "setup-apply",
                    apply_label,
                    true,
                    can_apply,
                    |this, _, cx| this.submit_setup(cx),
                    cx,
                    palette,
                )
                .test_support(),
            );

        let card = modal_dialog::card("setup-dialog-card", 460.0, cx, palette)
            .test_support()
            .relative()
            .child(modal_dialog::header(
                "Drift Setup",
                Some("Choose what Drift adds for your Windows user account."),
                palette,
            ))
            .child(body)
            .child(footer)
            .opacity(presence.opacity)
            .top(px(presence.offset));

        // Only the live dialog takes input. While it fades out, the backdrop is
        // visual only, so it never swallows the next click.
        let backdrop = if open {
            modal_dialog::backdrop(
                "setup-dialog-backdrop",
                |this, window, cx| this.cancel_setup(window, cx),
                cx,
            )
            .test_support()
        } else {
            div()
                .id("setup-dialog-fading")
                .test_support()
                .absolute()
                .inset_0()
        };
        Some(
            backdrop
                .bg(rgb(0x000000).alpha(0.16 * presence.opacity))
                .child(card)
                .into_any_element(),
        )
    }
}

fn section_label(text: &'static str, palette: config::Resolved) -> Div {
    div()
        .px_3()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(text_dim(palette))
        .child(text)
}

/// Where a shortcut will live, or a note when Drift Setup cannot run here.
fn setup_shortcut_detail(place: &str) -> String {
    crate::setup::shortcut_path(place).map_or_else(
        || "Available on Windows only".to_string(),
        |path| path.display().to_string(),
    )
}

/// One checkbox row. The whole row is the target, and a click flips the item.
#[allow(clippy::too_many_arguments)]
fn setup_row(
    id: &'static str,
    title: &'static str,
    detail: String,
    checked: bool,
    toggle: fn(&mut SetupChoices),
    disabled: bool,
    palette: config::Resolved,
    cx: &mut Context<Drift>,
) -> AnyElement {
    let row = div()
        .id(id)
        .test_support()
        .flex()
        .flex_row()
        .items_start()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_md()
        .child(
            div()
                .mt(px(2.0))
                .child(crate::render::option_checkbox_el(checked, palette)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_sm().text_color(text_main(palette)).child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(text_dim(palette))
                        .truncate()
                        .child(detail),
                ),
        );
    if disabled {
        return row.opacity(0.6).into_any_element();
    }
    row.cursor_pointer()
        .hover(move |style| style.bg(bg_hover(palette)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.edit_setup_choices(toggle, cx);
        }))
        .into_any_element()
}

/// The pending change in words, for the footer. "No changes" when the dialog
/// matches what is installed.
fn setup_change_summary(plan: crate::setup::SetupPlan) -> String {
    let mut parts = Vec::new();
    let mut describe = |label: &str, change: Option<bool>| {
        if let Some(enabled) = change {
            parts.push(format!(
                "{} {label}",
                if enabled { "Add" } else { "Remove" }
            ));
        }
    };
    describe("desktop shortcut", plan.desktop);
    describe("Start menu shortcut", plan.start_menu);
    describe("Win+E and File Explorer integration", plan.win_e);
    describe("Open folders in Drift", plan.open_folders);
    describe("Open in Drift folder menus", plan.context_menu);
    describe("PATH entry", plan.add_to_path);
    if parts.is_empty() {
        "No changes".to_string()
    } else {
        parts.join(" · ")
    }
}
