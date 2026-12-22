use super::*;
use crate::fs::validate_file_name;
use crate::rename_commands::perform_name_edit;

impl Drift {
    pub(super) fn start_name_prompt(
        &mut self,
        prompt: NamePrompt,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rename.pending {
            self.chrome.status_message = Some("Wait for the current name change to finish".into());
            cx.notify();
            return;
        }
        self.close_overlays();
        self.rename.name.set_text(value.clone());
        self.rename.error = None;
        self.set_name_prompt(Some(prompt));
        // Select the suggested name, as Explorer does, so typing replaces it.
        self.rename.name.input.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.select_all(window, cx);
        });
        let handle = self.rename.name.input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(super) fn start_sequential_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_inline_rename(window, cx);
    }

    pub(super) fn move_rename_prompt(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(NamePrompt::Rename { paths, index }) = self.rename.prompt.clone() else {
            self.chrome.status_message = Some(
                "Start Rename Selected Items before moving through the rename selection".into(),
            );
            cx.notify();
            return;
        };
        let next =
            (index as isize + delta).clamp(0, paths.len().saturating_sub(1) as isize) as usize;
        self.open_rename_index(paths, next, window, cx);
    }

    pub(super) fn open_rename_index(
        &mut self,
        paths: Vec<PathBuf>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.get(index) else { return };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.start_name_prompt(NamePrompt::Rename { paths, index }, name, window, cx);
    }

    pub(super) fn submit_name_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operations_hub.pending {
            self.rename.error = Some("Wait for the current file operation to finish.".into());
            cx.notify();
            return;
        }
        let Some(prompt) = self.rename.prompt.take() else {
            return;
        };
        // File-system names must preserve the exact text the user entered
        // (including edge spaces).
        let name = self.rename.name.text();
        if let Err(reason) = validate_file_name(name) {
            self.rename.error = Some(reason.to_string());
            self.chrome.status_message = Some(reason.to_string());
            self.set_name_prompt(Some(prompt));
            cx.notify();
            return;
        }
        let name = name.to_string();
        if matches!(
            prompt,
            NamePrompt::PortableRename(_)
                | NamePrompt::PortableRenameSequence { .. }
                | NamePrompt::PortableNewFolder(_)
                | NamePrompt::PortableNewFile(_)
        ) {
            self.submit_portable_name_prompt(prompt, name, window, cx);
            return;
        }
        self.set_name_prompt(Some(prompt.clone()));
        self.rename.pending = true;
        self.begin_file_operation();
        self.rename.error = None;
        self.chrome.status_message = Some("Updating item…".into());
        cx.spawn_in(window, async move |this, cx| {
            let worker_prompt = prompt.clone();
            let worker_name = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move { perform_name_edit(&worker_prompt, &worker_name) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rename.pending = false;
                let prompt_visible = this.overlays.is(Overlay::NamePrompt);
                match result {
                    Ok(edit) => {
                        let mutation_impact = if let Some(from) = edit.renamed_from.as_ref() {
                            crate::operation_impact::MutationImpact::from_changed_paths(
                                [from.clone(), edit.path.clone()],
                                [(from.clone(), edit.path.clone())],
                            )
                        } else {
                            let impact =
                                crate::operation_impact::MutationImpact::from_changed_paths(
                                    [edit.path.clone()],
                                    [],
                                );
                            if matches!(&prompt, NamePrompt::NewFolder(_)) {
                                impact.with_subtree_root(edit.path.clone())
                            } else {
                                impact
                            }
                        };
                        let history_items = if let Some(from) = edit.renamed_from.as_ref() {
                            file_history::rename_history_items(&[(from.clone(), edit.path.clone())])
                        } else {
                            vec![file_history::FileHistoryItem::Recycle {
                                path: edit.path.clone(),
                                recycle_id: None,
                                forward_to_bin: false,
                            }]
                        };
                        let history_label = if edit.renamed_from.is_some() {
                            "Rename"
                        } else if matches!(&prompt, NamePrompt::NewFolder(_)) {
                            "Create folder"
                        } else {
                            "Create file"
                        };
                        if let Some(entry) =
                            file_history::FileHistoryEntry::new(history_label, history_items, true)
                        {
                            this.operations_hub.history.record(entry);
                        }
                        this.select_created_path(&edit.path);
                        this.chrome.status_message = Some(format!(
                            "{} {name}",
                            if edit.renamed_from.is_some() {
                                "Renamed to"
                            } else {
                                "Created"
                            }
                        ));
                        this.set_name_prompt(None);
                        this.rename.name.reset_text();
                        this.refresh_after_operation(mutation_impact);
                        if prompt_visible {
                            window.focus(&this.chrome.focus_handle, cx);
                            if let NamePrompt::Rename { paths, index } = prompt {
                                if index + 1 < paths.len() {
                                    this.open_rename_index(paths, index + 1, window, cx);
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if prompt_visible {
                            this.rename.error = Some(error.message().to_string());
                        }
                        this.chrome.status_message = Some(format!("Operation failed: {error}"));
                    }
                }
                // Queued work starts only after this rename's own follow-up.
                this.end_file_operation();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn rename_commit(&mut self, cx: &mut Context<Self>) {
        if self.operations_hub.pending {
            self.chrome.status_message =
                Some("Wait for the current file operation to finish".into());
            cx.notify();
            return;
        }
        let active = self.active;
        if self.panel_portable_location(active).is_some() {
            self.commit_portable_batch_rename(cx);
            return;
        }
        let rows = self.panel_visible(active);
        let sel: Vec<FileEntry> = rows
            .into_iter()
            .filter(|(_, entry)| {
                self.panels
                    .get(&active)
                    .is_some_and(|p| p.is_entry_selected(entry))
            })
            .map(|(_, f)| f)
            .collect();
        let dir = match self
            .panels
            .get(&active)
            .and_then(|p| p.current_path.clone())
        {
            Some(d) => d,
            None => return,
        };
        let rule = crate::rename::RenameRule {
            find: self.rename.find.text().to_string(),
            replace_with: self.rename.replace.text().to_string(),
            add_date: self.rename.use_date,
            add_id: self.rename.use_id,
        };
        let plan = crate::rename::RenamePlan::build(&sel, &dir, &rule);
        if !plan.conflicts.is_empty() || plan.missing_dates > 0 {
            let mut reasons = Vec::new();
            if !plan.conflicts.is_empty() {
                reasons.push(format!(
                    "{} invalid or conflicting name(s)",
                    plan.conflicts.len()
                ));
            }
            if plan.missing_dates > 0 {
                reasons.push(format!(
                    "{} item(s) have no modified date",
                    plan.missing_dates
                ));
            }
            self.chrome.status_message = Some(format!(
                "Rename blocked: {}. Adjust the pattern and preview again.",
                reasons.join(", ")
            ));
            cx.notify();
            return;
        }
        if plan.ops.is_empty() {
            self.chrome.status_message = Some("No names would change".into());
            cx.notify();
            return;
        }
        self.close_overlay_if(Overlay::Rename);
        self.begin_file_operation();
        self.chrome.status_message = Some(format!("Renaming {} items…", plan.ops.len()));
        let context = BatchRenameContext {
            panel: active,
            tab: self.panels[&active]
                .tabs
                .id(self.panels[&active].active_tab),
            directory: dir,
            operations: plan.ops.clone(),
            unchanged: plan.unchanged,
            select_completed: true,
        };
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { plan.commit_detailed() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.complete_batch_rename(context, report, cx)
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn complete_batch_rename(
        &mut self,
        context: BatchRenameContext,
        report: crate::rename::RenameCommitReport,
        cx: &mut Context<Self>,
    ) {
        let BatchRenameContext {
            panel: active,
            tab: origin_tab,
            directory: dir,
            operations,
            unchanged,
            select_completed,
        } = context;
        self.end_file_operation();
        let completed_renames = operations
            .iter()
            .filter(|(_, to)| report.completed_paths.contains(to))
            .cloned()
            .collect::<Vec<_>>();
        let mutation_impact = if report.completed == completed_renames.len()
            && report.completed == report.completed_paths.len()
        {
            crate::operation_impact::MutationImpact::from_changed_paths(
                completed_renames
                    .iter()
                    .flat_map(|(from, to)| [from.clone(), to.clone()]),
                completed_renames.clone(),
            )
        } else if report.completed == 0 && report.completed_paths.is_empty() {
            crate::operation_impact::MutationImpact::NoChange
        } else {
            crate::operation_impact::MutationImpact::Unknown
        };
        if let Some(entry) = file_history::FileHistoryEntry::new(
            "Batch rename",
            file_history::rename_history_items(&completed_renames),
            true,
        ) {
            self.operations_hub.history.record(entry);
        }
        let unchanged_suffix = if unchanged > 0 {
            format!(", {unchanged} unchanged")
        } else {
            String::new()
        };
        let failed = report.failures.len();
        self.chrome.status_message = Some(if failed == 0 {
            format!("Renamed {} item(s){unchanged_suffix}", report.completed)
        } else {
            let first_failure = report
                .failures
                .first()
                .map(|failure| format!(" ({failure})"))
                .unwrap_or_default();
            if report.completed == 0 {
                format!(
                    "Rename failed for {failed} item(s); restored {} item(s){first_failure}{unchanged_suffix}",
                    report.rolled_back
                )
            } else {
                format!(
                    "Renamed {} item(s), {failed} item(s) failed; restored {} item(s){first_failure}{unchanged_suffix}",
                    report.completed,
                    report.rolled_back
                )
            }
        });
        self.operations_hub.details = operation_recovery::OperationDetails::from_rename(&report);
        self.overlays.set(
            Overlay::OperationDetails,
            self.operations_hub.details.is_some(),
        );
        if let Some(details) = &self.operations_hub.details {
            self.chrome.status_message = Some(format!("{}{unchanged_suffix}", details.summary));
        }
        self.refresh_after_operation(mutation_impact);
        if select_completed
            && !report.completed_paths.is_empty()
            && self.panels.get(&active).is_some_and(|panel| {
                panel.current_path.as_ref() == Some(&dir)
                    && panel.tabs.id(panel.active_tab) == origin_tab
            })
        {
            let mut states = self.capture_listing_refresh_state();
            if let Some(state) = states.get_mut(&active) {
                state.selected_paths = report.completed_paths.iter().cloned().collect();
                state.selection_anchor_path = report.completed_paths.last().cloned();
                state.preview_path = state
                    .preview_path
                    .as_ref()
                    .and(report.completed_paths.first().cloned());
            }
            self.restore_listing_refresh_state(states);
            if let Some(panel) = self
                .panels
                .get_mut(&active)
                .filter(|panel| panel.listing.include_subfolders)
            {
                panel.listing.pending_scope_selection = Some(panels::ScopedSelection {
                    names: report
                        .completed_paths
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                    anchor: report
                        .completed_paths
                        .last()
                        .map(|path| path.to_string_lossy().into_owned()),
                    preview: None,
                });
            }
        }
        cx.notify();
    }
}
