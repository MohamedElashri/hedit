use super::super::tests::{
    click_at, click_label, finish_app_job, frame, frame_size, key, run_app_frame,
    sidebar_options_rect, text_rect,
};
use super::*;

#[test]
fn git_history_opens_the_original_log_after_switching_repositories() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.choose_terminal(false);
    app.source_control
        .set_root(Some(directory.path().join("first")));
    app.source_control.error = Some("Failed to check repository".into());
    app.observe_notifications();
    app.source_control
        .set_root(Some(directory.path().join("second")));
    app.toggle_notifications();
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    click_label(&ctx, &mut app, "History");
    click_label(&ctx, &mut app, "Open log");
    let output = frame(&ctx, &mut app, vec![]);
    assert!(output
        .shapes
        .iter()
        .any(|shape| text_rect(&shape.shape, "Back to notifications").is_some()));
    assert!(!app.source_control.output_open);
    assert!(app.notifications.open);
}

#[test]
fn same_git_error_from_two_repositories_creates_two_notifications() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.choose_terminal(false);
    for repo in ["first", "second"] {
        app.source_control
            .set_root(Some(directory.path().join(repo)));
        app.source_control.error = Some("Failed to check repository".into());
        app.observe_notifications();
    }
    assert_eq!(app.notifications.unread(), 1);
}

#[test]
fn successful_git_refresh_clears_its_error_without_resolving_an_unrelated_operation() {
    let mut state = SourceControl::default();
    let mut notifications = notifications::State::default();
    state.set_root(Some(PathBuf::from("workspace")));
    state.report_operation_error(&mut notifications, Some("Push"), "Push failed".into());
    state.report_operation_error(
        &mut notifications,
        Some("Refresh repository"),
        "Refresh failed".into(),
    );
    assert_eq!(notifications.unread(), 2);

    state.resolve_operation_error(&mut notifications, Some("Refresh repository"));
    assert!(state.error.is_none());
    assert_eq!(notifications.unread(), 1);
    state.resolve_operation_error(&mut notifications, Some("Push"));
    assert_eq!(notifications.unread(), 0);
}

#[test]
fn switching_repositories_replaces_the_visible_git_output() {
    let mut state = SourceControl::default();
    state.set_root(Some(PathBuf::from("first")));
    state.log("Output from the first repository".into());
    state.output_open = true;
    state.set_root(Some(PathBuf::from("second")));
    state.log("Output from the second repository".into());
    assert_eq!(state.output, ["Output from the second repository"]);
    assert!(!state.output_open);
}

#[derive(Default)]
struct Storage(BTreeMap<String, String>);
impl eframe::Storage for Storage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

#[test]
fn change_groups_reuse_rows_until_the_snapshot_changes() {
    let mut groups = ChangeGroups::default();
    let snapshot = Arc::new(Snapshot {
        files: vec![
            FileStatus {
                path: "edited".into(),
                original: None,
                index: 'M',
                worktree: 'M',
                conflict: false,
            },
            FileStatus {
                path: "conflicted".into(),
                original: None,
                index: 'U',
                worktree: 'U',
                conflict: true,
            },
        ],
        ..Default::default()
    });
    let [conflicts, staged, working] = groups.for_snapshot(&snapshot);
    assert_eq!(conflicts[0].path, Path::new("conflicted"));
    assert_eq!(staged[0].path, Path::new("edited"));
    assert_eq!(working[0].path, Path::new("edited"));
    let [_, repeated, _] = groups.for_snapshot(&snapshot);
    assert!(Arc::ptr_eq(&staged, &repeated));

    let clean = Arc::new(Snapshot::default());
    assert!(groups
        .for_snapshot(&clean)
        .iter()
        .all(|files| files.is_empty()));
}

fn fixture() -> (tempfile::TempDir, egui::Context, HeditApp, Git) {
    let (directory, ctx, mut app, git) = fixture_with_local_git_disabled();
    app.settings.automatic_local_git = true;
    finish_git(&ctx, &mut app);
    (directory, ctx, app, git)
}

fn fixture_with_local_git_disabled() -> (tempfile::TempDir, egui::Context, HeditApp, Git) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let git = Git::default();
    git.command(&root, &["init", "-b", "main"]).unwrap();
    for (key, value) in [
        ("user.name", "Test Author"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "/nonexistent/hedit-test-hooks"),
        ("core.autocrlf", "false"),
    ] {
        git.command(&root, &["config", key, value]).unwrap();
    }
    let base = "use std::path::Path;\n\nfn load(path: &Path) -> String {\n    std::fs::read_to_string(path).unwrap()\n}\n";
    std::fs::write(root.join("main.rs"), base).unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Read project notes".into(),
            amend: false,
        },
    )
    .unwrap();
    std::fs::write(
        root.join("main.rs"),
        base.replace("unwrap()", "unwrap_or_default()"),
    )
    .unwrap();
    let (mut workspace, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    workspace.folders = vec![hedit::session::FolderView {
        path: root.to_string_lossy().into_owned(),
        visible: true,
        collapsed: false,
        expanded: vec![],
    }];
    let ctx = egui::Context::default();
    ctx.global_style_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
    let mut app = HeditApp::from_context(&ctx, None, workspace, errors, vec![]);
    app.settings.show_activity_bar = false;
    app.open_source_control(&ctx);
    finish_git(&ctx, &mut app);
    (directory, ctx, app, git)
}

#[test]
fn automatic_local_git_controls_existing_and_newly_attached_repositories() {
    let (_directory, ctx, mut app, git) = fixture_with_local_git_disabled();
    let root = app.source_control.root.clone().unwrap();
    assert!(!app.settings.automatic_local_git);
    assert!(app.source_control.snapshot.is_none());
    assert!(app.source_control.due().is_none());
    let disabled_worker = app
        .source_control
        .git_trust()
        .runner(Arc::new(AtomicBool::new(false)));
    assert!(disabled_worker.status_files(&root).is_err());
    app.source_control.request(&ctx, None);
    assert!(!app.source_control.pending);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Automatic local Git is off."));
    click_label(&ctx, &mut app, "Open Settings");
    assert!(app.preferences_open);
    assert_eq!(app.settings_browser.query, "automatic_local_git");

    app.set_browser_value("automatic_local_git", serde_json::json!(true))
        .unwrap();
    app.preferences_open = false;
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.snapshot.as_ref().unwrap().root, root);
    assert!(disabled_worker.status_files(&root).is_err());

    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git.command(&nested, &["init", "-b", "main"]).unwrap();
    let nested = git.discover(&nested).unwrap();
    app.workspace.folders.push(hedit::session::FolderView {
        path: nested.to_string_lossy().into_owned(),
        visible: true,
        collapsed: false,
        expanded: vec![],
    });
    finish_git(&ctx, &mut app);
    assert!(app.source_control.repos.contains(&nested));
    app.source_control.change_root(&ctx, nested.clone());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.snapshot.as_ref().unwrap().root, nested);

    let mut storage = Storage::default();
    app.source_control.save(&mut storage);
    assert!(SourceControl::load(Some(&storage))
        .git_trust()
        .check(&root)
        .is_err());
}

#[test]
fn replacing_repository_metadata_revokes_late_git_workers() {
    let (directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let worker = app
        .source_control
        .git_trust()
        .runner(Arc::new(AtomicBool::new(false)));
    assert!(worker.status_files(&root).is_ok());

    std::fs::rename(
        root.join(".git"),
        directory.path().join("previous-metadata"),
    )
    .unwrap();
    git.command(&root, &["init", "-b", "replacement"]).unwrap();
    assert!(worker.status_files(&root).is_err());
    app.prepare_source_control(&ctx);
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.snapshot.as_ref().unwrap().branch,
        "replacement"
    );
    assert!(worker.status_files(&root).is_err());
}

#[test]
fn reattaching_a_folder_replaces_its_local_git_worker() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let worker = app
        .source_control
        .git_trust()
        .runner(Arc::new(AtomicBool::new(false)));
    app.close_folder();
    assert!(worker.status_files(&root).is_err());
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.snapshot.as_ref().unwrap().root, root);
    assert!(worker.status_files(&root).is_err());
}

#[test]
fn disabling_automatic_local_git_revokes_workers_until_they_are_recreated() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let old_worker = app
        .source_control
        .git_trust()
        .runner(Arc::new(AtomicBool::new(false)));
    assert!(old_worker.status_files(&root).is_ok());

    app.set_browser_value("automatic_local_git", serde_json::json!(false))
        .unwrap();
    assert!(old_worker.status_files(&root).is_err());
    finish_git(&ctx, &mut app);
    assert!(app.source_control.snapshot.is_none());
    assert!(app.source_control.due().is_none());
    assert!(app.source_control.git_trust().check(&root).is_err());

    app.set_browser_value("automatic_local_git", serde_json::json!(true))
        .unwrap();
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.snapshot.as_ref().unwrap().root, root);
    assert!(old_worker.status_files(&root).is_err());
    assert!(app.source_control.git_trust().check(&root).is_ok());
}

#[test]
fn sidebar_navigation_preserves_documents_and_opens_a_named_diff_preview() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.leave_review();
    app.source_control.review_tab = false;
    app.workspace.open[0].page.text = "Keep this unsaved editor text".into();
    app.workspace.edit(0, "").unwrap();
    app.source_control.draft = "Keep this message".into();
    let count = app.workspace.open.len();
    app.execute(&ctx, Command::SourceControl);
    assert!(!app.source_control.open);
    let out = frame(&ctx, &mut app, vec![]);
    assert!(visible(&out, "Keep this unsaved editor text"));
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    assert!(app.source_control.open && app.source_control.review_tab);
    frame(&ctx, &mut app, vec![]);
    let out = frame(&ctx, &mut app, vec![]);
    let preview = "main.rs (Working Tree)";
    assert!(visible(&out, preview));
    app.select_tab(app.workspace.active);
    assert!(!app.source_control.open && app.source_control.review_tab);
    assert_eq!(app.sidebar, workbench_navigation::Sidebar::SourceControl);
    assert_eq!(app.active().page.text, "Keep this unsaved editor text");
    click_label(&ctx, &mut app, preview);
    assert!(app.source_control.open);
    let root = app.source_control.root.clone().unwrap();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    assert!(!app.source_control.open && app.source_control.review_tab);
    assert_eq!(
        app.active().page.info.path.as_deref(),
        root.join("main.rs").to_str()
    );
    click_label(&ctx, &mut app, preview);
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    assert!(
        !app.source_control.open,
        "Opening an already open file leaves review"
    );
    click_label(&ctx, &mut app, preview);
    app.execute(&ctx, Command::Close);
    assert!(!app.source_control.review_tab);
    assert_eq!(app.workspace.open.len(), count + 1);
    assert!(app.workspace.closed.is_empty());
    assert_eq!(app.source_control.draft, "Keep this message");
}
fn finish_git(ctx: &egui::Context, app: &mut HeditApp) {
    let start = Instant::now();
    loop {
        app.poll_source_control(ctx);
        if !app.source_control.pending {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "Git job did not complete"
        );
        thread::sleep(Duration::from_millis(5));
    }
    frame(ctx, app, vec![]);
}
fn visible(output: &egui::FullOutput, label: &str) -> bool {
    output
        .shapes
        .iter()
        .any(|s| text_rect(&s.shape, label).is_some_and(|r| s.clip_rect.contains_rect(r)))
}

#[test]
fn pinning_a_diff_keeps_it_open_when_the_next_preview_is_replaced() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("second.txt"), "Second change\n").unwrap();
    std::fs::write(root.join("third.txt"), "Third change\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);

    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    app.execute(&ctx, Command::PinTab);
    assert_eq!(app.git_diff_pinned(), Some(true));
    click_label(&ctx, &mut app, "second.txt");
    finish_git(&ctx, &mut app);
    assert_eq!(app.git_diff_pinned(), Some(false));
    click_label(&ctx, &mut app, "third.txt");
    finish_git(&ctx, &mut app);
    let out = frame(&ctx, &mut app, vec![]);
    assert!(visible(&out, "main.rs (Working Tree)"));
    assert!(visible(&out, "third.txt (Working Tree)"));
    assert!(!visible(&out, "second.txt (Working Tree)"));

    click_label(&ctx, &mut app, "main.rs (Working Tree)");
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        Path::new("main.rs")
    );
    assert!(app.source_control.diff.is_some());
    app.execute(&ctx, Command::Close);
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        Path::new("third.txt")
    );
    assert!(app.source_control.diff.is_some());
}

fn sidebar_bounds(ctx: &egui::Context) -> egui::Rect {
    egui::containers::panel::PanelState::load(
        ctx,
        ctx.viewport_id().root_ui_id().with("source-control"),
    )
    .expect("Source Control sidebar")
    .outer_rect
}

fn open_git_menu(ctx: &egui::Context, app: &mut HeditApp, items: &[&str]) {
    let output = frame(ctx, app, vec![]);
    let pos = sidebar_options_rect(ctx, &output, "source-control").center();
    click_at(ctx, app, pos, egui::vec2(1280.0, 820.0));
    for item in items {
        let output = frame(ctx, app, vec![]);
        let pos = output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| {
                text_rect(&shape.shape, item).filter(|rect| shape.clip_rect.contains_rect(*rect))
            })
            .unwrap_or_else(|| panic!("Missing Git menu item {item}"))
            .center();
        click_at(ctx, app, pos, egui::vec2(1280.0, 820.0));
    }
}

fn click_group_action(ctx: &egui::Context, app: &mut HeditApp, group: &str, label: &str) {
    let output = frame(
        ctx,
        app,
        vec![egui::Event::PointerMoved(egui::pos2(700.0, 350.0))],
    );
    let header = output
        .shapes
        .iter()
        .find_map(|shape| {
            text_rect(&shape.shape, group)
                .filter(|rect| sidebar_bounds(ctx).contains(rect.center()))
        })
        .expect("Git changes group");
    let action = output
        .shapes
        .iter()
        .find_map(|shape| {
            text_rect(&shape.shape, label).filter(|rect| {
                sidebar_bounds(ctx).contains(rect.center())
                    && (header.center().y - rect.center().y).abs() < 8.0
            })
        })
        .expect("Git changes group action");
    click_at(ctx, app, action.center(), egui::vec2(1280.0, 820.0));
}

#[test]
fn dragging_a_file_between_groups_stages_and_unstages_it() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let sidebar_position = |output: &egui::FullOutput, label| {
        output
            .shapes
            .iter()
            .filter_map(|shape| text_rect(&shape.shape, label))
            .find(|rect| sidebar_bounds(&ctx).contains(rect.center()))
            .unwrap_or_else(|| panic!("Missing sidebar row {label}"))
            .center()
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for (group, staged) in [("Staged Changes", true), ("Unstaged Changes", false)] {
        let output = frame(&ctx, &mut app, vec![]);
        let start = sidebar_position(&output, "main.rs");
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start), button(start, true)],
        );
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start + egui::vec2(12.0, 0.0))],
        );
        let output = frame(&ctx, &mut app, vec![]);
        let target = sidebar_position(&output, group);
        frame(&ctx, &mut app, vec![egui::Event::PointerMoved(target)]);
        frame(&ctx, &mut app, vec![button(target, false)]);
        finish_git(&ctx, &mut app);
        let files = git.status_files(&root).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].staged(), staged);
        assert_eq!(files[0].working(), !staged);
    }
}

#[test]
fn staging_a_multi_selection_preserves_unselected_files() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("extra.txt"), "Selected\n").unwrap();
    std::fs::write(root.join("unselected.txt"), "Unselected\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    let pos = frame(&ctx, &mut app, vec![])
        .shapes
        .iter()
        .find_map(|shape| text_rect(&shape.shape, "extra.txt"))
        .expect("a second file row")
        .center();
    for pressed in [true, false] {
        run_app_frame(
            &ctx,
            &mut app,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 820.0),
                )),
                focused: true,
                events: vec![
                    egui::Event::ModifiersChanged(Modifiers::COMMAND),
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::COMMAND,
                    },
                ],
                ..Default::default()
            },
        )
        .textures_delta
        .clear();
    }
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::ModifiersChanged(Modifiers::NONE)],
    );
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.change_selection.rows.len(), 2);
    assert!(app.command_enabled(Command::GitStageSelection));
    app.execute(&ctx, Command::GitStageSelection);
    finish_git(&ctx, &mut app);
    let files = git.status_files(&root).unwrap();
    assert_eq!(files.iter().filter(|file| file.staged()).count(), 2);
    assert!(files
        .iter()
        .any(|file| file.path == Path::new("unselected.txt") && file.untracked()));
}

#[test]
fn kept_and_pinned_diff_tabs_round_trip_without_restoring_a_preview() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut source = SourceControl::default();
    let selection = |path: &str| Selection {
        path: path.into(),
        kind: DiffKind::Working,
        original: None,
    };
    source
        .diff_tabs
        .open(root.to_owned(), selection("kept.txt"));
    source.diff_tabs.keep_active();
    source
        .diff_tabs
        .open(root.to_owned(), selection("pinned.txt"));
    source.diff_tabs.pin_active();
    source
        .diff_tabs
        .open(root.to_owned(), selection("preview.txt"));
    let mut storage = Storage::default();
    source.save(&mut storage);
    let mut restored = SourceControl::load(Some(&storage));
    assert!(restored.review_tab);
    assert!(restored
        .diff_tabs
        .keeps_comparison(root, &selection("kept.txt")));
    assert!(restored
        .diff_tabs
        .keeps_comparison(root, &selection("pinned.txt")));
    assert!(!restored
        .diff_tabs
        .keeps_comparison(root, &selection("preview.txt")));
    restored.diff_tabs.retain(|_| false);
    assert!(restored.diff_tabs.is_empty());
}

fn accessible_node<'a>(output: &'a egui::FullOutput, label: &str) -> &'a egui::accesskit::Node {
    &output
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("Accessibility tree")
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .unwrap_or_else(|| panic!("Missing control {label}"))
        .1
}

#[test]
fn compact_diff_layout_controls_report_the_actual_layout_and_restore_the_preference() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(800.0, 600.0));
    assert!(visible(&output, "Automatic"));
    assert!(!visible(&output, "Before"));
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(1500.0, 600.0));
    assert!(visible(&output, "Before"));

    app.source_control.diff_view.set_test_split(true);
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(800.0, 600.0));
    assert!(visible(&output, "Side by Side"));
    assert!(visible(&output, "Before"));

    app.source_control.diff_view.set_test_split(false);
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(1500.0, 600.0));
    assert!(visible(&output, "Inline"));
    assert!(!visible(&output, "Before"));
}

#[test]
fn pending_diff_actions_stay_visible_disabled_and_keep_the_selection_highlight() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let index = app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .position(|l| l.kind == '-')
        .unwrap();
    let text = app.source_control.diff.as_ref().unwrap().lines[index].text[1..].to_owned();
    app.source_control.selected_lines.insert(index);
    app.source_control.pending = true;
    for split in [false, true] {
        app.source_control.diff_view.set_test_split(split);
        let output = frame(&ctx, &mut app, vec![]);
        assert!(visible(&output, "Stage hunk"));
        assert!(accessible_node(&output, "Stage hunk").is_disabled());
        assert!(accessible_node(&output, "Stage selected (1)").is_disabled());
        assert!(!accessible_node(&output, "Copy diff").is_disabled());
        let galley = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => Some(&shape.galley),
                _ => None,
            })
            .unwrap();
        assert!(galley
            .job
            .sections
            .iter()
            .all(|s| s.format.color == app.theme.selection_text.color()));
    }
    assert_eq!(app.source_control.selected_lines.len(), 1);
}

#[test]
fn horizontal_diff_scrolling_keeps_line_numbers_fixed_in_both_layouts() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let source = format!("let long = \"{}\";", "x".repeat(1200));
    std::fs::write(root.join("main.rs"), format!("{source}\n")).unwrap();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let x = |output: &egui::FullOutput, value: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.job.text == value
                        && shape.clip_rect.left() >= sidebar_bounds(&ctx).right() =>
                {
                    Some(text.pos.x)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing painted text {value}"))
    };
    for split in [false, true] {
        app.source_control.diff_view.set_test_split(split);
        app.source_control.last_refresh = Instant::now();
        let before = frame(&ctx, &mut app, vec![]);
        let number = x(&before, "1");
        let before_sidebar_width = sidebar_bounds(&ctx).width();
        let code = x(&before, &source);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(egui::pos2(700.0, 350.0)),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(-220.0, 0.0),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let after = frame(&ctx, &mut app, vec![]);
        assert!(
            x(&after, &source) < code - 10.0,
            "The code must scroll horizontally"
        );
        assert!(
            (x(&after, "1") - number).abs() < 0.1,
            "Line numbers must remain fixed, split={split}, old x={number}, new x={}, sidebar width {before_sidebar_width} -> {}",
            x(&after, "1"), sidebar_bounds(&ctx).width()
        );
    }
}

#[test]
fn diff_context_menus_copy_the_same_source_and_patch_in_both_layouts() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let patch = app.source_control.diff.as_ref().unwrap().patch.clone();
    let source = "    std::fs::read_to_string(path).unwrap()";
    let text_position = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .filter_map(|shape| text_rect(&shape.shape, label))
            .next_back()
            .unwrap_or_else(|| panic!("Missing {label}"))
            .center()
    };
    let button = |pos, button, pressed| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for (split, pending) in [(false, false), (true, false), (false, true), (true, true)] {
        app.source_control.diff_view.set_test_split(split);
        app.source_control.pending = pending;
        app.source_control.last_refresh = Instant::now();
        for (label, expected) in [("Copy line", source), ("Copy diff", patch.as_str())] {
            let output = frame(&ctx, &mut app, vec![]);
            let pos = text_position(&output, source);
            frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    button(pos, egui::PointerButton::Secondary, true),
                ],
            );
            frame(
                &ctx,
                &mut app,
                vec![button(pos, egui::PointerButton::Secondary, false)],
            );
            let output = frame(&ctx, &mut app, vec![]);
            assert!(visible(&output, "Copy line"));
            assert!(visible(&output, "Copy diff"));
            let pos = text_position(&output, label);
            frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    button(pos, egui::PointerButton::Primary, true),
                ],
            );
            let output = frame(
                &ctx,
                &mut app,
                vec![button(pos, egui::PointerButton::Primary, false)],
            );
            assert!(output.platform_output.commands.iter().any(|command|
                matches!(command, egui::OutputCommand::CopyText(text) if text == expected)),
                "Clipboard action must match in both layouts, split={split}, pending={pending}, action={label}");
        }
    }
}

#[test]
fn diff_context_menu_stages_selected_ranges_in_both_layouts() {
    for split in [false, true] {
        let (_directory, ctx, mut app, git) = fixture();
        let root = app.source_control.root.clone().unwrap();
        let selection = Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        };
        app.source_control.select(&ctx, selection.clone());
        finish_git(&ctx, &mut app);
        app.source_control.diff_view.set_test_split(split);
        app.source_control.selected_lines = app
            .source_control
            .diff
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| matches!(line.kind, '+' | '-').then_some(index))
            .collect();
        let output = frame(&ctx, &mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| {
                text_rect(&shape.shape, "    std::fs::read_to_string(path).unwrap()")
                    .filter(|rect| shape.clip_rect.contains_rect(*rect))
            })
            .unwrap()
            .center();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        click_label(&ctx, &mut app, "Stage Selected Ranges");
        finish_git(&ctx, &mut app);
        let files = git.status_files(&root).unwrap();
        assert!(files[0].staged());
        assert!(!files[0].working());
    }
}

#[test]
fn shared_display_commands_preserve_git_review_and_editor_state() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    app.source_control.draft = "Keep this draft while changing appearance".into();
    let selection = app.source_control.selection.clone();
    let patch = app.source_control.diff.as_ref().unwrap().patch.clone();
    let editor = app.active().page.text.clone();
    let revision = app.active().page.info.revision;
    for command in [
        Command::ZoomIn,
        Command::ZoomOut,
        Command::ResetZoom,
        Command::LineNumbers,
        Command::LineNumbers,
        Command::Sidebar,
        Command::Sidebar,
        Command::StatusBar,
        Command::StatusBar,
    ] {
        app.execute(&ctx, command);
        frame(&ctx, &mut app, vec![]);
        assert!(
            app.source_control.open,
            "Display command {command:?} must preserve Git review"
        );
        assert_eq!(app.source_control.selection, selection);
        assert_eq!(app.source_control.diff.as_ref().unwrap().patch, patch);
        assert_eq!(
            app.source_control.draft,
            "Keep this draft while changing appearance"
        );
    }
    app.font_families = Some(vec![]);
    app.execute(&ctx, Command::ChooseFont);
    assert!(app.source_control.open);
    assert!(app.palette);
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.source_control.open);
    assert_eq!(app.active().page.text, editor);
    assert_eq!(app.active().page.info.revision, revision);
}

#[test]
fn review_controls_remain_visible_across_themes_fonts_gutters_and_window_sizes() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!visible(&output, "Stage selected (0)"));
    assert!(!visible(&output, "Hide unchanged lines"));
    click_label(&ctx, &mut app, "Diff options");
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Hide unchanged lines"));
    assert!(visible(&output, "Accessible Diff Viewer"));
    egui::Popup::close_all(&ctx);
    click_label(&ctx, &mut app, "File tools");
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Edit beside diff"));
    assert!(visible(&output, "Git output"));
    egui::Popup::close_all(&ctx);
    let index = app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .position(|l| l.kind == '-')
        .unwrap();
    app.source_control.selected_lines.insert(index);
    for theme in ["Hedit Ink", "Hedit Paper"] {
        app.set_theme(&ctx, hedit::theme::builtin(theme).unwrap());
        for (size, padding) in [(10.0, 0.0), (14.0, 0.0), (28.0, 8.0)] {
            app.settings.font_size = size;
            app.settings.line_padding = padding;
            for numbers in [false, true] {
                app.settings.line_numbers = numbers;
                for width in [800.0, 1280.0] {
                    for split in [false, true] {
                        app.source_control.diff_view.set_test_split(split);
                        app.source_control.last_refresh = Instant::now();
                        let output = frame_size(&ctx, &mut app, vec![], egui::vec2(width, 600.0));
                        assert!(discard_icon_bounds(&output)
                            .any(|rect| rect.left() >= sidebar_bounds(&ctx).right()));
                        assert!(!visible(&output, ux::DISCARD_CHANGES));
                        for label in [
                            "Stage file",
                            "File tools",
                            "Copy diff",
                            "Stage selected (1)",
                            "Clear selection",
                            "Stage hunk",
                        ] {
                            assert!(visible(&output, label), "Hidden {label}: theme={theme}, font={size}, padding={padding}, numbers={numbers}, width={width}, split={split}");
                        }
                        let has_numbers = output.shapes.iter().any(|shape| {
                            shape.clip_rect.left() >= sidebar_bounds(&ctx).right()
                                && text_rect(&shape.shape, "1").is_some()
                        });
                        assert_eq!(
                            has_numbers, numbers,
                            "Line-number setting must apply in both layouts"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn changed_lines_can_be_selected_and_staged_in_both_layouts() {
    for split in [false, true] {
        let (_directory, ctx, mut app, git) = fixture();
        let root = app.source_control.root.clone().unwrap();
        app.source_control.diff_view.set_test_split(split);
        click_label(&ctx, &mut app, "main.rs");
        finish_git(&ctx, &mut app);
        let before = "    std::fs::read_to_string(path).unwrap()";
        click_label(&ctx, &mut app, before);
        assert_eq!(app.source_control.selected_lines.len(), 1);
        // An unchanged background refresh preserves the review selection.
        app.source_control.request(&ctx, None);
        finish_git(&ctx, &mut app);
        assert_eq!(app.source_control.selected_lines.len(), 1);
        click_label(&ctx, &mut app, "Stage selected (1)");
        finish_git(&ctx, &mut app);
        assert!(app.source_control.selected_lines.is_empty());
        let indexed = git.command(&root, &["show", ":main.rs"]).unwrap();
        assert!(!indexed.contains("read_to_string"));
        assert!(std::fs::read_to_string(root.join("main.rs"))
            .unwrap()
            .contains("unwrap_or_default"));
        app.source_control.select(
            &ctx,
            Selection {
                original: None,
                path: "main.rs".into(),
                kind: DiffKind::Staged,
            },
        );
        finish_git(&ctx, &mut app);
        click_label(&ctx, &mut app, before);
        click_label(&ctx, &mut app, "Unstage selected (1)");
        finish_git(&ctx, &mut app);
        assert!(git
            .command(&root, &["show", ":main.rs"])
            .unwrap()
            .contains("unwrap()"));
    }
}

#[test]
fn selecting_a_line_keeps_the_adjacent_change_in_place_in_both_layouts() {
    let size = egui::vec2(1280.0, 820.0);
    let position = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| {
                let rect = text_rect(&shape.shape, label)?.intersect(shape.clip_rect);
                rect.is_positive().then_some(rect.center())
            })
            .unwrap_or_else(|| panic!("Missing visible changed line: {label}"))
    };
    for split in [false, true] {
        let (_directory, ctx, mut app, _git) = fixture();
        app.source_control.diff_view.set_test_split(split);
        click_label(&ctx, &mut app, "main.rs");
        finish_git(&ctx, &mut app);

        let before = "    std::fs::read_to_string(path).unwrap()";
        let after = "    std::fs::read_to_string(path).unwrap_or_default()";
        let initial = frame(&ctx, &mut app, vec![]);
        let next = position(&initial, after);
        click_at(&ctx, &mut app, position(&initial, before), size);
        let selected = frame(&ctx, &mut app, vec![]);
        assert!(visible(&selected, "Stage selected (1)"));
        assert_eq!(position(&selected, after).y, next.y, "split={split}");

        let modifiers = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        for pressed in [true, false] {
            run_app_frame(
                &ctx,
                &mut app,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    focused: true,
                    events: vec![
                        egui::Event::ModifiersChanged(modifiers),
                        egui::Event::PointerMoved(next),
                        egui::Event::PointerButton {
                            pos: next,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers,
                        },
                    ],
                    ..Default::default()
                },
            );
        }
        assert_eq!(app.source_control.selected_lines.len(), 2, "split={split}");
    }
}

#[test]
fn hunk_action_fits_on_its_header_when_ui_text_is_larger_than_diff_text() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.settings.ui_font_size = 20.0;
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);

    for split in [false, true] {
        app.source_control.diff_view.set_test_split(split);
        let output = frame(&ctx, &mut app, vec![]);
        let action = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "Stage hunk" => {
                    Some(&text.galley)
                }
                _ => None,
            })
            .expect("Stage hunk is visible");
        assert_eq!(action.rows.len(), 1, "split={split}");
        assert!(!action.elided, "split={split}");
    }
}

#[test]
fn diff_layouts_shape_and_reorder_rtl_without_changing_reviewed_text() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let source = "let title = \"עברית العربية\";";
    std::fs::write(root.join("main.rs"), format!("{source}\n")).unwrap();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    for split in [false, true] {
        app.source_control.diff_view.set_test_split(split);
        let output = frame(&ctx, &mut app, vec![]);
        let galley = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == source => Some(&text.galley),
                _ => None,
            })
            .expect("The diff must render the reviewed source line");
        let glyphs = &galley.rows[0].glyphs;
        let first = source.chars().position(|c| c == 'ע').unwrap();
        assert!(
            glyphs[first].pos.x > glyphs[first + 1].pos.x,
            "Hebrew glyphs must read right to left"
        );
        let arabic = source.chars().position(|c| c == 'ا').unwrap();
        assert!(
            glyphs[arabic].pos.x > glyphs[arabic + 1].pos.x,
            "Arabic glyphs must read right to left"
        );
        assert!(app
            .source_control
            .diff
            .as_ref()
            .unwrap()
            .patch
            .contains(source));
    }
    assert_eq!(
        std::fs::read_to_string(root.join("main.rs")).unwrap(),
        format!("{source}\n")
    );
}

#[test]
fn diff_code_matches_editor_typography_syntax_and_selection_for_custom_themes() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let source = "\tfn main(){\tlet n = 42;}\n";
    std::fs::write(root.join("main.rs"), source).unwrap();
    app.leave_review();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    app.workspace.open[app.workspace.active].view.tab_size = Some(8);
    let display = hedit::advanced::Projection::new(source, 8, &[]).text;
    let line_text = display.trim_end_matches('\n');
    let find = |output: &egui::FullOutput, text: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => {
                    Some(shape.galley.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing code layout: {text:?}"))
    };
    for name in ["Hedit Ink", "Hedit Paper"] {
        let mut theme = hedit::theme::builtin(name).unwrap();
        // Nonstandard status and selection colors expose a separate Git palette.
        theme.success = hedit::theme::Rgb::new(40, 110, 210);
        theme.error = hedit::theme::Rgb::new(180, 55, 155);
        theme.selection = hedit::theme::Rgb::new(65, 75, 100);
        theme.selection_text = hedit::theme::Rgb::new(245, 246, 247);
        app.set_theme(&ctx, theme.clone());
        assert_eq!(status_color('A', &theme), theme.success.color());
        assert_eq!(status_color('D', &theme), theme.error.color());
        assert_eq!(status_color('M', &theme), theme.warning.color());
        for (size, padding) in [(14.0, 0.0), (24.0, 7.0)] {
            app.settings.font_size = size;
            app.settings.line_padding = padding;
            app.leave_review();
            let output = frame(&ctx, &mut app, vec![]);
            let editor = find(&output, &display);
            app.open_source_control(&ctx);
            finish_git(&ctx, &mut app);
            app.source_control.select(
                &ctx,
                Selection {
                    original: None,
                    path: "main.rs".into(),
                    kind: DiffKind::Working,
                },
            );
            finish_git(&ctx, &mut app);
            for split in [false, true] {
                app.source_control.diff_view.set_test_split(split);
                app.source_control.clear_line_selection();
                app.source_control.last_refresh = Instant::now();
                let output = frame(&ctx, &mut app, vec![]);
                let diff = find(&output, line_text);
                assert_eq!(editor.rows[0].rect().height(), diff.rows[0].rect().height());
                for byte in line_text.char_indices().map(|(i, _)| i) {
                    let a = editor
                        .job
                        .sections
                        .iter()
                        .find(|s| s.byte_range.contains(&egui::text::ByteIndex(byte)))
                        .unwrap();
                    let b = diff
                        .job
                        .sections
                        .iter()
                        .find(|s| s.byte_range.contains(&egui::text::ByteIndex(byte)))
                        .unwrap();
                    assert_eq!(a.format.font_id, b.format.font_id);
                    assert_eq!(
                        a.format.color, b.format.color,
                        "Syntax color at byte {byte}, {name}"
                    );
                }
                assert!(output.shapes.iter().any(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) =>
                        rect.fill == theme.success.color().gamma_multiply(0.10),
                    _ => false,
                }));
                let index = app
                    .source_control
                    .diff
                    .as_ref()
                    .unwrap()
                    .lines
                    .iter()
                    .position(|l| l.kind == '+')
                    .unwrap();
                app.source_control.selected_lines.insert(index);
                let output = frame(&ctx, &mut app, vec![]);
                let selected = find(&output, line_text);
                assert!(selected
                    .job
                    .sections
                    .iter()
                    .all(|s| s.format.color == theme.selection_text.color()));
                assert!(output.shapes.iter().any(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => rect.fill == theme.selection.color(),
                    _ => false,
                }));
            }
        }
    }
    assert_eq!(
        std::fs::read_to_string(root.join("main.rs")).unwrap(),
        source
    );
}

#[test]
fn diff_font_changes_and_zoom_stay_in_sync_with_the_editor() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let source = "fn main() { let title = \"AVATAR\"; }\n";
    std::fs::write(root.join("main.rs"), source.replace("AVATAR", "AxATAR")).unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Prepare font comparison".into(),
            amend: false,
        },
    )
    .unwrap();
    std::fs::write(root.join("main.rs"), source).unwrap();
    app.leave_review();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    app.open_source_control(&ctx);
    finish_git(&ctx, &mut app);
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    assert!(app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .any(|line| line.kind == '+' && !line.emphasis.is_empty()));
    let find = |output: &egui::FullOutput, text: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => {
                    Some(shape.galley.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing code layout: {text:?}"))
    };
    // A proportional face makes a stale family detectable through actual glyph
    // advances, even though both layouts' FontIds resolve to Monospace.
    let custom = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/fonts/NotoSans-Regular.ttf")
        .to_string_lossy()
        .into_owned();
    let mut widths = vec![];
    for face in [String::new(), custom, String::new()] {
        app.settings.font_face = face.clone();
        frame(&ctx, &mut app, vec![]);
        let start = Instant::now();
        while app.font_applied != face || app.editor_font.is_none() != face.is_empty() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Font did not load"
            );
            frame(&ctx, &mut app, vec![]);
            thread::sleep(Duration::from_millis(5));
        }
        for (scale, padding) in [(1.0, 0.0), (1.5, 6.0), (2.0, 0.0)] {
            ctx.set_pixels_per_point(scale);
            app.settings.line_padding = padding;
            for (size, event) in [
                (10.0, None),
                (14.0, None),
                (15.0, Some(key(Key::Plus, Modifiers::COMMAND))),
                (14.0, Some(key(Key::Minus, Modifiers::COMMAND))),
                (28.0, None),
            ] {
                let measure = event.is_none() && size == 14.0 && scale == 1.0;
                if event.is_none() {
                    app.settings.font_size = size;
                }
                let output = frame(&ctx, &mut app, event.into_iter().collect());
                assert!(app.source_control.open);
                assert_eq!(app.settings.font_size, size);
                let first = find(&output, source.trim_end());
                for split in [false, true] {
                    app.source_control.diff_view.set_test_split(split);
                    let output = frame(&ctx, &mut app, vec![]);
                    let diff = find(&output, source.trim_end());
                    app.leave_review();
                    let output = frame(&ctx, &mut app, vec![]);
                    let editor = find(&output, source);
                    // Compare resolved glyph metrics, not just the requested size
                    // or family: both surfaces must actually render the same face.
                    let metrics = |galley: &egui::Galley| {
                        galley.rows[0]
                            .glyphs
                            .iter()
                            .map(|glyph| {
                                (
                                    glyph.chr,
                                    glyph.pos,
                                    glyph.advance_width,
                                    glyph.line_height,
                                    glyph.font_height,
                                    glyph.uv_rect,
                                )
                            })
                            .collect::<Vec<_>>()
                    };
                    for (i, (diff, editor)) in
                        metrics(&diff).into_iter().zip(metrics(&editor)).enumerate()
                    {
                        assert_eq!(
                            diff, editor,
                            "glyph={i}, face={face}, size={size}, scale={scale}, padding={padding}, split={split}"
                        );
                    }
                    assert_eq!(diff.rows[0].glyphs.len(), editor.rows[0].glyphs.len());
                    assert_eq!(diff.rows[0].rect(), editor.rows[0].rect());
                    assert!(diff
                        .job
                        .sections
                        .iter()
                        .all(|section| { section.format.font_id == FontId::monospace(size) }));
                    app.source_control.open = true;
                }
                if measure {
                    widths.push(first.rows[0].rect().width());
                }
            }
        }
    }
    assert_ne!(
        widths[0], widths[1],
        "The custom font must change glyph metrics"
    );
    assert_eq!(
        widths[0], widths[2],
        "Restoring the built-in font must restore glyph metrics"
    );
}

#[test]
fn conflict_previews_share_editor_font_spacing_and_syntax_colors() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.settings.font_size = 24.0;
    app.settings.line_padding = 6.0;
    let current = "let current = 12;";
    let incoming = "let incoming = 34;";
    app.source_control.selection = Some(Selection {
        original: None,
        path: "main.rs".into(),
        kind: DiffKind::Conflict,
    });
    app.source_control.diff = Some(Arc::new(Diff {
        conflict: Some(git::Conflict {
            marker_width: 7,
            base: None,
            ours: Some(current.into()),
            theirs: Some(incoming.into()),
            expected: String::new(),
        }),
        ..Default::default()
    }));
    for name in ["Hedit Ink", "Hedit Paper"] {
        app.set_theme(&ctx, hedit::theme::builtin(name).unwrap());
        app.source_control.last_refresh = Instant::now();
        let output = frame(&ctx, &mut app, vec![]);
        for source in [current, incoming] {
            let galley = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == source => Some(&text.galley),
                    _ => None,
                })
                .expect("Conflict sides must render with the shared code layout");
            let font = galley.job.sections[0].format.font_id.clone();
            assert_eq!(font, FontId::monospace(24.0));
            let expected_height = ctx.fonts_mut(|f| f.row_height(&font)) + 6.0;
            assert!((galley.rows[0].rect().height() - expected_height).abs() < 0.1);
            let sample = hedit::syntax::highlight_sample(
                source,
                24.0,
                f32::INFINITY,
                hedit::syntax::Language::Rust,
                &app.theme,
            );
            for byte in source.char_indices().map(|(i, _)| i) {
                let expected = sample
                    .sections
                    .iter()
                    .find(|s| s.byte_range.contains(&egui::text::ByteIndex(byte)))
                    .unwrap();
                let actual = galley
                    .job
                    .sections
                    .iter()
                    .find(|s| s.byte_range.contains(&egui::text::ByteIndex(byte)))
                    .unwrap();
                assert_eq!(actual.format.color, expected.format.color);
            }
        }
    }
}

#[test]
fn line_selection_clears_after_a_changed_diff_and_unsaved_text_blocks_staging() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let diff = app.source_control.diff.clone().unwrap();
    let changed: Vec<_> = diff
        .lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| matches!(l.kind, '+' | '-').then_some(i))
        .collect();
    app.source_control.select_line(changed[0], &diff, false);
    app.source_control
        .select_line(*changed.last().unwrap(), &diff, true);
    assert_eq!(app.source_control.selected_lines.len(), changed.len());
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    let before = app.active().page.text.clone();
    let index = app.workspace.active;
    app.workspace.open[index]
        .page
        .text
        .push_str("\n// keep unsaved\n");
    app.workspace.edit(index, &before).unwrap();
    app.git_action(
        &ctx,
        Operation::Lines {
            selection: app.source_control.selection.clone().unwrap(),
            expected: diff.patch.clone(),
            lines: changed,
        },
    );
    assert!(!app.source_control.pending);
    assert!(app
        .source_control
        .error
        .as_ref()
        .unwrap()
        .contains("Save or close"));
    assert!(!git.snapshot(&root, 200).unwrap().files[0].staged());
    std::fs::write(root.join("main.rs"), "new saved text\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.selected_lines.is_empty());
    assert!(app.active().page.text.contains("keep unsaved"));
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Staged,
        },
    );
    finish_git(&ctx, &mut app);
    let diff = app.source_control.diff.clone().unwrap();
    let lines = diff
        .lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| matches!(l.kind, '+' | '-').then_some(i))
        .collect();
    app.git_action(
        &ctx,
        Operation::Lines {
            selection: app.source_control.selection.clone().unwrap(),
            expected: diff.patch.clone(),
            lines,
        },
    );
    assert!(
        app.source_control.pending,
        "Index-only line unstaging allows unsaved editor text"
    );
    finish_git(&ctx, &mut app);
    assert!(!git.snapshot(&root, 200).unwrap().files[0].staged());
    assert!(app.active().page.text.contains("keep unsaved"));
}

fn discard_icon_bounds(output: &egui::FullOutput) -> impl Iterator<Item = egui::Rect> + '_ {
    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
    tree.nodes.iter().filter_map(|(_, node)| {
        if node.label() != Some(ux::DISCARD_CHANGES) {
            return None;
        }
        assert_eq!(node.role(), egui::accesskit::Role::Button);
        let bounds = node.bounds().unwrap();
        let rect = egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        );
        output
            .shapes
            .iter()
            .any(|shape| {
                matches!(&shape.shape, egui::Shape::CubicBezier(curve)
                if rect.contains_rect(curve.visual_bounding_rect())
                    && shape.clip_rect.contains_rect(rect))
            })
            .then_some(rect)
    })
}

#[test]
fn change_status_marks_distinguish_staged_and_working_rows_in_both_layouts() {
    let (_directory, ctx, mut app, git) = fixture();
    ctx.enable_accesskit();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("old.txt"), "Old notes\n").unwrap();
    git.command(&root, &["add", "old.txt"]).unwrap();
    git.command(&root, &["commit", "-m", "Add old notes"])
        .unwrap();
    std::fs::remove_file(root.join("old.txt")).unwrap();
    std::fs::create_dir_all(root.join("src/nested")).unwrap();
    let added = "src/nested/new.rs";
    std::fs::write(root.join(added), "// Added to the index\n").unwrap();
    git.command(&root, &["add", added]).unwrap();
    std::fs::write(root.join(added), "// Edited after staging\n").unwrap();
    std::fs::write(root.join("notes.md"), "# Untracked notes\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);

    // At this window width the sidebar is clamped to its minimum width.
    let size = egui::vec2(640.0, 620.0);
    for tree_view in [false, true] {
        app.source_control.tree_view = tree_view;
        let output = frame_size(&ctx, &mut app, vec![], size);
        let text_bounds = |label| {
            output.shapes.iter().filter_map(move |shape| {
                text_rect(&shape.shape, label).filter(|rect| shape.clip_rect.contains_rect(*rect))
            })
        };
        let discard_buttons: Vec<_> = discard_icon_bounds(&output).collect();
        assert_eq!(discard_buttons.len(), 4);
        for (file, status) in [
            ("new.rs", "A"),
            ("new.rs", "M"),
            ("main.rs", "M"),
            ("old.txt", "D"),
            ("notes.md", "U"),
        ] {
            assert!(
                text_bounds(file).any(|name| text_bounds(status).any(|badge| {
                    ["+", "−"].into_iter().flat_map(text_bounds).any(|action| {
                        name.right() < action.left()
                            && action.right() < badge.left()
                            && (name.center().y - action.center().y).abs() < 3.0
                            && (name.center().y - badge.center().y).abs() < 3.0
                            && discard_buttons.iter().any(|discard| {
                                name.right() < discard.left()
                                    && discard.right() < action.left()
                                    && (name.center().y - discard.center().y).abs() < 3.0
                            }) == matches!(status, "M" | "D" | "U")
                    })
                })),
                "Wrong file actions between {file} and {status} (tree view: {tree_view})"
            );
        }
        let marks: Vec<_> = ["A", "M", "D", "U"]
            .into_iter()
            .flat_map(text_bounds)
            .collect();
        assert_eq!(marks.len(), 5);
        let column = marks[0].center().x;
        assert!(marks
            .iter()
            .all(|rect| (rect.center().x - column).abs() < 1.0));
    }
}

#[test]
fn notebook_discard_is_visible_from_changes_and_review_and_restores_only_the_worktree() {
    let (_directory, ctx, mut app, git) = fixture();
    ctx.enable_accesskit();
    let root = app.source_control.root.clone().unwrap();
    let name = "review.ipynb";
    let notebook = root.join(name);
    let staged = "{\"nbformat\":4,\"nbformat_minor\":5,\"metadata\":{},\"cells\":[]}\n";
    let working = staged.replace("\"metadata\":{}", "\"metadata\":{\"title\":\"Draft\"}");
    std::fs::write(&notebook, staged).unwrap();
    git.execute(&root, &Operation::Stage(vec![name.into()]))
        .unwrap();
    std::fs::write(&notebook, &working).unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);

    for (from_review, confirm) in [(false, false), (true, false), (true, true)] {
        if from_review {
            app.settings.ui_font_size = 20.0;
            app.settings.ui_density = hedit::ui_style::Density::Comfortable;
            click_label(&ctx, &mut app, "Notebook diff");
            let size = egui::vec2(720.0, 620.0);
            frame_size(&ctx, &mut app, vec![], size);
            let output = frame_size(&ctx, &mut app, vec![], size);
            assert!(app.source_control.raw_notebook.is_none());
            let discard = discard_icon_bounds(&output)
                .find(|rect| !sidebar_bounds(&ctx).contains(rect.center()))
                .expect("visible Discard action in structured notebook review");
            click_at(&ctx, &mut app, discard.center(), size);
        } else {
            let size = egui::vec2(1280.0, 800.0);
            let output = frame_size(&ctx, &mut app, vec![], size);
            let names: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| text_rect(&shape.shape, name))
                .filter(|rect| sidebar_bounds(&ctx).contains(rect.center()))
                .collect();
            let discard = discard_icon_bounds(&output)
                .find(|discard| {
                    names.iter().any(|name| {
                        name.right() < discard.left()
                            && (name.center().y - discard.center().y).abs() < 3.0
                    })
                })
                .expect("visible Discard Changes action for the notebook's working row");
            click_at(&ctx, &mut app, discard.center(), size);
        }
        finish_git(&ctx, &mut app);

        assert!(matches!(
            app.source_control.prompt.as_ref(),
            Some(Prompt::Confirm {
                operation: Operation::Discard { selection, expected, .. }, ..
            }) if selection.path == Path::new(name)
                && selection.kind == DiffKind::Working
                && expected.contains("Draft")
        ));
        assert_eq!(std::fs::read_to_string(&notebook).unwrap(), working);
        click_label(
            &ctx,
            &mut app,
            if confirm { "Discard changes" } else { "Cancel" },
        );
        finish_git(&ctx, &mut app);
        assert_eq!(
            std::fs::read_to_string(&notebook).unwrap(),
            if confirm { staged } else { &working },
        );
        if !confirm {
            assert!(!app.workspace.store.directory().join("git-backups").exists());
        }
    }

    assert_eq!(
        git.command(&root, &["show", ":review.ipynb"]).unwrap(),
        staged
    );
    let backups = app.workspace.store.directory().join("git-backups");
    let mut backups = std::fs::read_dir(backups).unwrap();
    let backup = backups.next().unwrap().unwrap().path();
    assert_eq!(std::fs::read_to_string(backup).unwrap(), working);
    assert!(backups.next().is_none());
}

#[test]
fn discard_reports_unsaved_editor_changes_before_opening_a_confirmation() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let file = root.join("main.rs");
    let saved = std::fs::read_to_string(&file).unwrap();
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    let index = app.workspace.active;
    app.workspace.open[index].page.text.push_str("// unsaved\n");
    app.workspace.edit(index, &saved).unwrap();

    app.git_request_discard(
        &ctx,
        Selection {
            path: "main.rs".into(),
            original: None,
            kind: DiffKind::Working,
        },
    );
    assert!(app.source_control.prompt.is_none());
    assert!(!app.source_control.pending);
    assert!(app
        .source_control
        .error
        .as_ref()
        .unwrap()
        .contains("Save or close"));
    assert!(app.active().page.text.ends_with("// unsaved\n"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    assert!(!git.snapshot(&root, 10).unwrap().files[0].staged());
    assert!(!app.workspace.store.directory().join("git-backups").exists());
}

#[test]
fn discarding_the_only_change_for_a_file_closes_its_diff_preview() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("another.txt"), "Another change\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);

    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    assert!(!app.source_control.diff_tabs.is_empty());
    let selection = app.source_control.selection.clone().unwrap();
    app.git_request_discard(&ctx, selection);
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "Discard changes");
    finish_git(&ctx, &mut app);

    assert!(!git
        .snapshot(&root, 10)
        .unwrap()
        .files
        .iter()
        .any(|file| file.path == Path::new("main.rs")));
    assert!(app.source_control.diff_tabs.is_empty());
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Git review"));
    assert!(visible(&output, "1 change ready to review"));
}

#[test]
fn source_control_commit_is_filled_and_remote_actions_are_outlined() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    let root = app.source_control.root.as_ref().unwrap();
    std::fs::write(root.join("next.txt"), "A second change\n").unwrap();
    app.source_control.draft = "Review two files".into();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let output = frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(egui::pos2(700.0, 400.0))],
    );
    let bounds = |label| {
        output
            .shapes
            .iter()
            .filter_map(|shape| text_rect(&shape.shape, label))
            .find(|rect| sidebar_bounds(&ctx).contains(rect.center()))
            .unwrap_or_else(|| panic!("Missing Source Control label {label}"))
    };
    let first = bounds("main.rs");
    let next = bounds("next.txt");
    assert_eq!(next.center().y - first.center().y, 22.0);
    let target = |output: &egui::FullOutput, label| {
        let rect = accessible_node(output, label).bounds().unwrap();
        egui::Rect::from_min_max(
            egui::pos2(rect.x0 as f32, rect.y0 as f32),
            egui::pos2(rect.x1 as f32, rect.y1 as f32),
        )
    };
    let primary = target(&output, "Commit");
    assert!((primary.height() - 28.0).abs() <= 1.0, "{primary:?}");
    let inline = target(&output, "Stage Changes");
    assert_eq!(inline.size(), egui::Vec2::splat(20.0));
    assert!(inline.left() > first.right() && inline.right() < bounds("M").left());
    let painted_frame = |output: &egui::FullOutput, button: egui::Rect| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.rect.contains(button.center())
                    && (rect.rect.width() - button.width()).abs() < 3.0
                    && (rect.rect.height() - button.height()).abs() < 3.0
                    && (rect.fill.a() > 0 || rect.stroke.color.a() > 0) =>
            {
                Some((rect.fill, rect.stroke))
            }
            _ => None,
        })
    };
    let (fill, stroke) = painted_frame(&output, primary).expect("commit fill");
    assert_eq!(fill, app.theme.accent.color());
    assert_eq!(stroke, egui::Stroke::NONE);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(primary.center())],
    );
    let hovered = frame(&ctx, &mut app, vec![]);
    assert_eq!(target(&hovered, "Commit"), primary);
    let (fill, stroke) = painted_frame(&hovered, primary).expect("commit hover fill");
    assert_ne!(fill, app.theme.accent.color());
    assert_eq!(stroke, egui::Stroke::NONE);

    Arc::make_mut(app.source_control.snapshot.as_mut().unwrap())
        .files
        .clear();
    let output = frame(&ctx, &mut app, vec![]);
    let publish = target(&output, "Publish Branch");
    let (fill, stroke) = painted_frame(&output, publish).expect("publish outline");
    assert_eq!(fill, egui::Color32::TRANSPARENT);
    assert_eq!(stroke.color, app.theme.border.color());
}

#[test]
fn narrow_sidebar_section_labels_do_not_overlap_their_actions() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.as_deref().unwrap();
    git.command(root, &["add", "main.rs"]).unwrap();
    std::fs::write(root.join("main.rs"), "// after staging\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    app.settings.ui_font_size = 20.0;
    app.settings.ui_density = hedit::ui_style::Density::Comfortable;
    let size = egui::vec2(720.0, 620.0);
    frame_size(&ctx, &mut app, vec![], size);
    let output = frame_size(&ctx, &mut app, vec![], size);
    let bounds = |labels: &[&str]| {
        output
            .shapes
            .iter()
            .find_map(|shape| {
                labels.iter().find_map(|label| {
                    text_rect(&shape.shape, label).filter(|rect| {
                        sidebar_bounds(&ctx).contains(rect.center())
                            && shape.clip_rect.contains_rect(*rect)
                    })
                })
            })
            .unwrap_or_else(|| panic!("Missing visible sidebar label {labels:?}"))
    };
    for (heading, action) in [
        (&["Staged Changes", "Staged"][..], "Unstage all"),
        (&["Unstaged Changes", "Unstaged"][..], "Stage all"),
        (&["Source Control Graph", "Graph"][..], "Refs"),
    ] {
        let label = bounds(heading);
        let button = bounds(&[action]);
        assert!(label.right() < button.left());
        assert!((label.center().y - button.center().y).abs() < 5.0);
    }
}

#[test]
fn sidebar_tabs_keep_history_branches_remotes_and_stashes_reachable() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.command(&root, &["branch", "topic"]).unwrap();
    git.command(&root, &["remote", "add", "example", "."])
        .unwrap();
    git.execute(&root, &Operation::Stash("Review stash".into()))
        .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);

    click_label(&ctx, &mut app, "History");
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::History);
    assert!(visible(
        &frame(&ctx, &mut app, vec![]),
        "Read project notes"
    ));

    click_label(&ctx, &mut app, "Branches");
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::Branches);
    let output = frame(&ctx, &mut app, vec![]);
    for label in [
        "Create Branch from",
        "Worktrees",
        "Switch",
        "Actions",
        "Remotes",
        "example",
        "Fetch",
        "Add remote…",
    ] {
        assert!(visible(&output, label), "Missing {label}");
    }

    click_label(&ctx, &mut app, "Stashes");
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::Stashes);
    let output = frame(&ctx, &mut app, vec![]);
    for label in ["Stash options", "Preview", "Apply", "Drop…"] {
        assert!(visible(&output, label), "Missing {label}");
    }
}

#[test]
fn periodic_refresh_waits_for_the_worktrees_menu_to_close() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.visit(&ctx, View::Branches, false);
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "Worktrees");
    assert!(visible(
        &frame(&ctx, &mut app, vec![]),
        "Create Worktree..."
    ));

    app.source_control.last_refresh = Instant::now() - Duration::from_secs(5);
    app.poll_source_control(&ctx);
    assert!(!app.source_control.pending);
    assert!(app.source_control.refresh_due(&ctx).is_none());
    assert!(visible(
        &frame(&ctx, &mut app, vec![]),
        "Create Worktree..."
    ));

    egui::Popup::close_all(&ctx);
    app.poll_source_control(&ctx);
    assert!(app.source_control.pending);
    finish_git(&ctx, &mut app);
}

#[test]
fn branch_switch_does_not_move_during_fetch_feedback() {
    let (_directory, ctx, mut app, git) = fixture();
    ctx.enable_accesskit();
    let root = app.source_control.root.clone().unwrap();
    git.command(&root, &["branch", "topic"]).unwrap();
    git.command(&root, &["remote", "add", "example", "."])
        .unwrap();
    app.close_git_review(&ctx);
    app.source_control.visit(&ctx, View::Branches, false);
    finish_git(&ctx, &mut app);

    let switch = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| {
                text_rect(&shape.shape, "Switch").filter(|rect| {
                    shape.clip_rect.contains_rect(*rect)
                        && sidebar_bounds(&ctx).contains(rect.center())
                })
            })
            .expect("Visible Switch action in the sidebar")
    };
    let before = switch(&frame(&ctx, &mut app, vec![]));

    // Hold the activity state to test the busy frame without racing the local fetch.
    app.source_control.pending = true;
    app.source_control.ux.activity = Some("Fetching remotes…");
    let busy = frame(&ctx, &mut app, vec![]);
    assert_eq!(switch(&busy), before);
    assert!(visible(&busy, "Cancel"));
    click_label(&ctx, &mut app, "Cancel");
    assert!(app.source_control.cancel.load(Ordering::Relaxed));
    app.source_control.pending = false;
    app.source_control.ux.activity = None;

    app.git_action(&ctx, Operation::Fetch);
    finish_git(&ctx, &mut app);
    let result = frame(&ctx, &mut app, vec![]);
    assert_eq!(switch(&result), before);
    assert_eq!(
        app.source_control.ux.notice,
        Some("Remote references updated")
    );
    let dismiss = accessible_node(&result, "Dismiss Git result")
        .bounds()
        .unwrap();
    click_at(
        &ctx,
        &mut app,
        egui::pos2(
            ((dismiss.x0 + dismiss.x1) / 2.0) as f32,
            ((dismiss.y0 + dismiss.y1) / 2.0) as f32,
        ),
        egui::vec2(1280.0, 820.0),
    );
    assert!(app.source_control.ux.notice.is_none());
    assert_eq!(switch(&frame(&ctx, &mut app, vec![])), before);
}

#[test]
fn large_git_actions_fit_the_sidebar_and_drop_starts_on_cancel() {
    let (_directory, ctx, mut app, git) = fixture();
    ctx.enable_accesskit();
    app.settings.ui_font_size = 20.0;
    app.settings.ui_density = hedit::ui_style::Density::Comfortable;
    let size = egui::vec2(720.0, 620.0);
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], size);
    }
    let output = frame_size(&ctx, &mut app, vec![], size);
    let sidebar = sidebar_bounds(&ctx);
    let commit = accessible_node(&output, "Commit").bounds().unwrap();
    let choices = accessible_node(&output, "Commit Actions").bounds().unwrap();
    assert!(commit.height() >= 35.0 && choices.height() >= 35.0);
    assert!(choices.width() >= 35.0 && commit.x1 <= choices.x0);
    assert!(choices.x1 <= f64::from(sidebar.right()));

    let root = app.source_control.root.clone().unwrap();
    git.execute(&root, &Operation::Stash("Review this stash".into()))
        .unwrap();
    app.source_control.visit(&ctx, View::Stashes, false);
    finish_git(&ctx, &mut app);
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], size);
    }
    let output = frame_size(&ctx, &mut app, vec![], size);
    for label in ["Preview", "Pop...", "Apply", "Drop…"] {
        let rect = accessible_node(&output, label).bounds().unwrap();
        assert!(
            rect.x1 <= f64::from(sidebar_bounds(&ctx).right()),
            "{label} {rect:?}"
        );
        assert!(rect.height() >= 35.0, "{label} {rect:?}");
    }
    let drop = output
        .shapes
        .iter()
        .find_map(|s| text_rect(&s.shape, "Drop…").filter(|r| s.clip_rect.contains_rect(*r)))
        .unwrap();
    click_at(&ctx, &mut app, drop.center(), size);
    frame_size(&ctx, &mut app, vec![], size);
    let output = frame_size(&ctx, &mut app, vec![], size);
    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
    let (_, focus) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(focus.label(), Some("Cancel"));
    frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], size);
    assert!(app.source_control.prompt.is_none());
    assert!(!app.source_control.pending);
    assert_eq!(git.snapshot(&root, 10).unwrap().stashes.len(), 1);
}

#[test]
fn file_tree_collapses_filters_and_keeps_duplicate_names_distinct() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.tree_view = true;
    let root = app.source_control.root.clone().unwrap();
    for (folder, text) in [("src/nested", "source\n"), ("tests/nested", "test\n")] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("same.rs"), text).unwrap();
    }
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "src/nested  (1)");
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "tests/nested  (1)"));
    app.source_control.filter = "src/nested".into();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!visible(&output, "tests/nested  (1)"));
    open_git_menu(&ctx, &mut app, &["View & Sort", "View as List"]);
    app.source_control.filter.clear();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "same.rs"));
    assert!(visible(&output, "src/nested"));
    assert!(visible(&output, "tests/nested"));
    click_label(&ctx, &mut app, "src/nested");
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        PathBuf::from("src/nested/same.rs")
    );
}

#[test]
fn large_changed_file_trees_only_paint_visible_rows_and_filter_hidden_files() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.tree_view = true;
    let mut snapshot = (**app.source_control.snapshot.as_ref().unwrap()).clone();
    snapshot.files = (0..10_000)
        .map(|i| FileStatus {
            path: format!("generated/file-{i:05}.rs").into(),
            original: None,
            index: '.',
            worktree: 'M',
            conflict: false,
        })
        .collect();
    app.source_control.snapshot = Some(Arc::new(snapshot));
    let output = frame(&ctx, &mut app, vec![]);
    let painted = output
        .shapes
        .iter()
        .filter(|shape| match &shape.shape {
            egui::Shape::Text(text) => text.galley.job.text.starts_with("file-"),
            _ => false,
        })
        .count();
    assert!(
        painted > 0 && painted < 50,
        "Only visible rows should be painted, got {painted}"
    );
    app.source_control.filter = "file-09999".into();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "file-09999.rs"));
    assert!(!visible(&output, "file-00000.rs"));
}

#[test]
fn changes_groups_scroll_below_the_commit_controls_and_above_the_graph() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.tree_view = true;
    let mut snapshot = (**app.source_control.snapshot.as_ref().unwrap()).clone();
    snapshot.files.extend((0..100).map(|index| FileStatus {
        path: format!("staged/{index:03}.rs").into(),
        original: None,
        index: 'A',
        worktree: '.',
        conflict: false,
    }));
    app.source_control.snapshot = Some(Arc::new(snapshot));
    let size = egui::vec2(800.0, 600.0);
    let initial = frame_size(&ctx, &mut app, vec![], size);
    assert!(visible(&initial, "Staged Changes"));
    assert!(!visible(&initial, "main.rs"));
    let commit_bounds = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| {
                let rect = text_rect(&shape.shape, "Commit")?;
                shape.clip_rect.contains_rect(rect).then_some(rect)
            })
            .expect("visible Commit button")
    };
    let initial_commit = commit_bounds(&initial);
    let pos = initial
        .shapes
        .iter()
        .find_map(|shape| text_rect(&shape.shape, "staged  (100)"))
        .unwrap()
        .center();
    let mut scrolled = initial;
    for _ in 0..24 {
        app.source_control.last_refresh = Instant::now();
        scrolled = frame_size(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -12.0),
                    modifiers: Modifiers::NONE,
                },
            ],
            size,
        );
        if visible(&scrolled, "main.rs") {
            break;
        }
    }
    assert!(visible(&scrolled, "Unstaged Changes"));
    assert!(visible(&scrolled, "main.rs"));
    assert!(visible(&scrolled, "Source Control"));
    assert!(visible(&scrolled, "Source Control Graph"));
    assert_eq!(commit_bounds(&scrolled), initial_commit);
}

#[test]
fn compact_changes_list_stays_above_the_graph_with_two_repositories() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.settings.show_activity_bar = true;
    let mut snapshot = (**app.source_control.snapshot.as_ref().unwrap()).clone();
    app.source_control.repos.push(snapshot.root.join("second"));
    snapshot.files.extend((0..5).map(|index| FileStatus {
        path: format!("note-{index}.txt").into(),
        original: None,
        index: '.',
        worktree: 'M',
        conflict: false,
    }));
    app.source_control.snapshot = Some(Arc::new(snapshot));
    let size = egui::vec2(760.0, 530.0);
    frame_size(&ctx, &mut app, vec![], size);
    let output = frame_size(&ctx, &mut app, vec![], size);
    let graph = output
        .shapes
        .iter()
        .find(|shape| text_rect(&shape.shape, "Source Control Graph").is_some())
        .expect("visible graph heading")
        .clip_rect;
    let changes = output
        .shapes
        .iter()
        .find(|shape| text_rect(&shape.shape, "Unstaged Changes").is_some())
        .expect("visible changes heading")
        .clip_rect;
    assert!(
        changes.bottom() <= graph.top(),
        "{changes:?} overlaps {graph:?}"
    );
    assert!(visible(&output, "main.rs"));
    let mut scrolled = output;
    for _ in 0..8 {
        scrolled = frame_size(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(changes.center()),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -4.0),
                    modifiers: Modifiers::NONE,
                },
            ],
            size,
        );
        if visible(&scrolled, "note-4.txt") {
            break;
        }
    }
    assert!(visible(&scrolled, "note-4.txt"));
}

#[test]
fn large_type_keeps_the_changes_actions_visible_in_a_short_window() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    app.settings.show_activity_bar = true;
    app.settings.ui_font_size = 20.0;
    let root = app.source_control.root.as_ref().unwrap();
    app.source_control.repos.push(root.join("second"));

    let size = egui::vec2(720.0, 530.0);
    frame_size(&ctx, &mut app, vec![], size);
    let output = frame_size(&ctx, &mut app, vec![], size);
    assert!(app.source_control.ux.graph_limited);
    assert!(visible(&output, "Unstaged") || visible(&output, "Unstaged Changes"));
    assert!(discard_icon_bounds(&output).any(|rect| sidebar_bounds(&ctx).contains_rect(rect)));

    frame_size(&ctx, &mut app, vec![], egui::vec2(1280.0, 820.0));
    assert!(!app.source_control.ux.graph_limited);
    assert!(!app.source_control.ux.graph_collapsed);
}

#[test]
fn collapsed_changes_reveal_filter_matches_and_restore_the_group_state() {
    let (_directory, ctx, mut app, _git) = fixture();
    click_label(&ctx, &mut app, "Unstaged Changes");
    assert!(!visible(&frame(&ctx, &mut app, vec![]), "main.rs"));
    app.source_control.filter = "main".into();
    assert!(visible(&frame(&ctx, &mut app, vec![]), "main.rs"));
    app.source_control.filter.clear();
    assert!(!visible(&frame(&ctx, &mut app, vec![]), "main.rs"));
    open_git_menu(&ctx, &mut app, &["View & Sort", "Expand All"]);
    assert!(visible(&frame(&ctx, &mut app, vec![]), "main.rs"));
}

#[test]
fn review_switches_between_staged_and_unstaged_diffs_for_the_same_file() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    let staged = std::fs::read_to_string(root.join("main.rs")).unwrap();
    std::fs::write(
        root.join("main.rs"),
        format!("{staged}\n// after staging\n"),
    )
    .unwrap();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Staged,
        },
    );
    finish_git(&ctx, &mut app);
    assert!(!app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("after staging"));
    click_label(&ctx, &mut app, "Unstaged");
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().kind,
        DiffKind::Working
    );
    assert!(app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("+// after staging"));
    click_label(&ctx, &mut app, "Staged");
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().kind,
        DiffKind::Staged
    );
    assert!(!app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("after staging"));
}

#[test]
fn sidebar_stages_and_commits_saved_files_and_preserves_the_editor() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let revision = app.active().page.info.revision;
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Source Control"));
    assert!(!visible(&output, "OPEN FILES"));
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    assert!(app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("+    std::fs::read_to_string(path).unwrap_or_default()"));
    click_label(&ctx, &mut app, "Stage file");
    finish_git(&ctx, &mut app);
    assert!(git.snapshot(&root, 200).unwrap().files[0].staged());
    // The commit form stays available after leaving the diff tab.
    app.select_tab(app.workspace.active);
    click_label(&ctx, &mut app, "Message");
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("Avoid a panic while loading note".into())],
    );
    assert!(!app.source_control.open);
    let output = frame(&ctx, &mut app, vec![]);
    let commit_pos = output
        .shapes
        .iter()
        .find_map(|shape| text_rect(&shape.shape, "Commit"))
        .unwrap()
        .center();
    let pointer_button = |pressed| egui::Event::PointerButton {
        pos: commit_pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("s".into()),
            egui::Event::PointerMoved(commit_pos),
            pointer_button(true),
        ],
    );
    frame(&ctx, &mut app, vec![pointer_button(false)]);
    finish_git(&ctx, &mut app);
    assert!(git.snapshot(&root, 200).unwrap().files.is_empty());
    assert_eq!(
        git.history(&root, 200).unwrap()[0].subject,
        "Avoid a panic while loading notes"
    );
    assert!(app.source_control.draft.is_empty());
    assert!(!app.source_control.open);
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Commit created"));
    assert_eq!(app.active().page.info.revision, revision);
    click_label(&ctx, &mut app, "Files");
    assert_eq!(app.sidebar, workbench_navigation::Sidebar::Files);
    assert!(
        app.workspace.closed.is_empty(),
        "Git view must not create Closed Files entries"
    );
}

#[test]
fn sidebar_separates_staged_edits_and_stages_only_filter_matches() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    let staged = git.command(&root, &["show", ":main.rs"]).unwrap();
    let working = format!("{staged}\n// later edit\n");
    std::fs::write(root.join("main.rs"), &working).unwrap();
    std::fs::write(root.join("draft.txt"), "Draft").unwrap();
    app.leave_review();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Staged Changes"));
    assert!(visible(&output, "Unstaged Changes"));

    click_label(&ctx, &mut app, "Message");
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("Commit only the staged version".into()),
            key(Key::Enter, Modifiers::COMMAND),
        ],
    );
    finish_git(&ctx, &mut app);
    assert_eq!(
        git.command(&root, &["show", "HEAD:main.rs"]).unwrap(),
        staged
    );
    assert_eq!(
        std::fs::read_to_string(root.join("main.rs")).unwrap(),
        working
    );
    assert!(!app.source_control.open);

    app.source_control.filter = "draft.txt".into();
    click_group_action(&ctx, &mut app, "Unstaged Changes", "Stage matches");
    finish_git(&ctx, &mut app);
    let status = git.status_files(&root).unwrap();
    assert!(status
        .iter()
        .any(|f| f.path == Path::new("draft.txt") && f.staged()));
    assert!(status
        .iter()
        .any(|f| f.path == Path::new("main.rs") && f.working() && !f.staged()));
}

#[test]
fn committing_without_staged_files_asks_before_staging_the_displayed_changes() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let before = git.resolve_commit(&root, "HEAD").unwrap();
    app.source_control.draft = "Commit the reviewed files".into();

    click_label(&ctx, &mut app, "Commit");
    finish_git(&ctx, &mut app);
    assert!(matches!(
        app.source_control.prompt,
        Some(Prompt::Confirm { .. })
    ));
    click_label(&ctx, &mut app, "Cancel");
    assert_eq!(git.resolve_commit(&root, "HEAD").unwrap(), before);
    assert!(git
        .status_files(&root)
        .unwrap()
        .iter()
        .all(|file| !file.staged()));
    assert_eq!(app.source_control.draft, "Commit the reviewed files");

    click_label(&ctx, &mut app, "Commit");
    finish_git(&ctx, &mut app);
    std::fs::write(root.join("new.txt"), "Outside the reviewed changes").unwrap();
    click_label(&ctx, &mut app, "Stage and Commit");
    finish_git(&ctx, &mut app);
    let files = git.status_files(&root).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, Path::new("new.txt"));
    assert!(files[0].untracked());
    assert_eq!(
        git.history(&root, 1).unwrap()[0].subject,
        "Commit the reviewed files"
    );
    assert!(app.source_control.draft.is_empty());
}

#[test]
fn staging_edits_to_a_renamed_file_keeps_both_sides_of_the_index_rename() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.command(&root, &["mv", "main.rs", "renamed.rs"])
        .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    click_group_action(&ctx, &mut app, "Unstaged Changes", "Stage all");
    finish_git(&ctx, &mut app);
    let files = git.status_files(&root).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].index, 'R');
    assert_eq!(files[0].worktree, '.');
    click_group_action(&ctx, &mut app, "Staged Changes", "Unstage all");
    finish_git(&ctx, &mut app);
    assert!(git
        .status_files(&root)
        .unwrap()
        .iter()
        .all(|file| !file.staged()));
    assert!(root.join("renamed.rs").is_file());
}

#[test]
fn recreated_file_can_be_reviewed_separately_from_its_staged_deletion() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.command(&root, &["rm", "-f", "--", "main.rs"]).unwrap();
    std::fs::write(root.join("main.rs"), "Recreated file\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.snapshot.as_ref().unwrap().files.len(), 2);
    let selection = Selection {
        original: None,
        path: "main.rs".into(),
        kind: DiffKind::Untracked,
    };
    app.source_control.select(&ctx, selection.clone());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.selection, Some(selection));
    assert!(app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("+Recreated file"));
}

#[test]
fn opening_a_deleted_file_from_git_keeps_the_diff_and_does_not_create_a_tab() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.command(&root, &["rm", "-f", "--", "main.rs"]).unwrap();
    let selection = Selection {
        original: None,
        path: "main.rs".into(),
        kind: DiffKind::Staged,
    };
    app.source_control.select(&ctx, selection.clone());
    finish_git(&ctx, &mut app);
    let tabs = app.workspace.open.len();

    app.git_open_file(&ctx, &selection.path);
    let start = Instant::now();
    while app.opens.pending() {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.is_some());
    assert!(app.source_control.open);
    assert_eq!(app.source_control.selection, Some(selection));
    assert_eq!(app.workspace.open.len(), tabs);
    assert!(!root.join("main.rs").exists());
}

#[test]
fn discovery_prefers_the_active_file_and_adds_new_workspace_repositories() {
    let (directory, ctx, mut app, git) = fixture();
    let active_root = app.source_control.root.clone().unwrap();
    let earlier = directory.path().join("first");
    let later = directory.path().join("later");
    for root in [&earlier, &later] {
        std::fs::create_dir(root).unwrap();
        git.command(root, &["init", "-b", "main"]).unwrap();
    }
    app.open(&ctx, Some(active_root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    app.source_control = SourceControl::default();
    let folder = |root: &Path| hedit::session::FolderView {
        path: root.to_string_lossy().into_owned(),
        visible: true,
        collapsed: false,
        expanded: vec![],
    };
    app.workspace.folders = vec![folder(&earlier), folder(&active_root)];
    app.execute(&ctx, Command::SourceControl);
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.root.as_deref(),
        Some(active_root.as_path())
    );
    let earlier = git.discover(&earlier).unwrap();
    assert!(app.source_control.repos.contains(&earlier));

    app.workspace.folders.push(folder(&later));
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.root.as_deref(),
        Some(active_root.as_path())
    );
    assert!(app
        .source_control
        .repos
        .contains(&git.discover(&later).unwrap()));
}

#[test]
fn discovery_keeps_new_repositories_when_the_selected_repository_disappears() {
    let (directory, ctx, mut app, git) = fixture();
    let selected = app.source_control.root.clone().unwrap();
    let available = directory.path().join("available");
    std::fs::create_dir(&available).unwrap();
    git.command(&available, &["init", "-b", "main"]).unwrap();
    let available = git.discover(&available).unwrap();
    std::fs::rename(selected.join(".git"), directory.path().join("old-metadata")).unwrap();
    app.workspace.folders.push(hedit::session::FolderView {
        path: available.to_string_lossy().into_owned(),
        visible: true,
        collapsed: false,
        expanded: vec![],
    });

    finish_git(&ctx, &mut app);
    assert!(app.source_control.snapshot.is_none());
    assert!(app.source_control.repos.contains(&available));
    app.source_control.change_root(&ctx, available.clone());
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.snapshot.as_ref().unwrap().root,
        available
    );
}

#[cfg(unix)]
#[test]
fn a_failed_commit_is_visible_in_the_sidebar_and_keeps_the_draft_and_index() {
    use std::os::unix::fs::PermissionsExt;

    let (directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let hooks = directory.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho 'Check the commit hook' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    git.command(
        &root,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    )
    .unwrap();
    let before = git.resolve_commit(&root, "HEAD").unwrap();
    app.leave_review();
    click_group_action(&ctx, &mut app, "Unstaged Changes", "Stage all");
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "Message");
    let message = "Keep this message after failure";
    frame(&ctx, &mut app, vec![egui::Event::Text(message.into())]);
    click_label(&ctx, &mut app, "Commit");
    finish_git(&ctx, &mut app);

    let output = frame(&ctx, &mut app, vec![]);
    let error = app
        .source_control
        .error
        .as_deref()
        .expect("commit rejection");
    assert!(error.contains("Check the commit hook"), "{error}");
    assert!(visible(&output, "Git error"));
    assert_eq!(app.source_control.draft, message);
    assert_eq!(git.resolve_commit(&root, "HEAD").unwrap(), before);
    assert!(git.status_files(&root).unwrap()[0].staged());
    assert!(!app.source_control.open);
}

#[test]
fn unsaved_buffers_block_staging_and_worktree_changes_without_losing_text() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    let index = app.workspace.active;
    let before = app.active().page.text.clone();
    app.workspace.open[index]
        .page
        .text
        .push_str("\n// unsaved note\n");
    app.workspace.edit(index, &before).unwrap();
    let text = app.active().page.text.clone();
    app.git_action(&ctx, Operation::Stage(vec!["main.rs".into()]));
    assert!(!app.source_control.pending);
    assert!(app
        .source_control
        .error
        .as_ref()
        .unwrap()
        .contains("Save or close"));
    assert!(!git.snapshot(&root, 200).unwrap().files[0].staged());
    app.git_action(&ctx, Operation::CreateBranch("feature".into()));
    assert_eq!(git.snapshot(&root, 200).unwrap().branch, "main");
    assert_eq!(app.active().page.text, text);
    assert!(app.active().page.info.dirty);
}

#[test]
fn branch_prompt_cancel_escape_and_create_have_distinct_outcomes() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.source_control.view = View::Branches;
    app.source_control.prompt = Some(Prompt::Branch("cancelled".into()));
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Cancel");
    assert!(app.source_control.prompt.is_none());
    assert!(!app.source_control.pending);
    app.source_control.prompt = Some(Prompt::Branch("escaped".into()));
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.source_control.prompt.is_none());
    app.source_control.prompt = Some(Prompt::Branch("feature".into()));
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Create");
    finish_git(&ctx, &mut app);
    assert_eq!(git.snapshot(&root, 200).unwrap().branch, "feature");
}

#[test]
fn source_control_history_and_compact_layout_keep_actions_visible() {
    let (_directory, ctx, mut app, _git) = fixture();
    for name in ["Hedit Ink", "Hedit Paper"] {
        app.set_theme(&ctx, hedit::theme::builtin(name).unwrap());
        for size in [egui::vec2(1280.0, 820.0), egui::vec2(800.0, 600.0)] {
            let output = frame_size(&ctx, &mut app, vec![], size);
            assert!(visible(&output, "Commit"));
            assert!(visible(&output, "Source Control"));
        }
    }
    app.source_control.view = View::History;
    let commit = app.source_control.snapshot.as_ref().unwrap().commits[0]
        .oid
        .clone();
    app.source_control.commit = Some(commit);
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.files.len(), 1);
    assert!(app.source_control.body.contains("Read project notes"));
    let output = frame(&ctx, &mut app, vec![]);
    assert!(
        visible(&output, "A"),
        "Commit review must show the file's added status"
    );
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    assert!(app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("+use std::path::Path;"));
}

#[test]
fn shortcut_close_and_commit_drafts_preserve_editor_state() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.source_control.draft = "Keep this message across restarts".into();
    let mut storage = Storage::default();
    app.source_control.tree_view = false;
    app.source_control.save(&mut storage);
    assert!(!SourceControl::load(Some(&storage)).tree_view);
    assert_eq!(
        SourceControl::load(Some(&storage))
            .drafts
            .get(&root)
            .unwrap(),
        "Keep this message across restarts"
    );
    let count = app.workspace.open.len();
    frame(&ctx, &mut app, vec![key(Key::W, Modifiers::COMMAND)]);
    assert!(!app.source_control.open);
    assert_eq!(app.workspace.open.len(), count);
    frame(
        &ctx,
        &mut app,
        vec![key(Key::G, Modifiers::COMMAND | Modifiers::SHIFT)],
    );
    assert_eq!(app.sidebar, workbench_navigation::Sidebar::SourceControl);
    assert!(!app.source_control.open);
    assert!(!app.goto_open);
    finish_git(&ctx, &mut app);
    app.source_control.draft.clear();
    app.source_control.save(&mut storage);
    assert!(!SourceControl::load(Some(&storage))
        .drafts
        .contains_key(&root));
}

#[test]
fn workspace_switcher_preserves_drafts_and_files_across_themes_and_small_sidebars() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.settings.show_activity_bar = false;
    app.source_control.draft = "Keep my commit message".into();
    let id = app.active().view.id;
    for theme in ["Hedit Ink", "Hedit Paper"] {
        app.set_theme(&ctx, hedit::theme::builtin(theme).unwrap());
        click_label(&ctx, &mut app, "Files");
        assert_eq!(app.sidebar, workbench_navigation::Sidebar::Files);
        // Repaint after the mode switch so the Files panel has settled.
        frame(&ctx, &mut app, vec![]);
        click_label(&ctx, &mut app, "Source Control");
        finish_git(&ctx, &mut app);
        assert!(app.source_control.open);
        assert_eq!(app.source_control.draft, "Keep my commit message");
        assert_eq!(app.active().view.id, id);
        assert!(app.workspace.closed.is_empty());
    }
    click_label(&ctx, &mut app, "Files");
    app.start_test_job(None);
    click_label(&ctx, &mut app, "Source Control");
    assert_eq!(app.sidebar, workbench_navigation::Sidebar::Files);
    app.clear_test_job();
    click_label(&ctx, &mut app, "Source Control");
    finish_git(&ctx, &mut app);
    assert_eq!(app.sidebar, workbench_navigation::Sidebar::SourceControl);
    assert_eq!(app.source_control.draft, "Keep my commit message");
    // Fallback navigation remains inside a sidebar at its minimum width.
    let output = crate::app::tests::run_pass(
        &ctx,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(160.0, 80.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show_in_context(ctx, |ui| {
                app.workspace_header(ui, true);
            });
        },
    );
    assert!(visible(&output, "Files"));
    assert!(visible(&output, "Git"));
    assert!(output.shapes.iter().any(|shape| match &shape.shape {
        egui::Shape::Mesh(mesh)
            if hedit::icons::Icon::Remote.matches_texture(&ctx, mesh.texture_id) =>
        {
            shape.clip_rect.contains_rect(mesh.calc_bounds())
        }
        _ => false,
    }));
}

#[test]
fn staging_unstaging_and_committing_keep_the_selected_comparison_accurate() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("note.txt"), "new note\n").unwrap();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "note.txt".into(),
            kind: DiffKind::Untracked,
        },
    );
    finish_git(&ctx, &mut app);
    for (operation, kind) in [
        (Operation::Stage(vec!["note.txt".into()]), DiffKind::Staged),
        (
            Operation::Unstage(vec!["note.txt".into()]),
            DiffKind::Untracked,
        ),
        (Operation::Stage(vec!["note.txt".into()]), DiffKind::Staged),
    ] {
        app.git_action(&ctx, operation);
        finish_git(&ctx, &mut app);
        assert_eq!(app.source_control.selection.as_ref().unwrap().kind, kind);
        assert!(
            app.source_control.error.is_none(),
            "{:?}",
            app.source_control.error
        );
    }
    app.git_action(
        &ctx,
        Operation::Commit {
            message: "Add note".into(),
            amend: false,
        },
    );
    finish_git(&ctx, &mut app);
    assert!(app.source_control.selection.is_none());
    assert!(app.source_control.diff.is_none());
    assert!(app.source_control.error.is_none());
}

#[test]
fn index_only_hunk_unstage_keeps_unsaved_editor_text() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    let index = app.workspace.active;
    let old = app.active().page.text.clone();
    app.workspace.open[index]
        .page
        .text
        .push_str("\n// keep this unsaved comment\n");
    app.workspace.edit(index, &old).unwrap();
    let kept = app.active().page.text.clone();
    let selection = Selection {
        original: None,
        path: "main.rs".into(),
        kind: DiffKind::Staged,
    };
    let diff = git.diff(&root, &selection).unwrap();
    app.git_action(
        &ctx,
        Operation::Hunk {
            selection,
            expected: diff.patch,
            hunk: 0,
        },
    );
    assert!(
        app.source_control.pending,
        "Unstaging the index must not require saving editor text"
    );
    finish_git(&ctx, &mut app);
    assert!(git
        .command(&root, &["diff", "--cached"])
        .unwrap()
        .is_empty());
    assert_eq!(app.active().page.text, kept);
    assert!(app.active().page.info.dirty);
}

#[test]
fn a_disappearing_nested_repository_cannot_stage_a_parent_file() {
    let (directory, ctx, mut app, git) = fixture();
    let nested = app.source_control.root.clone().unwrap();
    git.command(directory.path(), &["init", "-b", "parent"])
        .unwrap();
    std::fs::write(
        directory.path().join("main.rs"),
        "parent file must stay unstaged\n",
    )
    .unwrap();
    std::fs::rename(
        nested.join(".git"),
        directory.path().join("nested-git-backup"),
    )
    .unwrap();
    app.git_action(&ctx, Operation::Stage(vec!["main.rs".into()]));
    finish_git(&ctx, &mut app);
    assert!(git
        .command(directory.path(), &["diff", "--cached", "--name-only"])
        .unwrap()
        .is_empty());
    assert!(app
        .source_control
        .error
        .as_ref()
        .is_some_and(|e| e.contains("repository")));
}

#[test]
fn cancelled_repository_picker_preserves_selection_and_draft_without_an_error() {
    let (_directory, ctx, mut app, _git) = fixture();
    let selection = Selection {
        original: None,
        path: "main.rs".into(),
        kind: DiffKind::Working,
    };
    app.source_control.select(&ctx, selection.clone());
    finish_git(&ctx, &mut app);
    let root = app.source_control.root.clone();
    app.source_control.draft = "Retain this draft".into();
    app.source_control.pending = true;
    app.source_control.tx.send(None).unwrap();
    app.poll_source_control(&ctx);
    assert!(!app.source_control.pending);
    assert!(app.source_control.error.is_none());
    assert_eq!(app.source_control.root, root);
    assert_eq!(app.source_control.selection, Some(selection));
    assert!(app.source_control.diff.is_some());
    assert_eq!(app.source_control.draft, "Retain this draft");
}

#[test]
fn a_pending_diff_cannot_restore_a_selection_after_changing_views() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    app.source_control.view = View::History;
    app.source_control.selection = None;
    app.source_control.diff = None;
    finish_git(&ctx, &mut app);
    assert!(app.source_control.selection.is_none());
    assert!(app.source_control.diff.is_none());
}

#[test]
#[ignore = "writes native source control preview images"]
fn source_control_visual_preview() {
    let (directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/settings.rs"),
        "pub const AUTO_SAVE: bool = true;\n",
    )
    .unwrap();
    git.execute(&root, &Operation::Stage(vec!["src/settings.rs".into()]))
        .unwrap();
    std::fs::write(
        root.join("README.md"),
        "# Project notes\n\nA small native project.\n",
    )
    .unwrap();
    app.source_control.draft =
        "Handle missing notes gracefully\n\nUse an empty document when a file cannot be read."
            .into();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let destination = std::env::var_os("HEDIT_PREVIEW_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| directory.path().into());
    std::fs::create_dir_all(&destination).unwrap();
    app.source_control.selected_lines = app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| matches!(l.kind, '+' | '-').then_some(i))
        .collect();
    for name in ["Hedit Ink", "Hedit Paper"] {
        app.set_theme(&ctx, hedit::theme::builtin(name).unwrap());
        for split in [false, true] {
            app.source_control.diff_view.set_test_split(split);
            let output = frame(&ctx, &mut app, vec![]);
            let bytes =
                super::super::rtl_tests::rasterize(&ctx, output, egui::vec2(1280.0, 820.0), 1.0);
            std::fs::write(
                destination.join(format!(
                    "git-{}-{}.ppm",
                    if name == "Hedit Ink" { "dark" } else { "light" },
                    if split { "split" } else { "unified" }
                )),
                bytes,
            )
            .unwrap();
        }
    }
}

#[test]
fn branch_comparison_uses_read_only_diff_and_refreshes_moving_revisions() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let base = git.resolve_commit(&root, "HEAD").unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Handle missing notes".into(),
            amend: false,
        },
    )
    .unwrap();
    app.git_start_comparison(&ctx, base.clone(), "HEAD".into());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::Compare);
    assert!(app.source_control.error.is_none());
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    assert!(matches!(
        app.source_control.selection.as_ref().unwrap().kind,
        DiffKind::Compare { .. }
    ));
    assert!(!app.source_control.diff.as_ref().unwrap().supports_partial());
    for size in [egui::vec2(1280.0, 820.0), egui::vec2(800.0, 600.0)] {
        let output = frame_size(&ctx, &mut app, vec![], size);
        assert!(visible(&output, "Copy diff"));
        assert!(visible(&output, "Base"));
        assert!(!visible(&output, "Stage file"));
        assert!(!visible(&output, "Stage hunk"));
        let before = egui::containers::panel::PanelState::load(
            &ctx,
            ctx.viewport_id().root_ui_id().with("source-control"),
        )
        .unwrap()
        .outer_rect
        .width();
        for _ in 0..8 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let after = egui::containers::panel::PanelState::load(
            &ctx,
            ctx.viewport_id().root_ui_id().with("source-control"),
        )
        .unwrap()
        .outer_rect
        .width();
        assert!(
            (after - before).abs() < 1.0,
            "Revision inputs must not widen the sidebar on every frame: {before} to {after}"
        );
        assert!(after <= size.x * 0.4 + 1.0);
    }
    std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Newer change".into(),
            amend: false,
        },
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    assert!(
        app.source_control.selection.is_none(),
        "A moved tip must not display the old diff under the new comparison"
    );
    assert!(app.source_control.diff.is_none());
}

#[test]
fn advanced_queries_keep_file_scope_and_ignore_outdated_worker_results() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("other.txt"), "other\n").unwrap();
    git.execute(&root, &Operation::Stage(vec!["other.txt".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Unrelated commit".into(),
            amend: false,
        },
    )
    .unwrap();
    app.git_file_history(&ctx, "main.rs".into());
    finish_git(&ctx, &mut app);
    let data = app.source_control.inspection_data().unwrap();
    let inspect::Data::History(commits) = &*data else {
        panic!("Expected scoped history");
    };
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].subject, "Read project notes");
    app.git_branch_history(&ctx, "HEAD".into());
    // Simulate closing/changing the view before its background request completes.
    app.source_control.view = View::Changes;
    finish_git(&ctx, &mut app);
    assert!(app.source_control.inspection_data().is_none());
    app.git_line_history(&ctx, "main.rs".into());
    finish_git(&ctx, &mut app);
    let data = app.source_control.inspection_data().unwrap();
    let inspect::Data::Blame(lines) = &*data else {
        panic!("Expected line history");
    };
    assert!(lines.iter().any(|l| l.text.contains("unwrap()")));
    assert!(lines.iter().all(|l| !l.text.contains("unwrap_or_default")));
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(800.0, 600.0));
    assert!(visible(&output, "Show line history"));
    assert!(visible(&output, "main.rs"));
    assert!(visible(&output, "use std::path::Path;"));
}

#[test]
fn recovery_branch_and_soft_undo_preserve_unsaved_editor_text_but_rebase_is_blocked() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Second commit".into(),
            amend: false,
        },
    )
    .unwrap();
    let oid = git.resolve_commit(&root, "HEAD").unwrap();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    let before = app.active().page.text.clone();
    let index = app.workspace.active;
    app.workspace.open[index]
        .page
        .text
        .push_str("// unsaved idea\n");
    app.workspace.edit(index, &before).unwrap();
    app.source_control.open = true;
    app.git_action(&ctx, Operation::Rebase("main".into()));
    assert!(!app.source_control.pending);
    assert!(app
        .source_control
        .error
        .as_ref()
        .unwrap()
        .contains("Save or close"));
    app.source_control.prompt = Some(Prompt::Named {
        action: inspect::NamedAction::Branch(oid.clone()),
        name: "recovered".into(),
        message: String::new(),
    });
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Create branch");
    finish_git(&ctx, &mut app);
    assert_eq!(git.resolve_commit(&root, "recovered").unwrap(), oid);
    assert_eq!(git.snapshot(&root, 10).unwrap().branch, "main");
    app.git_action(
        &ctx,
        Operation::UndoCommit {
            expected: oid,
            branch: "main".into(),
        },
    );
    finish_git(&ctx, &mut app);
    assert!(app.active().page.text.ends_with("// unsaved idea\n"));
    assert!(app.active().page.info.dirty);
    assert!(git.snapshot(&root, 10).unwrap().files[0].staged());
}

#[test]
fn more_menu_opens_tags_and_recovery_without_crowding_primary_views() {
    let (_directory, ctx, mut app, _git) = fixture();
    open_git_menu(&ctx, &mut app, &["History", "Tags"]);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::Tags);
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(800.0, 600.0));
    assert!(visible(&output, "Tag HEAD…"));
    open_git_menu(&ctx, &mut app, &["History", "Reflog"]);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::Recovery);
    assert!(
        matches!(&*app.source_control.inspection_data().unwrap(), inspect::Data::Recovery(entries) if !entries.is_empty())
    );
}

#[test]
#[ignore = "writes native advanced Git preview images"]
fn advanced_git_visual_preview() {
    let (directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let base = git.resolve_commit(&root, "HEAD").unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "Handle missing notes gracefully".into(),
            amend: false,
        },
    )
    .unwrap();
    let oid = git.resolve_commit(&root, "HEAD").unwrap();
    git.execute(
        &root,
        &Operation::CreateTag {
            name: "v1.0.0".into(),
            oid: oid.clone(),
            message: "First native release".into(),
        },
    )
    .unwrap();
    let destination = std::env::var_os("HEDIT_PREVIEW_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| directory.path().into());
    std::fs::create_dir_all(&destination).unwrap();
    for (view, label) in [
        (View::Compare, "compare"),
        (View::Blame, "blame"),
        (View::Recovery, "recovery"),
        (View::History, "history"),
    ] {
        match view {
            View::Compare => {
                app.git_start_comparison(&ctx, base.clone(), "HEAD".into());
                finish_git(&ctx, &mut app);
                click_label(&ctx, &mut app, "main.rs");
                finish_git(&ctx, &mut app);
            }
            View::Blame => {
                app.git_line_history(&ctx, "main.rs".into());
                finish_git(&ctx, &mut app);
            }
            View::History => {
                app.git_branch_history(&ctx, "HEAD".into());
                finish_git(&ctx, &mut app);
                app.source_control.commit = Some(oid.clone());
                app.source_control.request(&ctx, None);
                finish_git(&ctx, &mut app);
                click_label(&ctx, &mut app, "main.rs");
                finish_git(&ctx, &mut app);
            }
            _ => {
                app.source_control.clear_review();
                app.source_control.view = view;
                app.source_control.request(&ctx, None);
                finish_git(&ctx, &mut app);
            }
        }
        for name in ["Hedit Ink", "Hedit Paper"] {
            app.set_theme(&ctx, hedit::theme::builtin(name).unwrap());
            for size in [egui::vec2(1280.0, 820.0), egui::vec2(800.0, 600.0)] {
                let output = frame_size(&ctx, &mut app, vec![], size);
                let bytes = super::super::rtl_tests::rasterize(&ctx, output, size, 1.0);
                std::fs::write(
                    destination.join(format!(
                        "git-{label}-{}-{}.ppm",
                        if name == "Hedit Ink" { "dark" } else { "light" },
                        size.x
                    )),
                    bytes,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn review_queue_and_keyboard_navigation_follow_the_filtered_files() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("a.txt"), "A\n").unwrap();
    std::fs::write(root.join("b.txt"), "B\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let first = app.source_control.review_queue();
    assert_eq!(first.len(), 3);
    assert!(
        Arc::ptr_eq(&first, &app.source_control.review_queue()),
        "Idle frames must reuse the review list"
    );
    click_label(&ctx, &mut app, "Review changes");
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        Path::new("a.txt")
    );
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::ALT)]);
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        Path::new("b.txt")
    );
    click_label(&ctx, &mut app, "Previous");
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        Path::new("a.txt")
    );
    app.source_control.filter = "main".into();
    assert_eq!(app.source_control.review_queue().len(), 1);
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::ALT)]);
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().path,
        Path::new("main.rs")
    );
    assert!(visible(&frame(&ctx, &mut app, vec![]), "File 1 of 1"));
    assert!(app.source_control.open);
}

#[test]
fn contextual_back_and_view_switches_restore_the_review_and_filters() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.filter = "main".into();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    let selection = app.source_control.selection.clone();
    app.git_file_history(&ctx, "main.rs".into());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::History);
    click_label(&ctx, &mut app, "Back to Changes");
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.selection, selection);
    assert_eq!(app.source_control.filter, "main");
    app.source_control.visit(&ctx, View::History, false);
    finish_git(&ctx, &mut app);
    app.source_control.filter = "Read project".into();
    let oid = app.source_control.snapshot.as_ref().unwrap().commits[0]
        .oid
        .clone();
    app.source_control.commit = Some(oid.clone());
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Commit(oid.clone()),
        },
    );
    finish_git(&ctx, &mut app);
    app.git_start_comparison(&ctx, oid.clone(), "HEAD".into());
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "Back to History");
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.filter, "Read project");
    assert_eq!(app.source_control.commit, Some(oid.clone()));
    assert_eq!(
        app.source_control.selection.as_ref().unwrap().kind,
        DiffKind::Commit(oid)
    );
    app.source_control.visit(&ctx, View::Changes, false);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.filter, "main");
    assert_eq!(app.source_control.selection, selection);
}

#[test]
fn commit_readiness_shortcut_feedback_and_amend_confirmation_are_consistent() {
    let (_directory, ctx, mut app, git) = fixture();
    ctx.enable_accesskit();
    let root = app.source_control.root.clone().unwrap();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!accessible_node(&output, "Commit").is_disabled());
    let editor_text = app.active().page.text.clone();
    app.git_action(&ctx, Operation::Stage(vec!["main.rs".into()]));
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Files staged"));
    assert!(!accessible_node(&output, "Commit").is_disabled());
    app.source_control.draft = "Commit with a shortcut".into();
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.open);
    assert_eq!(app.active().page.text, editor_text);
    assert_eq!(
        git.history(&root, 20).unwrap()[0].subject,
        "Commit with a shortcut"
    );
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Commit created"));
    let oid = git.resolve_commit(&root, "HEAD").unwrap();
    app.source_control.amend = true;
    app.source_control.draft = "Amended message".into();
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Amend commit"));
    click_label(&ctx, &mut app, "Cancel");
    assert_eq!(git.resolve_commit(&root, "HEAD").unwrap(), oid);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
    click_label(&ctx, &mut app, "Amend commit");
    finish_git(&ctx, &mut app);
    assert_eq!(
        git.history(&root, 20).unwrap()[0].subject,
        "Amended message"
    );
}

#[test]
fn background_refresh_keeps_navigation_live_and_repository_actions_disabled() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    app.source_control.pending = true;
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!visible(&output, "Git is working…"));
    assert!(!visible(&output, "Cancel"));
    assert!(!accessible_node(&output, "main.rs · Modified").is_disabled());
    assert!(accessible_node(&output, "Commit").is_disabled());
    open_git_menu(&ctx, &mut app, &["History", "Source Control Graph"]);
    assert_eq!(app.source_control.view, View::History);
    assert!(app.source_control.pending);
}

#[test]
fn branches_can_open_an_attached_worktree_without_switching_either_branch() {
    let (directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let linked = directory.path().join("linked");
    git.command(
        &root,
        &[
            "worktree",
            "add",
            "-b",
            "linked-branch",
            linked.to_str().unwrap(),
        ],
    )
    .unwrap();
    let linked = linked.canonicalize().unwrap();
    app.set_folder(hedit::folder::read_directory(linked.clone()).unwrap());
    finish_git(&ctx, &mut app);
    assert!(app.source_control.repos.contains(&linked));
    app.source_control.visit(&ctx, View::Branches, false);
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "linked-branch"));
    assert!(!visible(&output, "Switch"));
    click_label(&ctx, &mut app, "Open");
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.root.as_deref(), Some(linked.as_path()));
    assert_eq!(
        git.command(&root, &["branch", "--show-current"])
            .unwrap()
            .trim(),
        "main"
    );
    assert_eq!(
        git.command(&linked, &["branch", "--show-current"])
            .unwrap()
            .trim(),
        "linked-branch"
    );
}

#[test]
fn status_bar_loads_git_summary_and_upgrades_for_review() {
    let (directory, ctx, mut app, git) = fixture_with_local_git_disabled();
    ctx.enable_accesskit();
    let root = app.source_control.root.clone().unwrap();
    git.command(&root, &["branch", "feature/status"]).unwrap();
    let linked = directory.path().join("linked");
    git.command(
        &root,
        &[
            "worktree",
            "add",
            "-b",
            "linked-branch",
            linked.to_str().unwrap(),
        ],
    )
    .unwrap();
    git.command(&root, &["stash", "push", "-m", "Review-only stash"])
        .unwrap();
    std::fs::write(root.join("main.rs"), "Current working tree edit\n").unwrap();
    git.command(&root, &["remote", "add", "origin", "unused-remote"])
        .unwrap();
    git.command(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"])
        .unwrap();
    git.command(&root, &["branch", "--set-upstream-to=origin/main", "main"])
        .unwrap();

    app.leave_review();
    app.sidebar = workbench_navigation::Sidebar::Files;
    app.settings.show_status_bar = true;
    app.settings.automatic_local_git = true;
    finish_git(&ctx, &mut app);

    let snapshot = app.source_control.snapshot.as_ref().unwrap();
    assert!(app.source_control.snapshot_is_summary);
    assert_eq!(snapshot.branch, "main");
    assert_eq!(snapshot.upstream, "origin/main");
    assert_eq!(snapshot.push_remote, "origin");
    assert_eq!(snapshot.files.len(), 1);
    assert!(snapshot.commits.is_empty() && snapshot.graph.is_empty());
    assert!(snapshot.stashes.is_empty() && snapshot.worktrees.is_empty());

    app.source_control.last_refresh = Instant::now() - Duration::from_secs(16);
    app.poll_source_control(&ctx);
    assert!(
        app.source_control.pending,
        "status-only refresh did not start"
    );
    finish_git(&ctx, &mut app);
    assert!(app.source_control.snapshot_is_summary);
    assert!(app
        .source_control
        .snapshot
        .as_ref()
        .unwrap()
        .commits
        .is_empty());

    click_label(&ctx, &mut app, "main");
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Find a branch…"));
    assert!(visible(&output, "feature/status"));
    assert!(visible(&output, "origin/main"));
    assert!(accessible_node(&output, "linked-branch").is_disabled());
    assert!(app.source_control.snapshot_is_summary);

    app.activate_review();
    finish_git(&ctx, &mut app);
    let snapshot = app.source_control.snapshot.as_ref().unwrap();
    assert!(!app.source_control.snapshot_is_summary);
    assert_eq!(snapshot.commits[0].subject, "Read project notes");
    assert!(snapshot.stashes[0].subject.contains("Review-only stash"));
}

#[test]
fn hidden_git_diff_survives_status_only_refresh() {
    let (_directory, ctx, mut app, _git) = fixture();
    let selection = Selection {
        path: "main.rs".into(),
        original: None,
        kind: DiffKind::Working,
    };
    app.source_control.select(&ctx, selection.clone());
    finish_git(&ctx, &mut app);
    let diff = app.source_control.diff.clone().unwrap();
    app.leave_review();
    app.sidebar = workbench_navigation::Sidebar::Files;
    app.settings.show_status_bar = true;
    app.source_control.last_refresh = Instant::now() - Duration::from_secs(16);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.snapshot_is_summary);
    assert_eq!(app.source_control.selection.as_ref(), Some(&selection));
    assert!(Arc::ptr_eq(
        app.source_control.diff.as_ref().unwrap(),
        &diff
    ));
}

#[test]
fn compact_branch_picker_switches_branches_and_keeps_common_actions_discoverable() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let oid = git.resolve_commit(&root, "HEAD").unwrap();
    git.execute(
        &root,
        &Operation::CreateBranchAt {
            name: "feature/notes".into(),
            oid,
        },
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(800.0, 600.0));
    assert!(!visible(&output, "Add Remote…"));
    assert!(!visible(&output, "Pull"));
    assert!(!visible(&output, "Push"));
    click_label(&ctx, &mut app, "main");
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Find a branch…"));
    frame(&ctx, &mut app, vec![egui::Event::Text("notes".into())]);
    assert!(visible(&frame(&ctx, &mut app, vec![]), "feature/notes"));
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_git(&ctx, &mut app);
    assert_eq!(git.snapshot(&root, 20).unwrap().branch, "feature/notes");
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Branch switched"));
}

#[test]
fn sync_controls_distinguish_a_custom_tracking_ref_from_a_missing_upstream() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let remote = root.join("unused-remote");
    git.command(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    )
    .unwrap();
    let tracking_ref = "refs/tracking/origin/main";
    for (key, value) in [
        (
            "remote.origin.fetch",
            "+refs/heads/*:refs/tracking/origin/*",
        ),
        ("branch.main.remote", "origin"),
        ("branch.main.merge", "refs/heads/main"),
    ] {
        git.command(&root, &["config", key, value]).unwrap();
    }
    git.command(&root, &["update-ref", tracking_ref, "HEAD"])
        .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    let has_sync_icon = |output: &egui::FullOutput| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(rect)
                if rect.rect.top() > 780.0
                    && shape.clip_rect.contains_rect(rect.rect)
                    && rect.brush.as_ref().is_some_and(|brush|
                        hedit::icons::Icon::Refresh.matches_texture(&ctx, brush.fill_texture_id)))
        })
    };
    assert!(has_sync_icon(&output));
    assert!(!visible(&output, "Fetch"));

    git.command(&root, &["update-ref", "-d", tracking_ref])
        .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(
        app.source_control
            .snapshot
            .as_ref()
            .unwrap()
            .upstream_missing
    );
    assert!(visible(&output, "Publish Branch"));
    assert!(!has_sync_icon(&output));
}

#[test]
fn repeated_commit_shortcut_leaves_amend_confirmation_open() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let before = git.resolve_commit(&root, "HEAD").unwrap();
    app.source_control.amend = true;
    app.source_control.draft = "New message after confirmation".into();
    let press = key(Key::Enter, Modifiers::COMMAND);
    frame(&ctx, &mut app, vec![press.clone(), press.clone()]);
    assert!(matches!(
        app.source_control.prompt,
        Some(Prompt::Confirm { .. })
    ));
    frame(&ctx, &mut app, vec![press.clone()]);
    assert!(matches!(
        app.source_control.prompt,
        Some(Prompt::Confirm { .. })
    ));
    assert_eq!(git.resolve_commit(&root, "HEAD").unwrap(), before);

    let release = egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    frame(&ctx, &mut app, vec![release, press]);
    finish_git(&ctx, &mut app);
    assert_eq!(
        git.history(&root, 1).unwrap()[0].subject,
        "New message after confirmation"
    );
}

#[test]
fn resolved_merge_accepts_a_custom_message_with_an_unchanged_index() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let before = git.resolve_commit(&root, "HEAD").unwrap();
    git.command(&root, &["switch", "-c", "topic"]).unwrap();
    git.command(&root, &["commit", "--allow-empty", "-m", "Topic"])
        .unwrap();
    let topic = git.resolve_commit(&root, "HEAD").unwrap();
    git.command(&root, &["switch", "main"]).unwrap();
    git.command(
        &root,
        &["merge", "--no-commit", "--no-ff", "-s", "ours", "topic"],
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    app.source_control.draft = "Keep this merge message".into();
    assert!(app.command_enabled(Command::GitCommit));
    click_label(&ctx, &mut app, "Continue");
    finish_git(&ctx, &mut app);
    assert_eq!(
        git.command(&root, &["show", "-s", "--format=%s%n%P"])
            .unwrap()
            .trim(),
        format!("Keep this merge message\n{before} {topic}")
    );
    assert!(app.source_control.draft.is_empty());
    assert!(app
        .source_control
        .snapshot
        .as_ref()
        .unwrap()
        .operation
        .is_none());
    assert!(git.status_files(&root).unwrap()[0].working());
}

#[test]
fn comparison_starts_with_a_useful_base_and_swap_applies_immediately() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let base = git.resolve_commit(&root, "HEAD").unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(
        &root,
        &Operation::Commit {
            message: "A second commit".into(),
            amend: false,
        },
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    app.source_control.visit(&ctx, View::Compare, false);
    finish_git(&ctx, &mut app);
    let data = app.source_control.inspection_data().unwrap();
    let inspect::Data::Compare(before) = &*data else {
        panic!("Expected comparison");
    };
    assert_eq!(before.base, base);
    assert_eq!(before.files.len(), 1);
    click_label(&ctx, &mut app, "Swap");
    finish_git(&ctx, &mut app);
    let data = app.source_control.inspection_data().unwrap();
    let inspect::Data::Compare(after) = &*data else {
        panic!("Expected comparison");
    };
    assert_eq!(after.head, base);
    assert!(after.files.is_empty());
}

#[test]
fn git_commands_are_available_in_the_catalog_and_respect_custom_bindings() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let before = git.resolve_commit(&root, "HEAD").unwrap();
    assert!(Command::ALL.contains(&Command::GitCommit));
    assert!(Command::ALL.contains(&Command::GitNextFile));
    assert!(app.command_enabled(Command::GitCommit));
    app.execute(&ctx, Command::GitCommit);
    assert!(app.git_commit_editor_visible());
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
    assert!(app.git_commit_editor_visible());
    assert!(!app.source_control.pending);
    assert_eq!(git.resolve_commit(&root, "HEAD").unwrap(), before);
    app.close_git_commit_editor();
    assert!(app.command_enabled(Command::GitNextFile));
    assert!(!app.command_enabled(Command::GitPreviousFile));
    app.git_action(&ctx, Operation::Stage(vec!["main.rs".into()]));
    finish_git(&ctx, &mut app);
    app.source_control.draft = "Use a custom Git binding".into();
    app.quality.config.keybindings.push(quality::Binding {
        command: Command::GitCommit.into(),
        shortcut: "F9".into(),
        editor_only: false,
    });
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
    assert!(!app.source_control.pending);
    assert!(app.source_control.open);
    assert_eq!(git.resolve_commit(&root, "HEAD").unwrap(), before);
    frame(&ctx, &mut app, vec![key(Key::F9, Modifiers::NONE)]);
    finish_git(&ctx, &mut app);
    assert_eq!(
        git.history(&root, 20).unwrap()[0].subject,
        "Use a custom Git binding"
    );
    assert!(app.source_control.open);
}

#[test]
fn missing_repository_and_filtered_changes_offer_a_useful_next_step() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.filter = "does-not-match".into();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "No files match this filter"));
    assert!(!visible(&output, "Working tree clean"));
    click_label(&ctx, &mut app, "Clear filter");
    assert!(app.source_control.filter.is_empty());
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Review changes"));
    app.source_control.snapshot = None;
    app.source_control.root = None;
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Open a Git repository to get started"));
    assert!(!visible(&output, "Working tree clean"));
}

#[test]
fn diverged_branches_and_operation_banners_offer_actions_that_can_succeed() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    let mut snapshot = (**app.source_control.snapshot.as_ref().unwrap()).clone();
    snapshot.remotes = vec!["origin".into()];
    snapshot.upstream = "origin/main".into();
    snapshot.ahead = 2;
    snapshot.behind = 3;
    snapshot.operation = Some("Merge in progress".into());
    snapshot.files[0].conflict = true;
    app.source_control.snapshot = Some(Arc::new(snapshot));
    let output = frame_size(&ctx, &mut app, vec![], egui::vec2(800.0, 600.0));
    assert!(visible(&output, "Merge in progress"));
    assert!(visible(&output, "Merge Changes"));
    assert!(accessible_node(&output, "Continue").is_disabled());
    let snapshot = Arc::make_mut(app.source_control.snapshot.as_mut().unwrap());
    snapshot.operation = None;
    snapshot.files.clear();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Sync Changes 3↓ 2↑"));
    assert!(!accessible_node(&output, "Sync Changes 3↓ 2↑").is_disabled());
}

#[test]
fn commit_shortcut_includes_text_delivered_in_the_same_input_batch() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.git_action(&ctx, Operation::Stage(vec!["main.rs".into()]));
    finish_git(&ctx, &mut app);
    app.source_control.draft = "Message".into();
    click_label(&ctx, &mut app, "Message");
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("final".into()),
            key(Key::Enter, Modifiers::COMMAND),
        ],
    );
    finish_git(&ctx, &mut app);
    assert!(git.history(&root, 20).unwrap()[0].subject.contains("final"));
    assert!(app.source_control.draft.is_empty());
}

#[test]
fn missing_commit_details_report_an_error_instead_of_an_empty_review() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.view = View::History;
    app.source_control.commit = Some("0123456789012345678901234567890123456789".into());
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    assert!(
        app.source_control
            .error
            .as_ref()
            .is_some_and(|e| e.contains("commit")),
        "A pruned or otherwise missing commit must produce a visible error"
    );
    assert!(app.source_control.files.is_empty());
    assert!(app.source_control.diff.is_none());
}

#[test]
fn git_text_prompts_focus_the_first_field_and_accept_enter() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.source_control.prompt = Some(Prompt::Branch(String::new()));
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("typed-branch".into())],
    );
    assert!(
        matches!(&app.source_control.prompt, Some(Prompt::Branch(name)) if name == "typed-branch")
    );
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.prompt.is_none());
    assert_eq!(git.snapshot(&root, 20).unwrap().branch, "typed-branch");
}

#[test]
fn remote_branch_picker_reuses_an_existing_local_tracking_branch() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let remote = tempfile::tempdir().unwrap();
    git.command(remote.path(), &["init", "--bare", "-b", "main"])
        .unwrap();
    git.execute(
        &root,
        &Operation::AddRemote {
            name: "origin".into(),
            url: remote.path().to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    git.execute(
        &root,
        &Operation::Publish {
            remote: "origin".into(),
            branch: "main".into(),
        },
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "main");
    click_label(&ctx, &mut app, "origin/main");
    finish_git(&ctx, &mut app);
    assert!(
        app.source_control.error.is_none(),
        "Selecting an already-tracked remote branch must not fail: {:?}",
        app.source_control.error
    );
    assert_eq!(git.snapshot(&root, 20).unwrap().branch, "main");
}

#[test]
fn tracking_dialog_suggests_the_correct_name_for_remotes_containing_slashes() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let oid = git.resolve_commit(&root, "HEAD").unwrap();
    let remote = tempfile::tempdir().unwrap();
    git.command(remote.path(), &["init", "--bare"]).unwrap();
    git.execute(
        &root,
        &Operation::AddRemote {
            name: "team/origin".into(),
            url: remote.path().to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    git.command(
        &root,
        &["update-ref", "refs/remotes/team/origin/topic", &oid],
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "main");
    click_label(&ctx, &mut app, "team/origin/topic");
    assert!(
        matches!(&app.source_control.prompt,Some(Prompt::Named { name, .. }) if name == "topic")
    );
    frame(&ctx, &mut app, vec![egui::Event::Text("my-topic".into())]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_git(&ctx, &mut app);
    assert_eq!(git.snapshot(&root, 20).unwrap().branch, "my-topic");
    assert_eq!(
        git.command(&root, &["rev-parse", "--symbolic-full-name", "@{upstream}"])
            .unwrap()
            .trim(),
        "refs/remotes/team/origin/topic"
    );
}

#[test]
fn cloning_exposes_progress_and_a_failed_clone_preserves_the_current_review() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.select(
        &ctx,
        Selection {
            original: None,
            path: "main.rs".into(),
            kind: DiffKind::Working,
        },
    );
    finish_git(&ctx, &mut app);
    app.source_control.draft = "Keep my commit draft".into();
    let root = app.source_control.root.clone().unwrap();
    let selected = app.source_control.selection.clone();
    let patch = app.source_control.diff.as_ref().unwrap().patch.clone();
    // An existing destination is rejected before any clone process can write.
    app.git_clone(&ctx, "/nonexistent/disposable-source".into(), root.clone());
    let output = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
        ctx.root_ui(|root| app.source_control_editor(root))
    });
    assert!(visible(&output, "Cloning repository…"));
    assert!(visible(&output, "Cancel"));
    finish_git(&ctx, &mut app);
    assert!(app.source_control.error.is_some());
    assert_eq!(app.source_control.root, Some(root));
    assert!(app.source_control.snapshot.is_some());
    assert_eq!(app.source_control.selection, selected);
    assert_eq!(app.source_control.diff.as_ref().unwrap().patch, patch);
    assert_eq!(app.source_control.draft, "Keep my commit draft");
}

#[test]
fn tag_remote_and_clone_forms_work_by_keyboard_and_preserve_repository_drafts() {
    let (_directory, ctx, mut app, git) = fixture();
    let original = app.source_control.root.clone().unwrap();
    let oid = git.resolve_commit(&original, "HEAD").unwrap();
    app.source_control.draft = "Keep the original repository draft".into();
    app.source_control.prompt = Some(Prompt::Named {
        action: inspect::NamedAction::Tag(oid.clone()),
        name: String::new(),
        message: String::new(),
    });
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("keyboard-tag".into())],
    );
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("Keyboard annotation".into())],
    );
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.prompt.is_none());
    let tag = git
        .tags(&original)
        .unwrap()
        .into_iter()
        .find(|tag| tag.name == "keyboard-tag")
        .unwrap();
    assert_eq!(tag.commit, Some(oid));
    assert!(git
        .command(&original, &["cat-file", "-p", &tag.object])
        .unwrap()
        .contains("Keyboard annotation"));
    let mirror = tempfile::tempdir().unwrap();
    git.command(mirror.path(), &["init", "--bare", "-b", "main"])
        .unwrap();
    app.source_control.prompt = Some(Prompt::Remote {
        name: "origin".into(),
        url: String::new(),
        publish: None,
    });
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text("mirror".into())]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text(
            mirror.path().to_string_lossy().into_owned(),
        )],
    );
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.prompt.is_none());
    assert!(app.source_control.error.is_none());
    assert!(git
        .snapshot(&original, 20)
        .unwrap()
        .remotes
        .contains(&"mirror".into()));
    git.execute(
        &original,
        &Operation::Publish {
            remote: "mirror".into(),
            branch: "main".into(),
        },
    )
    .unwrap();
    let destination = tempfile::tempdir().unwrap();
    let cloned = destination.path().join("cloned");
    app.source_control.prompt = Some(Prompt::Clone {
        url: String::new(),
        destination: String::new(),
    });
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text(
            mirror.path().to_string_lossy().into_owned(),
        )],
    );
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text(cloned.to_string_lossy().into_owned())],
    );
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.prompt.is_none());
    assert!(app.source_control.error.is_none());
    assert_eq!(
        app.source_control.root,
        Some(git.discover(&cloned).unwrap())
    );
    assert!(visible(&frame(&ctx, &mut app, vec![]), "Repository cloned"));
    app.source_control.change_root(&ctx, original);
    finish_git(&ctx, &mut app);
    assert_eq!(
        app.source_control.draft,
        "Keep the original repository draft"
    );
}

#[test]
fn graph_shapes_arabic_subjects_and_expands_files_in_place() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let subject = "Fix \u{0628}\u{064e}\u{0645}\u{0651}\u{064e} API";
    let body = "\u{0634}\u{064e}\u{0631}\u{0652}\u{062d} \u{0627}\u{0644}\u{062a}\u{063a}\u{064a}\u{064a}\u{0631}";
    let path = PathBuf::from("reviewed.txt");
    std::fs::write(root.join(&path), "A committed file\n").unwrap();
    git.execute(&root, &Operation::Stage(vec![path.clone()]))
        .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let message = format!("{subject}\n\n{body}");
    click_label(&ctx, &mut app, "Message");
    frame(&ctx, &mut app, vec![egui::Event::Paste(message.clone())]);
    assert_eq!(app.source_control.draft, message);
    click_label(&ctx, &mut app, "Commit");
    finish_git(&ctx, &mut app);
    let oid = git.resolve_commit(&root, "HEAD").unwrap();
    assert_eq!(git.commit_message(&root, &oid).unwrap().trim_end(), message);

    let output = frame(&ctx, &mut app, vec![]);
    let galley = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == subject => Some(&text.galley),
            _ => None,
        })
        .expect("original subject is visible in the graph");
    let glyphs = &galley.rows[0].glyphs;
    assert!(
        glyphs[4].pos.x > glyphs[6].pos.x,
        "Arabic letters read right to left within the subject"
    );
    assert_eq!(
        glyphs[5].advance_width, 0.0,
        "Fatha does not occupy a letter's width"
    );
    assert!(glyphs.iter().map(|glyph| glyph.chr).eq(subject.chars()));

    click_label(&ctx, &mut app, subject);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.view, View::Changes);
    assert_eq!(app.source_control.commit.as_deref(), Some(oid.as_str()));
    assert!(visible(&frame(&ctx, &mut app, vec![]), "reviewed.txt"));

    click_label(&ctx, &mut app, "reviewed.txt");
    finish_git(&ctx, &mut app);
    let selection = app.source_control.selection.as_ref().unwrap();
    assert_eq!(selection.path, path);
    assert_eq!(selection.kind, DiffKind::Commit(oid.clone()));
    assert!(app
        .source_control
        .diff
        .as_ref()
        .unwrap()
        .patch
        .contains("A committed file"));

    app.git_inspect_commit(&ctx, oid.clone());
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    let galley = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().contains(body) => Some(&text.galley),
            _ => None,
        })
        .expect("commit details show the original message body");
    let body_row = galley
        .rows
        .iter()
        .find(|row| {
            row.glyphs
                .first()
                .is_some_and(|glyph| glyph.chr == '\u{0634}')
        })
        .unwrap();
    assert!(
        body_row.glyphs[0].pos.x > body_row.glyphs[2].pos.x,
        "the Arabic body reads right to left"
    );
    assert_eq!(
        app.source_control.body.trim_end(),
        format!("{subject}\n\n{body}")
    );
}

#[test]
fn history_rows_select_when_clicking_the_subject_author_or_reference_text() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.global_style_mut(|style| style.interaction.selectable_labels = true);
    app.source_control.visit(&ctx, View::History, false);
    finish_git(&ctx, &mut app);
    for field in 0..3 {
        app.source_control.clear_review();
        app.source_control.last_refresh = Instant::now();
        let commit = app.source_control.snapshot.as_ref().unwrap().commits[0].clone();
        let label = match field {
            0 => commit.subject.clone(),
            1 => format!("{} · {}", commit.author, commit.date),
            _ => commit.refs.clone(),
        };
        assert!(!label.is_empty());
        click_label(&ctx, &mut app, &label);
        finish_git(&ctx, &mut app);
        assert_eq!(
            app.source_control.commit,
            Some(commit.oid),
            "Clicking commit text must select its row: {label}"
        );
        assert!(!app.source_control.files.is_empty());
    }
}

#[test]
fn history_rows_expose_accessible_selection_state() {
    let (_directory, ctx, mut app, _git) = fixture();
    ctx.enable_accesskit();
    app.source_control.visit(&ctx, View::History, false);
    finish_git(&ctx, &mut app);
    let subject = app.source_control.snapshot.as_ref().unwrap().commits[0]
        .subject
        .clone();
    for selected in [false, true] {
        if selected {
            click_label(&ctx, &mut app, &subject);
            finish_git(&ctx, &mut app);
        }
        let output = frame(&ctx, &mut app, vec![]);
        assert!(
            output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some(subject.as_str())
                    && node.toggled()
                        == Some(if selected {
                            egui::accesskit::Toggled::True
                        } else {
                            egui::accesskit::Toggled::False
                        })),
            "Commit row must expose its selection state"
        );
    }
}

#[cfg(unix)]
#[test]
fn cancelling_a_running_commit_keeps_the_review_visible_and_allows_retry() {
    use std::os::unix::fs::PermissionsExt;
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    app.git_action(&ctx, Operation::Stage(vec!["main.rs".into()]));
    finish_git(&ctx, &mut app);
    let selection = Selection {
        original: None,
        path: "main.rs".into(),
        kind: DiffKind::Staged,
    };
    app.source_control.select(&ctx, selection.clone());
    finish_git(&ctx, &mut app);
    let before = git.command(&root, &["rev-parse", "HEAD"]).unwrap();
    let hooks = root.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\nprintf ready > hook-started\nexec sleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    git.command(
        &root,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    )
    .unwrap();
    app.source_control.draft = "Retry this cancelled commit".into();
    let operation = Operation::Commit {
        message: app.source_control.draft.clone(),
        amend: false,
    };
    app.git_action(&ctx, operation.clone());
    let started = Instant::now();
    while !root.join("hook-started").exists() {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    app.source_control.cancel.store(true, Ordering::Relaxed);
    while app.source_control.pending {
        assert!(started.elapsed() < Duration::from_secs(10));
        app.poll_source_control(&ctx);
        assert!(
            app.source_control.snapshot.is_some(),
            "Cancellation must keep the repository review visible"
        );
        assert_eq!(app.source_control.selection, Some(selection.clone()));
        assert!(app.source_control.diff.is_some());
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(git.command(&root, &["rev-parse", "HEAD"]).unwrap(), before);
    assert_eq!(app.source_control.draft, "Retry this cancelled commit");
    assert!(app
        .source_control
        .error
        .as_ref()
        .is_some_and(|e| e.contains("cancelled")));
    assert!(app
        .source_control
        .snapshot
        .as_ref()
        .unwrap()
        .files
        .iter()
        .any(FileStatus::staged));
    git.command(
        &root,
        &["config", "core.hooksPath", "/nonexistent/hedit-test-hooks"],
    )
    .unwrap();
    app.git_action(&ctx, operation);
    finish_git(&ctx, &mut app);
    assert_ne!(git.command(&root, &["rev-parse", "HEAD"]).unwrap(), before);
    assert!(app.source_control.draft.is_empty());
    assert!(app.source_control.error.is_none());
}

#[test]
fn activity_bar_switches_workspaces_without_losing_commit_drafts() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.settings.show_activity_bar = true;
    app.source_control.draft = "Keep my activity bar draft".into();
    let id = app.active().view.id;
    for icon in [
        hedit::icons::Icon::Files,
        hedit::icons::Icon::Remote,
        hedit::icons::Icon::SourceControl,
    ] {
        frame(&ctx, &mut app, vec![]);
        let out = frame(&ctx, &mut app, vec![]);
        let rect = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if icon.matches_texture(&ctx, mesh.texture_id) => {
                    Some(mesh.calc_bounds())
                }
                _ => None,
            })
            .unwrap();
        super::super::tests::click_at(&ctx, &mut app, rect.center(), egui::vec2(1280.0, 820.0));
    }
    finish_git(&ctx, &mut app);
    assert_eq!(app.sidebar, workbench_navigation::Sidebar::SourceControl);
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.source_control.draft, "Keep my activity bar draft");
}

#[test]
fn background_commit_editor_does_not_take_text_input_from_the_focused_group() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.split(1);
    app.open_git_commit_editor(&ctx, None);
    app.focus_group(1, false);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Commit Message"));
    assert!(!app.git_commit_editor_visible());
    frame(&ctx, &mut app, vec![egui::Event::Text("draft".into())]);
    assert!(app.source_control.draft.is_empty());
    assert_eq!(app.active().page.text, "draft");
    app.focus_group(0, false);
    assert!(app.git_commit_editor_visible());
}

#[test]
fn git_review_stays_in_its_group_while_another_group_edits_the_shared_document() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.leave_review();
    app.source_control.review_tab = false;
    app.source_control.review_selected = false;
    app.workspace.open[0].page.text = "Keep this shared draft".into();
    app.workspace.edit(0, "").unwrap();
    app.split(1);
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    let out = frame(&ctx, &mut app, vec![]);
    assert!(visible(&out, "main.rs (Working Tree)"));
    assert!(visible(&out, "Keep this shared draft"));
    app.focus_group(1, false);
    assert!(!app.source_control.open && app.source_control.review_selected);
    frame(&ctx, &mut app, vec![egui::Event::Text("prefix ".into())]);
    assert!(app.active().page.text.contains("prefix "));
    assert_eq!(app.workspace.open.len(), 1);
    app.focus_group(0, false);
    assert!(app.source_control.open);
    app.execute(&ctx, Command::Close);
    assert!(!app.source_control.review_tab);
    assert!(app.active().page.text.contains("prefix "));
}

#[test]
fn sidebar_confirmation_is_visible_without_an_active_git_review() {
    let (_directory, ctx, mut app, _git) = fixture();
    app.source_control.open = false;
    app.source_control.review_tab = false;
    let id = app.active().view.id;
    app.git_confirm(
        "Drop stash",
        "Confirm from the sidebar".into(),
        Operation::DropStash {
            name: "stash@{0}".into(),
            oid: "placeholder".into(),
            subject: String::new(),
        },
    );
    frame(&ctx, &mut app, vec![]);
    let out = frame(&ctx, &mut app, vec![]);
    assert!(visible(&out, "Confirm from the sidebar"));
    click_label(&ctx, &mut app, "Cancel");
    assert!(app.source_control.prompt.is_none());
    assert!(!app.source_control.open);
    assert_eq!(app.active().view.id, id);
}

#[test]
fn stage_and_commit_respects_the_filter_and_rechecks_the_confirmation() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    std::fs::write(root.join("other.txt"), "keep untracked\n").unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    app.source_control.filter = "main.rs".into();
    app.source_control.draft = "Commit matching files".into();
    app.git_submit_commit(&ctx);
    finish_git(&ctx, &mut app);
    assert!(matches!(&app.source_control.prompt, Some(Prompt::Confirm {
        operation: Operation::StageCommit { paths, .. }, ..
    }) if paths == &[PathBuf::from("main.rs")]));
    std::fs::write(root.join("main.rs"), "changed after confirmation\n").unwrap();
    click_label(&ctx, &mut app, "Stage and Commit");
    finish_git(&ctx, &mut app);
    assert!(app
        .source_control
        .error
        .as_ref()
        .is_some_and(|error| error.contains("changed after review")));
    assert!(git
        .status_files(&root)
        .unwrap()
        .iter()
        .all(|file| !file.staged()));
    assert_eq!(app.source_control.draft, "Commit matching files");
}

#[test]
fn closing_folders_from_explorer_clears_source_control_and_keeps_unsaved_text() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let file = root.join("main.rs");
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    let active = app.workspace.active;
    let before = app.active().page.text.clone();
    app.workspace.open[active]
        .page
        .text
        .push_str("// unsaved\n");
    app.workspace.edit(active, &before).unwrap();
    app.execute(&ctx, Command::FocusExplorer);
    ctx.enable_accesskit();

    let output = frame(&ctx, &mut app, vec![]);
    let bounds = accessible_node(&output, "Close all folders")
        .bounds()
        .unwrap();
    let position = egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    click_at(&ctx, &mut app, position, egui::vec2(1280.0, 820.0));

    assert!(!app.settings.show_folders);
    assert!(app.workspace.folders.is_empty());
    app.show_git_sidebar(&ctx);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.repos.is_empty());
    assert!(app.source_control.snapshot.is_none());
    assert_eq!(app.active().page.info.path.as_deref(), file.to_str());
    assert!(app.active().page.info.dirty);
    assert!(app.active().page.text.ends_with("// unsaved\n"));
}

#[test]
fn closing_the_workspace_folder_removes_scm_even_with_an_open_file_and_a_pending_refresh() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let open = root.join("main.rs");
    app.open(&ctx, Some(open.clone()));
    finish_app_job(&mut app, &ctx);
    app.source_control.draft = "Keep this draft when reopening".into();
    app.source_control.request(&ctx, None);
    assert!(app.source_control.pending);

    app.execute(&ctx, Command::CloseFolder);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.repos.is_empty());
    assert!(app.source_control.snapshot.is_none());
    assert_eq!(app.active().page.info.path.as_deref(), open.to_str());
    assert_eq!(
        app.source_control.drafts[&root],
        "Keep this draft when reopening"
    );

    let mut storage = Storage::default();
    app.source_control.save(&mut storage);
    app.source_control = SourceControl::load(Some(&storage));
    finish_git(&ctx, &mut app);
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.snapshot.is_none());

    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.root.as_deref(), Some(root.as_path()));
    assert_eq!(app.source_control.draft, "Keep this draft when reopening");
}

#[cfg(unix)]
#[test]
fn closing_a_folder_alias_detaches_the_canonical_repository() {
    let (directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let alias = directory.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    app.workspace.folders[0].path = alias.to_str().unwrap().into();
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    app.close_folder();
    finish_git(&ctx, &mut app);
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.repos.is_empty());
}

#[cfg(unix)]
#[test]
fn closing_a_missing_folder_alias_detaches_its_discovered_repository() {
    let (directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let alias = directory.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    app.workspace.folders[0].path = alias.to_str().unwrap().into();
    app.source_control = SourceControl::default();
    app.open_source_control(&ctx);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.discovered_roots.get(&alias), Some(&root));
    app.open(&ctx, Some(root.join("main.rs")));
    finish_app_job(&mut app, &ctx);
    std::fs::rename(&alias, directory.path().join("old-alias")).unwrap();

    app.close_folder();
    finish_git(&ctx, &mut app);
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.repos.is_empty());
}

#[test]
fn removing_a_folder_in_explorer_closes_its_restored_git_review_tab() {
    let (_directory, ctx, mut app, _git) = fixture();
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    app.execute(&ctx, Command::PinTab);
    assert_eq!(app.git_diff_pinned(), Some(true));
    let mut storage = Storage::default();
    app.source_control.save(&mut storage);
    app.source_control = SourceControl::load(Some(&storage));
    app.sidebar = workbench_navigation::Sidebar::Files;
    app.settings.show_folders = true;
    app.settings.show_status_bar = false;
    assert!(app.source_control.review_tab);

    app.settings.ui_font_size = 20.0;
    remove_folder_from_explorer(&ctx, &mut app, "project", egui::vec2(860.0, 480.0));
    assert!(app.workspace.folders.is_empty());
    assert!(app.source_control.diff_tabs.is_empty());
    assert!(!app.source_control.review_tab);
    app.open_source_control(&ctx);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.repos.is_empty());
}

fn remove_folder_from_explorer(
    ctx: &egui::Context,
    app: &mut HeditApp,
    name: &str,
    size: egui::Vec2,
) {
    let output = frame_size(ctx, app, vec![], size);
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| text_rect(&shape.shape, name))
        .unwrap()
        .center();
    for pressed in [true, false] {
        frame_size(
            ctx,
            app,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            size,
        );
    }
    let output = frame_size(ctx, app, vec![], size);
    let remove = output
        .shapes
        .iter()
        .find_map(|shape| {
            text_rect(&shape.shape, "Remove folder from workspace")
                .filter(|rect| shape.clip_rect.contains_rect(*rect))
        })
        .expect("Remove folder from workspace fits in the context menu");
    click_at(ctx, app, remove.center(), size);
}

#[test]
fn stash_preview_opens_a_read_only_staged_diff_in_git_review() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    git.execute(&root, &Operation::Stage(vec!["main.rs".into()]))
        .unwrap();
    git.execute(&root, &Operation::Stash("Review this stash".into()))
        .unwrap();
    let stash = git.snapshot(&root, 10).unwrap().stashes.remove(0);
    app.git_preview_stash(&ctx, stash.clone());
    finish_git(&ctx, &mut app);
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    let diff = app.source_control.diff.as_ref().unwrap();
    assert!(diff.patch.contains("unwrap_or_default()"));
    assert!(!diff.supports_partial());
    assert!(app
        .source_control
        .snapshot
        .as_ref()
        .unwrap()
        .files
        .is_empty());

    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "Drop stash…"));
    std::fs::write(root.join("main.rs"), "a different change\n").unwrap();
    git.execute(&root, &Operation::Stash("A different stash".into()))
        .unwrap();
    git.command(
        &root,
        &["stash", "store", "-m", "New stash entry", &stash.oid],
    )
    .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!visible(&output, "Drop stash…"));
    assert!(app.source_control.diff.is_some());
}

#[test]
fn removing_the_repository_folder_closes_git_even_with_an_open_child_folder() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let nested = root.join("nested");
    let file = nested.join("note.txt");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(&file, "Keep this open\n").unwrap();
    app.set_folder(hedit::folder::read_directory(nested.clone()).unwrap());
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    finish_git(&ctx, &mut app);

    app.execute(&ctx, Command::FocusExplorer);
    remove_folder_from_explorer(&ctx, &mut app, "project", egui::vec2(1280.0, 820.0));
    assert_eq!(app.workspace.folders.len(), 1);
    assert_eq!(Path::new(&app.workspace.folders[0].path), nested);
    assert!(app.source_control.repos.is_empty());
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.snapshot.is_none());
    assert_eq!(app.active().page.info.path.as_deref(), file.to_str());

    let mut storage = Storage::default();
    app.source_control.save(&mut storage);
    app.source_control = SourceControl::load(Some(&storage));
    app.open_source_control(&ctx);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.repos.is_empty());
    let output = frame(&ctx, &mut app, vec![]);
    assert!(visible(&output, "No open Git repositories."));

    app.set_folder(hedit::folder::read_directory(nested).unwrap());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.repos, vec![root.clone()]);
    assert_eq!(app.source_control.snapshot.as_ref().unwrap().root, root);
}

#[test]
fn removing_a_child_folder_keeps_the_open_repository_folder_attached() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    app.set_folder(hedit::folder::read_directory(nested.clone()).unwrap());
    finish_git(&ctx, &mut app);

    app.execute(&ctx, Command::FocusExplorer);
    click_label(&ctx, &mut app, "project");
    remove_folder_from_explorer(&ctx, &mut app, "nested", egui::vec2(1280.0, 820.0));
    app.open_source_control(&ctx);
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.root.as_deref(), Some(root.as_path()));
    assert_eq!(app.source_control.repos, vec![root]);

    app.execute(&ctx, Command::CloseFolder);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.repos.is_empty());
}

#[test]
fn removing_outer_folder_during_discovery_detaches_its_repository() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let folder = app.workspace.folders[0].path.clone();
    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git.command(&nested, &["init", "-b", "main"]).unwrap();
    let nested = git.discover(&nested).unwrap();

    // Explorer has added a folder whose own Git root is not known yet.
    app.set_folder(hedit::folder::read_directory(nested.clone()).unwrap());
    app.workspace.folders.retain(|entry| entry.path != folder);
    app.git_folders_removed([PathBuf::from(folder)]);
    finish_git(&ctx, &mut app);

    assert_eq!(app.source_control.repos, vec![nested.clone()]);
    assert_eq!(app.source_control.root.as_deref(), Some(nested.as_path()));
}

#[cfg(unix)]
#[test]
fn removing_a_missing_alias_discards_its_queued_discovery() {
    let (directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let alias = directory.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    app.workspace.folders[0].path = alias.to_str().unwrap().into();
    app.source_control = SourceControl::default();
    app.open_source_control(&ctx);
    let reply = app
        .source_control
        .rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(reply.repositories, vec![(alias.clone(), root)]);
    std::fs::rename(&alias, directory.path().join("old-alias")).unwrap();

    app.close_folder();
    app.source_control.tx.send(Some(reply)).unwrap();
    finish_git(&ctx, &mut app);

    assert!(app.source_control.repos.is_empty());
    assert!(app.source_control.root.is_none());
}

#[test]
fn close_repository_in_source_control_keeps_folder_and_files_open() {
    let (_directory, ctx, mut app, _git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let folder = app.workspace.folders[0].path.clone();
    let file = root.join("main.rs");
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    click_label(&ctx, &mut app, "main.rs");
    finish_git(&ctx, &mut app);
    app.execute(&ctx, Command::PinTab);
    assert_eq!(app.git_diff_pinned(), Some(true));
    app.source_control.draft = "Keep draft".into();

    app.settings.ui_font_size = 20.0;
    let size = egui::vec2(860.0, 480.0);
    let output = frame_size(&ctx, &mut app, vec![], size);
    let options = sidebar_options_rect(&ctx, &output, "source-control");
    click_at(&ctx, &mut app, options.center(), size);
    let output = frame_size(&ctx, &mut app, vec![], size);
    let close = output
        .shapes
        .iter()
        .find_map(|shape| {
            text_rect(&shape.shape, "Close Repository")
                .filter(|rect| shape.clip_rect.contains_rect(*rect))
        })
        .expect("Close Repository fits in the Git menu");
    click_at(&ctx, &mut app, close.center(), size);
    app.prepare_source_control(&ctx);
    finish_git(&ctx, &mut app);

    assert!(app.source_control.repos.is_empty());
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.diff_tabs.is_empty());
    assert!(!app.source_control.review_tab);
    assert_eq!(app.workspace.folders.len(), 1);
    assert_eq!(app.workspace.folders[0].path, folder);
    assert_eq!(
        std::fs::canonicalize(app.active().page.info.path.as_deref().unwrap()).unwrap(),
        file.canonicalize().unwrap()
    );
    assert_eq!(app.source_control.drafts[&root], "Keep draft");

    let mut storage = Storage::default();
    app.source_control.save(&mut storage);
    app.source_control = SourceControl::load(Some(&storage));
    app.prepare_source_control(&ctx);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.root.is_none());
    assert!(app.source_control.repos.is_empty());
    assert_eq!(app.workspace.folders[0].path, folder);

    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.root.as_deref(), Some(root.as_path()));
    assert_eq!(app.source_control.draft, "Keep draft");
}

#[test]
fn explicitly_opening_a_child_folder_reopens_its_closed_repository_after_restart() {
    let (_directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let child = root.join("nested");
    std::fs::create_dir(&child).unwrap();
    app.set_folder(hedit::folder::read_directory(child.clone()).unwrap());
    finish_git(&ctx, &mut app);
    app.close_git_repository();
    finish_git(&ctx, &mut app);
    assert!(app.source_control.closed_roots.contains(&root));
    let mut storage = Storage::default();
    app.source_control.save(&mut storage);

    app.source_control = SourceControl::load(Some(&storage));
    app.set_folder(hedit::folder::read_directory(child.clone()).unwrap());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.root.as_deref(), Some(root.as_path()));
    assert!(app.source_control.snapshot.is_some());
    assert!(!app.source_control.closed_roots.contains(&root));

    git.command(&child, &["init", "-b", "inner"]).unwrap();
    app.source_control = SourceControl::load(Some(&storage));
    app.set_folder(hedit::folder::read_directory(child.clone()).unwrap());
    finish_git(&ctx, &mut app);
    assert_eq!(app.source_control.root.as_deref(), Some(child.as_path()));
    assert!(app.source_control.closed_roots.contains(&root));
}

#[test]
fn reconciliation_uses_the_upstream_recovered_by_the_current_fetch() {
    let (directory, ctx, mut app, git) = fixture();
    let root = app.source_control.root.clone().unwrap();
    let bare = directory.path().join("upstream");
    std::fs::create_dir(&bare).unwrap();
    git.command(&bare, &["init", "--bare", "-b", "main"])
        .unwrap();
    git.command(&root, &["remote", "add", "origin", bare.to_str().unwrap()])
        .unwrap();
    git.command(&root, &["push", "-u", "origin", "main"])
        .unwrap();
    git.command(&root, &["update-ref", "-d", "refs/remotes/origin/main"])
        .unwrap();
    app.source_control.request(&ctx, None);
    finish_git(&ctx, &mut app);
    assert!(
        app.source_control
            .snapshot
            .as_ref()
            .unwrap()
            .upstream_missing
    );
    app.git_open_reconciliation(&ctx);
    finish_git(&ctx, &mut app);
    assert!(app.source_control.inspection_data().is_none());

    app.git_action(&ctx, Operation::Fetch);
    finish_git(&ctx, &mut app);
    assert!(matches!(
        app.source_control.inspection_data().as_deref(),
        Some(inspect::Data::Reconcile(_))
    ));
}
