use super::tests::finish_app_job;
use super::*;
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    path::Path,
};

fn app_at(directory: &Path) -> (egui::Context, HeditApp) {
    let (workspace, _) = Workspace::restore(directory.join("session")).unwrap();
    let ctx = egui::Context::default();
    let app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    (ctx, app)
}

fn open(app: &mut HeditApp, ctx: &egui::Context, path: &Path) {
    app.open(ctx, Some(path.into()));
    finish_app_job(app, ctx);
}

#[test]
fn saving_project_with_workspace_extension_keeps_the_workspace_snapshot() {
    let d = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_at(d.path());
    let file = d.path().join("notes.txt");
    fs::write(&file, "notes").unwrap();
    open(&mut app, &ctx, &file);
    let expected = app.workspace.open.len();
    let path = d.path().join("work.hedit-workspace");
    app.quality.project_path = Some(path);
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    let saved = app.quality.project_path.as_ref().unwrap();
    let state = hedit::projects::open_project_for_session(saved, &app.workspace.store)
        .unwrap()
        .state
        .unwrap();
    assert!(!hedit::projects::workspace_path(saved).exists());
    assert_eq!(state.tabs.len(), expected);
    assert!(state
        .tabs
        .iter()
        .any(|tab| tab.path.as_deref() == Some(file.canonicalize().unwrap().as_path())));
}

#[test]
fn project_round_trip_preserves_unsaved_utf8_bom_choice() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("notes.txt");
    fs::write(&path, "notes").unwrap();
    let (mut ws, _) = Workspace::restore(d.path().join("session")).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    doc.set_bom(true).unwrap();
    let page = doc.page(0).unwrap();
    assert!(page.info.bom);
    ws.add(doc, page).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, ws, vec![], vec![]);
    let project = d.path().join("work.hedit-project");
    app.quality.project_path = Some(project.clone());
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    drop(app);
    let (ctx, mut app) = app_at(d.path());
    app.load_project(&ctx, Some(project));
    finish_app_job(&mut app, &ctx);
    assert!(
        app.active().page.info.bom,
        "project reopen silently lost the selected BOM"
    );
}

#[test]
fn project_load_deduplicates_aliases_of_the_same_folder() {
    let d = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_at(d.path());
    app.set_folder(hedit::folder::read_directory(d.path().into()).unwrap());
    app.set_folder(hedit::folder::read_directory(d.path().into()).unwrap());
    assert_eq!(app.workspace.folders.len(), 1);

    let path = d.path().join("work.hedit-project");
    fs::write(&path, r#"{"folders":[".","./"]}"#).unwrap();
    app.load_project(&ctx, Some(path));
    finish_app_job(&mut app, &ctx);
    assert_eq!(
        app.workspace.folders.len(),
        1,
        "project open registered the same root twice"
    );
}

#[test]
fn restored_drafts_keep_their_unsaved_encoding_and_original_disk_baseline() {
    for changed in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.txt");
        let project = directory.path().join("work.hedit-project");
        fs::write(&path, "old\n!").unwrap();
        let (ctx, mut app) = app_at(directory.path());
        open(&mut app, &ctx, &path);
        let document = app.workspace.editor.get(app.active().view.id).unwrap();
        {
            let mut document = document.lock().unwrap();
            let info = document.info();
            document
                .replace(0, info.size, "draft text\n".into(), info.revision)
                .unwrap();
            document.set_encoding("UTF-16LE").unwrap();
            app.workspace.open[app.workspace.active].set_page(document.page(0).unwrap());
        }
        app.quality.project_path = Some(project.clone());
        app.save_project(&ctx, false);
        finish_app_job(&mut app, &ctx);
        drop(app);
        if changed {
            fs::write(&path, "external edit").unwrap();
        }

        let (ctx, mut app) = app_at(directory.path());
        app.load_project(&ctx, Some(project));
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "draft text\n");
        assert_eq!(app.active().page.info.encoding, "UTF-16LE");
        assert!(app.active().page.info.bom && app.active().page.info.dirty);
        let document = app.workspace.editor.get(app.active().view.id).unwrap();
        let saved = document.lock().unwrap().save(None);
        if changed {
            assert!(matches!(saved, Err(error) if error.contains("changed on disk")));
            assert_eq!(fs::read(path).unwrap(), b"external edit");
        } else {
            saved.unwrap();
            assert_eq!(
                fs::read(path).unwrap(),
                hedit::text_encoding::encode("draft text\n", "UTF-16LE", true).unwrap()
            );
        }
    }
}

#[test]
fn a_legacy_named_draft_can_be_recovered_without_overwriting_its_file() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("notes.txt");
    let project = directory.path().join("work.hedit-project");
    fs::write(&source, "current disk text").unwrap();
    fs::write(&project, "{}").unwrap();
    let (ctx, mut app) = app_at(directory.path());
    let state = hedit::projects::State {
        tabs: vec![hedit::projects::Tab {
            path: Some(source.clone()),
            text: Some("legacy draft".into()),
            view: app.active().view.clone(),
            encoding: "UTF-8".into(),
            bom: None,
            baseline: None,
        }],
        ..Default::default()
    };
    hedit::projects::atomic_json(&project.with_extension("hedit-workspace"), &state).unwrap();
    app.load_project(&ctx, Some(project));
    finish_app_job(&mut app, &ctx);

    assert_eq!(app.active().page.text, "legacy draft");
    let document = app.workspace.editor.get(app.active().view.id).unwrap();
    let mut document = document.lock().unwrap();
    assert!(matches!(document.save(None), Err(error) if error.contains("no saved disk version")));
    let recovered = directory.path().join("recovered.txt");
    document.save(Some(recovered.clone())).unwrap();
    assert_eq!(fs::read(source).unwrap(), b"current disk text");
    assert_eq!(fs::read(recovered).unwrap(), b"legacy draft");
}

#[test]
fn saving_a_project_with_a_changed_paged_source_keeps_its_previous_draft() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("paged.txt");
    let project = directory.path().join("work.hedit-project");
    fs::write(&path, "one line\n".repeat(400_000)).unwrap();
    let (ctx, mut app) = app_at(directory.path());
    open(&mut app, &ctx, &path);
    assert!(app.active().page.info.paged);
    let index = app.workspace.active;
    let old = app.active().page.text.clone();
    app.workspace.open[index]
        .page
        .text
        .replace_range(..3, "new");
    app.workspace.edit(index, &old).unwrap();
    app.quality.project_path = Some(project.clone());
    app.save_project(&ctx, false);
    finish_app_job(&mut app, &ctx);
    let mut snapshots = fs::read_dir(app.workspace.store.directory())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("project-")
        });
    let companion = snapshots.next().unwrap();
    assert!(snapshots.next().is_none());
    let saved = fs::read(&companion).unwrap();
    let mut source = fs::OpenOptions::new().write(true).open(&path).unwrap();
    source.seek(SeekFrom::Start(3_000_000)).unwrap();
    source.write_all(b"changed").unwrap();
    source.sync_all().unwrap();

    app.save_project(&ctx, false);
    let started = Instant::now();
    while app.jobs.is_running() {
        app.receive(&ctx);
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app
        .error
        .as_deref()
        .is_some_and(|error| error.contains("disk source")));
    assert_eq!(fs::read(companion).unwrap(), saved);
    assert!(app.active().page.text.starts_with("new line"));
}

fn set_draft(app: &mut HeditApp, text: &str) {
    let active = app.workspace.active;
    let old = std::mem::replace(&mut app.workspace.open[active].page.text, text.into());
    app.workspace.edit(active, &old).unwrap();
    app.changed();
}

#[test]
fn two_sessions_keep_independent_drafts_and_leave_the_legacy_copy_intact() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("shared.hedit-project");
    let (left, _) = Workspace::restore(directory.path().join("left")).unwrap();
    let (right, _) = Workspace::restore(directory.path().join("right")).unwrap();
    let state = |draft: &str| hedit::projects::State {
        tabs: vec![hedit::projects::Tab {
            path: None,
            text: Some(draft.to_owned()),
            view: left.open[0].view.clone(),
            encoding: "UTF-8".into(),
            bom: None,
            baseline: None,
        }],
        ..Default::default()
    };
    hedit::projects::save(&path, &Default::default(), &state("legacy")).unwrap();
    let companion = hedit::projects::workspace_path(&path);
    let original = fs::read(&companion).unwrap();
    let path = path.canonicalize().unwrap();
    let load = |store| {
        hedit::projects::open_project_for_session(&path, store)
            .unwrap()
            .state
            .unwrap()
            .tabs
            .remove(0)
            .text
            .unwrap()
    };
    assert_eq!(load(&left.store), "legacy");
    hedit::projects::save_workspace_for_session(&path, &state("left draft"), &left.store).unwrap();
    hedit::projects::save_workspace_for_session(&path, &state("right draft"), &right.store)
        .unwrap();
    assert_eq!(load(&left.store), "left draft");
    assert_eq!(load(&right.store), "right draft");
    assert_eq!(fs::read(companion).unwrap(), original);
}

#[test]
fn an_older_checkpoint_cannot_overwrite_a_project_save_or_switch() {
    for switch in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, mut app) = app_at(directory.path());
        let project = directory.path().join("current.hedit-project");
        let next = directory.path().join("next.hedit-project");
        hedit::projects::save(&next, &Default::default(), &Default::default()).unwrap();
        app.quality.project_path = Some(project.clone());
        set_draft(&mut app, "first draft");
        app.save_project(&ctx, false);
        finish_app_job(&mut app, &ctx);

        let older = app.project_snapshot().unwrap().read().unwrap();
        let checkpoint_path = app.quality.project_path.clone().unwrap();
        let store = Arc::clone(&app.workspace.store);
        let (release, delay) = mpsc::channel();
        app.checkpoint_job(&ctx, app.generation, move || {
            delay
                .recv_timeout(Duration::from_secs(5))
                .map_err(|error| error.to_string())?;
            hedit::projects::save_workspace_for_session(&checkpoint_path, &older, &store)
        });
        set_draft(&mut app, "newest draft");
        if switch {
            app.start_project_load(&ctx, Some(next.clone())).unwrap();
        } else {
            app.save_project(&ctx, false);
        }
        let until = Instant::now() + Duration::from_millis(100);
        while app.jobs.is_running() && Instant::now() < until {
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        let waiting = app.jobs.is_running();
        release.send(()).unwrap();
        finish_app_job(&mut app, &ctx);

        assert!(
            waiting,
            "project operation completed ahead of its older checkpoint"
        );
        let workspace = hedit::projects::open_project_for_session(&project, &app.workspace.store)
            .unwrap()
            .state
            .unwrap();
        assert_eq!(workspace.tabs[0].text.as_deref(), Some("newest draft"));
        if switch {
            assert_eq!(app.quality.project_path, Some(next.canonicalize().unwrap()));
        }
    }
}

#[test]
fn a_project_switch_discards_its_result_after_the_outgoing_draft_changes() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_at(directory.path());
    let project = directory.path().join("next.hedit-project");
    hedit::projects::save(&project, &Default::default(), &Default::default()).unwrap();
    set_draft(&mut app, "outgoing draft");
    let (release, delay) = mpsc::channel();
    app.checkpoint_job(&ctx, app.generation, move || {
        delay
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())
    });

    app.start_project_load(&ctx, Some(project)).unwrap();
    set_draft(&mut app, "newer outgoing draft");
    release.send(()).unwrap();
    let started = Instant::now();
    while app.jobs.is_running() {
        app.receive(&ctx);
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }

    assert!(app.quality.project_path.is_none());
    assert_eq!(app.active().page.text, "newer outgoing draft");
    assert!(app
        .error
        .as_deref()
        .is_some_and(|error| error.contains("workspace changed")));
}

fn checkpoint_and_wait(app: &mut HeditApp, ctx: &egui::Context) {
    app.checkpoint(ctx);
    app.checkpoint_worker.take().unwrap().wait();
    app.receive(ctx);
    assert!(!app.checkpoint_pending);
    assert_eq!(app.checkpoint_error, None);
}

#[test]
fn loose_tabs_restore_only_their_own_workspace_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_at(dir.path());
    app.quality.project_settings.formatting.indent_size = Some(7);
    let mut storage = super::tests::MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    drop(app);
    for expected in [Some(7), None] {
        let (workspace, errors) = Workspace::restore(dir.path().join("session")).unwrap();
        assert!(errors.is_empty());
        let app = HeditApp::from_context(&ctx, Some(&storage), workspace, errors, vec![]);
        assert_eq!(app.quality.project_path, None);
        assert_eq!(
            app.quality.project_settings.formatting.indent_size,
            expected
        );
        eframe::set_value(
            &mut storage,
            "project_path",
            &Some(dir.path().join("other.hedit-project")),
        );
    }
}

#[test]
fn restored_tabs_keep_their_project_even_if_window_state_saved_a_different_one() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let first = dir.path().join("first.hedit-project");
    let second = dir.path().join("second.hedit-project");
    let (ctx, mut app) = app_at(dir.path());
    for (path, text) in [(&second, "second draft"), (&first, "first draft")] {
        app.quality.project_path = Some(path.clone());
        set_draft(&mut app, text);
        app.save_project(&ctx, false);
        finish_app_job(&mut app, &ctx);
    }
    checkpoint_and_wait(&mut app, &ctx);
    drop(app);

    // A stdin launch can checkpoint before the desktop takes over.
    let (workspace, errors) = Workspace::restore(session.clone()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    workspace.checkpoint().unwrap();
    drop(workspace);
    let mut storage = super::tests::MemoryStorage::default();
    eframe::set_value(&mut storage, "project_path", &Some(&second));
    let (workspace, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let mut app = HeditApp::from_context(&ctx, Some(&storage), workspace, errors, vec![]);
    assert_eq!(
        app.quality.project_path,
        Some(first.canonicalize().unwrap())
    );
    assert_eq!(app.active().page.text, "first draft");
    checkpoint_and_wait(&mut app, &ctx);
    app.load_project(&ctx, Some(second));
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "second draft");
}

#[test]
fn incomplete_or_legacy_sessions_cannot_overwrite_private_project_drafts() {
    for case in ["legacy", "missing buffer", "backup"] {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session");
        let project = dir.path().join("work.hedit-project");
        let (ctx, mut app) = app_at(dir.path());
        app.quality.project_path = Some(project.clone());
        set_draft(&mut app, "earlier draft");
        app.save_project(&ctx, false);
        finish_app_job(&mut app, &ctx);
        checkpoint_and_wait(&mut app, &ctx);
        set_draft(&mut app, "latest draft");
        checkpoint_and_wait(&mut app, &ctx);
        drop(app);

        let path = session.join("session.json");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match case {
            "legacy" => {
                saved
                    .as_object_mut()
                    .unwrap()
                    .remove("projectPath")
                    .unwrap();
                fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
            }
            "missing buffer" => {
                let buffer = saved["open"][0]["document"]["buffer"].as_str().unwrap();
                fs::remove_file(session.join(buffer)).unwrap();
            }
            _ => fs::write(&path, "interrupted").unwrap(),
        }
        let mut storage = super::tests::MemoryStorage::default();
        eframe::set_value(&mut storage, "project_path", &Some(&project));
        let (workspace, errors) = Workspace::restore(session).unwrap();
        assert_eq!(errors.is_empty(), case == "legacy", "{case}: {errors:?}");
        let mut app = HeditApp::from_context(&ctx, Some(&storage), workspace, errors, vec![]);
        assert_eq!(app.quality.project_path, None, "{case}");
        if case != "legacy" {
            let warning = app.error.take().expect("show recovery warning");
            assert!(warning.contains("Reopen the project"), "{warning}");
        }
        match case {
            "legacy" => assert_eq!(app.active().page.text, "latest draft"),
            "missing buffer" => assert!(app.active().page.text.is_empty()),
            _ => assert_eq!(app.active().page.text, "earlier draft"),
        }
        set_draft(&mut app, "loose edit");
        checkpoint_and_wait(&mut app, &ctx);
        app.load_project(&ctx, Some(project));
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "latest draft", "{case}");
        assert!(app
            .workspace
            .open
            .iter()
            .any(|b| b.page.text == "loose edit"));
    }
}
