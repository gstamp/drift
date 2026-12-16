//! Progress for background file operations: a card in the panel where the
//! work lands, a floating pill once it runs longer than two seconds, the
//! Operations list behind the pill, and the Windows taskbar button.
use super::*;
use crate::operation_jobs::{self, Job, JobState, Outcome, PillState};
use std::time::{Duration, Instant};

const SUCCESS: u32 = 0x2e9e5b;
const CARD_WIDTH: f32 = 320.0;
const LIST_WIDTH: f32 = 380.0;
/// Clears the panel status bar, whose height varies with filter focus.
const ABOVE_STATUS_BAR: f32 = 44.0;

impl Drift {
    /// The status-bar line for `id`: `None` hides it, `Some(None)` is the
    /// indeterminate slide, and `Some(Some(f))` fills to `f`.
    pub(super) fn panel_operation_progress(&self, id: PanelId) -> Option<Option<f32>> {
        if !self.operations_hub.pending {
            return None;
        }
        match self.operations_hub.jobs.running() {
            Some(job) if job.spec.panel.is_some_and(|panel| panel != id) => None,
            Some(job) => Some(job.progress.fraction()),
            None => Some(None),
        }
    }

    pub(crate) fn open_operation_list(&mut self) {
        self.close_other_overlays();
        self.open_overlay(Overlay::OperationList);
        self.operations_hub.jobs.acknowledge_all();
    }

    pub(super) fn close_operation_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay_if(Overlay::OperationList);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    /// The cards for jobs landing in panel `id`, stacked above its status bar.
    pub(super) fn operation_cards(
        &self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.operations_hub.jobs.jobs.is_empty() {
            return None;
        }
        let now = self.clock.now();
        let mut cards = Vec::new();
        // Cards hidden a moment ago keep rendering so they fade out.
        for job in
            self.operations_hub.jobs.jobs.iter().filter(|job| {
                job.spec.panel == Some(id) && operation_jobs::card_on_screen(job, now)
            })
        {
            let card_id = SharedString::from(format!("operation-card-{}", job.id));
            let presence = motion::popup_motion(
                card_id.clone(),
                operation_jobs::card_visible(job, now),
                window,
                cx,
            );
            if !presence.should_render {
                continue;
            }
            cards.push(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .relative()
                    .top(px(presence.offset))
                    .opacity(presence.opacity)
                    .child(
                        overlay::popup_surface(card_id)
                            .test_support()
                            .w(px(CARD_WIDTH))
                            .max_w(relative(0.92))
                            .p_3()
                            .rounded_lg()
                            .bg(bg_main(self.palette))
                            .border_1()
                            .border_color(border_c(self.palette))
                            .shadow_lg()
                            .child(self.job_body(job, true, now, window, cx)),
                    )
                    .into_any_element(),
            );
        }
        (!cards.is_empty()).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(ABOVE_STATUS_BAR))
                .flex()
                .flex_col()
                .gap_2()
                .children(cards)
                .into_any_element()
        })
    }

    pub(super) fn operation_pill(
        &self,
        state: &PillState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let visible = *state != PillState::Hidden || self.overlays.is(Overlay::OperationList);
        let presence = motion::popup_motion("operation-pill", visible, window, cx);
        if !presence.should_render {
            return None;
        }
        let (label, border, fraction, color) = match state {
            PillState::Running {
                title,
                active,
                fraction,
                cancelling,
            } => {
                let percent = fraction
                    .map(|f| format!(" · {}%", (f * 100.0) as u32))
                    .unwrap_or_default();
                let label = match (cancelling, title) {
                    (true, _) => "Canceling…".to_string(),
                    (false, Some(title)) => format!("{title}{percent}"),
                    (false, None) => format!("{active} operations{percent}"),
                };
                (
                    label,
                    accent(self.palette),
                    *fraction,
                    text_main(self.palette),
                )
            }
            PillState::Waiting(count) => (
                if *count == 1 {
                    "An operation needs your answer".to_string()
                } else {
                    format!("{count} operations need your answer")
                },
                warning(),
                None,
                text_main(self.palette),
            ),
            PillState::Problems(count) => (
                format!(
                    "⚠ {count} operation{} had problems",
                    if *count == 1 { "" } else { "s" }
                ),
                danger(),
                None,
                danger(),
            ),
            PillState::Done(message) => (
                format!("✓ {message}"),
                rgb(SUCCESS),
                None,
                text_main(self.palette),
            ),
            PillState::Cancelled(message) => (
                message.clone(),
                border_c(self.palette),
                None,
                text_main(self.palette),
            ),
            PillState::Hidden => (
                "Operations".to_string(),
                border_c(self.palette),
                None,
                text_dim(self.palette),
            ),
        };
        // The fade sits on a wrapper so the pill itself stays hit-testable.
        let pill = div()
            .id("operation-pill")
            .test_support()
            .relative()
            .occlude()
            .h(px(30.0))
            .max_w(px(360.0))
            .px_3()
            .flex()
            .items_center()
            .rounded_full()
            .overflow_hidden()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border)
            .shadow_lg()
            .cursor_pointer()
            .text_xs()
            .text_color(color)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                if this.overlays.is(Overlay::OperationList) {
                    this.close_operation_list(window, cx);
                } else {
                    this.open_operation_list();
                    cx.notify();
                }
            }))
            .when_some(fraction, |element, fraction| {
                element.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(relative(fraction.clamp(0.0, 1.0)))
                        .bg(accent(self.palette).alpha(0.16)),
                )
            })
            .child(div().relative().truncate().child(label));
        Some(
            div()
                .absolute()
                .right(px(14.0))
                .bottom(px(ABOVE_STATUS_BAR - presence.offset))
                .opacity(presence.opacity)
                .child(pill)
                .into_any_element(),
        )
    }

    pub(super) fn operation_list(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let presence = motion::popup_motion(
            "operation-list",
            self.overlays.is(Overlay::OperationList),
            window,
            cx,
        );
        if !presence.should_render {
            return None;
        }
        let now = self.clock.now();
        let jobs = &self.operations_hub.jobs.jobs;
        let has_finished = jobs
            .iter()
            .any(|job| matches!(job.state, JobState::Finished(_)));
        let rows: Vec<AnyElement> = jobs
            .iter()
            .rev()
            .enumerate()
            .map(|(index, job)| {
                div()
                    .id(SharedString::from(format!("operation-row-{}", job.id)))
                    .test_support()
                    .px_3()
                    .py_2()
                    .when(index > 0, |row| {
                        row.border_t_1().border_color(border_c(self.palette))
                    })
                    .child(self.job_body(job, false, now, window, cx))
                    .into_any_element()
            })
            .collect();
        let window_height = f32::from(window.bounds().size.height);
        let list_height = (rows.len().max(1) as f32 * 92.0)
            .min(360.0)
            .min((window_height - 200.0).max(120.0));
        let body = if rows.is_empty() {
            div()
                .px_3()
                .py_4()
                .text_sm()
                .text_color(text_dim(self.palette))
                .child("No recent file operations.")
                .into_any_element()
        } else {
            div()
                .id("operation-list-rows")
                .h(px(list_height))
                .flex_shrink_0()
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .children(rows)
                        .drift_overflow_y_scrollbar(self.settings.reverse_scroll_direction)
                        .id("operation-list-scroll"),
                )
                .into_any_element()
        };
        let surface = overlay::popup_surface("operation-list")
            .test_support()
            .w(px(LIST_WIDTH))
            .rounded_lg()
            .bg(bg_main(self.palette))
            .border_1()
            .border_color(border_c(self.palette))
            .shadow_lg()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(border_c(self.palette))
                    .child(
                        div()
                            .text_sm()
                            .text_color(text_main(self.palette))
                            .child("Operations"),
                    )
                    .when(has_finished, |header| {
                        header.child(
                            hover_button(
                                "operation-clear-finished".into(),
                                window,
                                cx,
                                self.palette,
                            )
                            .text_color(accent(self.palette))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.operations_hub.jobs.clear_finished();
                                cx.notify();
                            }))
                            .child("Clear finished"),
                        )
                    }),
            )
            .child(body);
        // The fade sits on a wrapper so the list itself stays hit-testable.
        let surface = div()
            .absolute()
            .right(px(14.0))
            .bottom(px(ABOVE_STATUS_BAR + 38.0 - presence.offset))
            .opacity(presence.opacity)
            .child(surface);
        // Clicking anywhere else closes the list. Only the live list catches
        // clicks; while it fades out, input reaches the app underneath.
        Some(if self.overlays.is(Overlay::OperationList) {
            overlay::dismiss_layer("operation-list-dismiss")
                .on_click(cx.listener(|this, _, window, cx| this.close_operation_list(window, cx)))
                .child(surface)
                .into_any_element()
        } else {
            div().absolute().inset_0().child(surface).into_any_element()
        })
    }

    /// Mirror progress on the taskbar button, and flash it when a long job
    /// finishes while Drift is not the foreground window. Runs from the
    /// backend poll, so it keeps working while Drift is minimized.
    pub(crate) fn sync_operation_taskbar(&mut self, now: Instant) {
        let pill = self.operations_hub.jobs.pill(now);
        let state =
            operation_jobs::taskbar_state(&pill, self.operations_hub.jobs.running().is_some());
        self.chrome.taskbar.sync(self.chrome.window_handle, state);
        if let Some(id) = self.operations_hub.jobs.take_unannounced_finish() {
            let long = self
                .operations_hub
                .jobs
                .job(id)
                .is_some_and(|job| job.reached_pill(now));
            if long && !crate::taskbar_progress::is_foreground(self.chrome.window_handle) {
                crate::taskbar_progress::flash_until_focused(self.chrome.window_handle);
            }
        }
    }

    /// Shared content of a job's card and its row in the Operations list.
    fn job_body(
        &self,
        job: &Job,
        in_card: bool,
        now: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = job.id;
        let prefix = if in_card {
            "operation-card"
        } else {
            "operation"
        };
        let element_id = |key: &str| SharedString::from(format!("{prefix}-{key}-{id}"));

        if let Some(prompt) = job
            .prompt
            .as_ref()
            .filter(|_| job.state == JobState::NeedsAnswer)
        {
            return self.conflict_body(job, prompt, &element_id, window, cx);
        }
        let headline = match job.state {
            JobState::Finished(Outcome::Succeeded)
                if operation_jobs::Operations::has_report(job) =>
            {
                format!("✓ {}", job.headline())
            }
            _ if job.cancelling() => "Canceling…".to_string(),
            _ => job.headline(),
        };
        let headline_color = if job.state == JobState::Finished(Outcome::Failed) {
            danger()
        } else {
            text_main(self.palette)
        };
        let detail = match job.state {
            JobState::Queued if job.spec.detail.is_empty() => {
                "Waiting for the current operation".to_string()
            }
            JobState::Queued => format!("{} · waiting for the current operation", job.spec.detail),
            JobState::Running if job.cancelling() => {
                "Finishing the current item safely".to_string()
            }
            JobState::Finished(_) if job.reached_pill(now) => format!(
                "{} · took {}",
                job.spec.title,
                operation_jobs::format_duration(job.ran_for(now))
            ),
            JobState::Finished(_) => job.spec.title.clone(),
            JobState::Running | JobState::NeedsAnswer => job.spec.detail.clone(),
        };
        let cancellable = match job.state {
            JobState::Queued | JobState::NeedsAnswer => true,
            JobState::Running => job.progress.cancellable() && !job.cancelling(),
            JobState::Finished(_) => false,
        };

        let header = div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(
                        // The card wraps to two lines so results stay readable; the
                        // list rows stay single-line to keep their height fixed.
                        div()
                            .text_sm()
                            .text_color(headline_color)
                            .child(headline)
                            .when(in_card, |el| crate::inline_rename::grid_name_clamp(el, 2))
                            .when(!in_card, |el| el.truncate()),
                    )
                    .when(!detail.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(text_dim(self.palette))
                                .child(detail)
                                .when(in_card, |el| crate::inline_rename::grid_name_clamp(el, 2))
                                .when(!in_card, |el| el.truncate()),
                        )
                    }),
            )
            .when(cancellable, |header| {
                header.child(
                    hover_button(element_id("cancel"), window, cx, self.palette)
                        .flex_shrink_0()
                        .size(px(22.0))
                        .p_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(text_dim(self.palette))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_job(id);
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Close).small()),
                )
            });

        let mut body = div().flex().flex_col().gap_1().child(header);
        // The first failure says what went wrong; the full list stays behind
        // "View results". Only the card shows it: a taller list row pushes
        // the Retry button out of the Operations list's visible area.
        if in_card && job.state == JobState::Finished(Outcome::Failed) {
            if let Some(reason) = job
                .details
                .as_ref()
                .and_then(|details| details.lines.first())
            {
                body = body.child(crate::inline_rename::grid_name_clamp(
                    div()
                        .id(element_id("reason"))
                        .text_xs()
                        .text_color(danger())
                        .child(reason.clone()),
                    2,
                ));
            }
        }
        if matches!(job.state, JobState::Running | JobState::Queued) {
            let fraction = job.progress.fraction();
            let stats = fraction
                .filter(|_| job.state == JobState::Running)
                .map(|fraction| {
                    let percent = format!("{}%", (fraction * 100.0) as u32);
                    match job.remaining(now) {
                        Some(left) => {
                            format!("{percent} · {}", operation_jobs::format_remaining(left))
                        }
                        None => percent,
                    }
                });
            body = body
                .child(progress_track(
                    element_id("bar"),
                    if job.state == JobState::Queued {
                        Some(0.0)
                    } else {
                        fraction
                    },
                    self.palette,
                ))
                .when_some(stats, |body, stats| {
                    body.child(
                        div()
                            .id(element_id("stats"))
                            .test_support()
                            .text_xs()
                            .text_color(text_dim(self.palette))
                            .child(stats),
                    )
                });
        }

        let can_retry = job
            .details
            .as_ref()
            .and_then(|details| details.retry.as_ref())
            .is_some_and(|retry| !retry.paths.is_empty());
        let problem = matches!(
            job.state,
            JobState::Finished(Outcome::Failed | Outcome::Cancelled)
        );
        // Undo applies only while this job's entry is still the newest one,
        // and history stays untouched while other work runs.
        let can_undo = !self.operations_hub.pending
            && job.history_id.is_some()
            && job.history_id == self.operations_hub.history.newest_undo_id();
        let mut actions = Vec::new();
        if problem && can_retry {
            actions.push(
                hover_button(element_id("retry"), window, cx, self.palette)
                    .text_color(accent(self.palette))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry_job(id);
                        cx.notify();
                    }))
                    .child("Retry remaining")
                    .into_any_element(),
            );
        }
        if can_undo {
            actions.push(
                hover_button(element_id("undo"), window, cx, self.palette)
                    .text_color(if problem {
                        text_main(self.palette)
                    } else {
                        accent(self.palette)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue_file_history(file_history::HistoryDirection::Undo);
                        cx.notify();
                    }))
                    .child("Undo")
                    .into_any_element(),
            );
        }
        if job.state == JobState::Finished(Outcome::Failed) && job.details.is_some() {
            actions.push(
                hover_button(element_id("results"), window, cx, self.palette)
                    .text_color(text_main(self.palette))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_job_results(id);
                        window.focus(&this.chrome.focus_handle, cx);
                        cx.notify();
                    }))
                    .child("View results")
                    .into_any_element(),
            );
        }
        if !actions.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_1()
                    .ml(px(-8.0))
                    .children(actions),
            );
        }
        body.into_any_element()
    }
}

impl Drift {
    /// A paused Move's question: which names clash, Replace / Skip / Keep
    /// both, and "Do this for all N" when more than one clash is left.
    fn conflict_body(
        &self,
        job: &Job,
        prompt: &operation_jobs::ConflictPrompt,
        element_id: &dyn Fn(&str) -> SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = job.id;
        let remaining = prompt.remaining();
        let clashes = &prompt.question.clashes[prompt.current..];
        let all = prompt.apply_to_all && remaining > 1;
        let asked = if all { clashes } else { &clashes[..1] };
        let headline = crate::file_operations::clash_message(asked, &prompt.question.destination);
        let mut detail = job.spec.title.clone();
        if !all && prompt.question.clashes.len() > 1 {
            detail = format!(
                "{} of {} · {detail}",
                prompt.current + 1,
                prompt.question.clashes.len()
            );
        }
        if asked.iter().any(|clash| clash.existing_is_folder) {
            detail.push_str(" · Replace merges folders");
        }

        let header = div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(element_id("question"))
                            .test_support()
                            .text_sm()
                            .text_color(text_main(self.palette))
                            .truncate()
                            .child(headline),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_dim(self.palette))
                            .truncate()
                            .child(detail),
                    ),
            )
            .child(
                hover_button(element_id("cancel"), window, cx, self.palette)
                    .flex_shrink_0()
                    .size(px(22.0))
                    .p_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(text_dim(self.palette))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_job(id);
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::Close).small()),
            );

        let choices: Vec<AnyElement> = [
            ("replace", "Replace", fs::ConflictChoice::Replace),
            ("skip", "Skip", fs::ConflictChoice::Skip),
            ("keep-both", "Keep both", fs::ConflictChoice::KeepBoth),
        ]
        .into_iter()
        .map(|(key, label, value)| {
            hover_button(element_id(key), window, cx, self.palette)
                .border_1()
                .border_color(border_c(self.palette))
                .text_color(text_main(self.palette))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.answer_conflict(id, value);
                    cx.notify();
                }))
                .child(label)
                .into_any_element()
        })
        .collect();

        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .child(div().flex().flex_row().gap_1().children(choices));
        if remaining > 1 {
            let checked = prompt.apply_to_all;
            body = body.child(
                div()
                    .id(element_id("apply-all"))
                    .test_support()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.operations_hub.jobs.set_apply_to_all(id, !checked);
                        cx.notify();
                    }))
                    .child(option_checkbox_el(checked, self.palette))
                    .child(format!("Do this for all {remaining}")),
            );
        }
        body.into_any_element()
    }
}

/// A small text button with the app's hover fade.
fn hover_button(
    id: SharedString,
    window: &mut Window,
    cx: &mut App,
    palette: config::Resolved,
) -> impl Styled + StatefulInteractiveElement + ParentElement + IntoElement {
    motion::animated_hover(
        div().id(id.clone()).test_support(),
        id,
        motion::transparent(),
        bg_hover(palette),
        window,
        cx,
    )
    .px_2()
    .py_1()
    .rounded_md()
    .text_xs()
    .cursor_pointer()
}

/// A thin track; `None` slides to show work whose size is unknown.
fn progress_track(
    id: SharedString,
    fraction: Option<f32>,
    palette: config::Resolved,
) -> AnyElement {
    let track = div()
        .id(id.clone())
        .test_support()
        .relative()
        .h(px(4.0))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(bg_hover(palette));
    match fraction {
        Some(fraction) => track
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(relative(fraction.clamp(0.0, 1.0)))
                    .rounded_full()
                    .bg(accent(palette)),
            )
            .into_any_element(),
        None => track
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(relative(0.3))
                    .rounded_full()
                    .bg(accent(palette))
                    .with_animation(
                        SharedString::from(format!("{id}-slide")),
                        gpui_kit::Animation::new(Duration::from_millis(900))
                            .repeat()
                            .with_max_fps(24.0),
                        |bar, progress| bar.left(relative(progress * 0.7)),
                    ),
            )
            .into_any_element(),
    }
}
