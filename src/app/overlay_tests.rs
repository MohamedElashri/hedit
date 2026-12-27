//! Overlay dismissal, Escape order, and keyboard focus.
use super::tests::{click_at, click_label, finish_app_job, frame, key, text_rect};
use super::*;

const SIZE: egui::Vec2 = egui::vec2(1280.0, 820.0);

fn app_with(text: &str) -> (tempfile::TempDir, egui::Context, HeditApp) {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    workspace.open[0].page.text = text.into();
    workspace.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    (directory, ctx, app)
}

fn escape(ctx: &egui::Context, app: &mut HeditApp) {
    frame(ctx, app, vec![key(Key::Escape, Modifiers::NONE)]);
}

#[test]
fn recovery_settings_restore_focus_to_the_button_that_opened_them() {
    let (_directory, ctx, mut app) = app_with("notes");
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Recovery");
    assert!(app.preferences_open);
    assert_eq!(app.preferences_page, PreferencesPage::Recovery);
    let opener = ctx
        .interaction_snapshot(|snapshot| snapshot.clicked)
        .expect("pointer activated the recovery button");
    frame(&ctx, &mut app, vec![]);
    assert!(!ctx.memory(|memory| memory.has_focus(opener)));
    escape(&ctx, &mut app);
    assert!(!app.preferences_open);
    assert!(ctx.memory(|memory| memory.has_focus(opener)));
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.preferences_open);
}

#[test]
fn nested_notifications_restore_settings_then_find_without_editing_the_document() {
    let (_directory, ctx, mut app) = app_with("notes");
    app.execute(&ctx, Command::Find);
    frame(&ctx, &mut app, vec![]);
    assert!(app.find_input_focused(&ctx));
    app.execute(&ctx, Command::Settings);
    frame(&ctx, &mut app, vec![]);
    let settings = egui::Id::unique("settings-search");
    assert!(ctx.memory(|m| m.has_focus(settings)));

    for toggle in [false, true] {
        app.execute(&ctx, Command::Notifications);
        frame(&ctx, &mut app, vec![]);
        assert!(app.notifications.open);
        assert!(!ctx.memory(|m| m.has_focus(settings)));
        if toggle {
            app.execute(&ctx, Command::Notifications);
            frame(&ctx, &mut app, vec![]);
        } else {
            escape(&ctx, &mut app);
        }
        assert!(!app.notifications.open);
        assert!(app.preferences_open && app.find_open);
        assert!(ctx.memory(|m| m.has_focus(settings)));
    }
    frame(&ctx, &mut app, vec![egui::Event::Text("font".into())]);
    assert_eq!(app.settings_browser.query, "font");
    assert!(app.query.is_empty());
    escape(&ctx, &mut app);
    assert!(!app.preferences_open);
    assert!(app.find_input_focused(&ctx));
    frame(&ctx, &mut app, vec![egui::Event::Text("note".into())]);
    assert_eq!(app.query, "note");
    assert_eq!(app.active().page.text, "notes");
}

#[test]
fn replacing_settings_with_the_palette_preserves_the_replace_field_opener() {
    let (_directory, ctx, mut app) = app_with("notes");
    app.execute(&ctx, Command::Replace);
    frame(&ctx, &mut app, vec![]);
    let replace = egui::Id::unique(chrome::REPLACE_INPUT);
    ctx.memory_mut(|m| m.request_focus(replace));
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::Settings);
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::Palette);
    frame(&ctx, &mut app, vec![]);
    assert!(app.palette && !app.preferences_open);
    escape(&ctx, &mut app);
    assert!(ctx.memory(|m| m.has_focus(replace)));
    frame(&ctx, &mut app, vec![egui::Event::Text("new".into())]);
    assert_eq!(app.replacement, "new");
    assert_eq!(app.active().page.text, "notes");
}

#[test]
fn quick_pickers_close_when_clicking_elsewhere_but_survive_the_opening_click() {
    let (_directory, ctx, mut app) = app_with("notes");
    let away = egui::pos2(900.0, 600.0);
    // Opening from the menu: the click that runs the command must not close it.
    click_label(&ctx, &mut app, "Tools");
    click_label(&ctx, &mut app, "Command palette…");
    frame(&ctx, &mut app, vec![]);
    assert!(app.palette);
    click_at(&ctx, &mut app, away, SIZE);
    assert!(!app.palette);
    // The theme switcher restores the previous theme when dismissed this way.
    let original = app.theme.clone();
    app.execute(&ctx, Command::Appearance);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
    assert_ne!(app.theme, original);
    click_at(&ctx, &mut app, away, SIZE);
    assert!(!app.palette);
    assert_eq!(app.theme, original);
    for command in [Command::Goto, Command::Bookmarks, Command::Shelf] {
        app.execute(&ctx, command);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        click_at(&ctx, &mut app, away, SIZE);
        assert!(
            !app.goto_open && !app.bookmarks_open && !app.shelf_open,
            "{command:?}"
        );
    }
    assert_eq!(app.active().page.text, "notes");
}

#[test]
fn opening_a_window_closes_the_previous_one() {
    let (_directory, ctx, mut app) = app_with("");
    app.execute(&ctx, Command::Settings);
    assert!(app.preferences_open);
    app.execute(&ctx, Command::Palette);
    assert!(app.palette && !app.preferences_open);
    app.execute(&ctx, Command::Goto);
    assert!(app.goto_open && !app.palette);
    // The Find bar is a panel and stays beside windows.
    app.execute(&ctx, Command::Find);
    app.execute(&ctx, Command::Symbols);
    assert!(app.find_open && app.quality.symbols_open);
}

#[test]
fn escape_closes_only_the_topmost_window_then_extra_cursors() {
    let (_directory, ctx, mut app) = app_with("one two one");
    app.execute(&ctx, Command::Find);
    app.execute(&ctx, Command::Goto);
    frame(&ctx, &mut app, vec![]);
    escape(&ctx, &mut app);
    assert!(!app.goto_open);
    assert!(app.find_open, "one Escape closes one window");
    escape(&ctx, &mut app);
    assert!(!app.find_open);
    app.set_selections(vec![
        hedit::advanced::Selection::caret(0),
        hedit::advanced::Selection::caret(8),
    ]);
    app.execute(&ctx, Command::Goto);
    frame(&ctx, &mut app, vec![]);
    escape(&ctx, &mut app);
    assert!(!app.goto_open);
    assert_eq!(app.selections().len(), 2, "closing a window keeps cursors");
    app.error = Some("Something failed".into());
    escape(&ctx, &mut app);
    assert_eq!(app.error, None);
    assert_eq!(app.selections().len(), 2);
    escape(&ctx, &mut app);
    assert_eq!(app.selections().len(), 1);
}

#[test]
fn escape_closes_windows_while_a_background_job_runs() {
    let (_directory, ctx, mut app) = app_with("");
    app.execute(&ctx, Command::Palette);
    app.start_test_job(None);
    escape(&ctx, &mut app);
    assert!(!app.palette);
    app.clear_test_job();
}

#[test]
fn enter_in_the_find_bar_steps_through_matches_without_editing() {
    let text = "alpha beta alpha beta alpha";
    let (_directory, ctx, mut app) = app_with(text);
    frame(&ctx, &mut app, vec![key(Key::F, Modifiers::COMMAND)]);
    frame(&ctx, &mut app, vec![egui::Event::Text("beta".into())]);
    // Typing already selects the first match, as in Sublime.
    assert_eq!(app.active().view.anchor.min(app.active().view.head), 6);
    let mut found = vec![];
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        finish_app_job(&mut app, &ctx);
        frame(&ctx, &mut app, vec![]);
        assert!(app.find_input_focused(&ctx), "focus stays in Find");
        found.push(app.active().view.anchor.min(app.active().view.head));
    }
    assert_eq!(app.active().page.text, text);
    assert_eq!(found, vec![17, 6, 17]);
    // Shift+Enter goes back.
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::SHIFT)]);
    finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.active().page.text, text);
    assert_eq!(app.active().view.anchor.min(app.active().view.head), 6);
}

#[test]
fn palette_find_command_focuses_the_find_field() {
    let (_directory, ctx, mut app) = app_with("text");
    app.execute(&ctx, Command::Palette);
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("Find…".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    assert!(app.find_input_focused(&ctx));
    frame(&ctx, &mut app, vec![egui::Event::Text("x".into())]);
    assert_eq!(app.query, "x");
    assert_eq!(app.active().page.text, "text");
}

#[test]
fn enter_types_a_newline_beside_a_non_modal_window() {
    let (_directory, ctx, mut app) = app_with("ab");
    app.focus_editor = true;
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::FindFiles);
    frame(&ctx, &mut app, vec![]);
    // The window focuses its own field; move back to the editor as a click would.
    app.focus_editor = true;
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(
        !app.jobs.is_running(),
        "Enter outside the window does not start a search"
    );
    assert_eq!(app.active().page.text.matches('\n').count(), 1);
}

#[test]
fn routine_search_outcomes_are_notices_not_errors() {
    let (_directory, ctx, mut app) = app_with("nothing here");
    app.query = "absent".into();
    app.find(&ctx);
    let started = Instant::now();
    while app.jobs.is_running() || app.opens.pending() {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.error, None);
    assert_eq!(app.notice, "No matches found.");
}

fn open_binary(ctx: &egui::Context, app: &mut HeditApp, path: &std::path::Path) {
    // Let startup recovery settle before opening a file with a timed alert.
    let started = Instant::now();
    while app.checkpoint_pending || app.generation != app.persisted {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "startup checkpoint did not settle: {:?}",
            app.error
        );
        if !app.checkpoint_pending {
            app.checkpoint(ctx);
        }
        app.receive(ctx);
        thread::sleep(Duration::from_millis(5));
    }

    std::fs::write(path, [0, 1, 2, 3]).unwrap();
    app.open(ctx, Some(path.to_owned()));
    let started = Instant::now();
    while app.jobs.is_running() || app.opens.pending() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "binary open did not finish"
        );
        app.receive(ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.as_deref().unwrap().contains("binary file"));
}

#[test]
fn binary_file_error_expires_and_wakes_an_idle_window() {
    let (directory, ctx, mut app) = app_with("keep my notes");
    let id = app.active().view.id;
    open_binary(&ctx, &mut app, &directory.path().join("image.bin"));
    let (message, shown) = app.transient_error.clone().unwrap();
    let output = frame(&ctx, &mut app, vec![]);
    assert!(output
        .shapes
        .iter()
        .any(|s| text_rect(&s.shape, "Editor error").is_some()));
    let wake = app
        .next_wake(&ctx)
        .expect("repaint when the banner expires");
    assert!(wake > Duration::ZERO && wake <= FILE_ERROR_TIME);
    app.expire_error(shown + FILE_ERROR_TIME - Duration::from_millis(1));
    assert_eq!(app.error.as_ref(), Some(&message));
    app.expire_error(shown + FILE_ERROR_TIME);
    assert!(app.error.is_none());
    assert!(app.transient_error.is_none());
    let output = frame(&ctx, &mut app, vec![]);
    assert!(!output
        .shapes
        .iter()
        .any(|s| text_rect(&s.shape, "Editor error").is_some()));
    assert_eq!(app.next_wake(&ctx), None, "no polling after expiry");
    assert_eq!(app.active().view.id, id);
    assert_eq!(app.active().page.text, "keep my notes");
}

#[test]
fn binary_error_timeout_does_not_dismiss_newer_save_or_recovery_errors() {
    for error in [
        "Could not save notes.txt: permission denied.",
        "RECOVERY CHECKPOINT FAILED\nDisk full.",
    ] {
        let (directory, ctx, mut app) = app_with("keep my notes");
        open_binary(&ctx, &mut app, &directory.path().join("image.bin"));
        let shown = app.transient_error.as_ref().unwrap().1;
        app.error = Some(error.into());
        app.expire_error(shown + FILE_ERROR_TIME);
        assert_eq!(app.error.as_deref(), Some(error));
        assert!(app.transient_error.is_none());
    }
}

#[test]
fn another_binary_error_gets_a_fresh_timeout_and_can_still_be_dismissed() {
    let (directory, ctx, mut app) = app_with("notes");
    let path = directory.path().join("image.bin");
    open_binary(&ctx, &mut app, &path);
    app.transient_error.as_mut().unwrap().1 = Instant::now() - Duration::from_secs(4);
    let old_deadline = app.transient_error.as_ref().unwrap().1 + FILE_ERROR_TIME;
    open_binary(&ctx, &mut app, &path);
    app.expire_error(old_deadline);
    assert!(app.error.is_some(), "the new message gets all five seconds");
    escape(&ctx, &mut app);
    assert!(app.error.is_none());
    assert!(app.transient_error.is_none());
    assert_eq!(app.active().page.text, "notes");
}

#[test]
fn an_idle_window_schedules_no_redraws() {
    let (_directory, ctx, mut app) = app_with("");
    // Let the startup checkpoint finish.
    let started = Instant::now();
    while app.generation != app.persisted || app.checkpoint_pending {
        assert!(started.elapsed() < Duration::from_secs(15));
        app.checkpoint(&ctx);
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.next_wake(&ctx), None, "idle: wait for input");
    app.generation = app.generation.wrapping_add(1);
    assert!(app.next_wake(&ctx).unwrap() <= Duration::from_secs(2));
    app.generation = app.persisted;
    app.start_test_job(None);
    assert_eq!(app.next_wake(&ctx), Some(Duration::from_millis(50)));
    app.clear_test_job();
    app.workspace.open[0].follow = true;
    assert!(app.next_wake(&ctx).unwrap() <= Duration::from_secs(1));
}

#[test]
fn a_request_from_another_hedit_process_wakes_the_window() {
    let (directory, ctx, _app) = app_with("");
    let requests = directory.path().join("requests");
    std::fs::create_dir_all(&requests).unwrap();
    for _ in 0..3 {
        let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |_| {});
    }
    assert!(!ctx.has_requested_repaint());
    std::fs::write(requests.join("1.request"), "{}").unwrap();
    let started = Instant::now();
    while !ctx.has_requested_repaint() {
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "watcher did not wake the window"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_hidden_window_opens_requests_without_a_ui_pass() {
    let (directory, ctx, mut app) = app_with("");
    let file = directory.path().join("opened-while-hidden.txt");
    std::fs::write(&file, "ready").unwrap();
    let requests = directory.path().join("requests");
    std::fs::create_dir_all(&requests).unwrap();
    let request = hedit::ipc::Request {
        files: vec![hedit::ipc::WirePath::new(&file)],
        stdin: None,
        new_buffer: false,
        wait: None,
        activation: Default::default(),
    };
    std::fs::write(
        requests.join("1.request"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();

    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(true);
    let started = Instant::now();
    while app.active().page.text != "ready" {
        let _ = ctx.run_logic(&input, |ctx| app.poll_window(ctx));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            app.error
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.active().view.name, "opened-while-hidden.txt");
}

#[test]
fn dialogs_offer_cancel_and_confirm_with_enter() {
    let (_directory, ctx, mut app) = app_with("one\ntwo\nthree\n");
    app.execute(&ctx, Command::Goto);
    frame(&ctx, &mut app, vec![]);
    click_label(&ctx, &mut app, "Cancel");
    assert!(!app.goto_open);

    app.execute(&ctx, Command::Goto);
    frame(&ctx, &mut app, vec![]);
    // Enter does nothing until the field holds a line number.
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.goto_open);
    frame(&ctx, &mut app, vec![egui::Event::Text("3".into())]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_app_job(&mut app, &ctx);
    assert!(!app.goto_open);
    assert_eq!(app.active().view.head, 8);
}

#[test]
fn panels_and_banners_have_one_visible_working_close_button_each() {
    let (_directory, ctx, mut app) = app_with("notes");
    app.error = Some("Something failed.".into());
    app.find_open = true;
    app.show_build_output();
    frame(&ctx, &mut app, vec![]);

    let close = |app: &mut HeditApp, panel| {
        let output = frame(&ctx, app, vec![]);
        let bounds = egui::containers::panel::PanelState::load(
            &ctx,
            ctx.viewport_id().root_ui_id().with(panel),
        )
        .unwrap()
        .outer_rect;
        let mut buttons = output.shapes.iter().filter_map(|shape| {
            let egui::Shape::Mesh(mesh) = &shape.shape else {
                return None;
            };
            let rect = mesh.calc_bounds();
            (hedit::icons::Icon::Close.matches_texture(&ctx, mesh.texture_id)
                && bounds.contains_rect(rect)
                && shape.clip_rect.contains_rect(rect))
            .then_some(rect.center())
        });
        let button = buttons
            .next()
            .unwrap_or_else(|| panic!("missing close button in {panel}"));
        assert!(
            buttons.next().is_none(),
            "multiple close buttons in {panel}"
        );
        click_at(&ctx, app, button, SIZE);
    };
    close(&mut app, "editor-alert");
    assert!(app.error.is_none());
    assert!(app.active_panel().is_some() && app.find_open);
    close(&mut app, "workbench-panel");
    assert!(app.active_panel().is_none() && app.find_open);
    close(&mut app, "find-panel");
    assert!(!app.find_open);
    frame(&ctx, &mut app, vec![egui::Event::Text("!".into())]);
    assert_eq!(app.active().page.text, "!notes");
}

#[test]
fn escape_closes_the_picker_before_cancelling_a_pending_file_open() {
    let (_directory, ctx, mut app) = app_with("keep editing");
    let (tx, rx) = mpsc::channel();
    let (started_tx, started_rx) = mpsc::channel();
    app.read_open(&ctx, "slow file".into(), move || {
        started_tx.send(()).unwrap();
        rx.recv().unwrap();
        Ok(Action::Nothing)
    });
    // Exercise cancellation of a running read, independently of thread scheduling.
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    app.palette = true;
    escape(&ctx, &mut app);
    assert!(!app.palette);
    assert!(app.opens.pending());
    escape(&ctx, &mut app);
    assert!(!app.opens.pending());
    tx.send(()).unwrap();
    assert_eq!(app.active().page.text, "keep editing");
}
