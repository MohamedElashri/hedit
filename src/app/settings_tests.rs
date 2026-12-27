//! settings.json: migration, saving, reloading, and broken files.
use super::tests::{click_at, click_label, finish_app_job, frame, key, text_rect, MemoryStorage};
use super::*;
use eframe::Storage;
use std::path::Path;

/// An app whose settings live in `<directory>/config` for this test's thread.
fn app_in(directory: &Path, storage: Option<&dyn eframe::Storage>) -> (egui::Context, HeditApp) {
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = Some(directory.join("config")));
    let (workspace, _) = Workspace::restore(directory.join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, storage, workspace, vec![], vec![]);
    if app.terminal_onboarding_due() {
        app.choose_terminal(false);
    }
    (ctx, app)
}

fn refocus(ctx: &egui::Context, app: &mut HeditApp) {
    let input = egui::RawInput {
        events: vec![egui::Event::WindowFocused(true)],
        ..Default::default()
    };
    let mut output = super::tests::run_app_frame(ctx, app, input);
    output.textures_delta.clear();
}

pub(super) fn click_key_recorder(
    ctx: &egui::Context,
    app: &mut HeditApp,
    command: impl Into<quality::BindingCommand>,
) {
    let (filter, shortcut) = match command.into() {
        quality::BindingCommand::Builtin(command) => {
            (command.label().to_owned(), app.shortcut_text(command))
        }
        quality::BindingCommand::Extension(id) => {
            let shortcut = app.extension_shortcut_text(&id);
            (id, shortcut)
        }
    };
    app.key_filter = filter;
    frame(ctx, app, vec![]);
    frame(ctx, app, vec![]);
    click_label(
        ctx,
        app,
        if shortcut.is_empty() {
            "—"
        } else {
            &shortcut
        },
    );
    assert!(app.key_capture.is_some());
}

#[test]
fn new_snippet_stays_inactive_until_it_has_a_trigger_and_body() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    app.open_preferences(PreferencesPage::Snippets);
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Add snippet");
    let output = frame(&ctx, &mut app, vec![]);
    assert!(output
        .shapes
        .iter()
        .any(|shape| text_rect(&shape.shape, "New snippet").is_some()));
    let draft = app.quality.config.snippets.last_mut().unwrap();
    assert!(draft.trigger.is_empty());
    assert!(draft.body.is_empty());
    draft.trigger = "new".into();
    draft.description = "Unfinished example".into();

    app.preferences_open = false;
    app.batch(hedit::advanced::Batch {
        text: "new".into(),
        selections: vec![hedit::advanced::Selection::caret(3)],
    });
    assert!(!app.expand_trigger());
    assert_eq!(app.active().page.text, "new");

    app.execute(&ctx, Command::Snippets);
    frame(&ctx, &mut app, vec![]);
    let output = frame(&ctx, &mut app, vec![egui::Event::Text("new".into())]);
    assert!(!output
        .shapes
        .iter()
        .any(|shape| text_rect(&shape.shape, "new — Unfinished example").is_some()));
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.quality.snippets_open);
    assert_eq!(app.active().page.text, "new");

    app.quality.snippets_open = false;
    app.quality.config.snippets.last_mut().unwrap().body = "$0".into();
    assert!(app.expand_trigger());
    assert!(app.active().page.text.is_empty());
}

#[test]
fn keyboard_confirmation_starts_on_cancel_for_file_removal() {
    for operation in [
        quality::FileOperation::Delete,
        quality::FileOperation::Trash,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, mut app) = app_in(directory.path(), None);
        let path = directory.path().join("missing/file.txt");
        app.begin_file_action(&ctx, path, operation);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        let output = frame(&ctx, &mut app, vec![]);
        let focus = ctx.memory(|m| m.focused()).expect("focused Cancel");
        let button = ctx.read_response(focus).unwrap();
        assert!(output
            .shapes
            .iter()
            .any(|s| super::tests::text_rect(&s.shape, "Cancel")
                .is_some_and(
                    |rect| button.rect.contains_rect(rect) && s.clip_rect.contains_rect(rect)
                )));
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(app.quality.file_action.is_none());
        assert!(!app.jobs.is_running() && app.error.is_none());
    }
}

#[test]
fn trash_confirmation_can_be_disabled_only_by_confirming() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    // The missing parent lets the dialog submit without touching the system trash.
    let path = directory.path().join("missing/file.txt");
    let click_dialog = |app: &mut HeditApp, label| {
        frame(&ctx, app, vec![]);
        let output = frame(&ctx, app, vec![]);
        let rect = output
            .shapes
            .iter()
            .filter_map(|shape| super::tests::text_rect(&shape.shape, label))
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("Missing dialog control: {label}"));
        super::tests::click_at(&ctx, app, rect.center(), egui::vec2(1280.0, 820.0));
    };

    app.begin_file_action(&ctx, path.clone(), quality::FileOperation::Trash);
    click_dialog(&mut app, "Don't show again");
    click_dialog(&mut app, "Cancel");
    assert!(app.settings.confirm_trash);
    assert!(app.quality.file_action.is_none());

    app.begin_file_action(&ctx, path.clone(), quality::FileOperation::Trash);
    assert!(
        !app.quality
            .file_action
            .as_ref()
            .unwrap()
            .skip_trash_confirmation
    );
    click_dialog(&mut app, "Don't show again");
    click_dialog(&mut app, "Move to Trash");
    assert!(!app.settings.confirm_trash);
    assert!(app.quality.file_action.is_none());
    assert!(app.error.take().is_some());
    drop(app);

    let (ctx, mut app) = app_in(directory.path(), None);
    assert!(!app.settings.confirm_trash);
    app.begin_file_action(&ctx, path, quality::FileOperation::Trash);
    assert!(app.quality.file_action.is_none());
    assert!(
        app.error.is_some(),
        "the action should run without a dialog"
    );
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn first_run_imports_older_preferences_into_settings_files() {
    let directory = tempfile::tempdir().unwrap();
    let mut storage = MemoryStorage::default();
    eframe::set_value(&mut storage, "wrap", &true);
    eframe::set_value(&mut storage, "ruler_column", &80u16);
    eframe::set_value(&mut storage, "font_size", &17.0f32);
    storage.set_string("debugger", "/opt/cuda/bin/cuda-gdb".into());
    let session = directory.path().join("session");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(
        session.join("editor-settings.json"),
        r#"{"defaults":{"formatting":{"indent_size":2,"trim_trailing_whitespace":true},
            "languages":{"python":{"indent_style":"spaces"}}},
            "keybindings":[{"command":"save","shortcut":"Primary+Alt+S"}]}"#,
    )
    .unwrap();
    let (_ctx, app) = app_in(directory.path(), Some(&storage));
    assert_eq!(app.error, None);
    let config = directory.path().join("config");
    let (settings, warnings) =
        hedit::settings::Settings::load(&config.join("settings.json")).unwrap();
    assert!(warnings.is_empty());
    assert!(settings.word_wrap);
    assert_eq!(settings.rulers, [80]);
    assert_eq!(settings.font_size, 17.0);
    assert_eq!(settings.cuda_gdb_path, "/opt/cuda/bin/cuda-gdb");
    assert_eq!(settings.format.tab_size, Some(2));
    assert_eq!(
        settings.format.trim_trailing_white_space_on_save,
        Some(true)
    );
    assert_eq!(
        settings.syntax_specific["python"].translate_tabs_to_spaces,
        Some(true)
    );
    assert_eq!(app.settings, settings);
    assert!(std::fs::read_to_string(config.join("keybindings.json"))
        .unwrap()
        .contains("Primary+Alt+S"));
    assert!(config.join("snippets.json").is_file());
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn changes_are_written_after_they_settle_and_reloaded_after_outside_edits() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    let path = app.settings_path().unwrap();
    app.settings.show_minimap = true;
    app.persist_settings();
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"show_minimap\": true"),
        "a change is not written until it settles"
    );
    assert!(app.settings_due().is_some());
    app.flush_settings();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("\"show_minimap\": true"));
    assert_eq!(app.settings_due(), None);
    // Another editor changes the file; returning to hedit picks it up.
    thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, "{ \"font_size\": 20, // bigger\n }").unwrap();
    refocus(&ctx, &mut app);
    assert_eq!(app.settings.font_size, 20.0);
    assert!(
        !app.settings.show_minimap,
        "missing keys return to defaults"
    );
    assert_eq!(app.notice, "Settings reloaded.");
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn failed_settings_writes_remain_pending_and_retry_after_storage_recovers() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    let path = app.settings_path().unwrap();
    let saved = app.settings_files.saved.clone();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    app.settings.word_wrap = !saved.word_wrap;
    app.settings.terminal_font = Some(hedit::settings::TerminalFont::default());
    app.flush_settings();
    assert!(app
        .error
        .as_deref()
        .is_some_and(|e| e.contains("Cannot save settings")));
    assert_eq!(
        app.settings_files.saved, saved,
        "a failed write was marked saved"
    );
    assert!(app
        .settings_due()
        .is_some_and(|delay| delay > Duration::ZERO));
    app.settings_files.changed_at = Some(Instant::now() - Duration::from_secs(1));
    app.font_applied = "previous font".into();
    app.apply_editor_style(&ctx);
    assert_eq!(
        app.font_applied, app.settings.font_face,
        "failed saving blocked editor font changes"
    );
    assert_eq!(
        app.terminal_font_applied.as_deref(),
        Some(""),
        "failed saving blocked terminal font changes"
    );
    std::fs::remove_dir(&path).unwrap();
    app.persist_settings();
    let (loaded, _) = hedit::settings::Settings::load(&path).unwrap();
    assert_eq!(loaded.word_wrap, !saved.word_wrap);
    assert_eq!(app.settings_files.saved, app.settings);
    assert!(app.settings_due().is_none());
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn failed_config_writes_remain_pending_and_retry_after_storage_recovers() {
    let directory = tempfile::tempdir().unwrap();
    let (_ctx, mut app) = app_in(directory.path(), None);
    let path = directory.path().join("config/snippets.json");
    let saved = app.settings_files.config_saved.clone();
    assert!(!saved.snippets.is_empty());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    app.quality.config.snippets.clear();
    app.flush_settings();
    assert!(app
        .error
        .as_deref()
        .is_some_and(|e| e.contains("Cannot save key bindings or snippets")));
    assert_eq!(
        app.settings_files.config_saved, saved,
        "a partial config write was marked saved"
    );
    assert!(app
        .settings_due()
        .is_some_and(|delay| delay > Duration::ZERO));
    std::fs::remove_dir(&path).unwrap();
    app.settings_files.config_changed_at = Some(Instant::now() - Duration::from_secs(1));
    app.persist_settings();
    let snippets: Vec<hedit::intelligence::Snippet> =
        hedit::projects::read_json(&path, 4 * 1024 * 1024).unwrap();
    assert!(snippets.is_empty());
    assert_eq!(app.settings_files.config_saved, app.quality.config);
    assert!(app.settings_due().is_none());
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn resetting_a_shortcut_preserves_external_keybinding_edits() {
    let directory = tempfile::tempdir().unwrap();
    let (_ctx, mut app) = app_in(directory.path(), None);
    let path = directory.path().join("config/keybindings.json");
    app.set_binding(Command::FocusExplorer, Some("Primary+Alt+F9".into()));
    app.set_binding(Command::Find, Some("Primary+Alt+F10".into()));
    app.set_binding(Command::New, Some("Primary+Alt+F11".into()));
    app.flush_settings();

    let mut external = app.quality.config.keybindings.clone();
    external.retain(|binding| binding.command != Command::Find);
    external
        .iter_mut()
        .find(|binding| binding.command == Command::New)
        .unwrap()
        .shortcut = "Primary+Alt+F12".into();
    external.push(quality::Binding {
        command: Command::FocusSidebar.into(),
        shortcut: "Primary+Alt+F8".into(),
        editor_only: false,
    });
    hedit::projects::atomic_json(&path, &external).unwrap();
    external.retain(|binding| binding.command != Command::FocusExplorer);

    app.set_binding(Command::FocusExplorer, None);
    app.flush_settings();
    let saved: Vec<quality::Binding> = hedit::projects::read_json(&path, 1024 * 1024).unwrap();
    assert_eq!(saved, external);
    assert_eq!(app.quality.config.keybindings, external);
    assert_eq!(app.settings_files.config_saved, app.quality.config);
    assert!(app.settings_due().is_none());
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn conflicting_keybinding_edits_stay_pending_and_retry_after_reconciliation() {
    let directory = tempfile::tempdir().unwrap();
    let (_ctx, mut app) = app_in(directory.path(), None);
    let path = directory.path().join("config/keybindings.json");
    app.set_binding(Command::FocusExplorer, Some("Primary+Alt+F9".into()));
    app.flush_settings();
    let original = app.quality.config.keybindings.clone();

    let mut external = original.clone();
    external[0].shortcut = "Primary+Alt+F8".into();
    hedit::projects::atomic_json(&path, &external).unwrap();
    app.set_binding(Command::FocusExplorer, None);
    app.flush_settings();
    let saved: Vec<quality::Binding> = hedit::projects::read_json(&path, 1024 * 1024).unwrap();
    assert_eq!(saved, external);
    assert!(app.quality.config.keybindings.is_empty());
    assert_eq!(app.settings_files.config_saved.keybindings, original);
    assert!(app
        .error
        .as_deref()
        .is_some_and(|error| error.contains("also changed on disk")));
    assert!(app.settings_due().is_some());

    hedit::projects::atomic_json(&path, &original).unwrap();
    app.flush_settings();
    let saved: Vec<quality::Binding> = hedit::projects::read_json(&path, 1024 * 1024).unwrap();
    assert!(saved.is_empty());
    assert!(app.settings_due().is_none());
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn oversized_config_files_are_rejected_before_any_preferences_are_replaced() {
    let directory = tempfile::tempdir().unwrap();
    let (_ctx, mut app) = app_in(directory.path(), None);
    let config = directory.path().join("config");
    let files = ["keybindings.json", "snippets.json", "macros.json"];
    let original: Vec<_> = files
        .iter()
        .map(|name| std::fs::read(config.join(name)).ok())
        .collect();
    let previous = app.quality.config.clone();
    for (index, file) in files.iter().enumerate() {
        let mut candidate = previous.clone();
        candidate.keybindings.push(quality::Binding {
            command: Command::Save.into(),
            shortcut: "Primary+Alt+S".into(),
            editor_only: false,
        });
        match index {
            0 => candidate.keybindings[0].shortcut = "x".repeat(1024 * 1024),
            1 => candidate.snippets[0].body = "\"".repeat(2 * 1024 * 1024),
            _ => candidate.macros.push(macros::Macro {
                name: "large".into(),
                steps: vec![macros::Step::Text("x".repeat(4 * 1024 * 1024))],
            }),
        }
        let error = app
            .save_config(candidate)
            .expect_err("saved config that cannot be reloaded");
        assert!(error.contains(file), "{error}");
        assert_eq!(app.quality.config, previous);
        for (name, bytes) in files.iter().zip(&original) {
            assert_eq!(
                &std::fs::read(config.join(name)).ok(),
                bytes,
                "{name} changed while rejecting {file}"
            );
        }
    }
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn corrupt_config_files_survive_unrelated_edits_and_resume_saving_after_repair() {
    for (index, name) in ["keybindings.json", "snippets.json", "macros.json"]
        .into_iter()
        .enumerate()
    {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let path = config.join(name);
        let broken = b"[{ corrupt configuration worth preserving";
        std::fs::write(&path, broken).unwrap();
        let (_ctx, mut app) = app_in(directory.path(), None);
        assert!(app
            .error
            .as_deref()
            .is_some_and(|error| error.contains(name)));
        let fallback = match index {
            0 => serde_json::to_value(&app.quality.config.keybindings).unwrap(),
            1 => serde_json::to_value(&app.quality.config.snippets).unwrap(),
            _ => serde_json::to_value(&app.quality.config.macros).unwrap(),
        };
        if index == 0 {
            app.quality.config.snippets[0].description = "unrelated snippet edit".into();
        } else {
            app.set_binding(Command::Save, Some("Primary+Alt+S".into()));
        }
        app.flush_settings();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            broken,
            "unrelated edit overwrote {name}"
        );
        assert_eq!(
            app.settings_files.config_saved, app.quality.config,
            "unrelated changes did not save"
        );
        let expected = match index {
            0 => {
                app.set_binding(Command::Save, Some("Primary+Alt+S".into()));
                serde_json::to_value(&app.quality.config.keybindings).unwrap()
            }
            1 => {
                app.quality.config.snippets[0].description = "pending snippet edit".into();
                serde_json::to_value(&app.quality.config.snippets).unwrap()
            }
            _ => {
                app.quality.config.macros.push(macros::Macro {
                    name: "pending macro".into(),
                    steps: vec![macros::Step::Text("text".into())],
                });
                serde_json::to_value(&app.quality.config.macros).unwrap()
            }
        };
        app.flush_settings();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            broken,
            "editing fallback data overwrote {name}"
        );
        assert!(app
            .error
            .as_deref()
            .is_some_and(|error| error.contains("preserved")));
        std::fs::write(&path, serde_json::to_vec(&fallback).unwrap()).unwrap();
        app.flush_settings();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, expected);
        assert!(app.settings_due().is_none());
        settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
    }
}

#[test]
fn a_broken_settings_file_is_reported_and_never_overwritten() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let broken = "{ \"font_size\": 16, oops }";
    std::fs::write(config.join("settings.json"), broken).unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    assert!(app.error.as_deref().unwrap().contains("will not overwrite"));
    app.settings.word_wrap = true;
    app.flush_settings();
    assert_eq!(
        std::fs::read_to_string(config.join("settings.json")).unwrap(),
        broken
    );
    // Fixing the file brings it back into use.
    thread::sleep(Duration::from_millis(20));
    std::fs::write(config.join("settings.json"), "{ \"font_size\": 16 }").unwrap();
    refocus(&ctx, &mut app);
    assert_eq!(app.settings.font_size, 16.0);
    app.settings.word_wrap = true;
    app.flush_settings();
    assert!(std::fs::read_to_string(config.join("settings.json"))
        .unwrap()
        .contains("\"word_wrap\": true"));
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn saving_settings_json_in_hedit_applies_it() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    app.open_settings_file(&ctx);
    finish_app_job(&mut app, &ctx);
    let resolve = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
    assert_eq!(
        app.active()
            .page
            .info
            .path
            .as_deref()
            .map(PathBuf::from)
            .map(resolve),
        app.settings_path().map(resolve)
    );
    let text = app
        .active()
        .page
        .text
        .replace("\"line_numbers\": true", "\"line_numbers\": false");
    let index = app.workspace.active;
    let previous = std::mem::replace(&mut app.workspace.open[index].page.text, text);
    app.workspace.edit(index, &previous).unwrap();
    app.execute(&ctx, Command::Save);
    finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    assert!(!app.settings.line_numbers);
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn recorded_shortcuts_parse_back_to_the_same_keys() {
    for (modifiers, key) in [
        (Modifiers::COMMAND, Key::K),
        (
            Modifiers {
                shift: true,
                ..Modifiers::COMMAND
            },
            Key::F5,
        ),
        (Modifiers::ALT, Key::Comma),
        (Modifiers::NONE, Key::F9),
    ] {
        let text = settings_pages::binding_text(modifiers, key);
        let parsed = quality_windows::shortcut(&text).unwrap().unwrap();
        assert_eq!(parsed.logical_key, key, "{text}");
        assert_eq!(parsed.modifiers.command, modifiers.command, "{text}");
        assert_eq!(parsed.modifiers.shift, modifiers.shift, "{text}");
        assert_eq!(parsed.modifiers.alt, modifiers.alt, "{text}");
    }
}

#[test]
fn key_bindings_are_recorded_by_pressing_keys_and_saved() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    app.open_preferences(PreferencesPage::Keys);
    // Escape while recording cancels the recording, not the Settings window.
    click_key_recorder(&ctx, &mut app, Command::Goto);
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert_eq!(app.key_capture, None);
    assert!(app.preferences_open);
    assert!(!app.overridden(Command::Goto));
    // A shortcut that another command uses moves, and that command is unbound.
    click_key_recorder(&ctx, &mut app, Command::Goto);
    frame(&ctx, &mut app, vec![key(Key::F, Modifiers::COMMAND)]);
    // With no second key, the single key is used once the chord wait ends.
    app.key_capture.as_mut().unwrap().first.as_mut().unwrap().1 =
        Instant::now() - Duration::from_secs(5);
    frame(&ctx, &mut app, vec![]);
    assert!(!app.find_open, "the recorded keys do not run Find");
    assert_eq!(app.shortcut_text(Command::Goto), Command::Find.shortcut());
    assert_eq!(app.shortcut_text(Command::Find), "");
    assert!(app.notice.contains("Find"));
    app.flush_settings();
    drop(app);
    let (ctx, mut app) = app_in(directory.path(), None);
    assert_eq!(app.shortcut_text(Command::Goto), Command::Find.shortcut());
    assert_eq!(app.shortcut_text(Command::Find), "");
    frame(&ctx, &mut app, vec![key(Key::F, Modifiers::COMMAND)]);
    assert!(app.goto_open);
    assert!(!app.find_open);
    // Reset restores the default.
    app.set_binding(Command::Find, None);
    assert_eq!(
        app.shortcut_text(Command::Find),
        "",
        "Goto still claims these keys"
    );
    app.set_binding(Command::Goto, None);
    assert_eq!(app.shortcut_text(Command::Find), Command::Find.shortcut());
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn shortcut_recording_cancels_when_leaving_its_control() {
    for target in ["General", "Search settings by name or key…", "Project"] {
        let directory = tempfile::tempdir().unwrap();
        let (ctx, mut app) = app_in(directory.path(), None);
        app.open_preferences(PreferencesPage::Keys);
        click_key_recorder(&ctx, &mut app, Command::FocusExplorer);
        frame(&ctx, &mut app, vec![key(Key::F9, Modifiers::COMMAND)]);
        assert!(app.key_capture.as_ref().unwrap().first.is_some());

        let output = frame(&ctx, &mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .filter_map(|shape| text_rect(&shape.shape, target))
            .find(|rect| rect.top() > 35.0)
            .unwrap_or_else(|| panic!("missing visible settings control: {target}"))
            .center();
        click_at(&ctx, &mut app, pos, egui::vec2(1280.0, 820.0));
        frame(&ctx, &mut app, vec![key(Key::F8, Modifiers::NONE)]);
        assert!(
            app.key_capture.is_none(),
            "recording survived leaving for {target}"
        );
        assert!(
            app.quality.config.keybindings.is_empty(),
            "{target} changed a binding"
        );
        if target == "Search settings by name or key…" {
            frame(&ctx, &mut app, vec![egui::Event::Text("editor".into())]);
            assert_eq!(app.settings_browser.query, "editor");
        }
        settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
    }
}

#[test]
fn settings_choose_themes_by_name() {
    let directory = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(directory.path(), None);
    let path = app.settings_path().unwrap();
    // Choosing a theme in the app records its name.
    app.choose_theme(&ctx, hedit::theme::builtin("Nord").unwrap());
    app.flush_settings();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("\"color_theme\": \"Nord\""));
    // Naming a theme in the file switches to it.
    thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, r#"{ "color_theme": "Dracula" }"#).unwrap();
    app.reload_settings(&ctx);
    assert_eq!(app.theme.name, "Dracula");
    assert_eq!(
        ctx.global_style().visuals.panel_fill,
        app.theme.panel.color()
    );
    // An unknown name is reported and the current theme stays.
    thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, r#"{ "color_theme": "No Such Theme" }"#).unwrap();
    app.reload_settings(&ctx);
    assert_eq!(app.theme.name, "Dracula");
    assert!(app.error.is_none());
    assert!(app.notice.contains("Unknown theme “No Such Theme”"));
    // Following the system uses the dark and light names.
    thread::sleep(Duration::from_millis(20));
    std::fs::write(
        &path,
        r#"{ "follow_system_appearance": true, "light_color_theme": "GitHub Light", "dark_color_theme": "One Dark" }"#,
    )
    .unwrap();
    app.reload_settings(&ctx);
    assert!(app.appearance.follow_system);
    assert_eq!(app.appearance.light.name, "GitHub Light");
    assert_eq!(app.appearance.dark.name, "One Dark");
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn editor_font_results_trim_names_and_failures_preserve_document_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let (ctx, mut app) = app_in(dir.path(), None);
    let bytes = include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").to_vec();
    app.settings.font_face = " selected font ".into();
    let focus = egui::Id::unique("document-job");
    app.start_test_job(Some(focus));
    app.tx
        .send(Ok(Action::Font("selected font".into(), bytes, 0)))
        .unwrap();
    app.receive(&ctx);
    assert!(
        app.editor_font.is_some(),
        "a trimmed font result must match the selected family"
    );
    app.tx
        .send(Ok(Action::FontFailed(
            "selected font".into(),
            "missing font".into(),
        )))
        .unwrap();
    app.receive(&ctx);
    assert!(app.jobs.is_running());
    assert_eq!(app.test_job_focus(), Some(focus));
    assert!(app.editor_font.is_none());
    assert!(app.notice.contains("missing font"));
    let notice = app.notice.clone();
    app.tx
        .send(Ok(Action::FontFailed(
            "old selection".into(),
            "stale failure".into(),
        )))
        .unwrap();
    app.receive(&ctx);
    assert_eq!(app.notice, notice);
    assert!(app.jobs.is_running());
    app.clear_test_job();
    settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}
