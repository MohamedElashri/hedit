use super::tests::{finish_app_job, frame, frame_size, key, text_rect};
use super::*;
use hedit::projects;

#[test]
fn disk_comparison_keeps_both_choices_visible_and_disables_stale_actions() {
    let dir = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let size = egui::vec2(720.0, 480.0);
    app.settings.ui_font_size = 20.0;
    app.settings.ui_density = hedit::ui_style::Density::Comfortable;
    app.quality.diff_open = true;
    app.quality.diff = "- disk\n+ draft\n".repeat(200);
    app.quality.diff_target = Some((
        app.active().view.id,
        app.active().page.info.revision,
        quality::DiskVersion::Local("disk".into()),
    ));
    for stale in [false, true] {
        if stale {
            app.workspace.open[0].page.text = "newer draft".into();
            app.workspace.edit(0, "").unwrap();
        }
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let out = frame_size(&ctx, &mut app, vec![], size);
        let tree = out.platform_output.accesskit_update.unwrap();
        for label in ["Take disk version", "Keep editor version and save"] {
            assert!(
                out.shapes.iter().any(|s| text_rect(&s.shape, label)
                    .is_some_and(|r| s.clip_rect.contains_rect(r)
                        && egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(r))),
                "{label} clipped"
            );
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(label)
                        && node.role() == egui::Role::Button
                        && node.is_disabled() == stale),
                "{label} stale={stale}"
            );
        }
    }
}

#[test]
fn bottom_replace_buttons_stay_visible_and_replace_all_is_one_undo_step() {
    for size in [egui::vec2(1280.0, 820.0), egui::vec2(720.0, 480.0)] {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        workspace.open[0].page.text = "cat cat dog".into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::Replace);
        app.query = "cat".into();
        app.replacement = "fox".into();
        let mut output = frame_size(&ctx, &mut app, vec![], size);
        for _ in 0..2 {
            output = frame_size(&ctx, &mut app, vec![], size);
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut replace_all = None;
        for label in ["Replace selected", "Replace all"] {
            let shape = output
                .shapes
                .iter()
                .find_map(|shape| text_rect(&shape.shape, label).map(|rect| (shape, rect)))
                .unwrap_or_else(|| panic!("missing {label} at {size:?}"));
            assert!(
                screen.contains_rect(shape.1) && shape.0.clip_rect.contains_rect(shape.1),
                "{label} is clipped at {size:?}: {:?}",
                shape.1
            );
            if label == "Replace all" {
                replace_all = Some(shape.1.center());
            }
        }
        super::tests::click_at(&ctx, &mut app, replace_all.unwrap(), size);
        assert_eq!(app.active().page.text, "fox fox dog");
        assert_eq!(app.quality.match_status, "Replaced 2 matches");
        app.history(&ctx, false);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "cat cat dog");
    }
}

#[test]
fn failed_sidebar_preview_does_not_turn_the_next_explicit_open_into_a_preview() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let first_path = directory.path().join("first.txt");
    let next_path = directory.path().join("next.txt");
    let binary = directory.path().join("binary.dat");
    std::fs::write(&first_path, "first").unwrap();
    std::fs::write(&next_path, "next").unwrap();
    std::fs::write(&binary, [0, 1, 0, 2]).unwrap();
    app.quality.preview_request = true;
    app.open(&ctx, Some(first_path));
    finish_app_job(&mut app, &ctx);
    let first = app.active().view.id;
    app.quality.preview_request = true;
    app.open(&ctx, Some(binary));
    let started = Instant::now();
    while app.jobs.is_running() || app.opens.pending() {
        app.receive(&ctx);
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.take().is_some());
    app.transient_error = None;
    assert!(!app.quality.preview_request);
    app.open(&ctx, Some(next_path));
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.quality.preview, Some(first));
    assert_ne!(app.active().view.id, first);
    assert!(app.workspace.open.iter().any(|b| b.view.id == first));
}

#[test]
fn reopening_a_closed_path_finishes_the_sidebar_preview_with_current_disk_text() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let first_path = directory.path().join("first.txt");
    let second_path = directory.path().join("second.txt");
    std::fs::write(&first_path, "first").unwrap();
    std::fs::write(&second_path, "second").unwrap();
    app.open(&ctx, Some(second_path.clone()));
    finish_app_job(&mut app, &ctx);
    let second = app.active().view.id;
    app.execute(&ctx, Command::Close);
    app.quality.preview_request = true;
    app.open(&ctx, Some(first_path));
    finish_app_job(&mut app, &ctx);
    let first = app.active().view.id;
    app.quality.preview_request = true;
    std::fs::write(&second_path, "updated").unwrap();
    app.open(&ctx, Some(second_path));
    finish_app_job(&mut app, &ctx);
    assert!(!app.quality.preview_request);
    assert!(app.workspace.editor.get(second).is_err());
    assert_eq!(app.quality.preview, Some(app.active().view.id));
    assert_ne!(app.active().view.id, second);
    assert_eq!(app.active().page.text, "updated");
    assert!(app.workspace.recently_closed.is_empty());
    assert!(!app.workspace.open.iter().any(|b| b.view.id == first));
}

#[test]
fn projects_reopen_clean_files_in_their_selected_encoding() {
    for (encoding, text) in [("windows-1252", "café €\n"), ("UTF-16LE", "café λ\n")] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notes.txt");
        let project = directory.path().join("work.hedit-project");
        let bytes = hedit::text_encoding::encode(text, encoding, false).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let mut doc = Document::open_with_encoding(ws.editor.id(), &path, encoding).unwrap();
        let page = doc.page(0).unwrap();
        ws.add(doc, page).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
        app.quality.project_path = Some(project.clone());
        app.save_project(&ctx, false);
        finish_app_job(&mut app, &ctx);
        drop(app);

        let (ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
        app.load_project(&ctx, Some(project));
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, text);
        assert_eq!(app.active().page.info.encoding, encoding);
        assert!(!app.active().page.info.dirty);
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn advanced_find_replace_all_and_editorconfig_save_keep_backend_and_undo_together() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join(".editorconfig"),"root = true\n[*.py]\nindent_size = 2\ntrim_trailing_whitespace = true\ninsert_final_newline = true\nend_of_line = crlf\n").unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    ws.open[0].page.text = "λ_one λ_two  ".into();
    ws.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.query = r"λ_(\w+)".into();
    app.quality.options.regex = true;
    app.replacement = "α_${1}".into();
    app.replace_advanced(true);
    assert_eq!(app.active().page.text, "α_one α_two  ");
    assert!(app.quality.match_status.contains('2'));
    app.history(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "λ_one λ_two  ");
    let target = directory.path().join("first.py");
    app.save_to_path(&ctx, app.active().view.id, Some(target.clone()));
    finish_app_job(&mut app, &ctx);
    assert_eq!(std::fs::read_to_string(target).unwrap(), "λ_one λ_two\r\n");
    assert_eq!(app.active().page.text, "λ_one λ_two\r\n");
    assert_eq!(app.active().view.tab_size, Some(2));
    app.history(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "λ_one λ_two  ");
    assert!(app.active().page.info.dirty);
}

#[test]
fn identical_advanced_replacement_preserves_clean_documents_and_revisions() {
    let directory = tempfile::tempdir().unwrap();
    let cases = [
        ("small.txt", "needle\n".to_owned(), false),
        (
            "paged.txt",
            format!("needle\n{}", "long filler line\n".repeat(130_000)),
            true,
        ),
    ];
    for (name, text, paged) in cases {
        let path = directory.path().join(name);
        std::fs::write(&path, &text).unwrap();
        let (mut workspace, _) =
            Workspace::restore(directory.path().join(format!("{name}-session"))).unwrap();
        let mut document = Document::open(workspace.editor.id(), &path).unwrap();
        let page = document.page(0).unwrap();
        let revision = page.info.revision;
        let shown = page.text.clone();
        assert_eq!(page.info.paged, paged);
        assert!(!page.info.dirty);
        workspace.add(document, page).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.query = "needle".into();
        app.replacement = "needle".into();
        app.replace_advanced(true);
        assert_eq!(app.active().page.text, shown);
        assert!(!app.active().page.info.dirty);
        assert_eq!(app.active().page.info.revision, revision);
        assert_eq!(app.error.is_some(), paged);
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }
}

#[test]
fn editorconfig_can_remove_final_newlines_on_save() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join(".editorconfig"),
        "root = true\n[*.txt]\ninsert_final_newline = false\n",
    )
    .unwrap();
    for (name, text, expected) in [
        ("lf.txt", "first\n\nlast\n\n", "first\n\nlast"),
        ("crlf.txt", "first\r\n\r\nlast\r\n", "first\r\n\r\nlast"),
        ("unmatched.md", "last\n", "last\n"),
    ] {
        let session = directory.path().join(format!("{name}-session"));
        let (mut ws, _) = Workspace::restore(session).unwrap();
        ws.open[0].page.text = text.into();
        ws.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
        app.settings.format.ensure_newline_at_eof_on_save = Some(false);
        let target = directory.path().join(name);
        app.save_to_path(&ctx, app.active().view.id, Some(target.clone()));
        finish_app_job(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(target).unwrap(), expected);
        assert_eq!(app.active().page.text, expected);
    }
}

#[test]
fn projects_restore_unsaved_text_pin_cursor_and_split_and_preserve_other_work() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("src");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("main.rs");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    let project = directory.path().join("demo.hedit-project");
    let ctx = egui::Context::default();
    let (ws, _) = Workspace::restore(directory.path().join("first-session")).unwrap();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.open(&ctx, Some(root));
    finish_app_job(&mut app, &ctx);
    app.open(&ctx, Some(path));
    finish_app_job(&mut app, &ctx);
    let index = app.workspace.active;
    let old = app.active().page.text.clone();
    app.workspace.open[index].page.text = "fn main() { /* unsaved λ */ }\n".into();
    app.workspace.edit(index, &old).unwrap();
    app.workspace.open[index].view.head = 8;
    app.workspace.open[index].view.anchor = 8;
    app.workspace.open[index].view.pinned = true;
    app.split(1);
    frame(&ctx, &mut app, vec![]);
    app.quality.project_path = Some(project.clone());
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    let saved = projects::open_project_for_session(&project, &app.workspace.store).unwrap();
    drop(app);
    let (mut ws, _) = Workspace::restore(directory.path().join("second-session")).unwrap();
    // Give this session a project snapshot and independent outgoing editor state.
    projects::save_workspace_for_session(&saved.path, &saved.state.unwrap(), &ws.store).unwrap();
    // Older closed drafts migrate to ordinary loose tabs.
    for n in 0..50 {
        ws.new_buffer().unwrap();
        let active = ws.active;
        ws.open[active].page.text = format!("older shelved note {n}");
        ws.edit(active, "").unwrap();
    }
    let mut legacy = ws.view();
    legacy.closed.extend(legacy.open.drain(1..));
    ws.store.save(&ws.editor, legacy).unwrap();
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().join("second-session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    ws.open[0].page.text = "unrelated scratch".into();
    ws.edit(0, "").unwrap();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.load_project(&ctx, Some(project));
    finish_app_job(&mut app, &ctx);
    assert!(app.error.is_none(), "{:?}", app.error);
    assert!(app.workspace.closed.is_empty());
    for n in 0..50 {
        assert!(app
            .workspace
            .open
            .iter()
            .any(|b| b.page.text == format!("older shelved note {n}")));
    }
    app.workspace.checkpoint().unwrap();
    assert!(app.active().page.text.contains("unsaved λ"));
    assert!(app.active().view.pinned);
    assert_eq!(app.active().view.head, 8);
    assert_eq!(app.panes.mode, 1);
    assert_eq!(app.workspace.folders.len(), 1);
    assert!(app
        .workspace
        .open
        .iter()
        .any(|b| b.page.text == "unrelated scratch"));
    drop(app);
    let (ws, errors) = Workspace::restore(directory.path().join("second-session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ws.open.iter().any(|b| b.page.text == "unrelated scratch"));
    assert!(ws.open[ws.active].page.text.contains("unsaved \u{03bb}"));
}

#[test]
fn switching_projects_checkpoints_untitled_drafts_before_loading_the_next_project() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.hedit-project");
    let second = directory.path().join("second.hedit-project");
    projects::save(
        &first,
        &projects::Project::default(),
        &projects::State::default(),
    )
    .unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.start_project_load(&ctx, Some(first.clone())).unwrap();
    finish_app_job(&mut app, &ctx);
    let active = app.workspace.active;
    app.workspace.open[active].page.text = "draft from the first project".into();
    app.workspace.edit(active, "").unwrap();
    projects::save(
        &second,
        &projects::Project::default(),
        &projects::State::default(),
    )
    .unwrap();

    app.start_project_load(&ctx, Some(second.clone())).unwrap();
    assert!(app.jobs.is_running());
    finish_app_job(&mut app, &ctx);

    assert_eq!(
        app.quality.project_path,
        Some(second.canonicalize().unwrap())
    );
    assert!(app.workspace.closed.is_empty());
    assert!(!app
        .workspace
        .open
        .iter()
        .any(|b| b.page.text == "draft from the first project"));
    let state = projects::open_project_for_session(&first, &app.workspace.store)
        .unwrap()
        .state
        .unwrap();
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(
        state.tabs[0].text.as_deref(),
        Some("draft from the first project")
    );
    assert!(state.tabs[0].path.is_none());
}

#[test]
fn double_click_keeps_only_the_target_preview_in_single_and_split_panes() {
    use super::tests::click_at;

    for (mode, keep_preview) in [(0, true), (0, false), (1, true), (1, false)] {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.show_sidebar = false;
        app.split(mode);
        for (name, preview) in [("regular.txt", false), ("preview.txt", true)] {
            let path = directory.path().join(name);
            std::fs::write(&path, name).unwrap();
            app.quality.preview_request = preview;
            app.open(&ctx, Some(path));
            finish_app_job(&mut app, &ctx);
        }
        let preview = app.active().view.id;
        assert_eq!(app.quality.preview, Some(preview));

        let size = egui::vec2(1280.0, 820.0);
        let label = if keep_preview {
            "preview.txt"
        } else {
            "regular.txt"
        };
        frame_size(&ctx, &mut app, vec![], size);
        let output = frame_size(&ctx, &mut app, vec![], size);
        let position = output
            .shapes
            .iter()
            .find_map(|s| {
                let rect = text_rect(&s.shape, label)?;
                s.clip_rect.contains_rect(rect).then_some(rect.center())
            })
            .unwrap_or_else(|| panic!("missing visible tab {label} in layout {mode}"));
        click_at(&ctx, &mut app, position, size);
        assert_eq!(app.active().page.info.name, label);
        assert_eq!(app.quality.preview, Some(preview));
        click_at(&ctx, &mut app, position, size);
        assert_eq!(app.quality.preview, (!keep_preview).then_some(preview));

        let next = directory.path().join("next.txt");
        std::fs::write(&next, "next").unwrap();
        app.quality.preview_request = true;
        app.open(&ctx, Some(next));
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.quality.preview, Some(app.active().view.id));
        assert_eq!(
            app.workspace.open.iter().any(|b| b.view.id == preview),
            keep_preview,
            "{label} in layout {mode}"
        );
    }
}

#[test]
fn previews_replace_only_clean_unpinned_tabs_and_group_close_keeps_pins() {
    let directory = tempfile::tempdir().unwrap();
    let (ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    for name in ["first.txt", "second.txt", "third.txt"] {
        std::fs::write(directory.path().join(name), name).unwrap();
    }
    app.quality.preview_request = true;
    app.open(&ctx, Some(directory.path().join("first.txt")));
    finish_app_job(&mut app, &ctx);
    let first = app.active().view.id;
    assert_eq!(app.quality.preview, Some(first));
    app.quality.preview_request = true;
    app.open(&ctx, Some(directory.path().join("second.txt")));
    finish_app_job(&mut app, &ctx);
    assert!(!app.workspace.open.iter().any(|b| b.view.id == first));
    app.execute(&ctx, Command::PinTab);
    let pinned = app.active().view.id;
    app.quality.preview_request = true;
    app.open(&ctx, Some(directory.path().join("third.txt")));
    finish_app_job(&mut app, &ctx);
    app.execute(&ctx, Command::CloseOthers);
    assert_eq!(app.workspace.open.len(), 2);
    assert!(app.workspace.open.iter().any(|b| b.view.id == pinned));
}

#[test]
fn keybindings_override_defaults_and_snippet_triggers_use_normal_undo() {
    let directory = tempfile::tempdir().unwrap();
    let (ws, _) = Workspace::restore(directory.path().into()).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.quality.config.keybindings.push(quality::Binding {
        command: Command::New.into(),
        shortcut: "Primary+Shift+N".into(),
        editor_only: false,
    });
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::N, Modifiers::COMMAND)]);
    assert_eq!(app.workspace.open.len(), 1);
    frame(
        &ctx,
        &mut app,
        vec![key(
            Key::N,
            Modifiers {
                shift: true,
                ..Modifiers::COMMAND
            },
        )],
    );
    assert_eq!(app.workspace.open.len(), 2);
    let index = app.workspace.active;
    app.workspace.open[index].page.text = "todo".into();
    app.workspace.edit(index, "").unwrap();
    app.workspace.open[index].view.anchor = 4;
    app.workspace.open[index].view.head = 4;
    assert!(app.expand_trigger());
    assert_eq!(app.active().page.text, "TODO: ");
    app.history(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "todo");
}

#[test]
fn rename_retargets_open_and_closed_buffers_and_retains_external_save_guard() {
    let directory = tempfile::tempdir().unwrap();
    let old = directory.path().join("old.txt");
    std::fs::write(&old, "original").unwrap();
    let (ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.open(&ctx, Some(old.clone()));
    finish_app_job(&mut app, &ctx);
    std::fs::write(&old, "external version").unwrap();
    app.begin_file_action(&ctx, old, quality::FileOperation::Rename);
    app.quality.file_name = "renamed.txt".into();
    app.perform_file_action(&ctx);
    finish_app_job(&mut app, &ctx);
    assert!(app
        .active()
        .page
        .info
        .path
        .as_ref()
        .unwrap()
        .ends_with("renamed.txt"));
    let shared = app.workspace.editor.get(app.active().view.id).unwrap();
    assert!(shared.lock().unwrap().save(None).is_err());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("renamed.txt")).unwrap(),
        "external version"
    );
}

#[test]
fn explorer_file_actions_leave_the_active_recovery_directory_in_place() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("project");
    let session = parent.join("recovery");
    let (mut workspace, _) = Workspace::restore(session.clone()).unwrap();
    let ctx = egui::Context::default();
    workspace.open[0].page.text = "unsaved work".into();
    workspace.edit(0, "").unwrap();
    workspace.checkpoint().unwrap();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings.confirm_trash = true;

    app.begin_file_action(&ctx, session.clone(), quality::FileOperation::Trash);
    app.quality
        .file_action
        .as_mut()
        .unwrap()
        .skip_trash_confirmation = true;
    app.perform_file_action(&ctx);
    assert!(app.error.take().unwrap().contains("active recovery data"));
    assert!(app.settings.confirm_trash);

    for (operation, path) in [
        (quality::FileOperation::Rename, parent.clone()),
        (quality::FileOperation::Duplicate, session.clone()),
    ] {
        app.begin_file_action(&ctx, path, operation);
        app.quality.file_name = "unexpected".into();
        app.perform_file_action(&ctx);
        let started = Instant::now();
        while app.jobs.is_running() {
            assert!(started.elapsed() < Duration::from_secs(5));
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.error.take().unwrap().contains("active recovery data"));
    }

    let lock = session.join("session.lock");
    app.start_explorer_entry(&ctx, lock.to_string_lossy().into_owned(), false, true);
    app.project.create.as_mut().unwrap().name = "renamed.lock".into();
    app.submit_explorer_entry(&ctx);
    finish_app_job(&mut app, &ctx);
    let draft = app.project.create.as_ref().unwrap();
    assert!(draft
        .error
        .as_deref()
        .unwrap()
        .contains("active recovery data"));
    assert!(lock.is_file());
    assert!(!session.join("renamed.lock").exists());
    assert!(!parent.join("unexpected").exists());
    assert!(!directory.path().join("unexpected").exists());
    assert_eq!(app.active().page.text, "unsaved work");
    drop(app);

    let (restored, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(restored.open[restored.active].page.text, "unsaved work");
}

#[test]
fn deleting_a_folder_confirms_and_preserves_open_drafts_without_reviving_closed_files() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let folder = directory.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    let closed = folder.join("closed.txt");
    let open = folder.join("open.txt");
    std::fs::write(&closed, "closed file on disk").unwrap();
    std::fs::write(&open, "open file on disk").unwrap();

    let (ws, _) = Workspace::restore(session.clone()).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.open(&ctx, Some(closed.clone()));
    finish_app_job(&mut app, &ctx);
    app.workspace.close(app.workspace.active).unwrap();
    app.open(&ctx, Some(open));
    finish_app_job(&mut app, &ctx);
    let active = app.workspace.active;
    app.workspace.open[active].page.text = "unsaved work".into();
    app.workspace.edit(active, "open file on disk").unwrap();

    app.settings.confirm_trash = false;
    app.begin_file_action(&ctx, session.clone(), quality::FileOperation::Delete);
    app.perform_file_action(&ctx);
    assert!(app.error.take().unwrap().contains("active recovery data"));
    assert!(session.is_dir());

    app.begin_file_action(&ctx, folder.clone(), quality::FileOperation::Delete);
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![]);
    assert!(folder.exists(), "delete must wait for confirmation");
    let button = output
        .shapes
        .iter()
        .find_map(|shape| text_rect(&shape.shape, "Delete"))
        .unwrap();
    super::tests::click_at(&ctx, &mut app, button.center(), egui::vec2(1280.0, 820.0));
    finish_app_job(&mut app, &ctx);
    assert!(!folder.exists());
    assert_eq!(app.active().page.text, "unsaved work");
    drop(app);

    let (mut ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[ws.active].page.text, "unsaved work");
    assert!(ws.closed.is_empty());
    assert!(ws.reopen().is_err() || ws.recently_closed.is_empty());
    assert_eq!(ws.open[ws.active].page.text, "unsaved work");
    assert!(!closed.exists());
}

#[cfg(unix)]
#[test]
fn rename_through_symlinked_parent_retargets_folder_and_open_and_closed_buffers() {
    use std::path::Path;

    let directory = tempfile::tempdir().unwrap();
    let real = directory.path().join("real");
    let alias = directory.path().join("alias");
    let root = real.join("src");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("open.txt"), "open text").unwrap();
    std::fs::write(root.join("closed.txt"), "closed text").unwrap();
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let (ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.open(&ctx, Some(alias.join("src")));
    finish_app_job(&mut app, &ctx);
    app.open(&ctx, Some(alias.join("src/closed.txt")));
    finish_app_job(&mut app, &ctx);
    let closed_id = app.active().view.id;
    app.workspace.close(app.workspace.active).unwrap();
    app.open(&ctx, Some(alias.join("src/open.txt")));
    finish_app_job(&mut app, &ctx);
    app.begin_file_action(&ctx, alias.join("src"), quality::FileOperation::Rename);
    app.quality.file_name = "renamed".into();
    app.perform_file_action(&ctx);
    finish_app_job(&mut app, &ctx);

    let renamed = real.join("renamed").canonicalize().unwrap();
    assert_eq!(
        app.active().page.info.path.as_deref().map(Path::new),
        Some(renamed.join("open.txt").as_path())
    );
    assert_eq!(Path::new(&app.workspace.folders[0].path), renamed);
    assert!(app.workspace.editor.get(closed_id).is_err());
    assert_eq!(app.workspace.recently_closed, [renamed.join("closed.txt")]);
    app.execute(&ctx, Command::Reopen);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "closed text");
    assert!(!root.exists());
}

#[test]
fn project_replacement_edits_open_buffers_unsaved_and_keeps_newer_text() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("src");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("file.txt");
    std::fs::write(&path, "needle\n").unwrap();
    let (ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    app.open(&ctx, Some(root));
    finish_app_job(&mut app, &ctx);
    app.open(&ctx, Some(path.clone()));
    finish_app_job(&mut app, &ctx);
    app.quality.folder_query = "needle".into();
    app.quality.folder_replacement = "changed".into();
    app.folder_search(&ctx, true);
    finish_app_job(&mut app, &ctx);
    app.apply_folder_replacements(&ctx);
    finish_app_job(&mut app, &ctx);
    // The open file changes in the editor and waits to be saved.
    assert_eq!(app.active().page.text, "changed\n");
    assert!(app.active().page.info.dirty);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "needle\n");
    app.quality.folder_query = "changed".into();
    app.quality.folder_replacement = "disk edit".into();
    app.folder_search(&ctx, true);
    finish_app_job(&mut app, &ctx);
    // Typing after the preview keeps the newer text.
    let index = app.workspace.active;
    app.workspace.open[index].page.text = "my unsaved text".into();
    app.workspace.edit(index, "changed\n").unwrap();
    app.apply_folder_replacements(&ctx);
    while app.jobs.is_running() || app.opens.pending() {
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.is_none());
    assert!(app.notice.contains("fresh, complete replacement preview"));
    assert!(
        !app.quality.results.plans.is_empty(),
        "keep the old preview for review"
    );
    assert_eq!(app.active().page.text, "my unsaved text");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "needle\n");
}

#[test]
fn paged_project_replacement_requires_the_reviewed_disk_contents() {
    use std::io::Write;

    for changed_on_disk in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("large.txt");
        let line = "unchanged line\n";
        let text = format!(
            "needle\n{}",
            line.repeat(hedit::document::SMALL_LIMIT as usize / line.len() + 1)
        );
        std::fs::write(&path, &text).unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open(&ctx, Some(root));
        finish_app_job(&mut app, &ctx);
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        assert!(app.active().page.info.paged);

        app.quality.folder_query = "needle".into();
        app.quality.folder_replacement = "reviewed".into();
        app.folder_search(&ctx, true);
        finish_app_job(&mut app, &ctx);
        let [plan] = app.quality.results.plans.as_slice() else {
            panic!("expected a replacement preview for the paged file");
        };
        assert!(!plan.open, "the paged buffer uses a disk-based preview");

        let on_disk = if changed_on_disk {
            let changed = text.replacen("needle", "newer!", 1);
            let mut replacement = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
            replacement.write_all(changed.as_bytes()).unwrap();
            // Windows cannot overwrite the open paged file with MoveFileExW.
            // Keep its old handle readable and publish a new file at the path.
            std::fs::rename(&path, directory.path().join("original.txt")).unwrap();
            replacement.persist_noclobber(&path).unwrap();
            changed
        } else {
            text
        };
        app.apply_folder_replacements(&ctx);
        assert!(app.jobs.is_running());
        let started = Instant::now();
        while app.jobs.is_running() {
            assert!(started.elapsed() < Duration::from_secs(5));
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }

        assert_eq!(std::fs::read_to_string(&path).unwrap(), on_disk);
        if changed_on_disk {
            assert!(app
                .error
                .as_deref()
                .unwrap()
                .contains("changed since preview"));
            assert!(!app.active().page.info.dirty);
            assert!(app.active().page.text.starts_with("needle\n"));
        } else {
            assert!(app.error.is_none(), "{:?}", app.error);
            assert!(app.active().page.info.dirty);
            assert!(app.active().page.text.starts_with("reviewed\n"));
        }
    }
}

#[test]
fn quality_commands_open_visible_controls_and_escape_restores_the_draft_editor() {
    use super::overlays::Overlay;

    let size = egui::vec2(720.0, 480.0);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let draft = "al alpha alpine\nkeep this \u{3bb}";
    for (command, overlay, label) in [
        (Command::FindFiles, None, "Find all"),
        (
            Command::KeyBindings,
            Some(Overlay::Preferences),
            "Open settings.json",
        ),
        (
            Command::ProjectSettings,
            Some(Overlay::Preferences),
            "Save settings",
        ),
        (
            Command::Encoding,
            Some(Overlay::Encoding),
            "Use encoding for next save",
        ),
        (Command::Complete, Some(Overlay::Completion), "alpha"),
        (Command::Snippets, Some(Overlay::Snippets), "Insert snippet"),
        (
            Command::RecentProjects,
            Some(Overlay::Recent),
            "Recent projects",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
        ws.open[0].page.text = draft.into();
        ws.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
        frame_size(&ctx, &mut app, vec![], size);
        let document = app.active().view.id;
        if command == Command::Complete {
            app.set_selections(vec![hedit::advanced::Selection::caret(2)]);
        }
        app.execute(&ctx, command);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let output = frame_size(&ctx, &mut app, vec![], size);
        assert!(
            output.shapes.iter().any(|shape| {
                text_rect(&shape.shape, label).is_some_and(|rect| {
                    screen.contains_rect(rect) && shape.clip_rect.contains_rect(rect)
                })
            }),
            "{label} must be visible at minimum window size",
        );
        if let Some(overlay) = overlay {
            assert!(
                app.overlay_open(overlay),
                "{command:?} must open {overlay:?}"
            );
        }
        match command {
            Command::FindFiles => {
                assert_eq!(app.sidebar, workbench_navigation::Sidebar::Search);
                frame_size(
                    &ctx,
                    &mut app,
                    vec![egui::Event::Text("needle".into())],
                    size,
                );
                assert_eq!(app.quality.folder_query, "needle");
            }
            Command::KeyBindings => assert_eq!(app.preferences_page, PreferencesPage::Keys),
            Command::ProjectSettings => {
                assert_eq!(app.preferences_page, PreferencesPage::Formatting);
                assert!(app.settings_scope.scope == settings_scope::Scope::Project);
            }
            Command::Snippets => {
                frame_size(
                    &ctx,
                    &mut app,
                    vec![egui::Event::Text("snippet".into())],
                    size,
                );
                assert_eq!(app.quality.snippet_query, "snippet");
            }
            _ => {}
        }
        frame_size(
            &ctx,
            &mut app,
            vec![key(Key::Escape, Modifiers::NONE)],
            size,
        );
        frame_size(&ctx, &mut app, vec![], size);
        if let Some(overlay) = overlay {
            assert!(
                !app.overlay_open(overlay),
                "Escape must dismiss {overlay:?}"
            );
        } else {
            assert_eq!(app.sidebar, workbench_navigation::Sidebar::Search);
        }
        assert!(
            ctx.memory(|memory| memory.has_focus(app.editor_id())),
            "Escape must restore editor focus after {command:?}",
        );
        assert_eq!(app.active().view.id, document);
        assert_eq!(app.active().page.text, draft);
        assert!(app.active().page.info.dirty);
    }
}

#[test]
fn dragging_tabs_reorders_them_without_changing_the_active_document() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    ws.name_scratchpad(0, "Alpha tab").unwrap();
    ws.new_buffer().unwrap();
    ws.name_scratchpad(1, "Beta tab").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![]);
    let tabs = egui::containers::panel::PanelState::load(
        &ctx,
        ctx.viewport_id().root_ui_id().with("tabs"),
    )
    .unwrap()
    .outer_rect;
    let position = |label| {
        output
            .shapes
            .iter()
            .filter_map(|s| text_rect(&s.shape, label))
            .find(|rect| tabs.contains(rect.center()))
            .unwrap()
            .center()
    };
    let source = position("Alpha tab");
    let target = position("Beta tab");
    let active = app.active().view.id;
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::PointerMoved(source),
            egui::Event::PointerButton {
                pos: source,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(target)]);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerButton {
            pos: target,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(app.workspace.open[0].view.name, "Beta tab");
    assert_eq!(app.active().view.id, active);
}

#[test]
#[ignore = "writes quality dialog SVG previews to HEDIT_PREVIEW_DIR"]
fn export_quality_previews() {
    let output = PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    for (name, command) in [
        ("search", Command::FindFiles),
        ("settings", Command::KeyBindings),
        ("encoding", Command::Encoding),
        ("snippets", Command::Snippets),
    ] {
        for size in [egui::vec2(1280.0, 820.0), egui::vec2(720.0, 480.0)] {
            let directory = tempfile::tempdir().unwrap();
            let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
            ws.open[0].page.text = "fn main() {\n    // workspace notes λ\n}\n".into();
            ws.edit(0, "").unwrap();
            let ctx = egui::Context::default();
            let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
            app.query = "workspace".into();
            app.execute(&ctx, command);
            for _ in 0..3 {
                frame_size(&ctx, &mut app, vec![], size);
            }
            let rendered = frame_size(&ctx, &mut app, vec![], size);
            let svg = crate::preview::export(
                &rendered.shapes,
                [size.x, size.y],
                app.theme.background.color(),
            );
            std::fs::write(output.join(format!("quality-{name}-{}.svg", size.x)), svg).unwrap();
        }
    }
}

#[test]
fn keyboard_completion_selects_a_word_without_inserting_a_newline() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    let text = "alpha alpine al";
    ws.open[0].page.text = text.into();
    ws.edit(0, "").unwrap();
    ws.open[0].view.anchor = text.chars().count();
    ws.open[0].view.head = text.chars().count();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    app.open_completion(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.active().page.text, "alpha alpine alpine");
    assert!(app.auto.popup.is_none());
    app.history(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, text);
}

#[test]
fn zero_width_find_starts_at_the_cursor_and_navigation_replays_unicode_offsets() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    ws.open[0].page.text = "α\nβ\n".into();
    ws.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    let first = app.active().view.id;
    app.query = "^".into();
    app.quality.options.regex = true;
    app.find(&ctx);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.head, 0);
    app.find(&ctx);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.head, 2);
    let path = directory.path().join("second.txt");
    std::fs::write(&path, "second").unwrap();
    app.open(&ctx, Some(path));
    finish_app_job(&mut app, &ctx);
    let second = app.active().view.id;
    app.navigate(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.id, first);
    assert_eq!(app.active().view.head, 2);
    app.navigate(&ctx, true);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.id, second);
}

#[test]
fn modified_shortcuts_do_not_trigger_commands_with_fewer_modifiers() {
    for (key, expected) in [(Key::R, "name"), (Key::W, "wrap")] {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        workspace.open[0].page.text = "keep this unsaved note".into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        let wrap = app.settings.word_wrap;
        frame(
            &ctx,
            &mut app,
            vec![super::tests::key(
                key,
                Modifiers::COMMAND | Modifiers::SHIFT,
            )],
        );
        assert!(
            !app.quality.symbols_open,
            "{expected} must not open Symbols"
        );
        assert!(
            app.close_flow.is_none(),
            "{expected} must not close the tab"
        );
        if expected == "wrap" {
            assert_ne!(
                app.settings.word_wrap, wrap,
                "Cmd/Ctrl+Shift+W toggles wrapping"
            );
        } else {
            assert!(
                app.rename_target.is_some(),
                "Cmd/Ctrl+Shift+R names the unsaved file"
            );
        }
        assert_eq!(app.active().page.text, "keep this unsaved note");
    }
}

#[test]
fn file_comparison_uses_unsaved_editor_text() {
    let directory = tempfile::tempdir().unwrap();
    let left = directory.path().join("left.txt");
    let right = directory.path().join("right.txt");
    std::fs::write(&left, "old on disk\n").unwrap();
    std::fs::write(&right, "other file\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.open(&ctx, Some(left.clone()));
    finish_app_job(&mut app, &ctx);
    let active = app.workspace.active;
    app.workspace.open[active].page.text = "unsaved edit\n".into();
    app.workspace.edit(active, "old on disk\n").unwrap();
    #[cfg(unix)]
    let selected = {
        let link = directory.path().join("alias.txt");
        std::os::unix::fs::symlink(&left, &link).unwrap();
        link
    };
    #[cfg(not(unix))]
    let selected = left.clone();
    app.select_for_compare(selected.clone());
    app.compare_with_selected(&ctx, right.clone());
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.quality.comparison_paths, Some((selected, right)));
    assert!(app.quality.diff.contains("-unsaved edit"));
    assert!(app.quality.diff.contains("+other file"));
    assert_eq!(std::fs::read_to_string(left).unwrap(), "old on disk\n");
}
