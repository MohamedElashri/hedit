use super::*;
use crate::app::{
    extensions::tests::app_with,
    tests::{click_label, frame},
};
use serde_json::{json, Value};
use std::fs;
use std::time::{Duration, Instant};

const SAMPLE: &str = include_str!("../../../../examples/extensions/markdown-quote.json");

#[track_caller]
fn finish(app: &mut HeditApp, ctx: &egui::Context) {
    frame(ctx, app, vec![]);
    let start = Instant::now();
    while app.extension_manager.pending.is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Extension operation did not finish"
        );
        thread::sleep(Duration::from_millis(5));
        app.poll_extension_manager();
    }
    if let Some(Feedback::Error(error)) = &app.extension_manager.feedback {
        panic!("Extension action failed: {error}");
    }
    frame(ctx, app, vec![]);
}

fn show_picked_manifest(app: &mut HeditApp, source: &Path, config: &Path) {
    let review = ImportPreview::open(source.to_owned())
        .unwrap()
        .review(config)
        .unwrap();
    // Bypass the platform file picker and deliver the same reviewed
    // result the picker worker sends when the user selects a file.
    let (tx, rx) = mpsc::channel();
    app.extension_manager.pending = Some(rx);
    app.extension_manager.discard_file_review = false;
    tx.send(Ok(Update::File(Some(Review::Install(Box::new(review))))))
        .unwrap();
}

#[test]
fn narrow_extension_reset_review_keeps_cancel_focused() {
    use crate::app::tests::{key, run_pass, text_rect};
    let ctx = egui::Context::default();
    hedit::ui_style::apply(&ctx, 20.0, hedit::ui_style::Density::Comfortable);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(440.0, 360.0));
    let mut review = Review::ResetResourceApprovals;
    let theme = Theme::default();
    let mut draw = |events| {
        let mut choice = None;
        let output = run_pass(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                focused: true,
                ..Default::default()
            },
            |ctx| {
                let shown = egui::Modal::new(egui::Id::unique("review-extension-test"))
                    .show(ctx, |ui| review.show(ui, true, &theme));
                if shown.inner.is_some() {
                    choice = shown.inner;
                }
            },
        );
        (output, choice)
    };
    for _ in 0..3 {
        assert!(draw(vec![]).1.is_none());
    }
    let (out, _) = draw(vec![]);
    for label in ["Cancel", "Reset resource approvals"] {
        assert!(
            out.shapes.iter().any(|s| text_rect(&s.shape, label)
                .is_some_and(|r| screen.contains_rect(r) && s.clip_rect.contains_rect(r))),
            "{label} is clipped"
        );
    }
    let (_, choice) = draw(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert!(matches!(choice, Some(ReviewChoice::Cancel)));
}

#[test]
#[ignore = "requires building hedit with HEDIT_BUNDLED_PDF"]
fn settings_installs_and_uninstalls_the_bundled_viewer() {
    let config = tempfile::tempdir().unwrap();
    let (_session, ctx, mut app) = app_with("", Some(config.path()));
    app.open_preferences(PreferencesPage::Extensions);
    finish(&mut app, &ctx);

    let listing = app
        .extension_manager
        .view
        .as_ref()
        .unwrap()
        .viewer
        .as_ref()
        .unwrap();
    assert!(listing.installed.as_ref().unwrap().is_none());
    assert!(
        listing.available.is_ok(),
        "a bundled viewer must be available"
    );

    click_label(&ctx, &mut app, "Install…");
    finish(&mut app, &ctx);
    assert!(viewer::status(config.path()).unwrap().is_none());
    click_label(&ctx, &mut app, "Approve and enable");
    finish(&mut app, &ctx);
    let status = viewer::status(config.path()).unwrap().unwrap();
    assert!(status.enabled && status.approved_image().is_some());

    click_label(&ctx, &mut app, "Uninstall…");
    finish(&mut app, &ctx);
    click_label(&ctx, &mut app, "Uninstall");
    finish(&mut app, &ctx);
    let listing = app
        .extension_manager
        .view
        .as_ref()
        .unwrap()
        .viewer
        .as_ref()
        .unwrap();
    assert!(listing.available.is_ok());
    assert!(listing.installed.as_ref().unwrap().is_none());
}

#[test]
fn first_party_catalog_shows_entries_without_an_installer() {
    let config = tempfile::tempdir().unwrap();
    let listing = viewer::Listing::read(config.path());
    let entries = [
        FirstPartyEntry {
            id: "hedit.pdf".into(),
            title: "PDF Viewer".into(),
            description: "Open PDFs.".into(),
        },
        FirstPartyEntry {
            id: "hedit.example".into(),
            title: "Example extension".into(),
            description: "An extension declared in the catalog.".into(),
        },
    ];
    let context = egui::Context::default();
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        assert!(first_party_rows(ui, &entries, Some(&listing), true).is_none());
    });
    output.textures_delta.clear();
    for label in [
        "PDF Viewer",
        "Example extension",
        "Unavailable in this build.",
    ] {
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| { crate::app::tests::text_rect(&shape.shape, label).is_some() }),
            "missing catalog label {label}"
        );
    }
}

#[test]
fn settings_recovers_a_damaged_viewer_record() {
    let config = tempfile::tempdir().unwrap();
    hedit_broker::state::State::open(config.path(), [])
        .unwrap()
        .replace_viewer_record(b"{invalid")
        .unwrap();
    let (_session, ctx, mut app) = app_with("", Some(config.path()));
    app.open_preferences(PreferencesPage::Extensions);
    finish(&mut app, &ctx);

    click_label(&ctx, &mut app, "Reset installation...");
    finish(&mut app, &ctx);
    assert!(matches!(
        app.extension_manager.review,
        Some(Review::ResetViewer)
    ));
    assert!(viewer::status(config.path()).is_err());
    click_label(&ctx, &mut app, "Reset installation");
    finish(&mut app, &ctx);
    assert!(viewer::status(config.path()).unwrap().is_none());
}

#[test]
#[ignore = "requires building hedit with HEDIT_BUNDLED_PDF"]
fn failed_bundled_viewer_change_preserves_the_active_approval() {
    let config = tempfile::tempdir().unwrap();
    viewer::Review::bundled(config.path())
        .unwrap()
        .approve_bundled(config.path(), &std::sync::atomic::AtomicBool::new(false))
        .unwrap();
    let (_, ctx, mut app) = app_with("", Some(config.path()));
    let manager = &mut app.extension_manager;
    manager.mutate_viewer(&ctx, config.path().to_owned(), "Viewer changed.", |_| {
        Err("The operation failed before changing the record.".into())
    });
    let update = manager
        .pending
        .as_ref()
        .unwrap()
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    let Update::Viewer {
        listing,
        approval_changed,
        feedback: Feedback::Error(_),
    } = update
    else {
        panic!("expected failed viewer update");
    };
    assert!(!approval_changed);
    assert!(listing.approved_generation().is_some());
}

#[cfg(unix)]
pub(in crate::app) fn approve_bundled_fixture_pdf(app: &mut HeditApp, ctx: &egui::Context) {
    app.open_preferences(PreferencesPage::Extensions);
    finish(app, ctx);
    click_label(ctx, app, "Install…");
    finish(app, ctx);
    click_label(ctx, app, "Approve and enable");
    finish(app, ctx);
    app.preferences_open = false;
}

#[test]
fn extension_settings_reviews_install_update_command_approval_and_uninstall() {
    let config = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let original = source.path().join("original.json");
    let updated = source.path().join("updated.json");
    let installed = config.path().join("extensions/markdown-quote.json");
    let mut manifest: Value = serde_json::from_str(SAMPLE).unwrap();
    let mut second = manifest["commands"][0].clone();
    second["id"] = json!("another");
    second["title"] = json!("Quote another selection");
    manifest["commands"].as_array_mut().unwrap().push(second);
    let sample = manifest.to_string();
    let update = sample.replace("Quote selection as Markdown", "Quote updated text");
    fs::write(&original, &sample).unwrap();
    fs::write(&updated, &update).unwrap();

    let (_session, ctx, mut app) = app_with("", Some(config.path()));
    app.open_preferences(PreferencesPage::Extensions);
    finish(&mut app, &ctx);

    show_picked_manifest(&mut app, &original, config.path());
    finish(&mut app, &ctx);
    assert!(!installed.exists());
    click_label(&ctx, &mut app, "Install");
    finish(&mut app, &ctx);
    assert_eq!(fs::read_to_string(&installed).unwrap(), sample);
    assert!(app.extensions.is_empty());

    if crate::plugin_runtime::SUPPORTED {
        click_label(&ctx, &mut app, "Review permissions…");
        finish(&mut app, &ctx);
        assert!(app.extensions.is_empty());
        click_label(&ctx, &mut app, "Cancel");
        assert!(app.extension_manager.review.is_none());
        assert!(app.extensions.is_empty());

        click_label(&ctx, &mut app, "Review permissions…");
        finish(&mut app, &ctx);
        click_label(&ctx, &mut app, "Approve command");
        finish(&mut app, &ctx);
        assert_eq!(app.extensions.len(), 1);
        assert_eq!(app.extensions[0].id, "markdown-quote.quote");

        click_label(&ctx, &mut app, "Revoke approval");
        finish(&mut app, &ctx);
        assert!(app.extensions.is_empty());
        click_label(&ctx, &mut app, "Review permissions…");
        finish(&mut app, &ctx);
        click_label(&ctx, &mut app, "Approve command");
        finish(&mut app, &ctx);
        assert_eq!(app.extensions.len(), 1);
    }

    show_picked_manifest(&mut app, &updated, config.path());
    finish(&mut app, &ctx);
    assert_eq!(fs::read_to_string(&installed).unwrap(), sample);
    click_label(&ctx, &mut app, "Update");
    finish(&mut app, &ctx);
    assert_eq!(fs::read_to_string(&installed).unwrap(), update);
    assert!(app.extensions.is_empty());

    click_label(&ctx, &mut app, "Uninstall…");
    finish(&mut app, &ctx);
    assert!(installed.exists());
    click_label(&ctx, &mut app, "Cancel");
    assert!(installed.exists());

    click_label(&ctx, &mut app, "Uninstall…");
    finish(&mut app, &ctx);
    click_label(&ctx, &mut app, "Uninstall");
    finish(&mut app, &ctx);
    assert!(!installed.exists());
    assert!(app.extensions.is_empty());
    assert_eq!(fs::read_to_string(&original).unwrap(), sample);
    assert_eq!(fs::read_to_string(&updated).unwrap(), update);
}

#[test]
fn settings_allows_one_run_without_storing_an_approval() {
    if !crate::plugin_runtime::SUPPORTED {
        return;
    }
    let config = tempfile::tempdir().unwrap();
    let directory = config.path().join("extensions");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("markdown-quote.json"), SAMPLE).unwrap();
    let (_session, ctx, mut app) = app_with("", Some(config.path()));
    app.open_preferences(PreferencesPage::Extensions);
    finish(&mut app, &ctx);
    assert!(app.extensions.is_empty());

    click_label(&ctx, &mut app, "Review permissions…");
    finish(&mut app, &ctx);
    click_label(&ctx, &mut app, "Allow once");
    finish(&mut app, &ctx);
    let id = "markdown-quote.quote";
    let once = app.extension_manager.one_time_command().unwrap();
    assert_eq!(once.id, id);
    assert!(app.extensions.is_empty());
    assert!(!config.path().join("extensions-lua-grants.json").exists());

    assert!(!app
        .extension_manager
        .consume_one_time("markdown-quote.other"));
    assert!(app.extension_manager.consume_one_time(id));
    assert!(!app.extension_manager.consume_one_time(id));
    assert!(app.extension_manager.one_time_command().is_none());

    app.extension_manager
        .record(Invocation::new(id), InvocationOutcome::Denied);
    // A denied attempt records its status without recording its diagnostic.
    click_label(&ctx, &mut app, "Recent Lua activity");
}

#[test]
fn leaving_extensions_discards_a_file_picker_result() {
    let config = tempfile::tempdir().unwrap();
    let source = config.path().join("manifest.json");
    fs::write(&source, SAMPLE).unwrap();
    let (_session, ctx, mut app) = app_with("", Some(config.path()));
    app.open_preferences(PreferencesPage::Extensions);
    finish(&mut app, &ctx);

    show_picked_manifest(&mut app, &source, config.path());
    app.open_preferences(PreferencesPage::Editor);
    finish(&mut app, &ctx);
    app.open_preferences(PreferencesPage::Extensions);
    finish(&mut app, &ctx);
    assert!(app.extension_manager.review.is_none());
    assert!(app.extensions.is_empty());
}
