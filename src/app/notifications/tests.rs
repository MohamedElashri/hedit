use super::*;
use crate::app::tests::{click_label, finish_app_job, frame, frame_size, key, text_rect};
fn fixture() -> (tempfile::TempDir, egui::Context, HeditApp) {
    let dir = tempfile::tempdir().unwrap();
    settings_store::TEST_CONFIG_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("config")));
    let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.choose_terminal(false);
    (dir, ctx, app)
}
#[test]
fn history_deduplicates_caps_bytes_and_entries() {
    let mut state = State::default();
    state.push(
        Kind::Error,
        Source::Build,
        "same".into(),
        Some(Action::Output { run: 0 }),
    );
    state.push(
        Kind::Error,
        Source::Build,
        "same".into(),
        Some(Action::Output { run: 0 }),
    );
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[0].count, 2);
    assert_eq!(state.unread(), 1);
    for i in 0..300 {
        state.push(
            Kind::Info,
            Source::Editor,
            format!("{i}:{}", "ع".repeat(5000)),
            None,
        );
    }
    assert!(state.entries.len() <= MAX_ENTRIES);
    assert!(state.bytes <= MAX_BYTES);
    assert_eq!(
        state.bytes,
        state.entries.iter().map(Entry::bytes).sum::<usize>()
    );
    let id = state.entries[0].id;
    state.remove(id);
    assert_eq!(
        state.bytes,
        state.entries.iter().map(Entry::bytes).sum::<usize>()
    );
}

#[test]
fn different_long_messages_are_kept_as_separate_notifications() {
    let mut state = State::default();
    let prefix = "a".repeat(MAX_MESSAGE_CHARS);
    for suffix in ["first failure", "second failure"] {
        state.push(
            Kind::Error,
            Source::Editor,
            format!("{prefix}{suffix}"),
            None,
        );
    }
    assert_eq!(state.entries.len(), 2);
    assert_eq!(state.unread(), 2);
}

#[test]
fn repeats_in_the_same_scope_keep_their_read_state_and_do_not_merge_with_other_runs() {
    let (_dir, _ctx, mut app) = fixture();
    let event = |run| Event {
        scope: Scope::Search(run),
        kind: Kind::Error,
        message: "Folder could not be read".into(),
        context: Some("workspace".to_owned().into()),
        action: Some(Action::SearchRun { run }),
    };
    app.publish_notification(event(1), None);
    app.notifications.entries[0].read = true;
    app.notify(Kind::Info, "Something unrelated happened".into(), None);
    app.publish_notification(event(1), None);
    app.publish_notification(event(2), None);
    assert_eq!(app.notifications.entries.len(), 3);
    assert!(app.notifications.entries[1].read);
    assert_eq!(app.notifications.entries[1].count, 2);
    assert!(!app.notifications.entries[2].read);
}

#[test]
fn a_repeated_notification_moves_to_the_latest_position_in_history_order() {
    let (_dir, _ctx, mut app) = fixture();
    let event = || Event {
        scope: Scope::Search(1),
        kind: Kind::Error,
        message: "Folder could not be read".into(),
        context: None,
        action: Some(Action::SearchRun { run: 1 }),
    };
    app.publish_notification(event(), None);
    app.notifications.entries[0].read = true;
    app.notify(Kind::Info, "Something unrelated happened".into(), None);
    app.publish_notification(event(), None);

    let latest = app.notifications.entries.back().unwrap();
    assert_eq!(latest.message, "Folder could not be read");
    assert_eq!(latest.count, 2);
    assert!(latest.read);
}

#[test]
fn actionless_results_are_archived_without_an_unread_badge_when_their_scope_ends() {
    let (_dir, _ctx, mut app) = fixture();
    app.publish_notification(
        Event {
            scope: Scope::Build(app.build.run_id),
            kind: Kind::Success,
            message: "Old build finished".into(),
            context: None,
            action: None,
        },
        Some("original build log".into()),
    );
    app.build.run_id += 1;
    app.observe_notifications();

    let entry = app.notifications.entries.back().unwrap();
    assert_eq!(entry.lifecycle, Lifecycle::Superseded);
    assert!(entry.read);
    assert_eq!(app.notifications.log(entry.id), Some("original build log"));
}

#[test]
fn resolving_a_failure_with_a_dismissed_alert_retires_its_action_and_keeps_history() {
    let (_dir, ctx, mut app) = fixture();
    app.checkpoint_failed("Storage temporarily unavailable".into());
    let id = app.notifications.entries[0].id;
    app.notifications.dismiss_entry(id);
    app.dismiss_error();
    assert_eq!(app.notifications.entries[0].lifecycle, Lifecycle::Open);

    app.checkpoint(&ctx);
    let started = Instant::now();
    while app.checkpoint_pending {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    let entry = &app.notifications.entries[0];
    assert_eq!(entry.lifecycle, Lifecycle::Resolved);
    assert!(entry.action.is_none());
}

#[test]
fn archived_output_opens_the_original_run_and_expired_logs_keep_the_message() {
    let (_dir, ctx, mut app) = fixture();
    for run in 1..=MAX_LOGS as u64 + 2 {
        app.publish_notification(
            Event {
                scope: Scope::Build(run),
                kind: Kind::Success,
                message: format!("Build {run} finished"),
                context: Some(format!("Workspace {run}").into()),
                action: Some(Action::Output { run }),
            },
            Some(format!("Captured build output for run {run}")),
        );
    }
    assert_eq!(app.notifications.logs.len(), MAX_LOGS);
    assert!(app.notifications.log_bytes <= MAX_LOG_BYTES);
    let expired = &app.notifications.entries[0];
    assert!(expired.has_log);
    assert!(app.notifications.log(expired.id).is_none());
    assert_eq!(expired.message, "Build 1 finished");

    app.build.run_id = 100;
    app.notifications.tab = Tab::History;
    app.toggle_notifications();
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    let expected = app.notifications.entries.back().unwrap().id;
    click_label(&ctx, &mut app, "Open log");
    assert_eq!(app.notifications.shown_log, Some((expected, 0)));
    assert_eq!(
        app.notifications.log(expected),
        Some("Captured build output for run 10")
    );
    assert_ne!(app.active_panel(), Some(workbench_panel::Panel::Output));
}

#[test]
fn a_covered_notification_window_leaves_messages_unread() {
    let (_dir, ctx, mut app) = fixture();
    app.present_error("Check the original copy".into(), None);
    app.toggle_notifications();
    let draw = |app: &mut HeditApp, covered| {
        let mut output = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(850.0, 620.0),
                )),
                focused: true,
                ..Default::default()
            },
            |ctx| {
                if covered {
                    egui::Window::new("Cover")
                        .order(egui::Order::Foreground)
                        .fade_in(false)
                        .fixed_pos([0.0, 0.0])
                        .fixed_size([800.0, 590.0])
                        .show(ctx, |ui| {
                            ui.allocate_space(egui::vec2(790.0, 560.0));
                        });
                }
                app.notification_center(ctx);
            },
        );
        output.textures_delta.clear();
    };
    for _ in 0..3 {
        draw(&mut app, true);
    }
    assert_eq!(app.notifications.unread(), 1);
    for _ in 0..3 {
        draw(&mut app, false);
    }
    assert_eq!(app.notifications.unread(), 0);
}

#[test]
fn worker_errors_are_captured_before_the_next_ui_frame() {
    let (_dir, ctx, mut app) = fixture();
    app.tx.send(Err("First worker error".into())).unwrap();
    app.tx.send(Err("Second worker error".into())).unwrap();
    app.receive(&ctx);
    let messages: Vec<_> = app
        .notifications
        .entries
        .iter()
        .map(|entry| entry.message.as_str())
        .collect();
    assert_eq!(messages, ["First worker error", "Second worker error"]);
}

#[test]
fn changing_search_scope_discards_a_waiting_error_and_retires_old_search_actions() {
    let (dir, ctx, mut app) = fixture();
    let root = dir.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    let run = app.quality.folder_generation;
    let action = Action::SearchRun { run };
    app.folder_search_notification(Kind::Error, "Old search failed".into());
    assert!(action.available(&app));

    let (tx, rx) = mpsc::channel();
    app.quality.folder_task = Some(folder_search::Task {
        cancel: Arc::new(AtomicBool::new(false)),
        rx,
    });
    app.quality.folder_roots = vec![root];
    tx.send(Err("Late search failure".into())).unwrap();
    app.close_folder();
    app.receive_folder_search(&ctx);
    assert!(!action.available(&app));
    app.notification_action(&ctx, action);
    assert_ne!(app.sidebar, workbench_navigation::Sidebar::Search);
    assert_eq!(app.notifications.entries.len(), 1);
    assert_eq!(
        app.notifications.entries[0].lifecycle,
        Lifecycle::Superseded
    );
}

#[test]
fn a_background_open_failure_preserves_the_active_recovery_alert() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("binary.dat");
    std::fs::write(&file, [0, 1, 2, 3]).unwrap();
    app.open(&ctx, Some(file));
    assert!(app.opens.pending());
    app.opens.interrupt_focus();
    app.checkpoint_at = Instant::now();
    app.checkpoint_failed("Recovery needs attention".into());
    let recovery = app.error.clone();
    let started = Instant::now();
    while app.opens.pending() {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.error, recovery);
    assert!(app
        .notifications
        .entries
        .iter()
        .any(|entry| entry.message.contains("binary file")
            && entry.lifecycle == Lifecycle::Superseded));
}

#[test]
fn a_background_open_failure_reports_failure_to_the_requesting_editor() {
    let (dir, ctx, mut app) = fixture();
    let binary = dir.path().join("binary.dat");
    std::fs::write(&binary, [0, 1, 2, 3]).unwrap();
    forward_file(&dir, &ctx, &mut app, &binary);
    app.opens.interrupt_focus();
    assert!(forwarded_open_result(&dir, &ctx, &mut app)
        .unwrap_err()
        .contains("binary file"));
    assert!(app.error.is_none());
}

#[test]
fn an_unrelated_open_failure_does_not_fail_a_forwarded_open() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("notes.txt");
    let binary = dir.path().join("binary.dat");
    std::fs::write(&file, "forwarded content").unwrap();
    std::fs::write(&binary, [0, 1, 2, 3]).unwrap();
    forward_file(&dir, &ctx, &mut app, &file);
    app.open(&ctx, Some(binary));

    forwarded_open_result(&dir, &ctx, &mut app).unwrap();
    assert!(app
        .workspace
        .open
        .iter()
        .any(|buffer| buffer.page.text == "forwarded content"));
    assert!(app.error.as_deref().unwrap().contains("binary file"));
}

#[test]
fn cancelling_an_unrelated_open_does_not_cancel_a_completed_forwarded_open() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "forwarded content").unwrap();
    forward_file(&dir, &ctx, &mut app, &file);
    finish_app_job(&mut app, &ctx);

    app.open(&ctx, Some(dir.path().join("unrelated.txt")));
    app.cancel_opens();
    forwarded_open_result(&dir, &ctx, &mut app).unwrap();
    assert_eq!(app.active().page.text, "forwarded content");
}

#[test]
fn a_cancelled_forwarded_open_reports_cancellation() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "forwarded content").unwrap();
    forward_file(&dir, &ctx, &mut app, &file);
    app.cancel_opens();

    assert_eq!(
        forwarded_open_result(&dir, &ctx, &mut app).unwrap_err(),
        "File opening cancelled."
    );
}

#[test]
fn a_forwarded_project_open_reports_its_parser_failure() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("broken.hedit-project");
    std::fs::write(&file, "invalid project").unwrap();
    forward_file(&dir, &ctx, &mut app, &file);

    let error = forwarded_open_result(&dir, &ctx, &mut app).unwrap_err();
    assert_eq!(app.error.as_deref(), Some(error.as_str()));
}

#[test]
fn a_forwarded_project_open_reports_a_failure_to_checkpoint_the_old_workspace() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("new.hedit-project");
    hedit::projects::save(&file, &Default::default(), &Default::default()).unwrap();
    let obstructed = dir.path().join("session/session.json");
    std::fs::create_dir(&obstructed).unwrap();
    app.checkpoint_at = Instant::now();
    forward_file(&dir, &ctx, &mut app, &file);
    let start = Instant::now();
    while app.opens.pending() || app.jobs.is_running() {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    let error = app
        .error
        .clone()
        .expect("the old workspace checkpoint failed");
    assert!(app.quality.project_path.is_none());
    std::fs::remove_dir(&obstructed).unwrap();

    assert_eq!(forwarded_open_result(&dir, &ctx, &mut app), Err(error));
}

#[test]
fn a_project_switch_blocked_by_a_workspace_commit_keeps_every_tab() {
    let (dir, ctx, mut app) = fixture();
    let project = dir.path().join("next.hedit-project");
    hedit::projects::save(&project, &Default::default(), &Default::default()).unwrap();
    let old = dir.path().join("original.txt");
    let draft = dir.path().join("draft.txt");
    std::fs::write(&old, "saved text").unwrap();
    std::fs::write(&draft, "saved draft").unwrap();
    app.open(&ctx, Some(old));
    finish_app_job(&mut app, &ctx);
    app.open(&ctx, Some(draft));
    finish_app_job(&mut app, &ctx);
    let i = app.workspace.active;
    let text = app.workspace.open[i].page.text.clone();
    app.workspace.open[i]
        .page
        .text
        .push_str(" with unsaved edits");
    app.workspace.edit(i, &text).unwrap();
    let ids: Vec<_> = app
        .workspace
        .open
        .iter()
        .map(|buffer| buffer.view.id)
        .collect();
    let (generation, _) = app.workspace.editor.document_set().unwrap();
    let frozen = app
        .workspace
        .editor
        .freeze_workspace(generation, 1, &[])
        .unwrap();
    forward_file(&dir, &ctx, &mut app, &project);
    let start = Instant::now();
    while app.opens.pending() || app.jobs.is_running() {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }

    assert_eq!(
        app.workspace
            .open
            .iter()
            .map(|buffer| buffer.view.id)
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(app.active().page.text, "saved draft with unsaved edits");
    drop(frozen);

    let error = forwarded_open_result(&dir, &ctx, &mut app).unwrap_err();
    assert!(error.contains("awaiting a workspace commit"));
    assert!(app.quality.project_path.is_none());
}

#[test]
fn a_forwarded_open_waits_until_a_deferred_read_can_be_applied() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "before the commit").unwrap();
    app.checkpoint_at = Instant::now();
    let (generation, _) = app.workspace.editor.document_set().unwrap();
    let frozen = app
        .workspace
        .editor
        .freeze_workspace(generation, 1, &[])
        .unwrap();
    forward_file(&dir, &ctx, &mut app, &file);
    wait_for_deferred_open(&ctx, &mut app);

    app.checkpoint(&ctx);
    let start = Instant::now();
    while app.checkpoint_pending {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    app.poll_incoming(&ctx);
    assert!(!dir.path().join("session/requests/open.reply").exists());
    assert!(app.quality.incoming.is_some());
    std::fs::write(&file, "after the commit").unwrap();
    drop(frozen);

    forwarded_open_result(&dir, &ctx, &mut app).unwrap();
    assert_eq!(app.active().page.text, "after the commit");
}

#[test]
fn cancelling_a_deferred_forwarded_open_keeps_it_closed_after_the_commit() {
    for reread_in_progress in [false, true] {
        let (dir, ctx, mut app) = fixture();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "this should stay closed").unwrap();
        let (generation, _) = app.workspace.editor.document_set().unwrap();
        let frozen = app
            .workspace
            .editor
            .freeze_workspace(generation, 1, &[])
            .unwrap();
        forward_file(&dir, &ctx, &mut app, &file);
        wait_for_deferred_open(&ctx, &mut app);
        drop(frozen);

        let held = reread_in_progress.then(|| app.broker_deferred.pop_front().unwrap());
        app.broker_deferred_running = reread_in_progress;
        app.cancel_opens();
        if let Some(mut deferred) = held {
            deferred.refresh = false;
            app.tx
                .send(Ok(crate::app::Action::ExtensionDeferred(Box::new(
                    deferred,
                ))))
                .unwrap();
        }

        assert_eq!(
            forwarded_open_result(&dir, &ctx, &mut app).unwrap_err(),
            "File opening cancelled."
        );
        assert!(!app.broker_deferred_running);
        assert!(!app
            .workspace
            .open
            .iter()
            .any(|buffer| buffer.page.text == "this should stay closed"));
    }
}

#[test]
fn a_forwarded_location_that_changes_during_the_read_reports_failure() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "first line\nsecond line\n").unwrap();
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    let old = app.active().page.info.clone();
    let (generation, _) = app.workspace.editor.document_set().unwrap();
    let frozen = app
        .workspace
        .editor
        .freeze_workspace(generation, 1, &[(old.id, old.revision)])
        .unwrap();
    let target = PathBuf::from(format!("{}:2", file.display()));
    forward_file(&dir, &ctx, &mut app, &target);
    wait_for_deferred_open(&ctx, &mut app);

    std::fs::write(&file, "updated by the commit\n").unwrap();
    let mut document = Document::open(old.id, &file).unwrap();
    let mut page = document.page(0).unwrap();
    let shared = app.workspace.editor.get(old.id).unwrap();
    shared
        .lock()
        .unwrap()
        .accept_workspace_copy(1, document)
        .unwrap();
    page.info = shared.lock().unwrap().info();
    drop(frozen);
    app.workspace.open[app.workspace.active].page = page;

    let error = forwarded_open_result(&dir, &ctx, &mut app).unwrap_err();
    assert!(error.contains("file changed while opening"));
    assert_eq!(app.active().page.text, "updated by the commit\n");
}

fn wait_for_deferred_open(ctx: &egui::Context, app: &mut HeditApp) {
    let start = Instant::now();
    while app.broker_deferred.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(ctx);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_forwarded_pdf_refused_at_the_tab_limit_reports_failure_without_replacing_recovery() {
    let (dir, ctx, mut app) = fixture();
    let root = dir.path().canonicalize().unwrap();
    let group = app.panes.focused_id();
    for tab in 0..pdf_viewer::MAX_TABS {
        let path = root.join(format!("{tab}.pdf"));
        app.opened_pdf(&ctx, group, path, false).unwrap();
    }
    assert_eq!(app.pdf_tabs.open_paths().count(), pdf_viewer::MAX_TABS);
    let file = root.join("one-too-many.pdf");
    std::fs::write(&file, b"%PDF-1.7\n").unwrap();
    app.checkpoint_at = Instant::now();
    forward_file(&dir, &ctx, &mut app, &file);
    app.opens.interrupt_focus();
    app.checkpoint_failed("Existing recovery alert".into());
    let recovery = app.error.clone();

    let start = Instant::now();
    while app.opens.pending() {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.error, recovery);
    app.checkpoint(&ctx);
    let error = forwarded_open_result(&dir, &ctx, &mut app).unwrap_err();
    assert!(error.contains("Close a PDF tab"));
    assert!(app
        .notifications
        .entries
        .iter()
        .any(|entry| { entry.message == error && entry.lifecycle == Lifecycle::Superseded }));
}

fn forward_file(
    dir: &tempfile::TempDir,
    ctx: &egui::Context,
    app: &mut HeditApp,
    path: &std::path::Path,
) {
    let mailbox = dir.path().join("session/requests");
    std::fs::create_dir_all(&mailbox).unwrap();
    let request = hedit::ipc::Request {
        files: vec![hedit::ipc::WirePath::new(path)],
        stdin: None,
        new_buffer: false,
        wait: None,
        activation: Default::default(),
    };
    std::fs::write(
        mailbox.join("open.request"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    let started = Instant::now();
    while app.quality.incoming.is_none() {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.poll_incoming(ctx);
        thread::sleep(Duration::from_millis(5));
    }
    app.receive(ctx);
    assert!(app.opens.pending());
}

fn forwarded_open_result(
    dir: &tempfile::TempDir,
    ctx: &egui::Context,
    app: &mut HeditApp,
) -> Result<(), String> {
    let reply = dir.path().join("session/requests/open.reply");
    let started = Instant::now();
    while !reply.exists() {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(ctx);
        app.poll_incoming(ctx);
        thread::sleep(Duration::from_millis(5));
    }
    serde_json::from_slice(&std::fs::read(reply).unwrap()).unwrap()
}

#[test]
fn checkpoint_alert_offers_save_as_without_stealing_focus_and_keeps_it_after_dismissal() {
    let (_dir, ctx, mut app) = fixture();
    ctx.enable_accesskit();
    let save_as_enabled = |output: &egui::FullOutput| {
        !output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(Command::SaveAs.label()))
            .expect("Save As button")
            .1
            .is_disabled()
    };
    app.settings.show_sidebar = false;
    app.checkpoint_at = Instant::now() + Duration::from_secs(60);
    let size = egui::vec2(440.0, 360.0);
    frame_size(&ctx, &mut app, vec![], size);
    frame_size(
        &ctx,
        &mut app,
        vec![egui::Event::Text("draft".into())],
        size,
    );
    assert!(ctx.memory(|m| m.has_focus(app.editor_id())));
    app.checkpoint_failed("Scratch storage is full".into());
    let output = frame_size(&ctx, &mut app, vec![], size);
    assert!(ctx.memory(|m| m.has_focus(app.editor_id())));
    for label in [
        "Retry checkpoint",
        Command::SaveAs.label(),
        "Recent edits may be lost. Save each modified tab to disk.",
        "Scratch storage is full",
    ] {
        assert!(
            output.shapes.iter().any(|s| {
                text_rect(&s.shape, label)
                    .is_some_and(|rect| rect.right() <= size.x && s.clip_rect.contains_rect(rect))
            }),
            "{label} bounds and clip {:?}",
            output
                .shapes
                .iter()
                .find_map(|s| text_rect(&s.shape, label).map(|rect| (rect, s.clip_rect)))
        );
    }
    assert!(save_as_enabled(&output));

    app.dismiss_error();
    app.toggle_notifications();
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    let output = frame(&ctx, &mut app, vec![]);
    for label in ["Retry checkpoint", Command::SaveAs.label()] {
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, label).is_some()));
    }
    assert!(save_as_enabled(&output));
    assert_eq!(app.active().page.text, "draft");
    app.workspace.new_buffer().unwrap();
    assert!(!save_as_enabled(&frame(&ctx, &mut app, vec![])));
}

#[test]
fn checkpoint_save_as_cannot_target_a_hidden_or_switched_document() {
    let (_dir, ctx, mut app) = fixture();
    let action = Action::SaveDraftAs {
        view: app.active().view.id,
    };
    app.checkpoint_failed("Scratch storage is full".into());
    assert!(!action.available(&app));
    app.workspace.open[0].page.text = "first".into();
    app.workspace.edit(0, "").unwrap();
    assert!(action.available(&app));
    app.preferences_open = true;
    assert!(!action.available(&app));
    app.preferences_open = false;
    app.dismiss_error();
    app.toggle_notifications();
    app.workspace.new_buffer().unwrap();
    app.workspace.open[1].page.text = "second".into();
    app.workspace.edit(1, "").unwrap();
    assert!(!action.available(&app));
    app.notification_action(&ctx, action);
    assert!(app.notifications.open);
    assert!(!app.jobs.is_running());
    assert_eq!(app.active().page.text, "second");
    let current = Action::SaveDraftAs {
        view: app.active().view.id,
    };
    assert!(current.available(&app));
    app.checkpoint_error = None;
    assert!(!current.available(&app));
}

#[test]
fn automatic_checkpoint_retries_do_not_repeat_the_same_alert() {
    let (dir, ctx, mut app) = fixture();
    let manifest = dir.path().join("session/session.json");
    std::fs::create_dir(&manifest).unwrap();
    let finish = |app: &mut HeditApp| {
        assert!(app.checkpoint_pending);
        let started = Instant::now();
        while app.checkpoint_pending {
            assert!(started.elapsed() < Duration::from_secs(5));
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
    };

    app.changed();
    app.checkpoint(&ctx);
    finish(&mut app);
    let error = app.error.clone().unwrap();
    assert!(error.starts_with(CHECKPOINT_FAILED));
    app.dismiss_error();
    app.notifications.entries.back_mut().unwrap().read = true;

    app.checkpoint_at = Instant::now() - Duration::from_secs(2);
    app.receive(&ctx);
    finish(&mut app);
    assert_eq!(app.error, None);
    let entry = app.notifications.entries.back().unwrap();
    assert!(entry.read);
    assert_eq!(entry.count, 1);

    app.notification_action(&ctx, Action::Checkpoint);
    finish(&mut app);
    assert_eq!(app.error.as_deref(), Some(error.as_str()));
    assert!(!app.notifications.entries.back().unwrap().read);

    app.request_quit();
    app.receive(&ctx);
    finish(&mut app);
    assert!(!app.closing);
    assert!(!app.exit_ready);
    assert_ne!(app.generation, app.persisted);

    std::fs::remove_dir(&manifest).unwrap();
    app.notification_action(&ctx, Action::Checkpoint);
    finish(&mut app);
    assert_eq!(app.generation, app.persisted);
    assert_eq!(app.error, None);
}

#[test]
fn a_forwarded_open_respects_the_recovery_retry_delay() {
    let (dir, ctx, mut app) = fixture();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "forwarded content").unwrap();
    forward_file(&dir, &ctx, &mut app, &file);
    finish_app_job(&mut app, &ctx);
    let start = Instant::now();
    while app.checkpoint_pending {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }

    app.changed();
    app.checkpoint_failed("Storage temporarily unavailable".into());
    app.checkpoint_at = Instant::now();
    app.poll_incoming(&ctx);
    assert!(app.quality.incoming.is_some());
    assert!(!app.checkpoint_pending);
    app.checkpoint_at -= Duration::from_secs(2);
    forwarded_open_result(&dir, &ctx, &mut app).unwrap();
}

#[test]
fn successful_checkpoint_retires_retry_but_keeps_failure_in_history() {
    let (_dir, ctx, mut app) = fixture();
    app.checkpoint_failed("Temporary storage error".into());
    assert_eq!(
        app.notifications.entries.back().unwrap().action,
        Some(Action::Checkpoint)
    );
    app.checkpoint(&ctx);
    let started = Instant::now();
    while app.checkpoint_pending {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.is_none());
    let failure = app.notifications.entries.back().unwrap();
    assert!(failure.message.contains("Temporary storage error"));
    assert_eq!(failure.action, None);
}

#[test]
fn opening_update_details_from_history_replaces_the_other_dialogs() {
    let (_dir, ctx, mut app) = fixture();
    app.preferences_open = true;
    app.about_open = true;
    app.focus_editor = true;
    app.notification_action(&ctx, Action::UpdateRun { run: 0 });
    assert!(app.updates.open);
    assert!(!app.preferences_open);
    assert!(!app.about_open);
    assert!(!app.focus_editor);
    assert!(!app.updates.active());
}

#[test]
fn a_successful_save_retires_older_retry_actions() {
    let (dir, ctx, mut app) = fixture();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "original").unwrap();
    app.open(&ctx, Some(path));
    finish_app_job(&mut app, &ctx);
    let retry = Action::RetrySave {
        view: app.active().view.id,
        path: app.active().page.info.path.clone(),
        save_as: false,
    };
    app.present_error("The initial save failed".into(), Some(retry.clone()));
    app.save_file(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert!(app
        .notifications
        .entries
        .iter()
        .any(|entry| entry.message == "The initial save failed"));
    assert!(!app
        .notifications
        .entries
        .iter()
        .any(|entry| entry.action.as_ref() == Some(&retry)));
    assert_eq!(
        app.notifications.bytes,
        app.notifications
            .entries
            .iter()
            .map(Entry::bytes)
            .sum::<usize>()
    );
}

#[test]
fn save_as_destination_conflicts_offer_a_retry_for_the_original_tab() {
    let (dir, ctx, mut app) = fixture();
    let original = dir.path().join("original.txt");
    let occupied = dir.path().join("occupied.txt");
    std::fs::write(&original, "original").unwrap();
    std::fs::write(&occupied, "occupied").unwrap();
    app.open(&ctx, Some(original));
    finish_app_job(&mut app, &ctx);
    let view = app.active().view.id;
    let path = app.active().page.info.path.clone();
    app.open(&ctx, Some(occupied.clone()));
    finish_app_job(&mut app, &ctx);
    app.save_to_path(&ctx, view, Some(occupied.clone()));
    app.observe_notifications();
    assert_eq!(std::fs::read_to_string(occupied).unwrap(), "occupied");
    assert!(!app.jobs.is_running());
    let error = app.notifications.entries.back().unwrap();
    assert_eq!(error.source, Source::Save);
    assert_eq!(
        error.action,
        Some(Action::RetrySave {
            view,
            path,
            save_as: true
        })
    );
}
#[test]
fn passive_errors_do_not_take_focus_and_dismissal_keeps_history() {
    let (_dir, ctx, mut app) = fixture();
    frame(&ctx, &mut app, vec![]);
    let focus = ctx.memory(|m| m.focused());
    app.error = Some("A recoverable problem".into());
    app.observe_notifications();
    assert_eq!(ctx.memory(|m| m.focused()), focus);
    assert!(!app.notifications.open);
    assert_eq!(app.notifications.entries.len(), 1);
    app.error = None;
    app.observe_notifications();
    assert_eq!(app.notifications.entries.len(), 1);
    app.execute(&ctx, Command::Notifications);
    assert!(app.notifications.open);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    assert_eq!(app.notifications.unread(), 0);
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!app.notifications.open);
    assert_eq!(app.notifications.entries.len(), 1);
}

#[test]
fn filtering_history_leaves_hidden_alerts_unread() {
    let (_dir, ctx, mut app) = fixture();
    app.notify(
        Kind::Warning,
        "Build reported a warning".into(),
        Some(Action::Output { run: 0 }),
    );
    app.present_error("The file is unavailable".into(), None);
    app.notifications.filter = SeverityFilter::Warnings;
    app.toggle_notifications();
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    assert!(app.notifications.entries[0].read);
    assert!(!app.notifications.entries[1].read);
    assert_eq!(app.notifications.unread_kind(), Kind::Error);
}

#[test]
fn notification_filter_and_log_keep_keyboard_input_out_of_the_editor() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("Unsaved work".into())],
    );
    assert_eq!(app.active().page.text, "Unsaved work");
    assert!(app.active().page.info.dirty);
    let revision = app.active().page.info.revision;

    app.publish_notification(
        Event {
            scope: Scope::Editor,
            kind: Kind::Success,
            message: "Captured report".into(),
            context: None,
            action: None,
        },
        Some("report output".into()),
    );
    app.notifications.tab = Tab::History;
    app.execute(&ctx, Command::Notifications);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    frame(&ctx, &mut app, vec![egui::Event::Text("Captured".into())]);
    assert_eq!(app.notifications.query, "Captured");
    assert_eq!(app.active().page.info.revision, revision);

    click_label(&ctx, &mut app, "Open log");
    assert!(app.notifications.shown_log.is_some());
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.notifications.shown_log.is_none());
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text(" report".into())]);
    assert_eq!(app.notifications.query, "Captured report");
    assert_eq!(app.active().page.text, "Unsaved work");
    assert_eq!(app.active().page.info.revision, revision);
}

#[test]
fn long_alert_keeps_details_reachable_in_narrow_git_review() {
    let (_dir, ctx, mut app) = fixture();
    app.settings.show_folders = false;
    app.settings.show_sidebar = false;
    app.source_control.review_tab = true;
    app.activate_review();
    app.present_error(
        format!("Cannot open notes.txt\n{}", "Details\n".repeat(800)),
        None,
    );
    let size = egui::vec2(440.0, 360.0);
    frame_size(&ctx, &mut app, vec![], size);
    let output = frame_size(&ctx, &mut app, vec![], size);
    assert!(app.source_control.open);
    for label in ["Editor error", "View details", "Cannot open notes.txt"] {
        let rect = output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, label))
            .unwrap();
        assert!(
            rect.right() < size.x && rect.bottom() < 140.0,
            "{label}: {rect:?}"
        );
    }
}

#[test]
fn replaced_build_output_cannot_be_opened_from_history() {
    let (_dir, ctx, mut app) = fixture();
    let action = Action::Output {
        run: app.build.run_id,
    };
    assert!(action.available(&app));
    app.build.run_id += 1;
    assert!(!action.available(&app));
    app.notification_action(&ctx, action);
    assert_ne!(app.active_panel(), Some(workbench_panel::Panel::Output));
}

#[test]
fn a_background_error_cannot_take_a_save_retry() {
    let (_dir, ctx, mut app) = fixture();
    let (job, _) = app.start_test_job(None);
    let retry = Action::RetrySave {
        view: app.active().view.id,
        path: None,
        save_as: false,
    };
    app.notifications.pending_save = Some((job, retry.clone()));
    app.tx
        .send(Err("An unrelated worker stopped".into()))
        .unwrap();
    app.receive(&ctx);
    assert_eq!(app.notifications.entries.back().unwrap().action, None);
    app.tx
        .send(Ok(crate::app::Action::JobCompleted(Box::new(
            jobs::Completion {
                id: job,
                event: Err("Could not save".into()),
            },
        ))))
        .unwrap();
    app.receive(&ctx);
    let entry = app.notifications.entries.back().unwrap();
    assert_eq!(entry.source, Source::Save);
    assert_eq!(entry.action.as_ref(), Some(&retry));
}
#[test]
fn retry_save_uses_original_document_identity_after_switching_tabs() {
    let (dir, ctx, mut app) = fixture();
    let path = dir.path().join("original.txt");
    std::fs::write(&path, "original").unwrap();
    app.open(&ctx, Some(path.clone()));
    finish_app_job(&mut app, &ctx);
    let view = app.active().view.id;
    let original_path = app.active().page.info.path.clone();
    app.batch(hedit::advanced::Batch {
        text: "edited".into(),
        selections: vec![hedit::advanced::Selection::caret(0)],
    });
    app.execute(&ctx, Command::New);
    finish_app_job(&mut app, &ctx);
    let scratch = app.active().view.id;
    app.notification_action(
        &ctx,
        Action::RetrySave {
            view,
            path: original_path,
            save_as: false,
        },
    );
    finish_app_job(&mut app, &ctx);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "edited");
    assert_ne!(app.active().view.id, scratch);
    assert_eq!(app.active().view.id, view);
    assert!(app
        .workspace
        .open
        .iter()
        .any(|b| b.view.id == scratch && b.page.text.is_empty()));
}
#[test]
fn stale_retry_cannot_save_another_document_or_a_retargeted_path() {
    let (_dir, ctx, mut app) = fixture();
    let view = app.active().view.id;
    app.notification_action(
        &ctx,
        Action::RetrySave {
            view,
            path: Some("old.txt".into()),
            save_as: false,
        },
    );
    assert!(!app.jobs.is_running());
    assert!(app.notice.contains("original file"));
    assert!(app.active().page.info.path.is_none());
}
#[test]
fn notification_controls_cancel_only_named_cooperative_work() {
    let (_dir, ctx, mut app) = fixture();
    let cancel = Arc::new(AtomicBool::new(false));
    let (_tx, rx) = mpsc::channel();
    app.quality.folder_task = Some(folder_search::Task {
        cancel: cancel.clone(),
        rx,
    });
    app.execute(&ctx, Command::Notifications);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    click_label(&ctx, &mut app, "Cancel search");
    assert!(cancel.load(Ordering::Relaxed));
    assert!(app.notifications.open);
}
#[test]
fn clearing_history_does_not_dismiss_recovery_errors_or_cancel_work() {
    let (_dir, ctx, mut app) = fixture();
    app.error = Some("Recovery needs attention".into());
    app.observe_notifications();
    app.notify(Kind::Info, "A completed operation".into(), None);
    app.notifications.tab = Tab::History;
    let (_, cancel) = app.start_test_job(None);
    app.execute(&ctx, Command::Notifications);
    assert!(app.notifications.open);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    click_label(&ctx, &mut app, "Clear history");
    assert_eq!(app.notifications.entries.len(), 1);
    assert_eq!(app.notifications.entries[0].lifecycle, Lifecycle::Open);
    assert_eq!(app.error.as_deref(), Some("Recovery needs attention"));
    assert!(!cancel.load(Ordering::Relaxed));
}

#[test]
fn dismissing_recovery_in_notifications_keeps_the_retry_after_clearing_history() {
    let (_dir, ctx, mut app) = fixture();
    // Let startup recovery persist before simulating a later checkpoint failure.
    app.checkpoint(&ctx);
    let started = Instant::now();
    while app.checkpoint_pending {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            app.error
        );
        frame(&ctx, &mut app, vec![]);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.generation, app.persisted);
    assert!(app.error.is_none());
    app.checkpoint_failed("Scratch storage is full".into());
    app.toggle_notifications();
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    click_label(&ctx, &mut app, "Dismiss alert");
    assert!(app.error.is_none());
    app.notifications.clear_history();
    assert_eq!(app.notifications.entries.len(), 1);
    let recovery = &app.notifications.entries[0];
    assert_eq!(recovery.lifecycle, Lifecycle::Open);
    assert_eq!(recovery.action, Some(Action::Checkpoint));
}

#[test]
fn a_file_error_that_expires_unseen_remains_unread_in_history() {
    let (dir, ctx, mut app) = fixture();
    let path = dir.path().join("unreadable.dat");
    std::fs::write(&path, [0, 1, 2, 3]).unwrap();
    app.open(&ctx, Some(path));
    let started = Instant::now();
    while app.opens.pending() {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.notifications.unread(), 1);
    let (_, shown) = app.transient_error.as_ref().unwrap();
    app.expire_error(*shown + FILE_ERROR_TIME);

    assert!(app.error.is_none());
    assert_eq!(app.notifications.unread(), 1);
    let failure = app.notifications.entries.back().unwrap();
    assert!(failure.message.contains("binary file"));
    assert_eq!(failure.lifecycle, Lifecycle::Recorded);
}

#[test]
fn language_error_opens_server_settings_during_a_save() {
    let (_dir, ctx, mut app) = fixture();
    let (_, cancel) = app.start_test_job(None);
    app.toggle_notifications();
    app.notification_action(
        &ctx,
        Action::LanguageSession {
            session: app.languages.notification_session(),
        },
    );
    assert!(app.preferences_open);
    assert_eq!(app.preferences_page, PreferencesPage::LanguageServers);
    assert!(!app.notifications.open);
    assert!(app.jobs.is_running());
    assert!(!cancel.load(Ordering::Relaxed));
}
