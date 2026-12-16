use super::*;

struct Fixture(crate::test_support::TestPath);
impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = crate::test_support::TestPath::new(std::env::temp_dir().join(format!(
            "drift-rename-session-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        )));
        std::fs::create_dir(&root).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(root.join(name), name).unwrap();
        }
        Self(root)
    }
    fn origin(&self) -> Origin {
        Origin {
            panel: PanelId::from(1),
            tab: Some(crate::tabs::TabId::from(7)),
            directory: self.0.to_path_buf(),
        }
    }
    fn view(&self) -> View {
        View {
            origin: Some(self.origin()),
            listing_focused: true,
        }
    }
    fn start(&self, coordinator: &mut RenameSession, names: &[&str]) -> Draft {
        coordinator.start(
            self.origin(),
            names
                .iter()
                .map(|name| (self.0.join(name), false))
                .collect(),
            HashMap::new(),
        )
    }
    fn rows(&self) -> Vec<Source> {
        ["a.txt", "b.txt", "c.txt"]
            .into_iter()
            .map(|name| Source {
                path: self.0.join(name),
                folder: false,
                dates: FileDates::default(),
            })
            .collect()
    }
}

#[test]
fn unavailable_token_metadata_leaves_every_draft_and_selection_unchanged() {
    let fixture = Fixture::new();
    let mut coordinator = RenameSession::default();
    let mut draft = coordinator.start(
        fixture.origin(),
        vec![
            (fixture.0.join("a.txt"), false),
            (fixture.0.join("b.txt"), false),
        ],
        HashMap::from([(
            fixture.0.join("a.txt"),
            FileDates {
                created: Some(SystemTime::UNIX_EPOCH),
                modified: Some(SystemTime::UNIX_EPOCH),
            },
        )]),
    );
    let before = draft.names().clone();
    let selection = draft.selection(&fixture.0.join("a.txt"));
    assert!(draft
        .insert_token(Insertion::ModifiedDate, SystemTime::now())
        .unwrap_err()
        .message()
        .contains("unavailable"));
    assert_eq!(draft.names(), &before);
    assert_eq!(draft.selection(&fixture.0.join("a.txt")), selection);
    draft
        .insert_token(Insertion::CurrentDate, SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_ne!(draft.names(), &before);
    draft.history(false);
    assert_eq!(draft.names(), &before);
}

#[test]
fn validation_retry_preserves_drafts_selection_and_separate_correction_undo() {
    let fixture = Fixture::new();
    let mut coordinator = RenameSession::default();
    let mut draft = fixture.start(&mut coordinator, &["a.txt"]);
    let path = fixture.0.join("a.txt");
    draft.accept_native(&path, "b.txt".into(), Selection::at(1), false);
    let job = coordinator
        .request(draft, FinishIntent::Commit, &fixture.view(), &[])
        .unwrap();
    let old_ticket = job.ticket;
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    assert!(completion.error.unwrap().contains("already exists"));
    assert!(completion.batch.is_none());
    let EditorTransition::Retry(mut draft) = completion.editor else {
        panic!("retry expected");
    };
    assert_eq!(draft.names()[&path], "b.txt");
    assert_eq!(draft.selection(&path), Selection::at(1));
    draft.accept_native(&path, "bx.txt".into(), Selection::at(2), false);
    draft.history(false);
    assert_eq!(
        draft.names()[&path],
        "b.txt",
        "correction undoes independently"
    );
    draft.history(true);
    let job = coordinator
        .request(*draft, FinishIntent::Commit, &fixture.view(), &[])
        .unwrap();
    // A repeated validation result from the previous submission cannot consume the retry.
    assert!(coordinator
        .complete(
            CompletedRename {
                ticket: old_ticket,
                result: Err("late".into())
            },
            &fixture.view()
        )
        .is_none());
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    let batch = completion.batch.unwrap();
    assert_eq!(batch.report.completed, 1);
    assert!(batch.select_completed);
    assert_eq!(
        std::fs::read_to_string(fixture.0.join("bx.txt")).unwrap(),
        "a.txt"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.0.join("b.txt")).unwrap(),
        "b.txt"
    );
}

#[test]
fn advance_uses_precommit_visible_order_and_handles_previous_and_edges() {
    let fixture = Fixture::new();
    let mut coordinator = RenameSession::default();
    let mut draft = fixture.start(&mut coordinator, &["a.txt"]);
    draft.insert(vec!["z.txt".into()], true);
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &fixture.rows(),
        )
        .unwrap();
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    let EditorTransition::Start(source) = completion.editor else {
        panic!("advance expected");
    };
    assert_eq!(
        source.path,
        fixture.0.join("b.txt"),
        "z would sort last after commit"
    );
    let draft = fixture.start(&mut coordinator, &["b.txt", "c.txt"]);
    let rows = ["z.txt", "b.txt", "c.txt"].map(|name| Source {
        path: fixture.0.join(name),
        folder: false,
        dates: FileDates::default(),
    });
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Previous),
            &fixture.view(),
            &rows,
        )
        .unwrap();
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    assert_eq!(completion.batch.unwrap().unchanged, 2);
    let EditorTransition::Start(source) = completion.editor else {
        panic!("previous expected");
    };
    assert_eq!(source.path, fixture.0.join("z.txt"));
    let draft = fixture.start(&mut coordinator, &["c.txt"]);
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &rows,
        )
        .unwrap();
    assert!(matches!(
        coordinator
            .complete(job.run(), &fixture.view())
            .unwrap()
            .editor,
        EditorTransition::None
    ));
}

#[test]
fn cancellation_and_replacement_suppress_ui_but_deliver_filesystem_effects_once() {
    let fixture = Fixture::new();
    let mut coordinator = RenameSession::default();
    let mut draft = fixture.start(&mut coordinator, &["a.txt"]);
    draft.insert(vec!["z.txt".into()], true);
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &fixture.rows(),
        )
        .unwrap();
    let ticket = job.ticket;
    coordinator.cancel();
    let replacement = fixture.start(&mut coordinator, &["c.txt"]);
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    assert!(matches!(completion.editor, EditorTransition::None));
    let batch = completion.batch.unwrap();
    assert_eq!(batch.report.completed_paths, vec![fixture.0.join("z.txt")]);
    assert!(!batch.select_completed);
    assert!(coordinator
        .complete(
            CompletedRename {
                ticket,
                result: Err("duplicate".into())
            },
            &fixture.view()
        )
        .is_none());
    let job = coordinator
        .request(replacement, FinishIntent::Commit, &fixture.view(), &[])
        .unwrap();
    assert!(
        coordinator
            .complete(job.run(), &fixture.view())
            .unwrap()
            .batch
            .unwrap()
            .select_completed
    );

    let draft = fixture.start(&mut coordinator, &["b.txt"]);
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &fixture.rows(),
        )
        .unwrap();
    coordinator.cancel();
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    assert!(!completion.batch.unwrap().select_completed);
    assert!(matches!(completion.editor, EditorTransition::None));
}

#[test]
fn navigation_away_and_back_invalidates_continuation_without_losing_the_result() {
    let fixture = Fixture::new();
    let mut coordinator = RenameSession::default();
    let draft = fixture.start(&mut coordinator, &["a.txt"]);
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &fixture.rows(),
        )
        .unwrap();
    coordinator.leave_panel(fixture.origin().panel);
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    assert!(!completion.batch.unwrap().select_completed);
    assert!(matches!(completion.editor, EditorTransition::None));
}

#[test]
fn context_and_focus_changes_suppress_advance_and_validation_retry() {
    let fixture = Fixture::new();
    for change in 0..5 {
        for validation_error in [false, true] {
            let mut coordinator = RenameSession::default();
            let mut draft = fixture.start(&mut coordinator, &["a.txt"]);
            if validation_error {
                draft.insert(vec!["b.txt".into()], true);
            }
            let job = coordinator
                .request(
                    draft,
                    FinishIntent::CommitAndAdvance(Direction::Next),
                    &fixture.view(),
                    &fixture.rows(),
                )
                .unwrap();
            let mut view = fixture.view();
            match change {
                0 => {
                    let origin = view.origin.as_mut().unwrap();
                    origin.panel = crate::panels::PanelId::from(origin.panel.get() + 1);
                }
                1 => view.origin.as_mut().unwrap().tab = Some(crate::tabs::TabId::from(8)),
                2 => view.origin.as_mut().unwrap().directory.push("other"),
                3 => view.origin = None,
                _ => view.listing_focused = false,
            }
            let completion = coordinator.complete(job.run(), &view).unwrap();
            assert!(matches!(completion.editor, EditorTransition::None));
            if let Some(batch) = completion.batch {
                assert_eq!(batch.select_completed, change == 4);
            } else {
                assert!(completion.error.is_some());
            }
        }
    }
}

#[test]
fn execution_failure_keeps_real_rollback_report_and_never_advances() {
    let fixture = Fixture::new();
    let mut coordinator = RenameSession::default();
    let mut draft = fixture.start(&mut coordinator, &["a.txt", "b.txt"]);
    draft.insert(vec!["x.txt".into(), "y.txt".into()], true);
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &fixture.rows(),
        )
        .unwrap();
    // Planning permits missing sources; execution of the second move fails after the first succeeds.
    std::fs::remove_file(fixture.0.join("b.txt")).unwrap();
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    let batch = completion.batch.unwrap();
    assert_eq!(batch.report.rolled_back, 1);
    assert_eq!(batch.report.completed, 0);
    assert_eq!(batch.report.failures.len(), 1);
    assert_eq!(
        std::fs::read_to_string(fixture.0.join("a.txt")).unwrap(),
        "a.txt"
    );
    assert!(!fixture.0.join("x.txt").exists());
    assert!(matches!(completion.editor, EditorTransition::None));
}

#[test]
fn continuation_inside_renamed_ancestor_uses_the_new_path() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("folder");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("child.txt"), "child").unwrap();
    let mut coordinator = RenameSession::default();
    let mut draft = coordinator.start(
        fixture.origin(),
        vec![(folder.clone(), true)],
        HashMap::new(),
    );
    draft.insert(vec!["renamed".into()], true);
    let rows = vec![
        Source {
            path: folder.clone(),
            folder: true,
            dates: FileDates::default(),
        },
        Source {
            path: folder.join("child.txt"),
            folder: false,
            dates: FileDates::default(),
        },
    ];
    let job = coordinator
        .request(
            draft,
            FinishIntent::CommitAndAdvance(Direction::Next),
            &fixture.view(),
            &rows,
        )
        .unwrap();
    let completion = coordinator.complete(job.run(), &fixture.view()).unwrap();
    let EditorTransition::Start(source) = completion.editor else {
        panic!(
            "advance expected: error={:?} failures={:?}",
            completion.error,
            completion.batch.as_ref().map(|b| b.report.failures.clone())
        );
    };
    assert_eq!(source.path, fixture.0.join("renamed/child.txt"));
    assert_eq!(std::fs::read_to_string(source.path).unwrap(), "child");
}
