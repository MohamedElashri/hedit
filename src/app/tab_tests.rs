//! Switching and arranging tabs through the workbench.
use super::tests::{frame, key};
use super::*;

#[test]
#[cfg(not(target_os = "macos"))]
fn shifted_alt_layout_shortcuts_never_insert_their_native_text() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![egui::Event::Text("keep ب🦀".into())]);
    for (key, text, mode) in [
        (Key::Num2, "@", 1),
        (Key::Num2, "\"", 1),
        (Key::Num3, "#", 3),
        (Key::Num4, "$", 4),
        (Key::Num5, "%", 6),
        (Key::Num8, "*", 2),
        (Key::Num9, "(", 5),
        (Key::Num1, "!", 0),
    ] {
        app.execute(&ctx, Command::SelectAll);
        for repeats in [1, 2] {
            let events = (0..repeats)
                .flat_map(|_| {
                    [
                        super::tests::key(
                            key,
                            Modifiers {
                                alt: true,
                                shift: true,
                                ..Modifiers::NONE
                            },
                        ),
                        egui::Event::Text(text.into()),
                    ]
                })
                .collect();
            frame(&ctx, &mut app, events);
            assert_eq!(app.panes.mode, mode);
            assert_eq!(app.active().page.text, "keep ب🦀", "native text {text:?}");
        }
    }
}

#[test]
#[cfg(not(target_os = "macos"))]
fn shifted_number_row_layout_handles_a_logical_punctuation_key() {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    app.execute(&ctx, Command::SplitColumns);
    frame(&ctx, &mut app, vec![egui::Event::Text("keep".into())]);
    app.execute(&ctx, Command::SelectAll);
    let mut press = key(Key::Exclamationmark, Modifiers::ALT | Modifiers::SHIFT);
    if let egui::Event::Key { physical_key, .. } = &mut press {
        *physical_key = Some(Key::Num1);
    }
    frame(&ctx, &mut app, vec![press, egui::Event::Text("!".into())]);
    assert_eq!(app.panes.mode, 0);
    assert_eq!(app.active().page.text, "keep");
    frame(
        &ctx,
        &mut app,
        vec![
            key(Key::Exclamationmark, Modifiers::SHIFT),
            egui::Event::Text("!".into()),
        ],
    );
    assert_eq!(app.active().page.text, "!");
}

#[test]
fn consuming_an_alt_shortcut_preserves_other_text_in_the_input_batch() {
    let ctx = egui::Context::default();
    let _ = crate::app::tests::run_pass(
        &ctx,
        egui::RawInput {
            events: vec![
                egui::Event::Text("2".into()),
                super::tests::key(Key::Num2, Modifiers::ALT),
                egui::Event::Text("٢".into()),
                super::tests::key(Key::Num2, Modifiers::ALT),
                egui::Event::Text("٢".into()),
                super::tests::key(Key::A, Modifiers::NONE),
                egui::Event::Text("a".into()),
                egui::Event::Text("2".into()),
            ],
            ..Default::default()
        },
        |ctx| {
            assert!(tab_switch::take_exact(ctx, Modifiers::ALT, Key::Num2));
            assert_eq!(
                ctx.input(|i| i
                    .events
                    .iter()
                    .filter(|event| matches!(
                        event,
                        egui::Event::Key {
                            key: Key::Num2,
                            pressed: true,
                            ..
                        }
                    ))
                    .count()),
                1,
                "taking one shortcut must retain the next key press"
            );
            let remaining = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::Text(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>()
            });
            assert_eq!(remaining, "2a2");
        },
    );
}

fn app_with_tabs(count: usize) -> (tempfile::TempDir, egui::Context, HeditApp) {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    for _ in 1..count {
        workspace.new_buffer().unwrap();
    }
    workspace.active = 0;
    let ctx = egui::Context::default();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    (directory, ctx, app)
}

#[test]
fn split_tab_drop_over_the_close_button_uses_the_target_tab_position() {
    let (_directory, ctx, mut app) = app_with_tabs(2);
    app.workspace.name_scratchpad(1, "Moving tab").unwrap();
    let shared = app.active().view.id;
    let moving = app.workspace.open[1].view.id;
    app.split(1);
    app.focus_group(1, false);
    let mut add_tab = |name| {
        app.execute(&ctx, Command::New);
        let index = app.workspace.active;
        app.workspace.name_scratchpad(index, name).unwrap();
        app.active().view.id
    };
    let target = add_tab("Target tab");
    let last = add_tab("Last tab");

    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    let output = frame(&ctx, &mut app, vec![]);
    assert_eq!(app.group_tab_ids(0), [shared, moving]);
    assert_eq!(app.group_tab_ids(1), [shared, target, last]);
    let position = |label| {
        output
            .shapes
            .iter()
            .find_map(|s| {
                let rect = super::tests::text_rect(&s.shape, label)?;
                s.clip_rect.contains(rect.center()).then_some(rect.center())
            })
            .unwrap_or_else(|| panic!("missing visible tab {label:?}"))
    };
    let from = position("Moving tab");
    let target_text = position("Target tab");
    let next_text = position("Last tab");
    let to = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Mesh(mesh)
                if hedit::icons::Icon::Close.matches_texture(&ctx, mesh.texture_id) =>
            {
                let center = mesh.calc_bounds().center();
                (s.clip_rect.contains(center)
                    && center.x > target_text.x
                    && center.x < next_text.x
                    && (center.y - target_text.y).abs() < 5.0)
                    .then_some(center)
            }
            _ => None,
        })
        .expect("visible target tab close control");
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(from), pointer(from, true)],
    );
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(to)]);
    frame(&ctx, &mut app, vec![pointer(to, false)]);

    assert_eq!(app.group_tab_ids(0), [shared]);
    assert_eq!(app.group_tab_ids(1), [shared, moving, target, last]);
    assert_eq!(app.active().view.id, moving);
    assert_eq!(app.workspace.open.len(), 4);
    assert!(app.workspace.closed.is_empty());
    assert!(app.quality.tab_drag.is_none() && app.quality.tab_drag_group.is_none());
}

/// One frame with `held` modifiers down, as when Ctrl stays pressed.
fn held(ctx: &egui::Context, app: &mut HeditApp, held: Modifiers, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 820.0),
        )),
        focused: true,
        events: std::iter::once(egui::Event::ModifiersChanged(held))
            .chain(events)
            .collect(),
        ..Default::default()
    };
    let _ = crate::app::tests::run_pass(ctx, input, |ctx| {
        app.shortcuts(ctx);
        ctx.root_ui(|root| app.editor(root));
    });
}

fn control() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::CTRL
    } else {
        Modifiers::COMMAND
    }
}

#[test]
fn tab_titles_follow_untitled_numbering_through_undo_and_close() {
    let (_directory, ctx, mut app) = app_with_tabs(1);
    assert_eq!(app.tab_strip.label(0), "Untitled");
    app.execute(&ctx, Command::New);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.tab_strip.label(0), "Untitled 1");
    assert_eq!(app.tab_strip.label(1), "Untitled 2");

    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("Draft heading".into())],
    );
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.tab_strip.label(0), "Untitled");
    assert_eq!(app.tab_strip.label(1), "Draft heading");

    app.execute(&ctx, Command::Undo);
    super::tests::finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.tab_strip.label(0), "Untitled 1");
    assert_eq!(app.tab_strip.label(1), "Untitled 2");

    app.request_close(vec![app.active().view.id]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.workspace.open.len(), 1);
    assert_eq!(app.tab_strip.label(0), "Untitled");
}

#[test]
fn page_keys_step_through_tabs_in_order_and_wrap() {
    let (_directory, ctx, mut app) = app_with_tabs(3);
    frame(&ctx, &mut app, vec![key(Key::PageDown, control())]);
    assert_eq!(app.workspace.active, 1);
    frame(&ctx, &mut app, vec![key(Key::PageDown, control())]);
    frame(&ctx, &mut app, vec![key(Key::PageDown, control())]);
    assert_eq!(app.workspace.active, 0, "wraps to the first tab");
    frame(&ctx, &mut app, vec![key(Key::PageUp, control())]);
    assert_eq!(app.workspace.active, 2, "wraps to the last tab");
}

#[test]
fn number_keys_choose_a_tab_by_position_without_typing() {
    let (_directory, ctx, mut app) = app_with_tabs(3);
    let position = if cfg!(target_os = "macos") {
        Modifiers::COMMAND
    } else {
        Modifiers::ALT
    };
    app.focus_editor = true;
    frame(&ctx, &mut app, vec![]);
    // Some Linux keyboard layouts also type the digit with Alt; Cmd never does.
    let mut events = vec![key(Key::Num3, position)];
    if !cfg!(target_os = "macos") {
        events.push(egui::Event::Text("3".into()));
    }
    frame(&ctx, &mut app, events);
    assert_eq!(app.workspace.active, 2);
    assert!(app.workspace.open.iter().all(|b| b.page.text.is_empty()));
    frame(&ctx, &mut app, vec![key(Key::Num9, position)]);
    assert_eq!(app.workspace.active, 2, "a missing tab changes nothing");
    // Alt+Shift+1 is still a layout, not tab 1.
    if !cfg!(target_os = "macos") {
        frame(
            &ctx,
            &mut app,
            vec![key(Key::Num2, Modifiers::ALT | Modifiers::SHIFT)],
        );
        assert_eq!(app.workspace.active, 2);
        assert_eq!(app.panes.mode, 1);
    }
}

#[test]
fn control_tab_walks_recently_used_tabs_while_held() {
    let (_directory, ctx, mut app) = app_with_tabs(4);
    // Use tabs in the order 0, 2, 3: most recent first is 3, 2, 0, 1.
    for index in [2, 3] {
        app.select_tab(index);
        frame(&ctx, &mut app, vec![]);
    }
    held(&ctx, &mut app, control(), vec![key(Key::Tab, control())]);
    assert_eq!(app.workspace.active, 2);
    held(&ctx, &mut app, control(), vec![key(Key::Tab, control())]);
    assert_eq!(app.workspace.active, 0, "holding Ctrl goes further back");
    // Releasing Ctrl makes tab 0 the most recent; Ctrl+Tab then returns to 3.
    held(&ctx, &mut app, Modifiers::NONE, vec![]);
    held(&ctx, &mut app, control(), vec![key(Key::Tab, control())]);
    assert_eq!(app.workspace.active, 3);
    held(&ctx, &mut app, Modifiers::NONE, vec![]);
    let back = Modifiers {
        shift: true,
        ..control()
    };
    held(&ctx, &mut app, back, vec![key(Key::Tab, back)]);
    assert_eq!(
        app.workspace.active, 1,
        "Ctrl+Shift+Tab starts from the least recent"
    );
}
