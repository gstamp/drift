//! The results of a file operation that did not fully succeed: tallies, each
//! failed item with a plain reason and a way to find it, and what is left.
use super::*;
use crate::operation_recovery::Problem;

const SUCCESS: u32 = 0x2e9e5b;
/// Rows kept on screen; Copy report carries every line.
const SHOWN_LINES: usize = 200;

impl Drift {
    pub(super) fn operation_result_popup(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.overlays.is(Overlay::OperationDetails);
        let presence = motion::popup_motion("operation-result", open, window, cx);
        if !presence.should_render {
            return None;
        }
        let details = self.operations_hub.details.as_ref()?;
        let palette = self.palette;
        let summary = self
            .operations_hub
            .details_job
            .and_then(|id| self.operations_hub.jobs.job(id))
            .and_then(|job| job.result_summary());
        let (problems, lists) = details.sections();
        let failed = summary
            .as_ref()
            .map_or(!problems.is_empty(), |summary| summary.failed > 0);
        let tone: Hsla = if failed {
            danger().into()
        } else {
            warning().into()
        };
        let width = (f32::from(window.bounds().size.width) - 48.0).clamp(300.0, 560.0);
        let max_height = (f32::from(window.bounds().size.height) - 300.0).clamp(96.0, 380.0);
        let rem = self.settings.rem_size_px();

        let title = summary.as_ref().map_or_else(
            || match problems.len() {
                0 => "File operation results".to_string(),
                1 => "1 problem".to_string(),
                count => format!("{count} problems"),
            },
            |summary| summary.title.clone(),
        );
        let heading = div()
            .flex()
            .flex_row()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(36.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(tone.opacity(0.12))
                    .text_color(tone)
                    .child(Icon::new(IconName::TriangleAlert)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .id("operation-result-title")
                            .test_support()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_main(palette))
                            .child(title),
                    )
                    // The counts tell the story when there are any; otherwise
                    // the report's own summary does.
                    .when(summary.is_none(), |element| {
                        element.child(
                            div()
                                .text_xs()
                                .text_color(text_dim(palette))
                                .child(details.summary.clone()),
                        )
                    }),
            );

        let figures = summary.as_ref().map(|summary| {
            let mut figures = vec![
                (summary.done, "done", Hsla::from(rgb(SUCCESS))),
                (summary.failed, "failed", danger().into()),
            ];
            if summary.not_done > 0 {
                figures.push((summary.not_done, "not finished", warning().into()));
            }
            if summary.skipped > 0 {
                figures.push((summary.skipped, "skipped", text_dim(palette).into()));
            }
            div().flex().flex_row().gap_2().children(
                figures
                    .into_iter()
                    .enumerate()
                    .map(|(index, (count, label, color))| {
                        div()
                            .id(("operation-result-figure", index))
                            .test_support()
                            .flex_1()
                            .min_w(px(0.0))
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(bg_hover(palette))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if count == 0 {
                                        text_dim(palette).into()
                                    } else {
                                        color
                                    })
                                    .child(crate::fs::format_count(count as u64)),
                            )
                            .child(div().text_xs().text_color(text_dim(palette)).child(label))
                    })
                    .collect::<Vec<_>>(),
            )
        });

        // Problems first, then each titled list, all in one scrolling box.
        let mut rows = Vec::new();
        let mut estimated = rem * 0.6;
        for (index, problem) in problems.iter().take(SHOWN_LINES).enumerate() {
            estimated += rem * if problem.folder.is_some() { 4.0 } else { 2.8 };
            rows.push(self.problem_row(index, problem, window, cx));
        }
        let mut budget = SHOWN_LINES.saturating_sub(rows.len());
        for (title, entries) in &lists {
            if budget == 0 {
                break;
            }
            estimated += rem * 2.2;
            rows.push(
                div()
                    .pt_2()
                    .pb_1()
                    .px_2()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_dim(palette))
                    .child(title.clone())
                    .into_any_element(),
            );
            for entry in entries.iter().take(budget) {
                estimated += rem * 1.7;
                rows.push(
                    div()
                        .px_2()
                        .py_0p5()
                        .text_xs()
                        .text_color(text_dim(palette))
                        .truncate()
                        .child(entry.clone())
                        .into_any_element(),
                );
            }
            budget = budget.saturating_sub(entries.len());
        }
        let hidden = details.lines.len().saturating_sub(SHOWN_LINES);
        // The scroll wrapper needs a definite height; its contents cannot
        // give one through an overflow container.
        let list = (!rows.is_empty()).then(|| {
            div()
                .id("operation-result-lines")
                .test_support()
                .h(px(estimated.min(max_height)))
                .flex_shrink_0()
                .rounded_md()
                .border_1()
                .border_color(border_c(palette))
                .overflow_hidden()
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .py_1()
                        .children(rows)
                        .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                        .id("operation-result-scroll"),
                )
        });

        let key_hint = |key: &'static str, color: Hsla| {
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(color.opacity(0.4))
                .text_xs()
                .text_color(color.opacity(0.8))
                .child(key)
        };
        let copied = self.operations_hub.report_copied;
        let copy = motion::animated_hover(
            div().id("operation-copy-report").test_support(),
            "operation-copy-report",
            motion::transparent(),
            bg_hover(palette),
            window,
            cx,
        )
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .text_sm()
        .text_color(if copied {
            Hsla::from(rgb(SUCCESS))
        } else {
            text_main(palette).into()
        })
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(details) = &this.operations_hub.details {
                cx.write_to_clipboard(ClipboardItem::new_string(details.text()));
                this.operations_hub.report_copied = true;
                cx.notify();
            }
        }))
        .child(
            Icon::new(if copied {
                IconName::Check
            } else {
                IconName::Copy
            })
            .small(),
        )
        .child(if copied { "Copied" } else { "Copy report" });
        // Retries queue behind running work, so the button stays available.
        let retry = details.retry.is_some().then(|| {
            div()
                .id("operation-retry")
                .test_support()
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_sm()
                .border_1()
                .border_color(accent(palette).opacity(0.5))
                .text_color(accent(palette))
                .hover(|style| style.bg(accent(palette).opacity(0.08)))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.retry_file_operation(cx);
                    window.focus(&this.chrome.focus_handle, cx);
                }))
                .child(Icon::new(IconName::RefreshCw).small())
                .child("Retry remaining")
        });
        let close = div()
            .id("operation-result-close")
            .test_support()
            .px_3()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_sm()
            .bg(accent(palette))
            .text_color(rgb(0xffffff))
            .hover(|style| style.opacity(0.88))
            .on_click(cx.listener(|this, _, window, cx| this.close_operation_results(window, cx)))
            .child("Close")
            .child(key_hint("Esc", rgb(0xffffff).into()));

        let surface = overlay::popup_surface("operation-result")
            .test_support()
            .relative()
            .w(px(width))
            .min_w(px(0.0))
            .p_4()
            .rounded_lg()
            .bg(bg_main(palette))
            .border_1()
            .border_color(border_c(palette))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading)
            .when_some(figures, |element, figures| element.child(figures))
            .when_some(list, |element, list| element.child(list))
            .when(hidden > 0, |element| {
                element.child(div().text_xs().text_color(text_dim(palette)).child(format!(
                    "{} more lines. Copy report includes every result.",
                    crate::fs::format_count(hidden as u64)
                )))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(copy)
                    .child(div().flex_1())
                    .children(retry)
                    .child(close),
            )
            .opacity(presence.opacity)
            .top(px(presence.offset));

        // Only the live dialog takes input; during the exit fade the backdrop
        // is visual only, so it never swallows the next click.
        let backdrop = if open {
            overlay::dismiss_layer("operation-result-dismiss")
                .test_support()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_click(
                    cx.listener(|this, _, window, cx| this.close_operation_results(window, cx)),
                )
        } else {
            div()
                .id("operation-result-fading")
                .test_support()
                .absolute()
                .inset_0()
        };
        Some(
            backdrop
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).alpha(0.38 * presence.opacity))
                .child(surface)
                .into_any_element(),
        )
    }

    pub(super) fn close_operation_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay_if(Overlay::OperationDetails);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// One failed item: its name, a plain reason, where it is, and Show,
    /// which closes the dialog and selects it in the active panel.
    fn problem_row(
        &self,
        index: usize,
        problem: &Problem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let row_id = SharedString::from(format!("operation-result-problem-{index}"));
        let target = problem.path.clone();
        let text = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .when(!problem.name.is_empty(), |element| {
                element.child(
                    div()
                        .text_sm()
                        .text_color(text_main(palette))
                        .truncate()
                        .child(problem.name.clone()),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(danger())
                    .child(problem.reason.clone()),
            )
            .when_some(problem.folder.clone(), |element, folder| {
                element.child(
                    div()
                        .text_xs()
                        .text_color(text_dim(palette))
                        .truncate()
                        .child(folder),
                )
            });
        motion::animated_hover(
            div().id(row_id.clone()).test_support(),
            row_id,
            motion::transparent(),
            bg_hover(palette),
            window,
            cx,
        )
        .mx_1()
        .px_2()
        .py_1()
        .rounded_md()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_shrink_0()
                .text_color(danger())
                .child(Icon::new(IconName::File).small()),
        )
        .child(text)
        .when_some(target, |element, target| {
            element.child(
                div()
                    .id(SharedString::from(format!("operation-result-show-{index}")))
                    .test_support()
                    .flex_shrink_0()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(accent(palette))
                    .hover(|style| style.bg(accent(palette).opacity(0.1)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_operation_results(window, cx);
                        let active = this.active;
                        this.goto_reveal_path(active, &target, cx);
                    }))
                    .child("Show"),
            )
        })
        .into_any_element()
    }
}
