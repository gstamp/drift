use super::*;

impl Drift {
    pub(super) fn name_prompt_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let label = match self.rename.prompt {
            Some(
                NamePrompt::Rename { .. }
                | NamePrompt::PortableRename(_)
                | NamePrompt::PortableRenameSequence { .. },
            ) => "Rename item",
            Some(NamePrompt::NewFolder(_) | NamePrompt::PortableNewFolder(_)) => "Create folder",
            Some(NamePrompt::NewFile(_) | NamePrompt::PortableNewFile(_)) => "Create file",
            None => "Name",
        };
        let action = match self.rename.prompt {
            Some(
                NamePrompt::Rename { .. }
                | NamePrompt::PortableRename(_)
                | NamePrompt::PortableRenameSequence { .. },
            ) => "Rename",
            Some(
                NamePrompt::NewFolder(_)
                | NamePrompt::NewFile(_)
                | NamePrompt::PortableNewFolder(_)
                | NamePrompt::PortableNewFile(_),
            ) => "Create",
            None => "Apply",
        };
        let action = if self.rename.pending {
            "Working…"
        } else {
            action
        };
        let pending = self.rename.pending;
        let dialog = modal_dialog::card("name-dialog", 440.0, cx, self.palette)
            .test_support()
            .child(modal_dialog::header(label, None, self.palette))
            .child(
                div().px_4().pb_3().child(
                    Input::new(&self.rename.name.input)
                        .disabled(pending)
                        .appearance(true)
                        .bordered(true)
                        .cleanable(true),
                ),
            )
            .when_some(self.rename.error.clone(), |element, error| {
                element.child(
                    div()
                        .id("name-error")
                        .px_4()
                        .pb_3()
                        .text_sm()
                        .text_color(danger())
                        .child(error),
                )
            })
            .child(
                modal_dialog::footer(self.palette)
                    .child(
                        modal_dialog::button(
                            "name-cancel",
                            "Cancel",
                            false,
                            !pending,
                            |this, window, cx| this.cancel_name_prompt(window, cx),
                            cx,
                            self.palette,
                        )
                        .test_support(),
                    )
                    .child(
                        modal_dialog::button(
                            "name-enter",
                            action,
                            true,
                            !pending,
                            |this, window, cx| {
                                this.submit_name_prompt(window, cx);
                                let focus = this.rename.prompt.as_ref().map_or_else(
                                    || this.chrome.focus_handle.clone(),
                                    |_| this.rename.name.input.read(cx).focus_handle(cx),
                                );
                                window.focus(&focus, cx);
                            },
                            cx,
                            self.palette,
                        )
                        .test_support(),
                    ),
            );
        modal_dialog::backdrop(
            "name-dialog-backdrop",
            |this, window, cx| this.cancel_name_prompt(window, cx),
            cx,
        )
        .test_support()
        .child(dialog)
        .into_any_element()
    }

    fn cancel_name_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.pending {
            return;
        }
        self.set_name_prompt(None);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn rename_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.active;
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
        let dir = self
            .panels
            .get(&active)
            .and_then(|p| p.current_path.clone())
            .unwrap_or_else(fs::default_root);
        let rule = crate::rename::RenameRule {
            find: self.rename.find.text().to_string(),
            replace_with: self.rename.replace.text().to_string(),
            add_date: self.rename.use_date,
            add_id: self.rename.use_id,
        };
        let portable = self.panel_portable_location(active).is_some();
        let (pairs, conflicts, missing_dates, unchanged) = if portable {
            let plan = self.portable_rename_plan(active, &rule).unwrap_or_default();
            (
                plan.ops
                    .iter()
                    .map(|op| (op.from.clone(), op.to.clone()))
                    .collect::<Vec<_>>(),
                plan.conflicts.len(),
                plan.missing_dates,
                plan.unchanged,
            )
        } else {
            let plan = crate::rename::RenamePlan::build(&sel, &dir, &rule);
            (
                plan.ops
                    .iter()
                    .map(|(from, to)| {
                        (
                            from.strip_prefix(&dir)
                                .unwrap_or(from)
                                .to_string_lossy()
                                .into_owned(),
                            to.strip_prefix(&dir)
                                .unwrap_or(to)
                                .to_string_lossy()
                                .into_owned(),
                        )
                    })
                    .collect::<Vec<_>>(),
                plan.conflicts.len(),
                plan.missing_dates,
                plan.unchanged,
            )
        };
        let mut previews: Vec<AnyElement> = Vec::new();
        for (n, (old, new)) in pairs.iter().take(8).enumerate() {
            let (old, new) = (old.clone(), new.clone());
            previews.push(
                div()
                    .id(SharedString::from(format!("ren-{n}")))
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_3()
                    .py(px(2.0))
                    .text_sm()
                    .child(
                        div()
                            .truncate()
                            .text_color(text_dim(self.palette))
                            .child(old),
                    )
                    .child(div().text_color(text_faint(self.palette)).child("→"))
                    .child(
                        div()
                            .truncate()
                            .text_color(text_main(self.palette))
                            .child(new),
                    )
                    .into_any_element(),
            );
        }
        if previews.is_empty() {
            previews.push(
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(text_faint(self.palette))
                    .child(if sel.is_empty() {
                        "Select items, then type a pattern."
                    } else if conflicts > 0 {
                        "Some target names are invalid or already in use."
                    } else if missing_dates > 0 {
                        "Some selected items do not have a modified date."
                    } else {
                        "No names would change."
                    })
                    .into_any_element(),
            );
        }
        let extra = pairs.len().saturating_sub(8);
        let can_rename = !pairs.is_empty() && conflicts == 0 && missing_dates == 0;
        let rename_label = if conflicts > 0 {
            "Check names"
        } else if missing_dates > 0 {
            "Check dates"
        } else if pairs.is_empty() {
            "No changes"
        } else {
            "Rename"
        };
        let body = div()
            .id("batch-rename-panel")
            .px_4()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(text_dim(self.palette))
                                    .child("Find"),
                            )
                            .child(
                                Input::new(&self.rename.find.input)
                                    .small()
                                    .appearance(true)
                                    .bordered(true),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(text_dim(self.palette))
                                    .child("Replace with"),
                            )
                            .child(
                                Input::new(&self.rename.replace.input)
                                    .small()
                                    .appearance(true)
                                    .bordered(true),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap_4()
                    .text_sm()
                    .text_color(text_dim(self.palette))
                    .child(
                        Checkbox::new("ren-date")
                            .small()
                            .label("Append modified date")
                            .checked(self.rename.use_date)
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.rename.use_date = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("ren-id")
                            .small()
                            .label("Append sequence number")
                            .checked(self.rename.use_id)
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.rename.use_id = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(border_c(self.palette))
                    .pt_2()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .child("Preview"),
            )
            .child(div().flex().flex_col().gap_1().children(previews))
            .child(if conflicts > 0 {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .child(format!(
                        "{conflicts} invalid or conflicting target name(s); adjust the pattern."
                    ))
                    .into_any_element()
            } else if missing_dates > 0 {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .child(format!(
                        "{missing_dates} selected item(s) have no modified date."
                    ))
                    .into_any_element()
            } else if unchanged > 0 {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_dim(self.palette))
                    .child(format!(
                        "{unchanged} selected item(s) already have their target names."
                    ))
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .child(if extra > 0 {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(text_faint(self.palette))
                    .child(format!("+{extra} more"))
                    .into_any_element()
            } else {
                div().into_any_element()
            });
        let dialog = modal_dialog::card("batch-rename-dialog", 640.0, cx, self.palette)
            .test_support()
            .child(modal_dialog::header(
                format!("Rename {} items", sel.len()),
                Some("Replace text in selected names. File extensions are preserved."),
                self.palette,
            ))
            .child(body)
            .child(
                modal_dialog::footer(self.palette)
                    .child(
                        modal_dialog::button(
                            "ren-cancel",
                            "Cancel",
                            false,
                            true,
                            |this, window, cx| this.close_batch_rename(window, cx),
                            cx,
                            self.palette,
                        )
                        .test_support(),
                    )
                    .child(
                        modal_dialog::button(
                            "ren-go",
                            rename_label,
                            true,
                            can_rename,
                            |this, _, cx| this.rename_commit(cx),
                            cx,
                            self.palette,
                        )
                        .test_support(),
                    ),
            );
        modal_dialog::backdrop(
            "batch-rename-dialog-backdrop",
            |this, window, cx| this.close_batch_rename(window, cx),
            cx,
        )
        .test_support()
        .child(dialog)
        .into_any_element()
    }

    fn close_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay_if(Overlay::Rename);
        window.focus(&self.chrome.focus_handle, cx);
        cx.notify();
    }
}
