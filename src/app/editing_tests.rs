//! Sublime-style typing aids: bracket pairing, indentation detection, syntax.
use super::tests::{finish_app_job, frame, key};
use super::*;

fn app_with(text: &str) -> (tempfile::TempDir, egui::Context, HeditApp) {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    workspace.open[0].page.text = text.into();
    workspace.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.focus_editor = true;
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    (directory, ctx, app)
}

fn type_text(ctx: &egui::Context, app: &mut HeditApp, text: &str) {
    for c in text.chars() {
        frame(ctx, app, vec![egui::Event::Text(c.into())]);
    }
}

#[test]
fn automatic_indent_cleanup_clamps_a_selection_to_the_cleared_line() {
    let (_directory, ctx, mut app) = app_with("    use\nend\n");
    app.settings.trim_automatic_white_space = true;
    app.settings.smart_indent = true;
    app.set_selections(vec![hedit::advanced::Selection::caret(7)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.active().page.text, "    use\n    \nend\n");

    app.set_selections(vec![hedit::advanced::Selection { anchor: 9, head: 1 }]);
    app.trim_auto_indent();
    assert_eq!(app.active().page.text, "    use\n\nend\n");
    assert_eq!((app.active().view.anchor, app.active().view.head), (8, 1));
}

#[test]
fn typing_pairs_brackets_and_backspace_removes_both() {
    let (_directory, ctx, mut app) = app_with("");
    app.set_syntax(Some(syntax::Language::Python));
    type_text(&ctx, &mut app, "f(\"x");
    assert_eq!(app.active().page.text, "f(\"x\")");
    type_text(&ctx, &mut app, "\")");
    assert_eq!(
        app.active().page.text,
        "f(\"x\")",
        "closers are stepped over"
    );
    assert_eq!(app.active().view.head, 6);
    type_text(&ctx, &mut app, "[");
    assert_eq!(app.active().page.text, "f(\"x\")[]");
    frame(&ctx, &mut app, vec![key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(app.active().page.text, "f(\"x\")");
    // Turning the setting off types characters as they are.
    app.settings.auto_match_enabled = false;
    type_text(&ctx, &mut app, "(");
    assert_eq!(app.active().page.text, "f(\"x\")(");
}

#[test]
fn matching_brackets_do_not_draw_a_second_caret() {
    for pair in ["[]", "()"] {
        let (_directory, ctx, mut app) = app_with(pair);
        app.settings.caret_blink = false;
        app.set_selections(vec![hedit::advanced::Selection::caret(2)]);
        let output = frame(&ctx, &mut app, vec![]);
        let caret = app.caret_screen.unwrap();
        let accent = app.theme.accent.color();

        assert!(
            !output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect)
                if rect.stroke.color == accent && rect.stroke.width > 0.0
                    && caret.y_range().contains(rect.rect.center().y)
                    && rect.rect.right() <= caret.center().x + 1.0)
            }),
            "{pair} has a vertical bracket outline near the caret"
        );
        let lines: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::LineSegment {
                    points: [a, b],
                    stroke,
                } if stroke.color == accent && caret.y_range().contains((a.y + b.y) / 2.0) => {
                    Some([*a, *b])
                }
                _ => None,
            })
            .collect();
        let vertical: Vec<_> = lines.iter().filter(|[a, b]| a.x == b.x).collect();
        assert_eq!(vertical.len(), 1, "{pair} must have one caret");
        assert!((vertical[0][0].x - caret.center().x).abs() < 1.0);
        assert_eq!(
            lines
                .iter()
                .filter(|[a, b]| a.y == b.y && b.x <= caret.center().x + 1.0)
                .count(),
            2,
            "both brackets in {pair} should remain highlighted"
        );
    }
}

#[test]
fn opening_a_file_uses_its_own_indentation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tabs.c");
    std::fs::write(&path, "int main() {\n\treturn 0;\n}\n").unwrap();
    let spaces = directory.path().join("two.py");
    std::fs::write(&spaces, "def f():\n  if x:\n    pass\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings.format.translate_tabs_to_spaces = Some(true);
    app.settings.format.tab_size = Some(4);
    app.open(&ctx, Some(path));
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.indent.as_deref(), Some("tabs"));
    app.open(&ctx, Some(spaces));
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.indent.as_deref(), Some("spaces"));
    assert_eq!(app.active().view.tab_size, Some(2));
    // Without detection, the settings apply.
    app.settings.detect_indentation = false;
    app.apply_format_preferences();
    assert_eq!(app.active().view.tab_size, Some(4));
    // New files use the settings.
    app.settings.detect_indentation = true;
    app.settings.format.tab_size = Some(3);
    app.execute(&ctx, Command::New);
    assert_eq!(app.active().view.tab_size, Some(3));
    assert_eq!(app.active().view.indent.as_deref(), Some("spaces"));
}

#[test]
fn set_syntax_from_the_palette_applies_its_formatting() {
    let (_directory, ctx, mut app) = app_with("x");
    app.settings.syntax_specific.insert(
        "makefile".into(),
        hedit::settings::FormatSettings {
            translate_tabs_to_spaces: Some(false),
            ..Default::default()
        },
    );
    app.execute(&ctx, Command::Palette);
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("set syntax: makefile".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    assert_eq!(app.active().language(), syntax::Language::Makefile);
    assert_eq!(app.active().view.indent.as_deref(), Some("tabs"));
}

#[test]
fn display_settings_change_cursor_and_line_spacing() {
    let text = (1..=40).map(|n| format!("line {n}\n")).collect::<String>();
    let (_directory, ctx, mut app) = app_with(&text);
    app.settings.caret_width = 3.0;
    app.settings.caret_blink = false;
    frame(&ctx, &mut app, vec![]);
    let cursor = ctx.global_style().visuals.text_cursor;
    assert_eq!(cursor.stroke.width, 3.0);
    assert!(!cursor.blink);
    // Line spacing makes each laid-out row taller.
    frame(&ctx, &mut app, vec![]);
    let tight = app.editor_layout.row_height().unwrap();
    app.settings.line_padding = 6.0;
    frame(&ctx, &mut app, vec![]);
    let loose = app.editor_layout.row_height().unwrap();
    assert!(loose >= tight + 5.0, "{tight} → {loose}");
}

#[test]
fn tab_keeps_focus_in_a_long_file() {
    let text = (1..=200).map(|n| format!("line {n}\n")).collect::<String>();
    let (_directory, ctx, mut app) = app_with(&text);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    assert!(
        app.active().page.text.starts_with("        line 1"),
        "{:?}",
        &app.active().page.text[..20]
    );
}

#[test]
fn quit_and_zoom_shortcuts_follow_the_platform() {
    let (_directory, ctx, mut app) = app_with("text");
    let zoom = ctx.zoom_factor();
    frame(&ctx, &mut app, vec![key(Key::Plus, Modifiers::COMMAND)]);
    frame(&ctx, &mut app, vec![key(Key::Equals, Modifiers::COMMAND)]);
    assert_eq!(app.settings.font_size, 16.0);
    assert_eq!(ctx.zoom_factor(), zoom, "the interface does not zoom");
    frame(&ctx, &mut app, vec![key(Key::Num0, Modifiers::COMMAND)]);
    assert_eq!(app.settings.font_size, 14.0);
    assert_eq!(ctx.zoom_factor(), zoom);
    assert_eq!(
        Command::Quit.shortcut(),
        if cfg!(target_os = "macos") {
            "Cmd+Q"
        } else {
            "Ctrl+Q"
        }
    );
    assert_eq!(
        Command::Replace.shortcut(),
        if cfg!(target_os = "macos") {
            "Cmd+Option+F"
        } else {
            "Ctrl+H"
        }
    );
    frame(&ctx, &mut app, vec![key(Key::Q, Modifiers::COMMAND)]);
    assert!(
        app.closing,
        "Ctrl/Cmd+Q quits through the recovery checkpoint"
    );
}

#[test]
fn selection_shortcuts_follow_sublime() {
    let (_directory, ctx, mut app) = app_with("call(one, two)\nnext line\n");
    let shift = Modifiers {
        shift: true,
        ..Modifiers::COMMAND
    };
    let ranges = |app: &HeditApp| -> Vec<(usize, usize)> {
        app.selections()
            .iter()
            .map(|s| (s.start(), s.end()))
            .collect()
    };
    app.set_selections(vec![hedit::advanced::Selection::caret(6)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Space, shift)]);
    assert_eq!(
        ranges(&app),
        [(5, 8)],
        "Ctrl+Shift+Space expands to the word"
    );
    assert!(app.auto.popup.is_none(), "not Complete word");
    frame(&ctx, &mut app, vec![key(Key::M, shift)]);
    assert_eq!(
        ranges(&app),
        [(5, 13)],
        "Ctrl+Shift+M selects inside brackets"
    );
    // Ctrl+U steps back through selection changes.
    frame(&ctx, &mut app, vec![key(Key::U, Modifiers::COMMAND)]);
    assert_eq!(ranges(&app), [(5, 8)]);
    frame(&ctx, &mut app, vec![key(Key::U, Modifiers::COMMAND)]);
    assert_eq!(ranges(&app), [(6, 6)]);
    frame(&ctx, &mut app, vec![key(Key::U, shift)]);
    assert_eq!(ranges(&app), [(5, 8)], "Ctrl+Shift+U steps forward");
    // Ctrl+M jumps between brackets.
    app.set_selections(vec![hedit::advanced::Selection::caret(5)]);
    // Control+M on macOS, where Cmd+M minimizes the window.
    let jump = if cfg!(target_os = "macos") {
        Modifiers::CTRL
    } else {
        Modifiers::COMMAND
    };
    frame(&ctx, &mut app, vec![key(Key::M, jump)]);
    assert_eq!(ranges(&app), [(13, 13)]);
    // Ctrl+Shift+L splits a selection into one cursor per line.
    app.set_selections(vec![hedit::advanced::Selection {
        anchor: 0,
        head: 19,
    }]);
    frame(&ctx, &mut app, vec![key(Key::L, shift)]);
    assert_eq!(ranges(&app), [(0, 14), (15, 19)]);
    // Alt+F3 selects every occurrence.
    app.set_selections(vec![hedit::advanced::Selection {
        anchor: 15,
        head: 19,
    }]);
    frame(&ctx, &mut app, vec![key(Key::F3, Modifiers::ALT)]);
    assert_eq!(ranges(&app), [(15, 19)]);
    app.set_selections(vec![hedit::advanced::Selection {
        anchor: 10,
        head: 11,
    }]);
    frame(&ctx, &mut app, vec![key(Key::F3, Modifiers::ALT)]);
    assert_eq!(ranges(&app), [(10, 11), (18, 19)]);
    assert_eq!(app.active().page.text, "call(one, two)\nnext line\n");
}

#[test]
fn two_key_shortcuts_run_commands_and_can_be_recorded() {
    let (_directory, ctx, mut app) = app_with("abc def\nsecond\n");
    // Press and release, as a keyboard does; a held key repeats instead.
    let ctrl = |key| {
        let press = super::tests::key(key, Modifiers::COMMAND);
        let egui::Event::Key { key, modifiers, .. } = press.clone() else {
            unreachable!()
        };
        vec![
            press,
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            },
        ]
    };
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 3 }]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, ctrl(Key::K));
    assert!(app.chord.is_some());
    assert!(app.notice.contains("Waiting for the second key"));
    // Re-pressing Ctrl between strokes emits a separate modifier event.
    frame(&ctx, &mut app, vec![key(Key::ControlLeft, Modifiers::CTRL)]);
    assert!(app.chord.is_some());
    frame(&ctx, &mut app, ctrl(Key::U));
    assert_eq!(app.active().page.text, "ABC def\nsecond\n");
    assert!(app.chord.is_none());
    finish_app_job(&mut app, &ctx);
    // Escape cancels, and an unknown second key is reported, not typed.
    frame(&ctx, &mut app, ctrl(Key::K));
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.chord.is_none());
    assert_eq!(app.notice, "Shortcut cancelled.");
    frame(&ctx, &mut app, ctrl(Key::K));
    frame(&ctx, &mut app, ctrl(Key::X));
    assert!(app.notice.contains("not followed by that key"));
    assert_eq!(app.active().page.text, "ABC def\nsecond\n");
    // Ctrl+Shift+K is not mistaken for the start of a chord.
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![key(
            Key::K,
            Modifiers {
                shift: true,
                ..Modifiers::COMMAND
            },
        )],
    );
    assert!(app.chord.is_none());
    assert_eq!(app.active().page.text, "second\n");
    let release = egui::Event::Key {
        key: Key::K,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(&ctx, &mut app, vec![release]);
    // Recording: a second key soon after the first makes a chord.
    app.open_preferences(PreferencesPage::Keys);
    super::settings_tests::click_key_recorder(&ctx, &mut app, Command::Goto);
    frame(
        &ctx,
        &mut app,
        vec![key(Key::ControlRight, Modifiers::CTRL)],
    );
    assert!(app.key_capture.as_ref().unwrap().first.is_none());
    frame(&ctx, &mut app, ctrl(Key::K));
    frame(&ctx, &mut app, ctrl(Key::G));
    assert_eq!(app.key_capture, None);
    let primary = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    assert_eq!(
        app.shortcut_text(Command::Goto),
        format!("{primary}+K, {primary}+G")
    );
    app.preferences_open = false;
    frame(&ctx, &mut app, ctrl(Key::K));
    frame(&ctx, &mut app, ctrl(Key::G));
    assert!(app.goto_open, "the recorded chord runs Go to line");
}

#[test]
fn ctrl_b_saves_builds_and_f4_visits_errors() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("tool.py");
    std::fs::write(&file, "line one\nline two\nline three\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings.build_systems = vec![hedit::build::BuildSystem {
        name: "Check".into(),
        shell_cmd: if cfg!(windows) {
            r#"type "$file_name" >nul& echo $file_name:2:4: warning: two& echo $file_name:3:1: error: three& exit 2"#
        } else {
            r#"cat "$file_name" > /dev/null; echo "$file_name:2:4: warning: two"; echo "$file_name:3:1: error: three"; exit 2"#
        }.into(),
        file_regex: r"^(..[^:\n]*):(\d+):(\d+): (.*)$".into(),
        selector: vec!["python".into()],
        ..Default::default()
    }];
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    // An unsaved change is saved before building.
    let index = app.workspace.active;
    let previous = std::mem::replace(
        &mut app.workspace.open[index].page.text,
        "line one\nline two!\nline three\n".into(),
    );
    app.workspace.edit(index, &previous).unwrap();
    app.execute(&ctx, Command::Build);
    finish_app_job(&mut app, &ctx);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "line one\nline two!\nline three\n"
    );
    super::tests::approve_local_run(&ctx, &mut app, "Run build");
    app.execute(&ctx, Command::LanguageProblems);
    let started = Instant::now();
    while app.build.running() {
        assert!(started.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(10));
        app.poll_build(&ctx);
    }
    assert_eq!(
        app.active_panel(),
        Some(workbench_panel::Panel::Problems),
        "Build completion keeps the selected panel"
    );
    assert!(
        app.build.output.contains("tool.py:2:4: warning: two"),
        "{:?} {:?} {:?} pending",
        app.build.output,
        app.build.status,
        app.error
    );
    assert!(app.build.output.ends_with("with exit code 2]"));
    assert_eq!(app.build.locations.len(), 2);
    assert_eq!(
        app.build.locations[0].file,
        std::fs::canonicalize(directory.path().join("tool.py")).unwrap()
    );
    // F4 goes to each location in turn.
    frame(&ctx, &mut app, vec![key(Key::F4, Modifiers::NONE)]);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.build.current, Some(0));
    assert_eq!(app.notice, "warning: two");
    let b = app.active();
    let line = b
        .page
        .text
        .chars()
        .take(b.view.head)
        .filter(|&c| c == '\n')
        .count()
        + 1;
    assert_eq!(line, 2);
    frame(&ctx, &mut app, vec![key(Key::F4, Modifiers::SHIFT)]);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.build.current, Some(1));
    // Escape hides the panel.
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert_ne!(app.active_panel(), Some(workbench_panel::Panel::Output));
}

#[test]
fn layouts_have_up_to_four_groups_and_ctrl_n_focuses_one() {
    let (_directory, ctx, mut app) = app_with("first file");
    let both = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::NONE
    };
    for (key_number, mode, groups) in [
        (Key::Num3, 3, 3),
        (Key::Num4, 4, 4),
        (Key::Num5, 6, 4),
        (Key::Num9, 5, 3),
        (Key::Num8, 2, 2),
        (Key::Num1, 0, 1),
    ] {
        if cfg!(target_os = "macos") {
            break; // macOS uses Cmd+Option+N, checked by the command labels.
        }
        frame(&ctx, &mut app, vec![key(key_number, both)]);
        assert_eq!(app.panes.mode, mode, "{key_number:?}");
        assert_eq!(app.panes.groups(), groups);
    }
    // Three columns, each group showing its own file.
    app.execute(&ctx, Command::Columns3);
    app.execute(&ctx, Command::New);
    frame(&ctx, &mut app, vec![]);
    let second = app.active().page.info.id;
    // Ctrl+N focuses a group; Control+N on macOS, where Cmd+N is New file.
    let focus = if cfg!(target_os = "macos") {
        Modifiers::CTRL
    } else {
        Modifiers::COMMAND
    };
    frame(&ctx, &mut app, vec![key(Key::Num3, focus)]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.panes.focused, 2);
    frame(&ctx, &mut app, vec![key(Key::Num2, focus)]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.panes.focused, 1);
    let _ = second;
    // A layout saved by the two-group version still loads.
    let mut old: panes::Panes =
        serde_json::from_str(r#"{"mode":2,"focused":1,"views":[{},{}]}"#).unwrap();
    old.normalize();
    assert_eq!((old.mode, old.focused, old.groups()), (2, 1, 2));
    let mut bad: panes::Panes = serde_json::from_str(r#"{"mode":40,"focused":9}"#).unwrap();
    bad.normalize();
    assert_eq!((bad.mode, bad.focused), (0, 0));
}

#[test]
fn hedit_w_waits_until_the_files_are_closed() {
    assert!(
        hedit::cli::Options::parse(["-w".into(), "a.txt".into()])
            .unwrap()
            .wait
    );
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("COMMIT_EDITMSG");
    std::fs::write(&file, "message\n").unwrap();
    let closed = directory.path().join("closed");
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![file.clone()]);
    app.wait_for(
        &[PathBuf::from(format!("{}:1", file.display()))],
        closed.clone(),
    );
    finish_app_job(&mut app, &ctx);
    app.track_waits();
    assert!(!closed.exists(), "still open");
    app.execute(&ctx, Command::Close);
    app.track_waits();
    assert!(closed.exists(), "released once the file is closed");
    // A request from another `hedit -w` waits the same way.
    let other = directory.path().join("other.txt");
    std::fs::write(&other, "x").unwrap();
    let session = directory.path().join("session");
    let launch =
        hedit_core::private_io::temp_directory(&session, hedit::ipc::LAUNCH_PREFIX).unwrap();
    let released = launch.path().join(hedit::ipc::WAIT_MARKER);
    let options = hedit::cli::Options::parse(["-w".into(), other.into_os_string()]).unwrap();
    let wait = released.clone();
    let sender = thread::spawn(move || {
        hedit::ipc::forward(&session, &options, None, Some(&wait), &Default::default())
    });
    let started = Instant::now();
    while !sender.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            app.error
        );
        frame(&ctx, &mut app, vec![]);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        sender.join().unwrap().unwrap(),
        "running editor must acknowledge the request"
    );
    assert_eq!(app.active().page.text, "x");
    app.track_waits();
    assert!(!released.exists());
    // Closing the window releases every wait.
    app.release_waits();
    assert!(released.exists());
}

#[test]
fn closing_an_empty_extra_window_keeps_its_directory_and_skips_auto_restore() {
    let data = tempfile::tempdir().unwrap();
    let main = data.path().join("session");
    for (text, name, kept) in [
        ("", None, false),
        ("draft", None, true),
        ("", Some("Named note"), true),
    ] {
        let session = hedit::windows::new_session(&main);
        let (mut workspace, _) = Workspace::restore(session.clone()).unwrap();
        let unrelated = session.join("notes.txt");
        std::fs::write(&unrelated, "keep this file").unwrap();
        workspace.open[0].page.text = text.into();
        workspace.edit(0, "").unwrap();
        if let Some(name) = name {
            workspace.name_scratchpad(0, name).unwrap();
        }
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        eframe::App::on_exit(&mut app, None);
        drop(app);
        assert_eq!(
            std::fs::read_to_string(unrelated).unwrap(),
            "keep this file"
        );
        assert_eq!(
            hedit::windows::to_restore(&main).contains(&session),
            kept,
            "{text:?} {name:?}"
        );
        if !kept {
            hedit::windows::forget_empty_close(&session).unwrap();
            assert!(hedit::windows::to_restore(&main).contains(&session));
        }
    }
    // The main window's session is never removed.
    let (workspace, _) = Workspace::restore(main.clone()).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    eframe::App::on_exit(&mut app, None);
    drop(app);
    assert!(main.exists());
}

#[test]
fn add_cursor_below_keeps_its_column_and_types_on_every_line() {
    let (_directory, ctx, mut app) = app_with("abcdef\nab\nabcdef\n");
    app.set_selections(vec![hedit::advanced::Selection::caret(4)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let add = if cfg!(target_os = "macos") {
        Modifiers::CTRL | Modifiers::SHIFT
    } else {
        Modifiers::ALT | Modifiers::SHIFT
    };
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, add)]);
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, add)]);
    type_text(&ctx, &mut app, "|");
    assert_eq!(app.active().page.text, "abcd|ef\nab|\nabcd|ef\n");
    // Above, from a single cursor, the new cursor becomes the one in view.
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    app.execute(&ctx, Command::AddCursorAbove);
    assert_eq!(app.selections().len(), 2);
    assert!(app.active().view.head < app.active().view.selections[0].head);
}

#[test]
fn repeated_arrow_shortcuts_keep_the_editor_focused() {
    let (_directory, ctx, mut app) = app_with("one\ntwo\nthree\nfour\n");
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::COMMAND
    };
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![key(Key::ArrowDown, shift)]);
    }
    assert_eq!(app.active().page.text, "two\nthree\nfour\none\n");
}

#[test]
fn text_command_shortcuts_edit_the_file_as_one_undo_step() {
    let (_directory, ctx, mut app) = app_with("int a = 1;\nab\n");
    app.set_syntax(Some(syntax::Language::C));
    app.set_selections(vec![hedit::advanced::Selection { anchor: 4, head: 9 }]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    if cfg!(target_os = "macos") {
        app.execute(&ctx, Command::ToggleBlockComment);
    } else {
        // Ctrl+Shift+/ arrives as ?, and must not toggle the line comment.
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::Questionmark,
                Modifiers::COMMAND | Modifiers::SHIFT,
            )],
        );
    }
    assert_eq!(app.active().page.text, "int /*a = 1*/;\nab\n");
    app.execute(&ctx, Command::Undo);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "int a = 1;\nab\n");
    // Ctrl+T swaps the letters around the cursor.
    app.set_selections(vec![hedit::advanced::Selection::caret(12)]);
    frame(&ctx, &mut app, vec![]);
    let transpose = if cfg!(target_os = "macos") {
        Modifiers::CTRL
    } else {
        Modifiers::COMMAND
    };
    frame(&ctx, &mut app, vec![key(Key::T, transpose)]);
    assert_eq!(app.active().page.text, "int a = 1;\nba\n");
    // Ctrl+K, Ctrl+K deletes to the end of the line.
    app.set_selections(vec![hedit::advanced::Selection::caret(3)]);
    frame(&ctx, &mut app, vec![]);
    let release = egui::Event::Key {
        key: Key::K,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    frame(
        &ctx,
        &mut app,
        vec![key(Key::K, Modifiers::COMMAND), release.clone()],
    );
    frame(
        &ctx,
        &mut app,
        vec![key(Key::K, Modifiers::COMMAND), release],
    );
    assert_eq!(app.active().page.text, "int\nba\n");
    // Alt+Q wraps without typing q.
    app.settings.wrap_width = 2;
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    frame(&ctx, &mut app, vec![]);
    if cfg!(target_os = "macos") {
        app.execute(&ctx, Command::WrapLines);
    } else {
        frame(
            &ctx,
            &mut app,
            vec![key(Key::Q, Modifiers::ALT), egui::Event::Text("q".into())],
        );
    }
    assert_eq!(app.active().page.text, "int\nba\n");
    assert!(app.command_enabled(Command::Reindent));
    app.set_syntax(Some(syntax::Language::Python));
    assert!(!app.command_enabled(Command::Reindent));
}

#[test]
fn paste_history_lists_copies_and_pastes_at_every_cursor() {
    let (_directory, ctx, mut app) = app_with("alpha beta\n\n");
    assert!(!app.command_enabled(Command::PasteHistory));
    for range in [(0, 5), (6, 10), (0, 5)] {
        app.set_selections(vec![hedit::advanced::Selection {
            anchor: range.0,
            head: range.1,
        }]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![egui::Event::Copy]);
    }
    assert_eq!(
        app.paste_history,
        ["alpha", "beta"],
        "newest first, no repeats"
    );
    app.set_selections(vec![
        hedit::advanced::Selection::caret(11),
        hedit::advanced::Selection::caret(12),
    ]);
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::PasteHistory);
    assert!(app.palette && app.pick_list.is_some());
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text("bet".into())]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(!app.palette);
    assert_eq!(app.active().page.text, "alpha beta\nbeta\nbeta");
    assert_eq!(app.paste_history[0], "beta", "the pasted entry is newest");
    // The next palette is the ordinary one again.
    app.execute(&ctx, Command::Palette);
    frame(&ctx, &mut app, vec![]);
    assert!(app.pick_list.is_none());
}

#[test]
fn tab_moves_through_snippet_fields_and_mirrors_follow_typing() {
    let (_directory, ctx, mut app) = app_with("    fori");
    app.set_syntax(Some(syntax::Language::C));
    app.workspace.open[0].view.indent = Some("spaces".into());
    app.quality.config.snippets = vec![hedit::intelligence::Snippet {
        trigger: "fori".into(),
        description: "for loop".into(),
        body: "for (${1:i} = 0; $1 < ${2:n}; $1++) {\n\t$0\n}".into(),
        language: None,
    }];
    app.set_selections(vec![hedit::advanced::Selection::caret(8)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    assert_eq!(
        app.active().page.text,
        "    for (i = 0; i < n; i++) {\n        \n    }"
    );
    assert_eq!(app.selections().len(), 3, "field 1 and its mirrors");
    type_text(&ctx, &mut app, "k");
    assert_eq!(
        app.active().page.text,
        "    for (k = 0; k < n; k++) {\n        \n    }"
    );
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    type_text(&ctx, &mut app, "len");
    assert_eq!(
        app.active().page.text,
        "    for (k = 0; k < len; k++) {\n        \n    }"
    );
    // Shift+Tab goes back to the first field.
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::SHIFT)]);
    assert_eq!(app.selections().len(), 3);
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    // The last Tab ends at $0, and the next one indents as usual.
    assert_eq!(app.selections(), [hedit::advanced::Selection::caret(40)]);
    assert!(app.snippet.is_none());
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    assert_eq!(
        app.active().page.text,
        "    for (k = 0; k < len; k++) {\n            \n    }"
    );
}

#[test]
fn escape_or_moving_away_ends_snippet_fields() {
    let (_directory, ctx, mut app) = app_with("");
    app.insert_snippet(
        hedit::intelligence::Snippet {
            trigger: String::new(),
            description: String::new(),
            body: "${1:a}, ${2:b}".into(),
            language: None,
        },
        0,
    );
    frame(&ctx, &mut app, vec![]);
    assert!(app.snippet.is_some());
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.snippet.is_none());
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    assert_eq!(
        app.active().page.text,
        "    a, b",
        "Tab indents again after Escape"
    );
    app.insert_snippet(
        hedit::intelligence::Snippet {
            trigger: String::new(),
            description: String::new(),
            body: "${1:x}${2:y}".into(),
            language: None,
        },
        0,
    );
    frame(&ctx, &mut app, vec![]);
    assert!(app.snippet.is_some());
    app.set_selections(vec![hedit::advanced::Selection::caret(2)]);
    frame(&ctx, &mut app, vec![]);
    assert!(app.snippet.is_none(), "the cursor left the field");
}

#[test]
fn escape_keeps_typing_in_the_editor() {
    let (_directory, ctx, mut app) = app_with("");
    type_text(&ctx, &mut app, "a");
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    type_text(&ctx, &mut app, "b");
    assert_eq!(app.active().page.text, "ab");
}

/// Run frames until the background word index is ready.
fn wait_for_index(ctx: &egui::Context, app: &mut HeditApp) {
    let started = Instant::now();
    app.prepare_completion_index(ctx);
    frame(ctx, app, vec![]);
    while app.auto.building.is_some() {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
        frame(ctx, app, vec![]);
    }
}

#[test]
fn completions_appear_while_typing_and_tab_accepts() {
    let (_directory, ctx, mut app) = app_with("render_frame frame_count\n");
    app.settings.auto_complete_delay = 0;
    app.set_selections(vec![hedit::advanced::Selection::caret(25)]);
    wait_for_index(&ctx, &mut app);
    type_text(&ctx, &mut app, "fr");
    frame(&ctx, &mut app, vec![]);
    let popup = app
        .auto
        .popup
        .as_ref()
        .expect("the list opens after two letters");
    assert!(matches!(&popup.choices[0], auto_complete::Choice::Word(w) if w == "frame_count"));
    // Typing narrows the list; Tab accepts the first entry.
    type_text(&ctx, &mut app, "c");
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
    assert_eq!(
        app.active().page.text,
        "render_frame frame_count\nframe_count"
    );
    assert!(app.auto.popup.is_none());
    // A space closes the list without accepting anything.
    type_text(&ctx, &mut app, " ren");
    frame(&ctx, &mut app, vec![]);
    assert!(app.auto.popup.is_some());
    type_text(&ctx, &mut app, " ");
    frame(&ctx, &mut app, vec![]);
    assert!(app.auto.popup.is_none());
    assert_eq!(
        app.active().page.text,
        "render_frame frame_count\nframe_count ren "
    );
}

#[test]
fn completion_keys_follow_the_settings() {
    let (_directory, ctx, mut app) = app_with("alpha alpine\n");
    app.settings.auto_complete_delay = 0;
    app.set_selections(vec![hedit::advanced::Selection::caret(13)]);
    wait_for_index(&ctx, &mut app);
    // With commit on Tab, Enter starts a new line and closes the list.
    app.settings.auto_complete_commit_on_tab = true;
    type_text(&ctx, &mut app, "al");
    frame(&ctx, &mut app, vec![]);
    assert!(app.auto.popup.is_some());
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.auto.popup.is_none());
    assert_eq!(app.active().page.text, "alpha alpine\nal\n");
    // Escape closes the list, keeping the typed text.
    type_text(&ctx, &mut app, "alp");
    frame(&ctx, &mut app, vec![]);
    assert!(app.auto.popup.is_some());
    frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(app.auto.popup.is_none());
    assert_eq!(app.active().page.text, "alpha alpine\nal\nalp");
    // Turned off, typing shows nothing.
    app.settings.auto_complete = false;
    type_text(&ctx, &mut app, "h");
    frame(&ctx, &mut app, vec![]);
    assert!(app.auto.popup.is_none());
}

#[test]
#[ignore = "manual headless CPU timing for typing with completions in a large file"]
fn profile_completion_typing() {
    // About 1 MB with many distinct words.
    let source: String = (0..40_000)
        .map(|i| format!("let value_{i} = compute_{}(item);\n", i % 997))
        .collect();
    let (_directory, ctx, mut app) = app_with(&source);
    app.settings.auto_complete_delay = 0;
    let end = source.chars().count();
    app.set_selections(vec![hedit::advanced::Selection::caret(end)]);
    wait_for_index(&ctx, &mut app);
    for (label, auto) in [("off", false), ("on", true)] {
        app.settings.auto_complete = auto;
        if auto {
            wait_for_index(&ctx, &mut app);
        }
        let start = Instant::now();
        for c in "value_12".chars() {
            frame(&ctx, &mut app, vec![egui::Event::Text(c.into())]);
        }
        eprintln!(
            "Typing with completions {label} in {} bytes: {:.2} ms/frame ({} words indexed)",
            source.len(),
            start.elapsed().as_secs_f64() * 1000.0 / 8.0,
            app.auto.words_len()
        );
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        type_text(&ctx, &mut app, "\n");
    }
}

#[test]
fn nothing_is_indexed_until_a_word_is_typed() {
    let (_directory, ctx, mut app) = app_with("some words here\n");
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    assert!(app.auto.building.is_none() && app.auto.words_len() == 0);
    type_text(&ctx, &mut app, "s");
    frame(&ctx, &mut app, vec![]);
    assert!(app.auto.wanted);
}

#[test]
fn f12_jumps_to_a_definition_and_shift_f12_lists_references() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("lib.c"),
        hedit::text_encoding::encode("int helper(int x) {\n    return x;\n}\n", "UTF-16LE", true)
            .unwrap(),
    )
    .unwrap();
    std::fs::write(root.join("blob.bin"), b"helper\0helper").unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    workspace.open[0].page.text = "int main() {\n    return helper(1) + helper(2);\n}\n".into();
    workspace.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    app.set_selections(vec![hedit::advanced::Selection::caret(26)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::F12, Modifiers::NONE)]);
    finish_app_job(&mut app, &ctx);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Key {
            key: Key::F12,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.name, "lib.c", "the only definition opens");
    assert_eq!(app.active().view.head, 4, "jump to the UTF-16 definition");
    // Back returns to the call.
    app.execute(&ctx, Command::NavBack);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.head, 26);
    // Let the reopened editor take focus before delivering the next shortcut.
    frame(&ctx, &mut app, vec![]);
    assert!(ctx.memory(|memory| memory.has_focus(app.editor_id())));
    frame(&ctx, &mut app, vec![key(Key::F12, Modifiers::SHIFT)]);
    finish_app_job(&mut app, &ctx);
    let list = app.pick_list.as_ref().expect("references are listed");
    assert!(list.title.contains("(2)"), "{}", list.title);
    // The cursor on nothing gives a notice instead.
    app.palette = false;
    frame(&ctx, &mut app, vec![]);
    app.set_selections(vec![hedit::advanced::Selection::caret(12)]);
    app.execute(&ctx, Command::GotoDefinition);
    assert!(app.notice.contains("cursor on a name"), "{}", app.notice);
}

#[test]
fn resting_on_a_name_lists_its_definitions_from_open_files() {
    let (_directory, ctx, mut app) = app_with("fn total() {}\nlet x = total();\n");
    // `total` in the call, on line 2.
    app.hover_target = Some((app.active().view.id, (22, 27), egui::pos2(100.0, 100.0)));
    frame(&ctx, &mut app, vec![]);
    let hover = app.hover.as_ref().expect("a definition is listed");
    assert_eq!(hover.found_lines(), [1]);
    // Moving the pointer away closes it; the definition itself lists nothing.
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(egui::pos2(600.0, 600.0))],
    );
    assert!(app.hover.is_none());
    app.hover_target = Some((app.active().view.id, (3, 8), egui::pos2(100.0, 100.0)));
    frame(&ctx, &mut app, vec![]);
    assert!(app.hover.is_none());
    app.settings.show_definitions = false;
    app.hover_target = Some((app.active().view.id, (22, 27), egui::pos2(100.0, 100.0)));
    frame(&ctx, &mut app, vec![]);
    assert!(app.hover.is_none());
}

#[test]
fn workspace_undo_restores_open_and_disk_folder_replacements_together() {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(directory.path())
        .unwrap()
        .join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("open.txt"), "old on disk\n").unwrap();
    std::fs::write(root.join("closed.txt"), "old closed\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    app.open(&ctx, Some(root.join("open.txt")));
    finish_app_job(&mut app, &ctx);
    // Unsaved text in the open file is what gets searched and replaced.
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    type_text(&ctx, &mut app, "old ");
    assert!(app.active().page.info.dirty);
    app.execute(&ctx, Command::FindFiles);
    app.quality.folder_query = "old".into();
    app.quality.folder_replacement = "new".into();
    app.quality.folder_replace = true;
    app.folder_search(&ctx, true);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.quality.results.hits.len(), 3);
    assert_eq!(app.quality.results.plans.len(), 2);
    frame(&ctx, &mut app, vec![]);
    app.apply_folder_replacements(&ctx);
    finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    let open = app
        .workspace
        .open
        .iter()
        .find(|b| b.view.name == "open.txt")
        .unwrap();
    assert_eq!(open.page.text, "new new on disk\n");
    assert!(open.page.info.dirty, "open files stay unsaved");
    assert_eq!(
        std::fs::read_to_string(root.join("open.txt")).unwrap(),
        "old on disk\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("closed.txt")).unwrap(),
        "new closed\n"
    );
    assert!(app.notice.contains("1 open files"), "{}", app.notice);
    app.review_workspace_undo(&ctx);
    finish_app_job(&mut app, &ctx);
    assert!(app.quality.undo_review.is_some());
    assert_eq!(app.active().page.text, "new new on disk\n");
    app.undo_workspace_edit(&ctx);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "old old on disk\n");
    assert!(app.active().page.info.dirty);
    assert_eq!(
        std::fs::read_to_string(root.join("closed.txt")).unwrap(),
        "old closed\n"
    );
    assert!(!app.can_undo_workspace_edit());
}

#[test]
fn f4_goes_through_folder_matches_after_a_search() {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(directory.path())
        .unwrap()
        .join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "x\nneedle\n").unwrap();
    std::fs::write(root.join("b.txt"), "needle\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    app.quality.folder_query = "needle".into();
    app.folder_search(&ctx, false);
    finish_app_job(&mut app, &ctx);
    assert!(app.command_enabled(Command::NextResult));
    app.execute(&ctx, Command::NextResult);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.name, "a.txt");
    assert_eq!(app.active().view.head, 2, "line 2, column 1");
    app.execute(&ctx, Command::NextResult);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.name, "b.txt");
    app.execute(&ctx, Command::PreviousResult);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().view.name, "a.txt");
}

/// The editor text's rectangle on screen, from last frame.
fn editor_rect(ctx: &egui::Context, app: &HeditApp) -> egui::Rect {
    let id = egui::Id::unique(("editor", app.active().page.info.id, app.active().page.start));
    ctx.read_response(id).expect("editor drawn").rect
}

#[test]
fn fold_arrows_in_the_gutter_fold_and_unfold_blocks() {
    let (_directory, ctx, mut app) = app_with("fn a() {\n    one();\n    two();\n}\nfn b() {}\n");
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    frame(&ctx, &mut app, vec![]);
    let rect = editor_rect(&ctx, &app);
    let row = app.settings.font_size * 1.3;
    let arrow = egui::pos2(rect.left() - 6.0, rect.top() + row / 2.0);
    // Arrows appear while the pointer is over the gutter.
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(arrow)]);
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(arrow)]);
    let click = |pressed| egui::Event::PointerButton {
        pos: arrow,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(&ctx, &mut app, vec![click(true)]);
    frame(&ctx, &mut app, vec![click(false)]);
    assert_eq!(
        app.active().view.folds.len(),
        1,
        "the block under line 1 folds"
    );
    frame(&ctx, &mut app, vec![click(true)]);
    frame(&ctx, &mut app, vec![click(false)]);
    assert!(
        app.active().view.folds.is_empty(),
        "the folded arrow unfolds it"
    );
}

#[test]
fn editor_menu_and_tab_menu_commands() {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(directory.path())
        .unwrap()
        .join("project");
    std::fs::create_dir_all(root.join("src/deep")).unwrap();
    let file = root.join("src/deep/main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    assert!(
        !app.command_enabled(Command::CopyPath),
        "unsaved files have no path"
    );
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    app.open(&ctx, Some(file.clone()));
    finish_app_job(&mut app, &ctx);
    app.settings.show_sidebar = false;
    app.execute(&ctx, Command::RevealInSidebar);
    assert!(app.settings.show_sidebar && app.settings.show_folders);
    let src = root.join("src").to_string_lossy().into_owned();
    let deep = root.join("src/deep").to_string_lossy().into_owned();
    assert!(app.project.expanded.contains(&src) && app.project.expanded.contains(&deep));
    let output = {
        app.execute(&ctx, Command::CopyPath);
        frame(&ctx, &mut app, vec![])
    };
    let _ = output;
    assert_eq!(
        app.paste_history.first().map(String::as_str),
        Some(file.to_str().unwrap())
    );
    // Right-clicking moves the cursor to the click and opens the menu.
    frame(&ctx, &mut app, vec![]);
    let rect = editor_rect(&ctx, &app);
    let at = egui::pos2(rect.left() + 40.0, rect.top() + 6.0);
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
    frame(&ctx, &mut app, vec![press(true)]);
    frame(&ctx, &mut app, vec![press(false)]);
    assert!(app.active().view.head > 0, "the cursor moved to the click");
    let output = frame(&ctx, &mut app, vec![]);
    let texts: Vec<String> = output
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t == "Go to definition"),
        "the menu is open"
    );
}

#[test]
fn hovering_a_git_marker_shows_its_change() {
    let (_directory, ctx, mut app) = app_with("one\ntwo\n");
    let id = app.active().view.id;
    app.quality.git_lines.insert(id, [1].into_iter().collect());
    app.quality
        .git_cache
        .insert(id, "@@ -1 +1 @@\n-uno\n+one\n".into());
    let output = frame(&ctx, &mut app, vec![]);
    let at = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.fill == app.theme.warning.color() && rect.rect.width() == 5.0 =>
            {
                Some(rect.rect.center())
            }
            _ => None,
        })
        .expect("Git change marker is visible");
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
    let mut seen = false;
    for _ in 0..60 {
        let output = frame(&ctx, &mut app, vec![]);
        seen |= output
            .shapes
            .iter()
            .any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text().contains("+one")));
    }
    assert!(seen, "the hunk shows on hover");
}

/// Run frames until spelling results for the active file are in.
fn wait_for_spelling(ctx: &egui::Context, app: &mut HeditApp) {
    let started = Instant::now();
    loop {
        frame(ctx, app, vec![]);
        let view = app.active().view.id;
        let revision = app.active().page.info.revision;
        if app.spell.pending.is_none() && app.spell_checked(view) == Some(revision) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "spelling timed out"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn f6_checks_spelling_and_the_menu_fixes_words() {
    let (_directory, ctx, mut app) = app_with("A smal tset of wrods.\n");
    assert!(app.misspellings(app.active().view.id).is_none());
    frame(&ctx, &mut app, vec![key(Key::F6, Modifiers::NONE)]);
    assert!(app.settings.spell_check);
    wait_for_spelling(&ctx, &mut app);
    let view = app.active().view.id;
    assert_eq!(
        app.misspellings(view).unwrap().as_slice(),
        &[2..6, 7..11, 15..20]
    );
    // Ctrl+F6 selects the next misspelled word.
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    frame(&ctx, &mut app, vec![key(Key::F6, Modifiers::COMMAND)]);
    assert_eq!(
        app.selections(),
        [hedit::advanced::Selection { anchor: 2, head: 6 }]
    );
    // A suggestion replaces the word; ranges after it follow along.
    app.word_menu_at(view, 3);
    let menu = app.spell.menu.as_ref().unwrap();
    assert_eq!(menu.word, "smal");
    assert!(menu.suggestions.iter().any(|w| w == "small"));
    app.spell_action(spell_check::SpellAction::Replace("small".into()));
    assert_eq!(app.active().page.text, "A small tset of wrods.\n");
    assert_eq!(app.misspellings(view).unwrap().as_slice(), &[8..12, 16..21]);
    // Adding a word to the dictionary saves it and checks again.
    app.word_menu_at(view, 9);
    app.spell_action(spell_check::SpellAction::Add);
    assert_eq!(app.settings.added_words, ["tset"]);
    wait_for_spelling(&ctx, &mut app);
    assert_eq!(app.misspellings(view).unwrap().to_vec(), vec![16..21; 1]);
    // Turned off, nothing is underlined.
    app.execute(&ctx, Command::ToggleSpellCheck);
    frame(&ctx, &mut app, vec![]);
    assert!(app.misspellings(view).is_none());
}

#[test]
fn resting_the_pointer_on_a_call_finds_its_definition() {
    let (_directory, ctx, mut app) = app_with("fn total() {}\ntotal();\n");
    frame(&ctx, &mut app, vec![]);
    let rect = editor_rect(&ctx, &app);
    // The middle of `total` on line 2.
    let row = app.settings.font_size * 1.3;
    let at = egui::pos2(rect.left() + 20.0, rect.top() + row * 1.5);
    let run = |app: &mut HeditApp, time: f64, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            time: Some(time),
            focused: true,
            events,
            ..Default::default()
        };
        let _ = crate::app::tests::run_pass(&ctx, input, |ctx| {
            app.shortcuts(ctx);
            ctx.root_ui(|root| app.chrome(root));
            ctx.root_ui(|root| app.search_panel(root));
            ctx.root_ui(|root| app.workbench_panel(root));
            ctx.root_ui(|root| app.editor(root));
            app.quality_windows(ctx);
        });
    };
    run(&mut app, 10.0, vec![egui::Event::PointerMoved(at)]);
    run(&mut app, 11.0, vec![]);
    run(&mut app, 11.1, vec![]);
    let hover = app.hover.as_ref().expect("the definition is listed");
    assert_eq!(hover.found_lines(), [1]);
}

#[test]
fn typing_in_find_does_not_open_editor_completions() {
    let (_directory, ctx, mut app) = app_with("alpha alpine al");
    app.settings.auto_complete_delay = 0;
    app.set_selections(vec![hedit::advanced::Selection::caret(15)]);
    wait_for_index(&ctx, &mut app);
    app.execute(&ctx, Command::Find);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text("p".into())]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.query, "p");
    assert!(app.auto.popup.is_none());
}

#[test]
fn undo_replacements_leaves_files_edited_since_alone() {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(directory.path())
        .unwrap()
        .join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "old\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
    app.quality.folder_query = "old".into();
    app.quality.folder_replacement = "new".into();
    app.folder_search(&ctx, true);
    finish_app_job(&mut app, &ctx);
    app.apply_folder_replacements(&ctx);
    finish_app_job(&mut app, &ctx);
    // Open the replaced file and edit it without saving.
    app.open(&ctx, Some(root.join("a.txt")));
    finish_app_job(&mut app, &ctx);
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    type_text(&ctx, &mut app, "x");
    app.review_workspace_undo(&ctx);
    finish_app_job(&mut app, &ctx);
    app.undo_workspace_edit(&ctx);
    while app.jobs.is_running() || app.opens.pending() {
        app.receive(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.error.as_ref().unwrap().contains("unsaved changes"));
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "new\n"
    );
    assert_eq!(app.active().page.text, "xnew\n");
}

#[test]
fn full_screen_and_distraction_free_turn_on_and_off_separately() {
    let (_directory, ctx, mut app) = app_with("text");
    app.execute(&ctx, Command::DistractionFree);
    assert!(
        app.distraction_free && !app.fullscreen,
        "it leaves full screen alone"
    );
    app.execute(&ctx, Command::Fullscreen);
    assert!(app.distraction_free && app.fullscreen);
    app.execute(&ctx, Command::DistractionFree);
    assert!(
        !app.distraction_free && app.fullscreen,
        "full screen stays on"
    );
    app.execute(&ctx, Command::Fullscreen);
    assert!(!app.distraction_free && !app.fullscreen);
}

#[test]
fn the_palette_matches_letters_in_order_best_first() {
    let (_directory, ctx, mut app) = app_with("text");
    app.set_syntax(Some(syntax::Language::Python));
    app.execute(&ctx, Command::Palette);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text("tglc".into())]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.active().page.text, "# text");
}

#[test]
fn find_shortcuts_select_matches_and_reuse_the_selection() {
    let (_directory, ctx, mut app) = app_with("λ cat, cat;\ncat\n");
    // Ctrl+E takes the word at the cursor as the Find text.
    app.set_selections(vec![hedit::advanced::Selection::caret(3)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::E, Modifiers::COMMAND)]);
    assert_eq!(app.query, "cat");
    // Alt+Enter puts a cursor on every match, in characters.
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::ALT)]);
    let ranges: Vec<(usize, usize)> = app
        .selections()
        .iter()
        .map(|s| (s.start(), s.end()))
        .collect();
    assert_eq!(ranges, [(2, 5), (7, 10), (12, 15)]);
    assert_eq!(
        app.active().page.text,
        "λ cat, cat;\ncat\n",
        "nothing typed"
    );
    // Ctrl+Shift+E fills Replace.
    app.set_selections(vec![hedit::advanced::Selection { anchor: 5, head: 6 }]);
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![key(Key::E, Modifiers::COMMAND | Modifiers::SHIFT)],
    );
    assert_eq!(app.replacement, ",");
    // Ctrl+F3 selects the word, then its next copies, wrapping around.
    app.set_selections(vec![hedit::advanced::Selection::caret(8)]);
    frame(&ctx, &mut app, vec![]);
    let next = |app: &mut HeditApp, ctx: &egui::Context| {
        frame(ctx, app, vec![key(Key::F3, Modifiers::COMMAND)]);
        app.selections()[0]
    };
    assert_eq!(
        next(&mut app, &ctx),
        hedit::advanced::Selection {
            anchor: 7,
            head: 10
        }
    );
    assert_eq!(
        next(&mut app, &ctx),
        hedit::advanced::Selection {
            anchor: 12,
            head: 15
        }
    );
    assert_eq!(
        next(&mut app, &ctx),
        hedit::advanced::Selection { anchor: 2, head: 5 }
    );
    frame(
        &ctx,
        &mut app,
        vec![key(Key::F3, Modifiers::COMMAND | Modifiers::SHIFT)],
    );
    assert_eq!(
        app.selections()[0],
        hedit::advanced::Selection {
            anchor: 12,
            head: 15
        }
    );
}

#[test]
fn change_markers_navigate_and_revert_against_the_saved_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    std::fs::write(&path, "one\ntwo\nthree\nfour\nfive\n").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings.mini_diff = "saved".into();
    app.open(&ctx, Some(path.clone()));
    finish_app_job(&mut app, &ctx);
    // Change line 2 and delete line 4.
    let index = app.workspace.active;
    let old = app.workspace.open[index].page.text.clone();
    app.workspace.open[index].page.text = "one\nTWO\nthree\nfive\n".into();
    app.workspace.edit(index, &old).unwrap();
    // Wait for the markers.
    let started = Instant::now();
    while app
        .quality
        .git_lines
        .get(&app.active().view.id)
        .is_none_or(|l| l.is_empty())
    {
        assert!(started.elapsed() < Duration::from_secs(5));
        app.quality.git_at = None;
        frame(&ctx, &mut app, vec![]);
        app.poll_git(&ctx);
        thread::sleep(Duration::from_millis(10));
        app.receive(&ctx);
    }
    let line = |app: &HeditApp| {
        let b = app.active();
        b.page
            .text
            .chars()
            .take(b.view.head)
            .filter(|c| *c == '\n')
            .count()
            + 1
    };
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    app.execute(&ctx, Command::NextChange);
    assert_eq!(line(&app), 2);
    app.execute(&ctx, Command::NextChange);
    assert_eq!(line(&app), 4, "where line four was deleted");
    app.execute(&ctx, Command::NextChange);
    assert_eq!(line(&app), 2, "wraps around");
    app.execute(&ctx, Command::RevertChange);
    assert_eq!(app.active().page.text, "one\ntwo\nthree\nfive\n");
    app.execute(&ctx, Command::Undo);
    finish_app_job(&mut app, &ctx);
    assert_eq!(
        app.active().page.text,
        "one\nTWO\nthree\nfive\n",
        "reverting is undoable"
    );
    // The two-key shortcut reaches the next change.
    let release = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![key(Key::K, Modifiers::COMMAND), release(Key::K)],
    );
    frame(
        &ctx,
        &mut app,
        vec![key(Key::Period, Modifiers::COMMAND), release(Key::Period)],
    );
    assert_eq!(line(&app), 2);
}

#[test]
fn macros_record_typing_and_keys_then_play_and_save() {
    let directory = tempfile::tempdir().unwrap();
    super::settings_store::TEST_CONFIG_DIR
        .with(|dir| *dir.borrow_mut() = Some(directory.path().join("config")));
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.choose_terminal(false);
    app.focus_editor = true;
    let index = app.workspace.active;
    app.workspace.open[index].page.text = "one\ntwo\n".into();
    app.workspace.edit(index, "").unwrap();
    app.set_selections(vec![hedit::advanced::Selection::caret(3)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let (record, play) = macros::macro_keys();
    // Record: type “;”, go to the start of the line, type “- ”, go down.
    frame(&ctx, &mut app, vec![key(Key::Q, record)]);
    assert!(app.macros.recording.is_some());
    type_text(&ctx, &mut app, ";");
    frame(&ctx, &mut app, vec![key(Key::Home, Modifiers::NONE)]);
    type_text(&ctx, &mut app, "- ");
    frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![key(Key::End, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![key(Key::Q, record)]);
    assert!(app.macros.recording.is_none());
    assert_eq!(app.active().page.text, "- one;\ntwo\n");
    // Play it on the next line.
    frame(&ctx, &mut app, vec![key(Key::Q, play)]);
    for _ in 0..10 {
        frame(&ctx, &mut app, vec![]);
    }
    assert_eq!(app.active().page.text, "- one;\n- two;\n");
    // Save it, then run it by name.
    app.execute(&ctx, Command::SaveMacro);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text("bullet".into())]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.quality.config.macros[0].name, "bullet");
    app.flush_settings();
    let saved = std::fs::read_to_string(directory.path().join("config/macros.json")).unwrap();
    assert!(
        saved.contains("\"bullet\"") && saved.contains("Home"),
        "{saved}"
    );
    type_text(&ctx, &mut app, "three");
    app.execute(&ctx, Command::RunMacro);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    for _ in 0..10 {
        frame(&ctx, &mut app, vec![]);
    }
    assert_eq!(app.active().page.text, "- one;\n- two;\n- three;");
    super::settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
}

#[test]
fn copy_and_cut_without_a_selection_take_whole_lines() {
    let (_directory, ctx, mut app) = app_with("one\ntwo\nthree");
    app.set_selections(vec![hedit::advanced::Selection::caret(5)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Copy]);
    assert_eq!(app.paste_history[0], "two\n");
    // Pasting the line puts it above the cursor's line, cursor kept in place.
    app.set_selections(vec![hedit::advanced::Selection::caret(9)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Paste("two\n".into())]);
    assert_eq!(app.active().page.text, "one\ntwo\ntwo\nthree");
    assert_eq!(app.active().view.head, 13);
    // Cut takes the line away; the last line gains a line break when copied.
    frame(&ctx, &mut app, vec![egui::Event::Cut]);
    assert_eq!(app.active().page.text, "one\ntwo\ntwo\n");
    assert_eq!(app.paste_history[0], "three\n");
    // With the setting off, nothing is copied.
    app.settings.copy_with_empty_selection = false;
    app.set_selections(vec![hedit::advanced::Selection::caret(1)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Cut]);
    assert_eq!(app.active().page.text, "one\ntwo\ntwo\n");
}

#[test]
fn paste_and_indent_fits_lines_to_the_cursor_line() {
    assert_eq!(
        clipboard_lines::reindent_paste("if x {\n        y();\n\n    }\n", "    ", false, 4),
        "if x {\n        y();\n\n    }\n"
    );
    assert_eq!(
        clipboard_lines::reindent_paste("a\n\t\tb\n\t\t\tc", "  ", false, 4),
        "a\n  b\n      c"
    );
    // Whole lines keep their nesting relative to the first.
    assert_eq!(
        clipboard_lines::reindent_paste("    if x:\n        y\n", "  ", true, 4),
        "  if x:\n      y\n"
    );
    assert_eq!(
        clipboard_lines::reindent_paste("\tparent\n        child\n", "    ", true, 4),
        "    parent\n        child\n"
    );
    assert_eq!(
        clipboard_lines::reindent_paste("  parent\n\tchild\n", "  ", true, 8),
        "  parent\n        child\n"
    );
    let (_directory, ctx, mut app) = app_with("fn f() {\n    \n}\n");
    app.set_selections(vec![hedit::advanced::Selection::caret(13)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::PasteIndent);
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Paste("if a {\n  b();\n}".into())],
    );
    assert_eq!(
        app.active().page.text,
        "fn f() {\n    if a {\n      b();\n    }\n}\n"
    );
}

#[test]
fn bookmarks_can_all_be_selected_or_cleared() {
    let (_directory, ctx, mut app) = app_with("one\nλtwo\nthree\n");
    for at in [0, 4, 9] {
        app.set_selections(vec![hedit::advanced::Selection::caret(at)]);
        app.execute(&ctx, Command::Bookmark);
    }
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::F2, Modifiers::ALT)]);
    let carets: Vec<usize> = app.selections().iter().map(|s| s.head).collect();
    assert_eq!(carets, [0, 4, 9]);
    frame(
        &ctx,
        &mut app,
        vec![key(Key::F2, Modifiers::COMMAND | Modifiers::SHIFT)],
    );
    assert!(app.active().view.bookmarks.is_empty());
    assert!(!app.command_enabled(Command::SelectBookmarks));
}

#[test]
fn close_all_and_unmodified_keep_pinned_and_changed_files() {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    for _ in 0..3 {
        workspace.new_buffer().unwrap();
    }
    workspace.open[1].page.text = "changed".into();
    workspace.edit(1, "").unwrap();
    workspace.open[2].view.pinned = true;
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    let count = |app: &HeditApp| {
        app.workspace
            .open
            .iter()
            .filter(|b| !b.page.text.is_empty() || b.view.pinned)
            .count()
    };
    app.execute(&ctx, Command::CloseUnmodified);
    assert_eq!(count(&app), 2, "the changed and the pinned files stay");
    app.execute(&ctx, Command::CloseAll);
    assert!(app.close_flow.is_some());
    app.choose_close(&ctx, super::close::Choice::Discard);
    finish_app_job(&mut app, &ctx);
    assert_eq!(
        app.workspace.open.iter().filter(|b| b.view.pinned).count(),
        1
    );
    assert!(app.workspace.open.iter().all(|b| b.page.text.is_empty()));
    assert!(
        app.workspace.closed.is_empty() && app.workspace.recently_closed.is_empty(),
        "discarded notes cannot be reopened"
    );
}

#[test]
fn recent_files_reopen_from_a_list() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    std::fs::write(&path, "notes").unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.open(&ctx, Some(path.clone()));
    finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::CloseAll);
    frame(&ctx, &mut app, vec![]);
    assert!(app.recent_files[0].ends_with("notes.txt"));
    app.execute(&ctx, Command::OpenRecent);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, "notes");
}

#[test]
fn control_arrows_scroll_without_moving_the_cursor() {
    // Control+Option on macOS, where Cmd+Up and Cmd+Down go to the file's ends.
    let scroll = if cfg!(target_os = "macos") {
        Modifiers::CTRL | Modifiers::ALT
    } else {
        Modifiers::COMMAND
    };
    let text: String = (0..200).map(|n| format!("line {n}\n")).collect();
    let (_directory, ctx, mut app) = app_with(&text);
    app.set_selections(vec![hedit::advanced::Selection::caret(3)]);
    // Let the scroll to the cursor finish animating.
    for n in 0..30 {
        let input = egui::RawInput {
            time: Some(n as f64 * 0.1),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            focused: true,
            ..Default::default()
        };
        let _ = crate::app::tests::run_pass(&ctx, input, |ctx| {
            app.shortcuts(ctx);
            ctx.root_ui(|root| app.chrome(root));
            ctx.root_ui(|root| app.editor(root));
        });
    }
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![key(Key::ArrowDown, scroll)]);
    }
    frame(&ctx, &mut app, vec![]);
    assert!(
        app.active().view.scroll_top > 40.0,
        "{}",
        app.active().view.scroll_top
    );
    assert_eq!(app.active().view.head, 3);
    frame(&ctx, &mut app, vec![key(Key::ArrowUp, scroll)]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.active().view.head, 3);
}

#[test]
fn indentation_enter_added_goes_away_if_the_line_stays_empty() {
    let (_directory, ctx, mut app) = app_with("    a");
    app.set_syntax(Some(syntax::Language::PlainText));
    app.set_selections(vec![hedit::advanced::Selection::caret(5)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let enter = || key(Key::Enter, Modifiers::NONE);
    frame(&ctx, &mut app, vec![enter()]);
    assert_eq!(app.active().page.text, "    a\n    ");
    // Enter again: the line left behind loses its indentation.
    frame(&ctx, &mut app, vec![enter()]);
    assert_eq!(app.active().page.text, "    a\n\n    ");
    // Moving away does the same.
    frame(&ctx, &mut app, vec![key(Key::ArrowUp, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.active().page.text, "    a\n\n");
    // Typed text keeps its line.
    app.set_selections(vec![hedit::advanced::Selection::caret(5)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![enter()]);
    type_text(&ctx, &mut app, "b");
    frame(&ctx, &mut app, vec![key(Key::ArrowUp, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.active().page.text, "    a\n    b\n\n");
    // With the setting off, indentation stays.
    app.settings.trim_automatic_white_space = false;
    app.set_selections(vec![hedit::advanced::Selection::caret(11)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![enter()]);
    frame(&ctx, &mut app, vec![enter()]);
    assert_eq!(app.active().page.text, "    a\n    b\n    \n    \n\n");
}

#[test]
fn distraction_free_mode_hides_the_minimap() {
    let text: String = (0..300).map(|n| format!("line {n}\n")).collect();
    let (_directory, ctx, mut app) = app_with(&text);
    app.settings.show_minimap = true;
    // The minimap draws one short line per sampled text line at the right edge.
    let map_lines = |ctx: &egui::Context, app: &mut HeditApp| {
        frame(ctx, app, vec![]);
        let output = frame(ctx, app, vec![]);
        output
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape, egui::Shape::LineSegment { points, .. } if points[0].x > 1180.0 && points[0].y == points[1].y))
            .count()
    };
    assert!(map_lines(&ctx, &mut app) > 50);
    app.execute(&ctx, Command::DistractionFree);
    assert_eq!(map_lines(&ctx, &mut app), 0);
    assert!(app.settings.show_minimap, "the setting itself is kept");
    app.execute(&ctx, Command::DistractionFree);
    assert!(map_lines(&ctx, &mut app) > 50);
}

#[test]
fn the_font_picker_lists_families_and_sets_the_font() {
    let (_directory, ctx, mut app) = app_with("text");
    app.execute(&ctx, Command::ChooseFont);
    let started = Instant::now();
    while app.font_families.is_none() {
        assert!(started.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(10));
        app.receive(&ctx);
    }
    frame(&ctx, &mut app, vec![]);
    let list = app
        .pick_list
        .as_ref()
        .expect("the font list opens once listed");
    assert_eq!(list.items[0].0, "Built-in (Hack)");
    // Choose the second entry (an installed font, when there is one).
    if list.items.len() > 1 {
        let name = list.items[1].0.clone();
        frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.settings.font_face, name);
    }
}

#[test]
fn trimming_never_touches_lines_that_moved_or_were_not_entered() {
    // Enter, then two Backspaces join the lines again: the user's own blank
    // line below keeps its spaces.
    let (_directory, ctx, mut app) = app_with("    a\n        \nz");
    app.set_selections(vec![hedit::advanced::Selection::caret(5)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![key(Key::Backspace, Modifiers::NONE)]);
    }
    frame(&ctx, &mut app, vec![]);
    assert!(
        app.active().page.text.contains("\n        \n"),
        "{:?}",
        app.active().page.text
    );
    // Enter over a selection of several lines leaves other lines alone.
    let (_directory, ctx, mut app) = app_with("    a\n    b\n    c\n        \n    d");
    app.set_selections(vec![hedit::advanced::Selection {
        anchor: 5,
        head: 17,
    }]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    frame(&ctx, &mut app, vec![]);
    assert!(
        app.active().page.text.contains("\n        \n"),
        "{:?}",
        app.active().page.text
    );
}

#[test]
fn macros_replay_word_keys_with_their_modifiers() {
    let (_directory, ctx, mut app) = app_with("one two\nthree four");
    app.set_selections(vec![hedit::advanced::Selection::caret(7)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let (record, play) = macros::macro_keys();
    let word = Modifiers::CTRL | Modifiers::COMMAND;
    frame(&ctx, &mut app, vec![key(Key::Q, record)]);
    frame(&ctx, &mut app, vec![key(Key::Backspace, word)]);
    frame(&ctx, &mut app, vec![key(Key::Q, record)]);
    assert_eq!(app.active().page.text, "one \nthree four");
    // At the end of the second line, the same keys delete one word again.
    app.set_selections(vec![hedit::advanced::Selection::caret(15)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Q, play)]);
    for _ in 0..4 {
        frame(&ctx, &mut app, vec![]);
    }
    assert_eq!(app.active().page.text, "one \nthree ");
    assert!(matches!(&app.macros.last[0], macros::Step::Key(k) if k.ctrl && k.key == "Backspace"));
}

#[test]
fn find_shortcuts_keep_text_literal_in_regex_mode() {
    let (_directory, ctx, mut app) = app_with("a.b axb $price");
    app.quality.options.regex = true;
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 3 }]);
    app.execute(&ctx, Command::UseSelectionForFind);
    assert_eq!(app.query, "a\\.b");
    app.set_selections(vec![hedit::advanced::Selection {
        anchor: 8,
        head: 14,
    }]);
    app.execute(&ctx, Command::UseSelectionForReplace);
    assert_eq!(app.replacement, "$$price");
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 3 }]);
    app.execute(&ctx, Command::QuickFindNext);
    assert_eq!(app.query, "a\\.b");
    app.execute(&ctx, Command::SelectAllMatches);
    assert_eq!(app.selections().len(), 1, "axb is not a match");
}

#[test]
fn batched_copy_uses_the_new_selection_after_typing_on_a_paged_file() {
    let (_directory, ctx, mut app) = app_with("marker\nnext\n");
    app.workspace.open[0].page.info.paged = true;
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 6 }]);
    frame(&ctx, &mut app, vec![]);
    let (page_start, select_to_line_end) = if cfg!(target_os = "macos") {
        let cmd = Modifiers::COMMAND | Modifiers::MAC_CMD;
        (
            key(Key::ArrowUp, cmd),
            key(Key::ArrowRight, cmd | Modifiers::SHIFT),
        )
    } else {
        (
            key(Key::Home, Modifiers::CTRL),
            key(Key::End, Modifiers::SHIFT),
        )
    };
    let output = frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("x".into()),
            page_start,
            select_to_line_end,
            egui::Event::Copy,
        ],
    );
    assert_eq!(app.active().page.text, "x\nnext\n");
    assert_eq!(copied_texts(&output), ["x"]);
}

fn copied_texts(output: &egui::FullOutput) -> Vec<&str> {
    output
        .platform_output
        .commands
        .iter()
        .filter_map(|command| {
            if let egui::OutputCommand::CopyText(text) = command {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn batched_copy_and_cut_select_before_applying_the_whole_line_policy() {
    for event in [egui::Event::Copy, egui::Event::Cut] {
        let (_directory, ctx, mut app) = app_with("caf\u{e9}\nnext\n");
        app.settings.copy_with_empty_selection = true;
        app.set_selections(vec![hedit::advanced::Selection::caret(1)]);
        frame(&ctx, &mut app, vec![]);
        let cut = matches!(event, egui::Event::Cut);
        let output = frame(&ctx, &mut app, vec![key(Key::End, Modifiers::SHIFT), event]);
        assert_eq!(copied_texts(&output), ["af\u{e9}"]);
        assert!(app.line_clip.is_none());
        if cut {
            assert_eq!(app.active().page.text, "c\nnext\n");
            app.execute(&ctx, Command::Undo);
            finish_app_job(&mut app, &ctx);
        }
        assert_eq!(app.active().page.text, "caf\u{e9}\nnext\n");
    }
}

#[test]
fn batched_copy_keeps_source_tabs_instead_of_display_spaces() {
    let (_directory, ctx, mut app) = app_with("a\tb");
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 3 }]);
    frame(&ctx, &mut app, vec![]);
    let output = frame(
        &ctx,
        &mut app,
        vec![key(Key::A, Modifiers::COMMAND), egui::Event::Copy],
    );
    assert_eq!(copied_texts(&output), ["a\tb"]);
}

#[test]
fn batched_cut_cannot_remove_read_only_text() {
    let (_directory, ctx, mut app) = app_with("keep\n");
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 2 }]);
    frame(&ctx, &mut app, vec![]);
    app.workspace.open[0].follow = true;
    frame(
        &ctx,
        &mut app,
        vec![key(Key::A, Modifiers::COMMAND), egui::Event::Cut],
    );
    assert_eq!(app.active().page.text, "keep\n");
}

#[test]
fn ordinary_paste_respects_earlier_events_in_the_same_frame() {
    let (_directory, ctx, mut app) = app_with("old text");
    frame(
        &ctx,
        &mut app,
        vec![
            key(Key::A, Modifiers::COMMAND),
            egui::Event::Paste("replacement\nλ".into()),
        ],
    );
    assert_eq!(app.active().page.text, "replacement\nλ");

    let (_directory, ctx, mut app) = app_with("");
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::Text("typed first ".into()),
            egui::Event::Paste("pasted second".into()),
        ],
    );
    assert_eq!(app.active().page.text, "typed first pasted second");

    let (_directory, ctx, mut app) = app_with("head\ntail\n");
    app.edit_command(hedit::editing::Operation::ToCrlf);
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![
            key(Key::End, Modifiers::NONE),
            egui::Event::Paste(" café\nλ".into()),
        ],
    );
    assert_eq!(app.active().page.text, "head café\r\nλ\r\ntail\r\n");
}

#[test]
fn editing_after_end_keeps_crlf_pairs_intact() {
    for (key_code, expected) in [
        (Key::Backspace, "hea\r\ntail\r\n"),
        (Key::Delete, "headtail\r\n"),
    ] {
        let (_directory, ctx, mut app) = app_with("head\ntail\n");
        app.edit_command(hedit::editing::Operation::ToCrlf);
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![
                key(Key::End, Modifiers::NONE),
                key(key_code, Modifiers::NONE),
            ],
        );
        assert_eq!(app.active().page.text, expected);
    }
}

#[test]
fn empty_pastes_leave_single_and_multiple_selections_untouched() {
    for multiple in [false, true] {
        let (_directory, ctx, mut app) = app_with("one two three");
        let mut selections = vec![hedit::advanced::Selection { anchor: 0, head: 3 }];
        if multiple {
            selections.push(hedit::advanced::Selection { anchor: 4, head: 7 });
        }
        app.set_selections(selections.clone());
        frame(&ctx, &mut app, vec![]);
        let revision = app.active().page.info.revision;
        frame(&ctx, &mut app, vec![egui::Event::Paste(String::new())]);
        assert_eq!(app.active().page.text, "one two three");
        assert_eq!(app.selections(), selections);
        assert_eq!(app.active().page.info.revision, revision);
    }
}

#[test]
fn paste_selections_cannot_split_crlf_pairs() {
    for (anchor, head, expected) in [
        (5, 8, "headcafé\r\nλ\r\nil\r\n"),
        (1, 5, "hcafé\r\nλ\r\n\r\ntail\r\n"),
    ] {
        let (_directory, ctx, mut app) = app_with("head\ntail\n");
        app.edit_command(hedit::editing::Operation::ToCrlf);
        let original = app.active().page.text.clone();
        app.set_selections(vec![hedit::advanced::Selection { anchor, head }]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![egui::Event::Paste("café\nλ\n".into())]);
        assert_eq!(app.active().page.text, expected);
        app.history(&ctx, false);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, original);
    }
}

#[test]
fn ordinary_pastes_preserve_target_line_endings_and_undo() {
    for crlf in [false, true] {
        for selection in [0, 1, 2] {
            let (_directory, ctx, mut app) = app_with("head\ntail\n");
            if crlf {
                app.edit_command(hedit::editing::Operation::ToCrlf);
            }
            let original = app.active().page.text.clone();
            let ranges = match selection {
                0 => vec![hedit::advanced::Selection {
                    anchor: 0,
                    head: original.chars().count(),
                }],
                1 => vec![hedit::advanced::Selection::caret(if crlf { 5 } else { 4 })],
                _ => vec![
                    hedit::advanced::Selection::caret(0),
                    hedit::advanced::Selection::caret(original.chars().count()),
                ],
            };
            app.set_selections(ranges);
            frame(&ctx, &mut app, vec![]);
            let pasted = if crlf {
                "café\nλ\n"
            } else {
                "café\r\nλ\r\n"
            };
            frame(&ctx, &mut app, vec![egui::Event::Paste(pasted.into())]);
            let text = &app.active().page.text;
            let expected = if crlf {
                [
                    "café\r\nλ\r\n",
                    "headcafé\r\nλ\r\n\r\ntail\r\n",
                    "café\r\nλ\r\nhead\r\ntail\r\ncafé\r\nλ\r\n",
                ]
            } else {
                [
                    "café\nλ\n",
                    "headcafé\nλ\n\ntail\n",
                    "café\nλ\nhead\ntail\ncafé\nλ\n",
                ]
            };
            assert_eq!(text, expected[selection]);
            app.history(&ctx, false);
            finish_app_job(&mut app, &ctx);
            assert_eq!(app.active().page.text, original);
        }
    }
}

#[test]
fn indented_and_history_pastes_preserve_the_target_line_endings_and_undo() {
    for crlf in [false, true] {
        for (history, inside_crlf) in [(false, false), (true, false), (false, true), (true, true)] {
            let (_directory, ctx, mut app) = app_with("head\n    \ntail\n");
            if crlf {
                app.edit_command(hedit::editing::Operation::ToCrlf);
            }
            let original = app.active().page.text.clone();
            let at = if crlf {
                10 + usize::from(inside_crlf)
            } else {
                9
            };
            app.set_selections(vec![hedit::advanced::Selection::caret(at)]);
            frame(&ctx, &mut app, vec![]);
            let pasted = if crlf { "a\n  b\n" } else { "a\r\n  b\r\n" };
            if history {
                app.paste_entry(&ctx, pasted.into());
            } else {
                app.execute(&ctx, Command::PasteIndent);
                frame(&ctx, &mut app, vec![egui::Event::Paste(pasted.into())]);
            }
            let text = &app.active().page.text;
            if crlf {
                assert!(
                    text.as_bytes()
                        .iter()
                        .enumerate()
                        .all(|(i, b)| *b != b'\n' || (i > 0 && text.as_bytes()[i - 1] == b'\r')),
                    "CRLF paste produced mixed endings: {text:?}"
                );
            } else {
                assert!(
                    !text.contains("\r\n"),
                    "LF paste produced mixed endings: {text:?}"
                );
            }
            assert_eq!(app.active().page.info.eol, if crlf { "CRLF" } else { "LF" });
            app.history(&ctx, false);
            finish_app_job(&mut app, &ctx);
            assert_eq!(app.active().page.text, original);
        }
    }
}

#[test]
#[ignore = "manual release CPU frame distribution; not native input-to-screen latency"]
fn profile_typing_positions() {
    let source: String = (0..40_000)
        .map(|i| format!("let value_{i} = compute_{}(item);\n", i % 997))
        .collect();
    let (_directory, ctx, mut app) = app_with(&source);
    app.settings.auto_complete = false;
    for (label, fraction) in [("start", 0), ("middle", 2), ("end", 1)] {
        let mut samples = Vec::new();
        for _ in 0..64 {
            let length = app.active().page.text.chars().count();
            let position = length.checked_div(fraction).unwrap_or(0);
            app.set_selections(vec![hedit::advanced::Selection::caret(position)]);
            let start = Instant::now();
            frame(&ctx, &mut app, vec![egui::Event::Text("x".into())]);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "Typing at {label} in {} bytes, 64 CPU frames: p50={:.2}ms p95={:.2}ms p99={:.2}ms",
            source.len(),
            samples[31],
            samples[60],
            samples[63]
        );
    }
}

#[test]
fn split_into_lines_keeps_crlf() {
    use hedit::advanced::{self, Selection};
    let text = "one\r\ntwo\r\n";
    let selections = advanced::split_into_lines(
        text,
        &[Selection {
            anchor: 0,
            head: text.chars().count(),
        }],
    );
    assert_eq!(advanced::replace(text, &selections, "X").text, "X\r\nX\r\n");
}

#[test]
fn select_all_occurrences_uses_the_word_at_the_caret() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("cat dog cat cat");
    app.set_selections(vec![Selection::caret(1)]);
    app.execute(&ctx, Command::AllOccurrences);
    assert_eq!(
        app.selections(),
        [
            Selection { anchor: 0, head: 3 },
            Selection {
                anchor: 8,
                head: 11
            },
            Selection {
                anchor: 12,
                head: 15
            },
        ]
    );
}

#[test]
fn paste_whole_line_inside_indent_keeps_existing_indent() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("    line\n");
    app.set_selections(vec![Selection::caret(2)]);
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::PasteIndent);
    frame(&ctx, &mut app, vec![egui::Event::Paste("item\n".into())]);
    assert_eq!(app.active().page.text, "    item\n    line\n");
}

#[test]
fn copying_multiple_lines_includes_empty_final_line() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("one\n");
    app.settings.copy_with_empty_selection = true;
    app.set_selections(vec![Selection::caret(1), Selection::caret(4)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Copy]);
    assert_eq!(app.line_clip.as_deref(), Some("one\n\n"));
}

#[test]
fn selection_undo_stays_in_the_focused_group() {
    use hedit::advanced::Selection;
    let (_directory, _ctx, mut app) = app_with("abcdefghijk");
    app.set_selections(vec![Selection::caret(1)]);
    app.track_selection();
    app.split(1);
    app.focus_group(1, false);
    app.track_selection();
    app.set_selections(vec![Selection::caret(4)]);
    app.track_selection();
    app.focus_group(0, false);
    app.track_selection();
    app.set_selections(vec![Selection::caret(2)]);
    app.track_selection();
    app.focus_group(1, false);
    app.track_selection();
    assert_eq!(app.active().view.head, 4);
    app.soft_undo(false);
    assert_eq!(app.active().view.head, 1);
    app.focus_group(0, false);
    assert_eq!(app.active().view.head, 2);
}

#[test]
fn ordinary_copy_replaces_whole_line_clipboard_mode() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("one\nabc\n");
    app.settings.copy_with_empty_selection = true;
    app.set_selections(vec![Selection::caret(1)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Copy]);
    assert_eq!(app.line_clip.as_deref(), Some("one\n"));
    app.set_selections(vec![Selection { anchor: 0, head: 4 }]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Copy]);
    app.set_selections(vec![Selection::caret(5)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Paste("one\n".into())]);
    assert_eq!(app.active().page.text, "one\naone\nbc\n");
}

#[test]
fn clipboard_history_keeps_indentation_copies() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("    text");
    app.set_selections(vec![Selection { anchor: 0, head: 4 }]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Copy]);
    assert_eq!(app.paste_history.first().map(String::as_str), Some("    "));
    assert_eq!(super::paste_history::label("    ").0, "Whitespace");
}

#[test]
fn smart_indent_advances_after_a_python_colon() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("if ready:");
    app.set_syntax(Some(syntax::Language::Python));
    app.settings.auto_indent = true;
    app.settings.smart_indent = true;
    app.set_selections(vec![Selection::caret(9)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.active().page.text, "if ready:\n    ");
}

#[test]
fn multiple_carets_cross_crlf_as_one_step() {
    use hedit::advanced::Selection;
    let (_directory, ctx, mut app) = app_with("a\r\nb\r\n");
    app.set_selections(vec![Selection::caret(1), Selection::caret(4)]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    assert_eq!(app.selections(), [Selection::caret(3), Selection::caret(6)]);
    frame(&ctx, &mut app, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(app.selections(), [Selection::caret(1), Selection::caret(4)]);
}

#[test]
fn delete_line_removes_an_unterminated_last_line() {
    use hedit::editing::{apply, Operation};
    for text in ["one\ntwo", "one\r\ntwo"] {
        let caret = text.chars().count() - 1;
        let edited = apply(text, caret, caret, Operation::DeleteLine, 4, false, None);
        assert_eq!(edited.text, "one");
        assert_eq!(edited.head, 3);
    }
}

#[test]
fn smart_newline_splits_a_pair_only_on_the_same_line() {
    use hedit::advanced::{newline, Selection};
    let edited = newline("{\n}", Selection::caret(1), 4, false, true, false);
    assert_eq!(edited.text, "{\n    \n}");
    let edited = newline("{ }", Selection::caret(1), 4, false, true, false);
    assert_eq!(edited.text, "{\n    \n }");
}
