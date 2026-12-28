use super::close::Choice;
use super::tests::{click_label, finish_app_job, frame, frame_size, key, text_rect};
use super::*;

fn disk_app() -> (tempfile::TempDir, egui::Context, HeditApp, PathBuf, u64) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    std::fs::write(&path, "original\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.open(&ctx, Some(path.clone()));
    finish_app_job(&mut app, &ctx);
    // Finish startup recovery before the edit under test. Quit's deadline
    // measures the final checkpoint, independently of this setup write.
    while app.checkpoint_pending || app.generation != app.persisted {
        app.checkpoint(&ctx);
        assert!(app.error.is_none(), "{:?}", app.error);
        app.checkpoint_worker.take().unwrap().wait();
        app.receive(&ctx);
        assert!(app.error.is_none(), "{:?}", app.error);
    }
    let id = app.active().view.id;
    edit(&mut app, "edited\n");
    (directory, ctx, app, path, id)
}

fn edit(app: &mut HeditApp, text: &str) {
    let old = app.active().page.text.clone();
    app.workspace.open[app.workspace.active].page.text = text.into();
    app.workspace.edit(app.workspace.active, &old).unwrap();
    app.changed();
}

#[test]
fn closing_and_reopening_rotate_document_lifetimes_without_a_ui_frame() {
    let (_directory, _ctx, mut app, _path, id) = disk_app();
    let old = app.workspace.editor.document_lifetime(id).unwrap();
    app.workspace.open[app.workspace.active].page.info = app
        .workspace
        .editor
        .get(id)
        .unwrap()
        .lock()
        .unwrap()
        .save(None)
        .unwrap();
    app.workspace.close(app.workspace.active).unwrap();
    assert!(!old.current());
    assert!(app.workspace.editor.get(id).is_err());
    app.workspace.reopen().unwrap();
    let id = app.active().view.id;
    let reopened = app.workspace.editor.document_lifetime(id).unwrap();
    assert!(reopened.current() && !reopened.same(&old));
    app.workspace.forget(app.workspace.active).unwrap();
    assert!(!reopened.current());
    assert!(app.workspace.editor.get(id).is_err());
}

#[test]
fn last_blank_tab_has_no_close_button_and_ignores_close_actions() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let id = app.active().view.id;
    let name = app.active().view.name.clone();
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!app.command_enabled(Command::Close));
    assert!(!output
        .shapes
        .iter()
        .any(|s| text_rect(&s.shape, "OPEN FILES").is_some()));
    let tabs = egui::containers::panel::PanelState::load(
        &ctx,
        ctx.viewport_id().root_ui_id().with("tabs"),
    )
    .unwrap()
    .outer_rect;
    assert!(!output.shapes.iter().any(|s| matches!(&s.shape,
        egui::Shape::Mesh(mesh) if hedit::icons::Icon::Close.matches_texture(&ctx, mesh.texture_id)
            && tabs.contains_rect(mesh.calc_bounds())
    )));
    let tab = output
        .shapes
        .iter()
        .filter_map(|s| text_rect(&s.shape, &name))
        .find(|rect| tabs.contains(rect.center()))
        .unwrap();
    for pressed in [true, false] {
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(tab.center()),
                egui::Event::PointerButton {
                    pos: tab.center(),
                    button: egui::PointerButton::Middle,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    frame(&ctx, &mut app, vec![key(Key::W, Modifiers::COMMAND)]);
    for command in [Command::Close, Command::CloseAll, Command::CloseUnmodified] {
        app.execute(&ctx, command);
        assert_eq!(app.workspace.open.len(), 1);
        assert_eq!(app.active().view.id, id);
        assert_eq!(app.active().view.name, name);
        assert!(app.workspace.closed.is_empty());
        assert!(!app.closing);
    }
    app.execute(&ctx, Command::New);
    assert!(app.command_enabled(Command::Close));
    let output = frame(&ctx, &mut app, vec![]);
    let tabs = egui::containers::panel::PanelState::load(
        &ctx,
        ctx.viewport_id().root_ui_id().with("tabs"),
    )
    .unwrap()
    .outer_rect;
    assert_eq!(output.shapes.iter().filter(|s| matches!(&s.shape,
        egui::Shape::Mesh(mesh) if hedit::icons::Icon::Close.matches_texture(&ctx, mesh.texture_id)
            && tabs.contains_rect(mesh.calc_bounds())
    )).count(), 2);
    app.execute(&ctx, Command::CloseAll);
    assert_eq!(app.workspace.open.len(), 1);
    assert_eq!(app.active().view.id, id);
    assert!(app.workspace.closed.is_empty());
    app.execute(&ctx, Command::Quit);
    assert!(app.closing, "the empty tab must not prevent quitting");
}

#[test]
fn close_prompts_without_writing_and_cancel_keeps_edits() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    app.receive(&ctx);
    assert!(app.close_flow.is_some());
    assert!(!app.exit_ready);
    assert!(!app.jobs.is_running());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
    assert_eq!(app.active().view.id, id);
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![]);
    for label in ["Save", "Discard", "Cancel"] {
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, label).is_some()));
    }
    click_label(&ctx, &mut app, "Cancel");
    assert!(app.close_flow.is_none());
    assert!(!app.closing);
    assert_eq!(app.active().page.text, "edited\n");
    assert!(app.active().page.info.dirty);
}

#[test]
fn file_menu_save_writes_the_active_file_and_keeps_it_open() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "File");
    click_label(&ctx, &mut app, "Save");
    finish_app_job(&mut app, &ctx);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "edited\n");
    assert_eq!(app.active().view.id, id);
    assert!(!app.active().page.info.dirty);
}

#[test]
fn save_button_writes_before_closing_and_reopen_is_clean() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Save");
    finish_app_job(&mut app, &ctx);
    assert!(!app.closing);
    assert!(app.close_flow.is_none());
    assert!(!app.workspace.open.iter().any(|b| b.view.id == id));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited\n");
    app.execute(&ctx, Command::Reopen);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "edited\n");
    assert!(!app.active().page.info.dirty);
}

#[test]
fn dont_save_discards_from_shelf_undo_and_recovery_without_writing() {
    let (directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Discard");
    finish_app_job(&mut app, &ctx);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
    assert!(!app.workspace.open.iter().any(|b| b.view.id == id));
    app.execute(&ctx, Command::Reopen);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "original\n");
    assert!(!app.active().page.info.dirty);
    app.execute(&ctx, Command::Undo);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "original\n");
    app.workspace.checkpoint().unwrap();
    drop(app);
    let (restored, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(restored.open[restored.active].page.text, "original\n");
    assert!(!restored.open[restored.active].page.info.dirty);
}

#[test]
fn failed_ssh_discard_keeps_the_tab_and_its_draft() {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let id = workspace.editor.id();
    let mut document = Document::remote_memory(
        id,
        "hedit-ssh://disconnected-discard/notes.txt".into(),
        "unsaved remotely\n".into(),
        1,
        true,
        "UTF-8".into(),
        false,
    )
    .unwrap();
    let page = document.page(0).unwrap();
    workspace.add(document, page).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.request_close(vec![id]);
    // Keep local startup recovery out of this synthetic SSH fixture.
    app.persisted = app.generation;
    app.choose_close(&ctx, Choice::Discard);
    let completion = app.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    app.tx.send(completion).unwrap();
    app.receive(&ctx);
    assert!(!app.jobs.is_running());
    let kept = app
        .workspace
        .open
        .iter()
        .find(|buffer| buffer.view.id == id)
        .unwrap();
    assert!(kept.page.info.dirty);
    assert_eq!(kept.page.text, "unsaved remotely\n");
    assert!(
        app.error
            .as_deref()
            .is_some_and(|error| error.contains("disconnected")),
        "{:?}",
        app.error
    );
    assert!(!app.closing);
}

#[test]
#[ignore = "requires the disposable SSH fixture from make test-remote-live"]
fn ssh_save_as_keeps_close_pending_until_saved_or_cancelled() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = remote::live_test_workspace(directory.path());
    let remote = workspace.remote.clone().unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.remote_new(&ctx);
    finish_app_job(&mut app, &ctx);
    let id = app.active().view.id;
    assert!(app.active().page.info.path.is_none());
    edit(&mut app, "kept remotely\n");

    app.request_close(vec![id]);
    app.choose_close(&ctx, Choice::Save);
    assert!(app.close_flow.is_some());
    assert!(matches!(app.remote_ui.picker, Some(remote::Picker::Save(target)) if target == id));
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.close_flow.is_none());
    assert!(app.remote_ui.picker.is_none());
    assert_eq!(app.active().page.text, "kept remotely\n");
    assert!(app.active().page.info.dirty);

    app.request_close(vec![id]);
    app.choose_close(&ctx, Choice::Save);
    app.remote_ui.path = "saved-note.txt".into();
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Continue");
    finish_app_job(&mut app, &ctx);
    assert!(app.remote_ui.picker.is_none());
    assert!(app.close_flow.is_none());
    assert!(!app.workspace.open.iter().any(|buffer| buffer.view.id == id));
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(&remote.config.root).join("saved-note.txt")).unwrap(),
        "kept remotely\n"
    );
    remote.disconnect().unwrap();
}

#[test]
fn escape_cancels_tab_close_and_shortcuts_cannot_edit_behind_prompt() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    frame(&ctx, &mut app, vec![key(Key::W, Modifiers::COMMAND)]);
    assert!(app.close_flow.is_some());
    assert_eq!(app.active().view.id, id);
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.close_flow.is_none());
    assert!(!app.closing);
    assert_eq!(app.active().page.text, "edited\n");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
}

#[test]
fn quit_preserves_all_unsaved_buffers_without_prompting_across_restarts() {
    for window_close in [false, true] {
        let (directory, ctx, mut app, path, _) = disk_app();
        app.workspace.active = 0;
        edit(&mut app, "scratch notes");
        for _ in 0..3 {
            let ids: Vec<_> = app.workspace.open.iter().map(|b| b.view.id).collect();
            if window_close {
                // The native window-close handler uses the same request.
                app.request_quit();
            } else {
                app.execute(&ctx, Command::Quit);
            }
            assert!(app.close_flow.is_none(), "quitting must not ask to save");
            let output = frame(&ctx, &mut app, vec![]);
            for label in ["Save", "Discard", "Cancel"] {
                assert!(!output
                    .shapes
                    .iter()
                    .any(|s| text_rect(&s.shape, label).is_some()));
            }
            finish_quit(&mut app, &ctx);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
            drop(app);
            let (restored, errors) = Workspace::restore(directory.path().join("session")).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(
                restored.open.iter().map(|b| b.view.id).collect::<Vec<_>>(),
                ids
            );
            assert!(restored
                .open
                .iter()
                .any(|b| { b.page.info.path.is_none() && b.page.text == "scratch notes" }));
            assert!(restored.open.iter().any(|b| {
                b.page.info.path.is_some() && b.page.text == "edited\n" && b.page.info.dirty
            }));
            assert!(restored.closed.is_empty());
            app = HeditApp::from_context(&ctx, None, restored, vec![], vec![]);
        }
    }
}

pub(super) fn finish_quit(app: &mut HeditApp, ctx: &egui::Context) {
    let started = Instant::now();
    while !app.exit_ready {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "quit stalled: closing={}, busy={}, checkpoint_pending={}, worker_finished={:?}, generation={}, persisted={}, close_flow={}, installing={}",
            app.closing, app.jobs.is_running(), app.checkpoint_pending,
            app.checkpoint_worker.as_ref().map(|worker| worker.is_finished()),
            app.generation, app.persisted, app.close_flow.is_some(), app.updates.installing(),
        );
        app.receive(ctx);
        assert!(app.error.is_none(), "{:?}", app.error);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.generation, app.persisted);
}

#[test]
fn bulk_closes_prompt_for_each_dirty_disk_file_and_respect_pins() {
    for command in [Command::CloseAll, Command::CloseOthers, Command::CloseRight] {
        let (directory, ctx, mut app, path, first) = disk_app();
        let other_path = directory.path().join("other.txt");
        std::fs::write(&other_path, "other\n").unwrap();
        app.open(&ctx, Some(other_path.clone()));
        finish_app_job(&mut app, &ctx);
        let second = app.active().view.id;
        edit(&mut app, "other edited\n");
        app.workspace.active = 0;
        app.workspace.open[0].view.pinned = true;
        app.execute(&ctx, command);
        assert_eq!(app.active().view.id, second);
        app.choose_close(&ctx, Choice::Discard);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().view.id, first);
        assert!(app.close_flow.is_some());
        assert!(!app.workspace.open.iter().any(|b| b.view.id == second));
        app.choose_close(&ctx, Choice::Cancel);
        assert!(!app.closing);
        assert!(app.workspace.open.iter().any(|b| b.view.pinned));
        assert!(app.active().page.info.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
        assert_eq!(std::fs::read_to_string(&other_path).unwrap(), "other\n");
    }
}

#[test]
fn failed_save_aborts_close_and_retains_edits() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    std::fs::write(&path, "external changes with a different size\n").unwrap();
    app.execute(&ctx, Command::Close);
    app.choose_close(&ctx, Choice::Save);
    let started = Instant::now();
    while app.jobs.is_running() || app.opens.pending() {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.is_some());
    assert!(!app.closing);
    assert!(app.close_flow.is_none());
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.active().page.text, "edited\n");
    assert!(app.active().page.info.dirty);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "external changes with a different size\n"
    );
}

#[test]
fn long_close_prompt_keeps_warning_and_keyboard_actions_visible_at_large_ui_sizes() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    app.settings.ui_font_size = 20.0;
    app.settings.ui_density = hedit::ui_style::Density::Comfortable;
    // Exercise long display paths without depending on OS filename limits.
    let buffer = &mut app.workspace.open[app.workspace.active];
    buffer.view.name = format!("{}notes.txt", "long-name-".repeat(18));
    buffer.page.info.path = Some(format!("/{}{}", "directory/".repeat(120), buffer.view.name));
    // Both prompts use the same keyboard. A held Enter must not activate the next one.
    let tap = |code| {
        let press = key(code, Modifiers::NONE);
        let mut release = press.clone();
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        vec![press, release]
    };
    for size in [egui::vec2(440.0, 360.0), egui::vec2(720.0, 480.0)] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        app.execute(&ctx, Command::Close);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        for label in [Command::Save.label(), "Discard", "Cancel"] {
            if label != Command::Save.label() {
                frame_size(&ctx, &mut app, tap(Key::Tab), size);
            }
            let output = frame_size(&ctx, &mut app, vec![], size);
            let focused = ctx.memory(|m| m.focused()).expect("focused close action");
            let button = ctx.read_response(focused).unwrap().rect;
            assert!(screen.contains_rect(button), "{label} outside {size:?}");
            assert!(
                output.shapes.iter().any(|s| {
                    text_rect(&s.shape, label).is_some_and(|rect| {
                        button.contains(rect.center()) && s.clip_rect.contains_rect(rect)
                    })
                }),
                "{label} clipped or unfocused at {size:?}"
            );
            assert!(
                output.shapes.iter().any(|s| {
                    text_rect(
                        &s.shape,
                        "Your changes will be lost if you don't save them.",
                    )
                    .is_some_and(|rect| {
                        screen.contains_rect(rect) && s.clip_rect.contains_rect(rect)
                    })
                }),
                "warning clipped at {size:?}"
            );
        }
        frame_size(&ctx, &mut app, tap(Key::Enter), size);
        assert!(
            app.close_flow.is_none() && !app.jobs.is_running(),
            "Cancel failed at {size:?}"
        );
        assert_eq!(app.active().view.id, id);
        assert_eq!(app.active().page.text, "edited\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
    }
}

#[test]
fn keyboard_tab_reaches_cancel_without_saving_the_dirty_file() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    frame(&ctx, &mut app, vec![]);
    let mut output = frame(&ctx, &mut app, vec![]);
    for label in ["Save", "Discard", "Cancel"] {
        let focused = ctx.memory(|m| m.focused()).expect("focused close action");
        // Between frames read_response sees the preceding pass first. Advance
        // once so its rectangle belongs to this output, not the sizing pass.
        frame(&ctx, &mut app, vec![]);
        assert!(ctx.memory(|m| m.has_focus(focused)), "{label} lost focus");
        let response = ctx.read_response(focused).unwrap();
        assert!(
            output.shapes.iter().any(|s| {
                text_rect(&s.shape, label).is_some_and(|rect| response.rect.contains(rect.center()))
            }),
            "expected keyboard focus on {label}, focused rect {:?}, labels {:?}",
            response.rect,
            output
                .shapes
                .iter()
                .filter_map(|s| text_rect(&s.shape, label))
                .collect::<Vec<_>>(),
        );
        if label != "Cancel" {
            output = frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        }
    }
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.close_flow.is_none() && !app.jobs.is_running());
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.active().page.text, "edited\n");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
}

#[test]
fn holding_a_discard_key_cannot_confirm_the_next_dirty_tab() {
    for activation in [Key::Enter, Key::Space] {
        let (directory, ctx, mut app, path, first) = disk_app();
        let other_path = directory.path().join("other.txt");
        std::fs::write(&other_path, "other\n").unwrap();
        app.open(&ctx, Some(other_path.clone()));
        finish_app_job(&mut app, &ctx);
        let second = app.active().view.id;
        edit(&mut app, "other edited\n");
        app.request_close(vec![first, second]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        let press = key(activation, Modifiers::NONE);
        frame(&ctx, &mut app, vec![press.clone()]);
        finish_app_job(&mut app, &ctx);
        assert!(!app.workspace.open.iter().any(|b| b.view.id == first));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
        for _ in 0..2 {
            frame(&ctx, &mut app, vec![press.clone()]);
            assert!(app.close_flow.is_some() && !app.jobs.is_running());
            assert_eq!(app.active().view.id, second);
            assert_eq!(app.active().page.text, "other edited\n");
        }
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(!app.closing);
        assert_eq!(std::fs::read_to_string(other_path).unwrap(), "other\n");
    }
}

#[test]
fn holding_discard_does_not_type_into_the_next_editor() {
    for activation in [Key::Enter, Key::Space] {
        let (_directory, ctx, mut app, path, _) = disk_app();
        app.execute(&ctx, Command::Close);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        let press = key(activation, Modifiers::NONE);
        let mut events = vec![press.clone()];
        if activation == Key::Space {
            events.push(egui::Event::Text(" ".into()));
        }
        frame(&ctx, &mut app, events.clone());
        finish_app_job(&mut app, &ctx);
        assert!(app.close_flow.is_none());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, events.clone());
        assert!(app.active().page.text.is_empty());
        let mut release = press;
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        events.insert(0, release);
        frame(&ctx, &mut app, events);
        assert_eq!(
            app.active().page.text,
            if activation == Key::Space { " " } else { "\n" }
        );
    }
}

#[test]
fn enter_saves_and_closes_from_the_prompt() {
    let (_directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_app_job(&mut app, &ctx);
    assert!(!app.workspace.open.iter().any(|b| b.view.id == id));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "edited\n");
}

#[test]
fn missing_files_are_discarded_on_tab_close_but_preserved_on_quit() {
    for saved_before in [false, true] {
        for command in [Command::Close, Command::Quit] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("missing.txt");
            if saved_before {
                std::fs::write(&path, "original\n").unwrap();
            }
            let session = directory.path().join("session");
            let (workspace, _) = Workspace::restore(session.clone()).unwrap();
            let ctx = egui::Context::default();
            let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
            edit(&mut app, "keep these notes");
            app.open(&ctx, Some(path.clone()));
            finish_app_job(&mut app, &ctx);
            edit(&mut app, "unsaved edits");
            let id = app.active().view.id;
            if saved_before {
                std::fs::remove_file(&path).unwrap();
            }
            app.execute(&ctx, command);
            if command == Command::Close {
                assert!(app.close_flow.is_some());
                app.choose_close(&ctx, Choice::Discard);
                finish_app_job(&mut app, &ctx);
                assert!(!app.workspace.open.iter().any(|b| b.view.id == id));
                assert!(!app.workspace.closed.iter().any(|b| b.id == id));
                assert!(app.workspace.editor.get(id).is_err());
                app.workspace.checkpoint().unwrap();
            } else {
                assert!(app.close_flow.is_none());
                finish_quit(&mut app, &ctx);
            }
            assert!(app.close_flow.is_none());
            assert!(!path.exists());
            drop(app);
            let (restored, errors) = Workspace::restore(session).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(restored.open[0].page.text, "keep these notes");
            assert!(restored.closed.is_empty());
            if command == Command::Close {
                assert_eq!(restored.open.len(), 1);
            } else {
                assert_eq!(restored.open.len(), 2);
                assert_eq!(restored.open[1].view.id, id);
                assert_eq!(restored.open[1].page.text, "unsaved edits");
                assert!(restored.open[1].page.info.dirty);
            }
        }
    }
}

#[test]
fn quitting_during_a_tab_close_prompt_preserves_the_tab() {
    let (directory, ctx, mut app, path, id) = disk_app();
    app.execute(&ctx, Command::Close);
    assert!(app.close_flow.is_some());
    app.request_quit();
    assert!(app.close_flow.is_none());
    finish_quit(&mut app, &ctx);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
    drop(app);
    let (restored, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(restored
        .open
        .iter()
        .any(|b| b.view.id == id && b.page.text == "edited\n"));
}

#[test]
fn quitting_waits_for_inflight_buffers_and_checkpoints_them() {
    let (directory, ctx, mut app, _, _) = disk_app();
    let id = app.workspace.editor.id();
    let mut doc = Document::empty(id);
    doc.replace(
        0,
        0,
        "arrived during shutdown λ".into(),
        doc.info().revision,
    )
    .unwrap();
    let page = doc.page(0).unwrap();
    let (release, wait) = mpsc::channel();
    app.job(&ctx, move || {
        wait.recv().map_err(|e| e.to_string())?;
        Ok(Action::Add(Box::new(doc), page, None))
    });
    app.request_quit();
    app.receive(&ctx);
    assert!(!app.exit_ready);
    assert!(app.closing);
    assert!(app.close_flow.is_none());
    release.send(()).unwrap();
    finish_quit(&mut app, &ctx);
    drop(app);
    let (restored, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(restored.open.iter().any(|b| {
        b.view.id == id && b.page.text == "arrived during shutdown λ" && b.page.info.dirty
    }));
}

#[test]
fn failed_quit_checkpoint_keeps_the_window_and_unsaved_edits_then_retries() {
    let (directory, ctx, mut app, path, _) = disk_app();
    // Finish any earlier checkpoint before blocking replacement of the manifest.
    app.checkpoint_at = Instant::now() + Duration::from_secs(60);
    if let Some(worker) = app.checkpoint_worker.take() {
        worker.wait();
        app.receive(&ctx);
    }
    let manifest = directory.path().join("session/session.json");
    if manifest.exists() {
        std::fs::rename(&manifest, manifest.with_extension("before-failure.json")).unwrap();
    }
    std::fs::create_dir(&manifest).unwrap();
    edit(&mut app, "recover after failure\n");
    app.request_quit();
    app.receive(&ctx);
    assert!(app.checkpoint_pending);
    app.checkpoint_worker.take().unwrap().wait();
    app.receive(&ctx);
    assert!(!app.exit_ready);
    assert!(!app.closing);
    assert!(app.error.as_ref().unwrap().starts_with(CHECKPOINT_FAILED));
    assert_eq!(app.active().page.text, "recover after failure\n");
    assert!(app.active().page.info.dirty);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
    std::fs::remove_dir(&manifest).unwrap();
    app.error = None;
    app.request_quit();
    finish_quit(&mut app, &ctx);
    drop(app);
    let (restored, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        restored.open[restored.active].page.text,
        "recover after failure\n"
    );
}

#[test]
fn clean_files_close_without_prompting_but_nonempty_untitled_tabs_prompt() {
    let (_directory, ctx, mut app, _path, id) = disk_app();
    app.save_to_path(&ctx, id, None);
    finish_app_job(&mut app, &ctx);
    app.execute(&ctx, Command::Close);
    assert!(app.close_flow.is_none());
    assert!(!app.closing);
    edit(&mut app, "scratch notes");
    app.execute(&ctx, Command::Close);
    assert!(app.close_flow.is_some());
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![]);
    for label in ["Save", "Discard", "Cancel"] {
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, label).is_some()));
    }
    click_label(&ctx, &mut app, "Cancel");
    assert_eq!(app.active().page.text, "scratch notes");
    assert!(app.close_flow.is_none());
}

#[test]
fn discarded_notes_do_not_return_in_closed_files_or_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let (workspace, _) = Workspace::restore(session.clone()).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    edit(&mut app, "recover these notes\nwith another line");
    let id = app.active().view.id;
    app.checkpoint(&ctx);
    app.execute(&ctx, Command::Close);
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Discard");
    finish_app_job(&mut app, &ctx);
    assert!(app.close_flow.is_none());
    assert!(app.workspace.editor.get(id).is_err());
    assert!(!app.command_enabled(Command::Reopen));
    // No extra checkpoint or orderly quit to mask an incomplete discard.
    drop(app);
    let (workspace, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(workspace.closed.is_empty() && workspace.recently_closed.is_empty());
    assert_eq!(workspace.open.len(), 1);
    assert!(workspace.open[0].page.text.is_empty());
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.execute(&ctx, Command::Shelf);
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(output
        .shapes
        .iter()
        .any(|s| text_rect(&s.shape, "No recently closed files.").is_some()));
}

#[test]
fn failed_discard_keeps_the_live_document_and_undo() {
    let (directory, ctx, mut app, path, id) = disk_app();
    let manifest = directory.path().join("session/session.json");
    std::fs::rename(&manifest, manifest.with_extension("before-failure.json")).unwrap();
    std::fs::create_dir(&manifest).unwrap();
    app.request_close(vec![id]);
    app.choose_close(&ctx, Choice::Discard);
    let response = app.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    app.tx.send(response).unwrap();
    app.receive(&ctx);
    assert!(!app.jobs.is_running());
    assert!(app.error.is_some());
    assert!(!app.closing);
    assert_eq!(app.active().page.text, "edited\n");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
    assert!(app.workspace.recently_closed.is_empty());
    let doc = app.workspace.editor.get(id).unwrap();
    let mut doc = doc.lock().unwrap();
    let revision = doc.revision();
    assert_eq!(doc.history(false, 0, revision).unwrap().text, "original\n");
}

#[test]
fn cancelling_save_as_cancels_close_and_a_chosen_path_saves_then_remembers_the_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved-notes.txt");
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    edit(&mut app, "keep these notes\n");
    let id = app.active().view.id;
    app.execute(&ctx, Command::Close);
    // Deliver the native Save As dialog's cancellation/result without opening it in tests.
    app.start_test_job(None);
    app.send_test_job_result(Ok(Action::SaveCancelled));
    app.receive(&ctx);
    assert!(!app.closing);
    assert!(app.close_flow.is_none());
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.active().page.text, "keep these notes\n");
    assert!(app.workspace.closed.is_empty());
    assert!(!path.exists());
    app.execute(&ctx, Command::Close);
    app.start_test_job(None);
    app.send_test_job_result(Ok(Action::SaveTo(id, path.clone())));
    app.receive(&ctx);
    finish_app_job(&mut app, &ctx);
    assert!(!app.closing);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "keep these notes\n"
    );
    assert!(!app.workspace.open.iter().any(|b| b.view.id == id));
    assert_eq!(
        app.workspace.recently_closed,
        [path.canonicalize().unwrap()]
    );
    app.execute(&ctx, Command::Reopen);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "keep these notes\n");
    assert!(!app.active().page.info.dirty);
}

#[test]
fn bulk_close_prompts_for_each_nonempty_note_and_discards_only_confirmed_notes() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    edit(&mut app, "first note");
    let first = app.active().view.id;
    app.execute(&ctx, Command::New);
    edit(&mut app, "second note");
    let second = app.active().view.id;
    app.execute(&ctx, Command::CloseAll);
    for id in [second, first] {
        assert!(app.close_flow.is_some());
        assert_eq!(app.active().view.id, id);
        app.choose_close(&ctx, Choice::Discard);
        finish_app_job(&mut app, &ctx);
        assert!(app.workspace.editor.get(id).is_err());
    }
    assert!(app.close_flow.is_none());
    assert_eq!(app.workspace.open.len(), 1);
    assert!(app.active().page.text.is_empty());
    assert!(app.workspace.closed.is_empty() && app.workspace.recently_closed.is_empty());
}

#[test]
fn cancelling_pending_save_as_during_quit_still_preserves_the_session() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let (workspace, _) = Workspace::restore(session.clone()).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    edit(&mut app, "pending save λ");
    // Deliver the native dialog's cancellation after the window-close request.
    app.start_test_job(None);
    app.request_quit();
    app.send_test_job_result(Ok(Action::SaveCancelled));
    app.receive(&ctx);
    assert!(
        app.closing,
        "a cancelled Save As must not cancel app shutdown"
    );
    assert!(app.close_flow.is_none());
    finish_quit(&mut app, &ctx);
    drop(app);
    let (restored, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(restored.open[restored.active].page.text, "pending save λ");
}

#[test]
fn save_as_formatting_failure_cancels_tab_close_and_keeps_the_note() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join(".editorconfig"),
        "root = true\n[*.txt]\ncharset = latin1\n",
    )
    .unwrap();
    let path = directory.path().join("note.txt");
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    edit(&mut app, "keep this λ");
    let id = app.active().view.id;
    app.execute(&ctx, Command::Close);
    app.start_test_job(None);
    app.send_test_job_result(Ok(Action::SaveTo(id, path.clone())));
    app.receive(&ctx);
    assert!(app.error.is_some(), "Latin-1 cannot encode λ");
    assert!(!app.jobs.is_running());
    assert!(!app.closing);
    assert!(app.close_flow.is_none());
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.active().page.text, "keep this λ");
    assert!(!path.exists());
}

#[test]
fn discarding_two_notes_keeps_all_fifty_other_open_drafts() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let (workspace, _) = Workspace::restore(session.clone()).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    for n in 0..50 {
        edit(&mut app, &format!("other note {n}"));
        app.execute(&ctx, Command::New);
    }
    edit(&mut app, "first newly closed note");
    let first = app.active().view.id;
    app.execute(&ctx, Command::New);
    edit(&mut app, "second newly closed note");
    let second = app.active().view.id;
    app.request_close(vec![second, first]);
    for _ in 0..2 {
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        click_label(&ctx, &mut app, "Discard");
        finish_app_job(&mut app, &ctx);
        assert!(app.error.is_none(), "{:?}", app.error);
    }
    assert!(!app.closing);
    assert!(app.close_flow.is_none());
    for id in [first, second] {
        assert!(app.workspace.editor.get(id).is_err());
    }
    drop(app);
    let (workspace, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(workspace.closed.is_empty());
    assert_eq!(workspace.open.len(), 50);
    for (n, buffer) in workspace.open.iter().enumerate() {
        assert_eq!(buffer.page.text, format!("other note {n}"));
    }
}

#[test]
fn consecutive_reopen_shortcuts_reserve_distinct_files_and_read_current_text() {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    for name in ["first", "second"] {
        let path = directory.path().join(name);
        std::fs::write(&path, "old text").unwrap();
        let mut doc = Document::open(workspace.editor.id(), &path).unwrap();
        let page = doc.page(0).unwrap();
        workspace.add(doc, page).unwrap();
        workspace.close(workspace.active).unwrap();
        std::fs::write(&path, name).unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.execute(&ctx, Command::Reopen);
    app.execute(&ctx, Command::Reopen);
    assert!(!app.command_enabled(Command::Reopen));
    finish_app_job(&mut app, &ctx);
    assert!(app.workspace.recently_closed.is_empty());
    assert_eq!(app.workspace.open.len(), 3);
    assert!(app.workspace.open.iter().any(|b| b.page.text == "second"));
    assert_eq!(app.active().page.text, "first");
}

#[test]
fn discard_removes_the_draft_from_both_project_and_session() {
    let (directory, ctx, mut app, path, id) = disk_app();
    let project = directory.path().join("notes.hedit-project");
    app.quality.project_path = Some(project.clone());
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    let read = |app: &HeditApp| {
        hedit::projects::open_project_for_session(&project, &app.workspace.store)
            .unwrap()
            .state
            .unwrap()
    };
    assert!(read(&app)
        .tabs
        .iter()
        .any(|t| t.text.as_deref() == Some("edited\n")));
    app.checkpoint(&ctx);
    app.request_close(vec![id]);
    app.choose_close(&ctx, Choice::Discard);
    finish_app_job(&mut app, &ctx);
    assert!(!read(&app)
        .tabs
        .iter()
        .any(|t| t.path.as_ref() == Some(&path) || t.text.as_deref() == Some("edited\n")));
    drop(app);
    let (ws, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.recently_closed, [path.canonicalize().unwrap()]);
    assert!(!ws.open.iter().any(|b| b.page.text == "edited\n"));
}

#[test]
fn interrupted_project_discard_recovers_the_note_until_retry() {
    let ctx = egui::Context::default();
    let restore = |session: PathBuf| {
        let (workspace, errors) = Workspace::restore(session).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        HeditApp::from_context(&ctx, None, workspace, vec![], vec![])
    };
    let discard = |app: &mut HeditApp| {
        assert_eq!(app.active().page.text, "discard me");
        // A scheduled checkpoint must not mask a stale discard write.
        app.checkpoint_at = Instant::now() + Duration::from_secs(60);
        app.request_close(vec![app.active().view.id]);
        app.choose_close(&ctx, Choice::Discard);
        finish_app_job(app, &ctx);
        assert!(!app.checkpoint_pending);
    };
    if let Some(session) = crate::checkpoint_test::child_session() {
        discard(&mut restore(session));
        panic!("discard passed the interruption point");
    }

    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let mut app = restore(session.clone());
    edit(&mut app, "keep me");
    app.workspace.new_buffer().unwrap();
    edit(&mut app, "discard me");
    app.quality.project_path = Some(directory.path().join("work.hedit-project"));
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    let project = app.quality.project_path.clone().unwrap();
    let project_notes = |app: &HeditApp| {
        hedit::projects::open_project_for_session(&project, &app.workspace.store)
            .unwrap()
            .state
            .unwrap()
            .tabs
            .into_iter()
            .map(|tab| tab.text.unwrap())
            .collect::<Vec<_>>()
    };
    app.request_quit();
    finish_quit(&mut app, &ctx);
    assert_eq!(project_notes(&app), ["keep me", "discard me"]);
    drop(app);

    let mut other = restore(directory.path().join("other"));
    edit(&mut other, "private to another window");
    hedit::projects::save_workspace_for_session(
        &project,
        &other.project_snapshot().unwrap().read().unwrap(),
        &other.workspace.store,
    )
    .unwrap();

    crate::checkpoint_test::interrupt(&session, "project-written");

    let mut app = restore(session.clone());
    assert_eq!(app.quality.project_path.as_ref(), Some(&project));
    assert_eq!(project_notes(&app), ["keep me"]);
    assert_eq!(app.workspace.open.len(), 2);
    assert!(app.active().page.info.dirty);
    discard(&mut app);
    drop(app);

    // Read the private project directly before any switch can resave it.
    let app = restore(session);
    assert_eq!(app.workspace.open.len(), 1);
    assert_eq!(app.active().page.text, "keep me");
    assert!(!app.command_enabled(Command::Reopen));
    assert_eq!(project_notes(&app), ["keep me"]);
    assert_eq!(project_notes(&other), ["private to another window"]);
}

#[test]
fn quit_flushes_project_state_deferred_by_a_running_job() {
    let (directory, ctx, mut app, _, _) = disk_app();
    let project = directory.path().join("draft.hedit-project");
    app.quality.project_path = Some(project.clone());
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    edit(&mut app, "latest draft");
    app.start_test_job(None);
    app.checkpoint(&ctx);
    app.checkpoint_worker.take().unwrap().wait();
    app.receive(&ctx);
    assert_eq!(app.generation, app.persisted);
    assert!(app.project_checkpoint_due);
    app.request_quit();
    app.send_test_job_result(Ok(Action::Nothing));
    finish_quit(&mut app, &ctx);
    assert!(!app.project_checkpoint_due);
    let saved = hedit::projects::open_project_for_session(&project, &app.workspace.store)
        .unwrap()
        .state
        .unwrap();
    assert!(saved
        .tabs
        .iter()
        .any(|t| t.text.as_deref() == Some("latest draft")));
}

#[test]
fn native_window_close_checkpoints_edits_without_the_pending_ime_candidate() {
    let (directory, ctx, mut app, path, id) = disk_app();
    app.focus_editor = true;
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".into(),
            active_range_chars: None,
        })],
    );
    assert!(app.editor_preedit.is_some());

    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    input
        .events
        .push(egui::Event::Ime(egui::ImeEvent::Commit("你".into())));
    super::tests::run_app_frame(&ctx, &mut app, input);
    assert!(app.closing);
    assert!(app.editor_preedit.is_none());
    finish_quit(&mut app, &ctx);
    drop(app);

    let (restored, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let buffer = restored.open.iter().find(|b| b.view.id == id).unwrap();
    assert_eq!(buffer.page.text, "edited\n");
    assert!(buffer.page.info.dirty);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original\n");
}

#[test]
fn saving_while_composing_writes_only_committed_text() {
    let (_directory, ctx, mut app, path, _) = disk_app();
    app.focus_editor = true;
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".into(),
            active_range_chars: None,
        })],
    );
    assert!(app.editor_preedit.is_some());
    app.execute(&ctx, Command::Save);
    assert!(app.editor_preedit.is_none());
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "edited\n");
    assert!(!app.active().page.info.dirty);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "edited\n");
}
