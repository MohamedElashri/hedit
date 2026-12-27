use super::tests::{frame, key};
use super::*;
use accesskit_consumer::Tree;

fn fixture(text: &str) -> (tempfile::TempDir, egui::Context, HeditApp) {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    if !text.is_empty() {
        workspace.open[0].page.text = text.into();
        workspace.edit(0, "").unwrap();
    }
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    frame(&ctx, &mut app, vec![]);
    (directory, ctx, app)
}

fn settled_tree(ctx: &egui::Context, app: &mut HeditApp) -> Tree {
    frame(ctx, app, vec![]);
    let output = frame(ctx, app, vec![]);
    Tree::new(output.platform_output.accesskit_update.unwrap(), true)
}

fn assert_focus(tree: &Tree, role: egui::Role, name: &str) {
    let focus = tree.state().focus().expect("accessible focus");
    assert_eq!(focus.role(), role, "{name}");
    assert_eq!(focus.label().as_deref(), Some(name));
}

#[test]
fn text_runs_preserve_words_and_line_endings_at_chunk_boundaries() {
    let first = format!("{} ", "x".repeat(254));
    let second = format!("a b{}", "c".repeat(252));
    let text = format!("{first}{second}\n{}word\n", "a".repeat(255));
    let (_dir, ctx, mut app) = fixture(&text);
    app.settings.word_wrap = false;
    app.set_selections(vec![hedit::advanced::Selection {
        anchor: 255,
        head: 510,
    }]);
    let tree = settled_tree(&ctx, &mut app);
    let editor = tree.state().focus().unwrap();
    assert_eq!(editor.document_range().text(), text);
    assert_eq!(editor.text_selection().unwrap().text(), second);
    let runs: Vec<_> = editor.children().collect();
    assert_eq!(runs.len(), 6);
    assert_eq!(runs[0].raw_value(), Some(first.as_str()));
    assert_eq!(runs[1].raw_value(), Some(second.as_str()));
    assert_eq!(runs[1].data().word_starts(), &[0, 2]);
    assert_eq!(runs[2].raw_value(), Some("\n"));
    assert_eq!(runs[4].raw_value(), Some("word\n"));
    assert!(runs[4].data().word_starts().is_empty());
    assert_eq!(runs[5].raw_value(), Some(""));
}

#[test]
fn logical_tabs_survive_chunk_boundaries_and_screen_reader_selection() {
    use egui::accesskit::{Action, ActionData, ActionRequest, TextPosition, TextSelection, TreeId};
    let text = format!(
        "a\t\tb\n{}\tword\n\u{0633}\u{0644}\u{0627}\u{0645}",
        "x".repeat(253)
    );
    let (_dir, ctx, mut app) = fixture(&text);
    app.settings.word_wrap = false;
    app.set_selections(vec![hedit::advanced::Selection { anchor: 1, head: 3 }]);
    let tree = settled_tree(&ctx, &mut app);
    let editor = tree.state().focus().unwrap();
    assert_eq!(editor.document_range().text(), text);
    assert_eq!(editor.text_selection().unwrap().text(), "\t\t");
    let runs: Vec<_> = editor.children().collect();
    assert_eq!(runs[0].data().word_starts(), &[3]);
    assert_eq!(
        runs.last().unwrap().data().text_direction(),
        Some(egui::accesskit::TextDirection::RightToLeft)
    );
    for run in &runs {
        let n = run.raw_value().unwrap().chars().count();
        assert_eq!(run.data().character_lengths().len(), n);
        assert_eq!(run.data().character_positions().unwrap().len(), n);
        assert_eq!(run.data().character_widths().unwrap().len(), n);
    }
    let target_node = app.editor_id().accesskit_id();
    for (row, column, expected, selected) in [(0usize, 3, (3, 4), "b"), (1, 253, (258, 259), "\t")]
    {
        let node = app.editor_id().with(row).with(0usize).accesskit_id();
        let selection = TextSelection {
            anchor: TextPosition {
                node,
                character_index: column,
            },
            focus: TextPosition {
                node,
                character_index: column + 1,
            },
        };
        let output = frame(
            &ctx,
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::SetTextSelection,
                target_tree: TreeId::ROOT,
                target_node,
                data: Some(ActionData::SetTextSelection(selection)),
            })],
        );
        assert_eq!((app.active().view.anchor, app.active().view.head), expected);
        let tree = Tree::new(output.platform_output.accesskit_update.unwrap(), true);
        let editor = tree.state().focus().unwrap();
        assert_eq!(editor.text_selection().unwrap().text(), selected);
    }
    app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
    let output = frame(&ctx, &mut app, vec![egui::Event::Text("x".into())]);
    let tree = Tree::new(output.platform_output.accesskit_update.unwrap(), true);
    let editor = tree.state().focus().unwrap();
    assert_eq!(editor.document_range().text(), format!("x{text}"));
    assert_eq!(
        editor
            .text_selection()
            .unwrap()
            .start()
            .to_global_usv_index(),
        1
    );
}

#[test]
fn large_accessible_text_stays_complete_after_editing_and_reconnecting() {
    let line = format!("{} words\n", "a".repeat(75));
    let text = line.repeat(1024);
    let (_dir, ctx, mut app) = fixture(&text);
    app.settings.word_wrap = false;
    let check = |app: &mut HeditApp, expected: &str| {
        // A newly connected reader must be able to start on any frame.
        let tree = settled_tree(&ctx, app);
        let editor = tree.state().focus().unwrap();
        assert_eq!(editor.document_range().text(), expected);
        assert_eq!(editor.children().count(), expected.split('\n').count());
    };
    check(&mut app, &text);
    let end = if cfg!(target_os = "macos") {
        key(Key::ArrowDown, Modifiers::MAC_CMD | Modifiers::COMMAND)
    } else {
        key(Key::End, Modifiers::CTRL | Modifiers::COMMAND)
    };
    frame(&ctx, &mut app, vec![end]);
    frame(&ctx, &mut app, vec![egui::Event::Text("edited".into())]);
    check(&mut app, &format!("{text}edited"));
    ctx.disable_accesskit();
    frame(&ctx, &mut app, vec![egui::Event::Text(" again".into())]);
    ctx.enable_accesskit();
    check(&mut app, &format!("{text}edited again"));
}

#[test]
fn nested_search_fields_keep_distinct_names_as_focus_returns() {
    let (_dir, ctx, mut app) = fixture("");
    for (command, name) in [
        (Command::Find, "Find"),
        (Command::Settings, "Search settings"),
        (Command::Notifications, "Filter notifications"),
    ] {
        app.execute(&ctx, command);
        assert_focus(&settled_tree(&ctx, &mut app), egui::Role::TextInput, name);
    }
    for name in ["Search settings", "Find"] {
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert_focus(&settled_tree(&ctx, &mut app), egui::Role::TextInput, name);
    }
    app.execute(&ctx, Command::Replace);
    frame(&ctx, &mut app, vec![]);
    ctx.memory_mut(|m| m.request_focus(egui::Id::unique(chrome::REPLACE_INPUT)));
    assert_focus(
        &settled_tree(&ctx, &mut app),
        egui::Role::TextInput,
        "Replace with",
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_focus_tracks_the_selected_shell_and_returns_to_the_editor() {
    let (_dir, ctx, mut app) = fixture("");
    let editor = app.active().view.name.clone();
    app.choose_terminal(true);
    for (index, label) in ["Build", "Tests"].into_iter().enumerate() {
        app.execute(&ctx, Command::NewTerminal);
        app.terminal.tabs[index].name = label.into();
    }
    let check = |app: &mut HeditApp, active| {
        let tree = settled_tree(&ctx, app);
        assert_focus(&tree, egui::Role::Terminal, active);
        let terminal = tree.state().focus().unwrap();
        assert!(terminal.raw_value().is_none());
        #[cfg(target_os = "linux")]
        {
            assert_eq!(terminal.live(), egui::accesskit::Live::Off);
            assert_eq!(terminal.document_range().text(), active);
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(terminal.live(), egui::accesskit::Live::Polite);
        let output = frame(&ctx, app, vec![]);
        let update = output.platform_output.accesskit_update.unwrap();
        assert_eq!(update.focus, app.terminal.input_id().accesskit_id());
        for name in ["Build", "Tests"] {
            assert!(update.nodes.iter().any(|(_, node)| {
                node.role() == egui::Role::Tab
                    && node.label() == Some(name)
                    && node.is_selected() == Some(name == active)
            }));
        }
    };
    check(&mut app, "Tests");
    let previous = app.terminal.input_id();
    app.cycle_terminal(false);
    assert_ne!(previous, app.terminal.input_id());
    check(&mut app, "Build");
    app.close_terminal(&ctx, app.terminal.active);
    assert_eq!(previous, app.terminal.input_id());
    assert_focus(&settled_tree(&ctx, &mut app), egui::Role::Terminal, "Tests");
    app.execute(&ctx, Command::Terminal);
    assert_focus(
        &settled_tree(&ctx, &mut app),
        egui::Role::MultilineTextInput,
        &editor,
    );
}

#[test]
fn close_actions_belong_to_the_named_dialog_for_the_dirty_document() {
    let (_dir, ctx, mut app) = fixture("draft");
    let name = app.active().view.name.clone();
    let question = format!("Save changes to {name}?");
    app.execute(&ctx, Command::Close);
    for label in ["Save", "Discard", "Cancel"] {
        if label != "Save" {
            frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        }
        let tree = settled_tree(&ctx, &mut app);
        assert_focus(&tree, egui::Role::Button, label);
        let dialog = tree.state().active_dialog().unwrap();
        assert_eq!(dialog.label().as_deref(), Some(question.as_str()));
        assert!(dialog.is_modal());
    }
    frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
    let tree = settled_tree(&ctx, &mut app);
    assert!(tree.state().active_dialog().is_none());
    assert_eq!(
        tree.state().root().label().as_deref(),
        Some(app.window_title.as_str())
    );
    assert_focus(&tree, egui::Role::MultilineTextInput, &name);
    assert_eq!(app.active().page.text, "draft");
}

#[test]
fn accessibility_exposes_navigation_and_editor_text() {
    let (_dir, ctx, mut app) = fixture("Accessible sample note");
    let output = frame(&ctx, &mut app, vec![]);
    let tree = output
        .platform_output
        .accesskit_update
        .expect("expected an accessibility tree");
    for label in ["File", "Files", "Source Control"] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label)),
            "missing accessible control: {label}"
        );
    }
    assert!(
        tree.nodes.iter().any(|(_, node)| node
            .value()
            .is_some_and(|value| value.contains("Accessible sample note"))),
        "the editor contents must reach the accessibility tree"
    );
}
