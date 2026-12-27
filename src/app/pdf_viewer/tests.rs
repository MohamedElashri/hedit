use super::*;

#[test]
fn a_pdf_finishing_after_its_split_is_removed_opens_in_the_remaining_group() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let path = directory.path().join("paper.pdf");
    let read_path = path.clone();
    app.split(1);
    app.focus_group(1, false);
    let removed = app.panes.focused_id();
    let (release, gate) = std::sync::mpsc::channel();
    app.read_open(&ctx, "paper.pdf".into(), move || {
        gate.recv().unwrap();
        Ok(super::super::Action::OpenPdf {
            path: read_path,
            existing: None,
        })
    });
    app.split(0);
    assert!(!app.panes.has_group(removed));
    release.send(()).unwrap();
    finish_app_job(&mut app, &ctx);

    let id = app.pdf_tabs.id_for_path(&path).unwrap();
    assert!(app
        .pdf_tabs
        .group_targets(app.panes.focused_id())
        .any(|target| target == TabTarget::Pdf(id)));
    assert!(!app.showing_pdf());
}

#[test]
fn background_pdf_keeps_the_shared_text_editor_focused() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.split(1);
    let group = app.panes.group_id(1);
    app.pdf_tabs
        .open(group, directory.path().join("paper.pdf"), true)
        .unwrap();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(output
        .shapes
        .iter()
        .any(|shape| { crate::app::tests::text_rect(&shape.shape, "Fit width").is_some() }));
    assert_ne!(app.panes.focused_id(), group);
    assert!(!app.showing_pdf());
    assert!(!app.active().restore_cursor);
    assert!(app.pdf_tabs.active(group).is_some());
}

#[test]
fn merging_a_removed_group_keeps_selection_in_the_receiving_tab_strip() {
    let mut tabs = Tabs::default();
    tabs.open(33, "paper.pdf".into(), true).unwrap();
    let id = tabs.active(33).unwrap();
    tabs.regroup(&[11, 22], &[], 33, 22);
    assert_eq!(tabs.active(22), Some(id));
    assert_eq!(
        tabs.group_targets(22).collect::<Vec<_>>(),
        [TabTarget::Pdf(id)]
    );
    assert_eq!(tabs.group_targets(11).count(), 0);
    assert!(tabs.move_active(22, 22));
    assert_eq!(tabs.active(22), Some(id));
    tabs.close(22, id);
    assert!(tabs.docs.is_empty());
}

#[test]
fn a_page_error_leaves_the_document_and_other_pages_available() {
    let mut tabs = Tabs::default();
    tabs.open(11, "paper.pdf".into(), true).unwrap();
    let id = tabs.active(11).unwrap();
    let doc = tabs.docs.get_mut(&id).unwrap();
    doc.pending = Some(Pending::Info(3));
    doc.rejected(wire::WorkerError::GeometryLimit);
    assert!(doc.pending.is_none());
    assert!(doc.error.is_none());
    assert_eq!(
        doc.page_errors.get(&3),
        Some(&wire::WorkerError::GeometryLimit)
    );
    assert!(!doc.page_errors.contains_key(&4));

    doc.pending = Some(Pending::Info(4));
    doc.rejected(wire::WorkerError::ResourceLimit);
    assert!(doc.error.is_some());
}
use crate::app::tests::{finish_app_job, frame};
use crate::app::Workspace;

#[test]
fn a_custom_close_binding_works_when_a_pdf_tab_has_focus() {
    let root = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(root.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let group = app.panes.focused_id();
    app.pdf_tabs
        .open(group, root.path().join("paper.pdf"), true)
        .unwrap();
    app.set_binding(crate::app::Command::Close, Some("F8".into()));

    use crate::app::tests::key;
    frame(
        &ctx,
        &mut app,
        vec![key(egui::Key::W, egui::Modifiers::COMMAND)],
    );
    assert!(app.showing_pdf());
    frame(
        &ctx,
        &mut app,
        vec![key(egui::Key::F8, egui::Modifiers::NONE)],
    );
    assert!(!app.showing_pdf());
    assert_eq!(app.workspace.open.len(), 1);
}

#[test]
fn ordinary_text_with_pdf_suffix_uses_the_text_open_path() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("notes.PDF");
    std::fs::write(&path, "Ordinary notes").unwrap();
    let (workspace, _) = Workspace::restore(root.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.open_existing(&ctx, path);
    finish_app_job(&mut app, &ctx);
    assert!(!app.showing_pdf());
    assert_eq!(app.active().page.text, "Ordinary notes");
}

#[test]
fn reopening_keeps_the_tab_type_when_the_pdf_signature_changes() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().canonicalize().unwrap();
    let text = directory.join("notes.pdf");
    let pdf = directory.join("paper.pdf");
    std::fs::write(&text, "Ordinary notes").unwrap();
    std::fs::write(&pdf, "%PDF-1.7\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings_files.dir = None;
    app.open_existing(&ctx, text.clone());
    finish_app_job(&mut app, &ctx);
    let text_tab = app.tab_target();
    let text_index = app.workspace.active;
    app.workspace.open[text_index].page.text = "Unsaved notes".into();
    app.workspace.edit(text_index, "Ordinary notes").unwrap();

    app.open_existing(&ctx, pdf.clone());
    finish_app_job(&mut app, &ctx);
    let TabTarget::Pdf(pdf_id) = app.tab_target() else {
        panic!("expected a PDF tab");
    };
    let text_count = app.workspace.open.len();

    std::fs::write(&pdf, "incomplete build").unwrap();
    let mut stale_read = hedit::document::Document::open(100, &pdf).unwrap();
    let page = stale_read.page(0).unwrap();
    assert!(matches!(
        app.reconcile_open(super::super::Action::Add(Box::new(stale_read), page, None)),
        super::super::Action::OpenPdf { path, existing: Some(tab) } if path == pdf && tab.id == pdf_id
    ));
    app.open_existing(&ctx, pdf.clone());
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.tab_target(), TabTarget::Pdf(pdf_id));
    assert_eq!(app.workspace.open.len(), text_count);

    std::fs::write(&text, "%PDF-1.7\n").unwrap();
    assert!(matches!(
        app.reconcile_open(super::super::Action::OpenPdf { path: text.clone(), existing: None }),
        super::super::Action::Activate(id, _) if TabTarget::Text(id) == text_tab
    ));
    app.open_existing(&ctx, text);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.tab_target(), text_tab);
    assert_eq!(app.active().page.text, "Unsaved notes");
    assert_eq!(app.pdf_tabs.docs.len(), 1);
    let group = app.panes.focused_id();
    app.pdf_tabs.select_pdf(group, pdf_id);
    app.split(1);
    assert!(app.close_pdf(&ctx));
    assert!(app.pdf_tabs.docs.contains_key(&pdf_id));
    assert!(matches!(
        app.reconcile_open(super::super::Action::OpenPdf {
            path: pdf.clone(),
            existing: Some(ExistingPdf {
                id: pdf_id,
                group: Some(group),
            }),
        }),
        super::super::Action::Nothing
    ));
    app.focus_group(1, false);
    assert!(app.close_pdf(&ctx));
    assert!(matches!(
        app.reconcile_open(super::super::Action::OpenPdf {
            path: pdf,
            existing: Some(ExistingPdf {
                id: pdf_id,
                group: None,
            }),
        }),
        super::super::Action::Nothing
    ));
}

#[test]
fn pinned_search_and_git_review_take_selection_from_a_pdf() {
    let root = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(root.path().join("session")).unwrap();
    let context = egui::Context::default();
    let mut app = HeditApp::from_context(&context, None, workspace, vec![], vec![]);
    let group = app.panes.focused_id();
    app.opened_pdf(&context, group, root.path().join("paper.pdf"), true)
        .unwrap();
    let TabTarget::Pdf(id) = app.tab_target() else {
        panic!("expected a PDF tab")
    };
    app.quality.folder_state = super::super::folder_search::State::Ready;
    app.quality.folder_snapshot = Some(("notes".into(), String::new(), Default::default()));
    app.quality.results.hits.push(hedit::search::Hit {
        path: root.path().join("notes.txt"),
        line: 1,
        column: 1,
        text: "notes".into(),
    });
    app.pin_search(&context);
    assert!(app.showing_pinned_search());
    assert!(!app.showing_pdf());
    app.execute(&context, Command::Close);
    assert!(!app.showing_pinned_search());
    assert!(app.pdf_tabs.docs.contains_key(&id));

    app.pdf_tabs.select_pdf(group, id);
    app.focus_pdf(&context);
    app.source_control.show_review();
    app.sync_review_group();
    assert!(app.review_in_group(app.panes.focused));
    assert!(!app.showing_pdf());
    assert!(app.pdf_tabs.docs.contains_key(&id));
}

#[test]
fn focused_pdf_does_not_modify_or_persist_the_text_behind_it() {
    let root = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(root.path().join("session")).unwrap();
    workspace.open[0].page.text = "unsaved text".into();
    workspace.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings_files.dir = None;
    let path = root.path().canonicalize().unwrap().join("scientific.pdf");
    std::fs::write(&path, b"%PDF-1.7\ntruncated test document").unwrap();
    app.open_existing(&ctx, path.clone());
    finish_app_job(&mut app, &ctx);
    assert!(app.showing_pdf());
    let id = app.active().view.id;
    let before = app.active().page.text.clone();
    let revision = app.active().page.info.revision;
    let selection = (app.active().view.anchor, app.active().view.head);
    app.split(1);
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("typed".into()),
            egui::Event::Paste("pasted".into()),
            egui::Event::Ime(egui::ImeEvent::Commit("composed".into())),
        ],
    );
    app.execute(&ctx, Command::Undo);
    app.execute(&ctx, Command::Save);
    assert_eq!(app.active().page.text, before);
    assert_eq!(app.active().page.info.revision, revision);
    assert_eq!(
        (app.active().view.anchor, app.active().view.head),
        selection
    );
    assert_eq!(app.workspace.open.len(), 1);
    let TabTarget::Pdf(viewer) = app.tab_target() else {
        panic!("expected a PDF tab");
    };
    app.pdf_tabs.docs.get_mut(&viewer).unwrap().opened = true;
    let released = root.path().join("released");
    app.wait_for(&[path], released.clone());
    app.track_waits();
    assert!(!released.exists());
    app.pdf_tabs.policy_changed();
    app.track_waits();
    assert!(!released.exists(), "revocation leaves the PDF tab open");
    app.execute(&ctx, Command::Close);
    app.focus_group(1, false);
    app.execute(&ctx, Command::Close);
    app.track_waits();
    assert!(released.exists());
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.active().page.text, before);
    assert!(app.pdf_tabs.open_paths().next().is_none());
}

#[test]
fn newer_generation_keeps_only_the_previous_committed_preview() {
    let mut tabs = Tabs::default();
    tabs.open(1, PathBuf::from("fixture.pdf"), true).unwrap();
    let id = tabs.active(1).unwrap();
    let doc = tabs.docs.get_mut(&id).unwrap();
    doc.displayed = doc.generation;
    doc.pages = 3;
    doc.sizes.insert(
        0,
        wire::PageSize {
            page: 0,
            width: 612.0,
            height: 792.0,
        },
    );
    tabs.refresh(id);
    tabs.refresh(id);
    let doc = &tabs.docs[&id];
    assert_eq!(
        (doc.displayed, doc.generation, doc.pages, doc.next_pages),
        (1, 3, 3, 0)
    );
    assert_eq!(doc.prior_sizes.len(), 1);
    assert!(doc.sizes.is_empty());
    let doc = tabs.docs.get_mut(&id).unwrap();
    doc.next_pages = 1;
    doc.sizes.insert(
        0,
        wire::PageSize {
            page: 0,
            width: 300.0,
            height: 300.0,
        },
    );
    doc.pending = Some(Pending::Info(0));
    doc.rejected(wire::WorkerError::ResourceLimit);
    assert_eq!(doc.page_count(), 3);
    assert!(doc.sizes.is_empty());
    assert_eq!(doc.prior_sizes[&0].width, 612.0);
    tabs.policy_changed();
    assert!(tabs.docs[&id].prior_sizes.is_empty());
    assert_eq!(tabs.docs[&id].displayed, 0);
}

#[cfg(unix)]
#[test]
fn approval_watcher_notices_removal_of_the_configuration_directory() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().canonicalize().unwrap();
    let config = directory.join("config");
    let document = directory.join("input").join("paper.pdf");
    std::fs::create_dir_all(config.join("extensions-broker")).unwrap();
    std::fs::create_dir(document.parent().unwrap()).unwrap();

    let (changed, _watcher, _stop) =
        Changed::watch(&document, &config, egui::Context::default()).unwrap();
    assert!(changed.policy_watched);
    std::fs::rename(config, directory.join("old-config")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !changed.policy.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "approval watcher missed a directory move"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires the separately built renderer and a normal Hedit bootstrap executable"]
fn signed_worker_renders_and_reloads_read_only_tab() {
    let worker = PathBuf::from(
        std::env::var_os("HEDIT_PDF_TEST_WORKER").expect("supply the built PDF worker"),
    )
    .canonicalize()
    .unwrap();
    renders_and_reloads_read_only_tab(Some(worker));
}

#[cfg(unix)]
#[test]
#[ignore = "requires an embedded PDF worker and a normal Hedit bootstrap executable"]
fn bundled_worker_renders_and_reloads_read_only_tab() {
    renders_and_reloads_read_only_tab(None);
}

#[cfg(unix)]
fn renders_and_reloads_read_only_tab(signed_worker: Option<PathBuf>) {
    use crate::app::tests::{finish_app_job, frame};
    let editor = PathBuf::from(
        std::env::var_os("HEDIT_PDF_TEST_EDITOR").expect("supply a normal Hedit binary"),
    );
    hedit_plugin::tool::fixture_launcher(&editor).unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let file = path.join("document.pdf");
    let config = path.join("config");
    let correct = include_bytes!("../../../tests/fixtures/viewer/geometry.pdf");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(&file, correct).unwrap();
    let (workspace, _) = crate::app::Workspace::restore(path.join("session")).unwrap();
    let context = egui::Context::default();
    let mut app = HeditApp::from_context(&context, None, workspace, vec![], vec![]);
    app.settings_files.dir = Some(config.clone());
    if app.terminal_onboarding_due() {
        app.choose_terminal(false);
    }
    app.pdf_tabs.fixture_publisher = signed_worker
        .as_ref()
        .map(|worker| crate::app::extensions::approve_fixture_pdf(&config, worker));
    app.open_existing(&context, file.clone());
    finish_app_job(&mut app, &context);
    let TabTarget::Pdf(id) = app.tab_target() else {
        panic!("expected a PDF tab")
    };
    fn await_view(
        app: &mut HeditApp,
        context: &egui::Context,
        step: &str,
        mut ready: impl FnMut(&Tabs) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready(&app.pdf_tabs) {
            frame(context, app, vec![]);
            assert!(
                Instant::now() < deadline,
                "PDF frame timed out during {step}: {:?}, {} cached tiles, worker running: {}",
                app.pdf_tabs
                    .docs
                    .values()
                    .map(|doc| (
                        doc.generation,
                        doc.displayed,
                        doc.next_pages,
                        doc.sizes.len(),
                        doc.pending.as_ref().map(Pending::page),
                        doc.changed
                            .as_ref()
                            .map(|watch| (watch.file_watched, watch.policy_watched)),
                        doc.retry_on_change,
                        &doc.page_errors,
                        &doc.error
                    ))
                    .collect::<Vec<_>>(),
                app.pdf_tabs.tiles.len(),
                app.pdf_tabs.running.is_some()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if signed_worker.is_none() {
        await_view(&mut app, &context, "unapproved PDF", |tabs| {
            tabs.docs[&id].error.is_some()
        });
        crate::app::extensions::approve_bundled_fixture_pdf(&mut app, &context);
    }
    await_view(&mut app, &context, "first render", |tabs| {
        tabs.docs[&id].displayed != 0
    });
    let first_render = app.pdf_tabs.docs[&id].displayed;
    assert_eq!(app.pdf_tabs.docs[&id].pages, 4);
    let replacement = path.join("replacement.pdf");
    std::fs::write(&replacement, b"%PDF-1.7\ntruncated test document").unwrap();
    std::fs::rename(&replacement, &file).unwrap();
    await_view(&mut app, &context, "invalid reload", |tabs| {
        tabs.docs[&id].error.is_some()
    });
    assert_eq!(app.pdf_tabs.docs[&id].displayed, first_render);
    assert!(app.pdf_tabs.tiles.iter().any(|tile| tile.id == id));
    std::fs::write(&replacement, correct).unwrap();
    std::fs::rename(&replacement, &file).unwrap();
    await_view(&mut app, &context, "valid reload", |tabs| {
        tabs.docs[&id].displayed > first_render
    });
    assert!(app
        .pdf_tabs
        .tiles
        .iter()
        .all(|tile| tile.generation == app.pdf_tabs.docs[&id].displayed));
    let group = app.panes.focused_id();
    app.pdf_tabs.select_text(group);
    await_view(&mut app, &context, "return to text", |tabs| {
        tabs.running.is_none()
    });
    assert!(app.pdf_tabs.docs[&id].displayed > first_render);
    assert!(!app.pdf_tabs.tiles.is_empty());
    let released = path.join("released");
    app.wait_for(std::slice::from_ref(&file), released.clone());
    app.track_waits();
    crate::app::extensions::revoke_fixture_pdf(&config, app.pdf_tabs.fixture_publisher.as_deref());
    await_view(&mut app, &context, "external revoke", |tabs| {
        tabs.running.is_none() && tabs.docs[&id].displayed == 0
    });
    assert!(app.pdf_tabs.tiles.is_empty());
    assert!(app.pdf_tabs.docs[&id].sizes.is_empty());
    assert!(app.pdf_tabs.docs[&id].prior_sizes.is_empty());
    assert!(!app.pdf_tabs.docs[&id].retry_on_change);
    app.track_waits();
    assert!(
        !released.exists(),
        "revocation must keep waiting on this tab"
    );
    std::fs::write(&replacement, correct).unwrap();
    std::fs::rename(&replacement, &file).unwrap();
    app.pdf_tabs.select_pdf(group, id);
    frame(&context, &mut app, vec![]);
    assert!(app.pdf_tabs.running.is_none());
    app.execute(&context, Command::Close);
    await_view(&mut app, &context, "close PDF", |tabs| {
        tabs.running.is_none()
    });
    assert!(app.pdf_tabs.tiles.is_empty());
    assert!(app.pdf_tabs.docs.is_empty());
    app.track_waits();
    assert!(released.exists());
    assert_eq!(app.workspace.open.len(), 1);
}
