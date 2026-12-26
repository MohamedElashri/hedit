use hedit::{document::Document, workspace::Workspace};
use std::{fs, path::Path};

fn edit(ws: &mut Workspace, text: &str) {
    let index = ws.active;
    let old = ws.open[index].page.text.clone();
    ws.open[index].page.text = text.into();
    ws.edit(index, &old).unwrap();
}

fn open_file(ws: &mut Workspace, path: &Path) -> u64 {
    let mut document = Document::open(ws.editor.id(), path).unwrap();
    let id = document.id;
    let page = document.page(0).unwrap();
    ws.add(document, page).unwrap();
    id
}

fn save_legacy_closed(ws: &Workspace, from: usize) {
    let mut view = ws.view();
    view.closed.extend(view.open.drain(from..));
    ws.store.save(&ws.editor, view).unwrap();
}

#[test]
fn closing_the_last_empty_untitled_tab_keeps_its_identity_and_history() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    let id = ws.open[0].view.id;
    for _ in 0..5 {
        assert!(!ws.can_close(0));
        ws.close(0).unwrap();
        assert_eq!(ws.open.len(), 1);
        assert_eq!(ws.open[0].view.id, id);
        assert_eq!(ws.open[0].view.name, "Untitled");
        assert!(ws.closed.is_empty());
        assert!(ws.recently_closed.is_empty());
    }
    edit(&mut ws, "note");
    assert!(ws.can_close(0));
    edit(&mut ws, "");
    ws.close(0).unwrap();
    assert_eq!(ws.open[0].view.id, id);
    // Keeping the blank tab also preserves the undo history of deleted text.
    let page = ws
        .editor
        .get(id)
        .unwrap()
        .lock()
        .unwrap()
        .history(false, 0, ws.open[0].page.info.revision)
        .unwrap();
    assert_eq!(page.text, "note");
}

#[test]
fn untitled_numbers_only_distinguish_open_tabs_without_a_name() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    for _ in 0..3 {
        edit(&mut ws, "A note to recover");
        assert!(ws.close(ws.active).is_err());
        assert_eq!(ws.open[ws.active].page.text, "A note to recover");
        ws.forget(ws.active).unwrap();
        assert_eq!(ws.open[0].view.name, "Untitled");
    }
    assert!(ws.closed.is_empty() && ws.recently_closed.is_empty());
    let first = ws.open[0].view.id;
    ws.new_buffer().unwrap();
    assert_eq!(ws.open[0].view.name, "Untitled 1");
    assert_eq!(ws.open[1].view.name, "Untitled 2");

    edit(&mut ws, "\n  Draft heading  \nmore text");
    assert_eq!(ws.open[0].view.name, "Untitled");
    assert_eq!(ws.open[1].view.name, "Draft heading");
    edit(&mut ws, " \n\t");
    assert_eq!(ws.open[0].view.name, "Untitled 1");
    assert_eq!(ws.open[1].view.name, "Untitled 2");

    ws.name_scratchpad(1, "Untitled 7").unwrap();
    assert_eq!(ws.open[0].view.name, "Untitled");
    assert_eq!(ws.open[1].view.name, "Untitled 7");
    ws.name_scratchpad(1, "").unwrap();
    assert!(ws.close(1).is_err());
    assert_eq!(ws.open[0].view.id, first);
    save_legacy_closed(&ws, 1);
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ws.closed.is_empty() && ws.recently_closed.is_empty());
    assert_eq!(ws.open[0].view.name, "Untitled 1");
    assert_eq!(ws.open[1].view.name, "Untitled 2");
    assert_eq!(ws.open[1].page.text, " \n\t");
    ws.forget(1).unwrap();
    assert_eq!(ws.open[0].view.name, "Untitled");
}

#[test]
fn other_empty_tabs_disk_files_and_named_scratchpads_can_close() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let first = ws.open[0].view.id;
    ws.new_buffer().unwrap();
    assert!(ws.can_close(1));
    ws.close(1).unwrap();
    assert_eq!(ws.open[0].view.id, first);
    assert!(!ws.can_close(0));
    ws.name_scratchpad(0, "Planned notes").unwrap();
    assert!(ws.can_close(0));
    ws.close(0).unwrap();
    assert!(!ws.closed.iter().any(|view| view.id == first));
    assert!(ws.editor.get(first).is_err());
    let path = directory.path().join("empty.txt");
    fs::write(&path, "").unwrap();
    let id = open_file(&mut ws, &path);
    ws.close(0).unwrap();
    assert_eq!(ws.open[0].view.id, id);
    assert!(ws.can_close(0));
    ws.close(0).unwrap();
    assert!(ws.editor.get(id).is_err());
    assert!(ws.closed.is_empty());
    assert_eq!(ws.recently_closed, [path.canonicalize().unwrap()]);
}

#[test]
fn scratchpad_name_survives_edits_and_legacy_restore_without_creating_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "first line");
    ws.name_scratchpad(0, "Investigation notes").unwrap();
    edit(&mut ws, "a completely different line");
    assert_eq!(ws.open[0].view.name, "Investigation notes");
    assert!(ws.open[0].page.info.path.is_none());
    save_legacy_closed(&ws, 0);
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty());
    assert!(ws.closed.is_empty() && ws.recently_closed.is_empty());
    let active = ws.active;
    assert_eq!(ws.open[active].page.text, "a completely different line");
    assert_eq!(ws.open[active].view.name, "Investigation notes");
    ws.name_scratchpad(active, "").unwrap();
    assert_eq!(ws.open[active].view.name, "a completely different line");
    assert!(!directory.path().join("Investigation notes").exists());
}

#[test]
fn recently_closed_reopens_selected_disk_file_and_retains_unselected_paths() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut paths = Vec::new();
    for name in ["first", "second", "third"] {
        let path = directory.path().join(name);
        fs::write(&path, name).unwrap();
        open_file(&mut ws, &path);
        paths.push(path.canonicalize().unwrap());
    }
    save_legacy_closed(&ws, 1);
    drop(ws);
    let (mut ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.recently_closed, paths);
    assert!(ws.closed.is_empty());
    fs::write(&paths[1], "updated second").unwrap();
    ws.reopen_at(1).unwrap();
    assert_eq!(ws.open[ws.active].page.text, "updated second");
    paths.remove(1);
    assert_eq!(ws.recently_closed, paths);
    assert!(ws.reopen_at(40).is_err());
    assert_eq!(ws.recently_closed, paths);
    ws.reopen().unwrap();
    assert_eq!(ws.open[ws.active].page.text, "third");
    assert_eq!(ws.recently_closed, paths[..1]);
}

#[test]
fn closing_a_clean_disk_file_keeps_all_restored_legacy_drafts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.txt");
    fs::write(&path, "saved text").unwrap();
    let session = directory.path().join("session");
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    for n in 0..50 {
        ws.new_buffer().unwrap();
        edit(&mut ws, &format!("unsaved note {n}"));
    }
    save_legacy_closed(&ws, 1);
    drop(ws);
    let (mut ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open.len(), 51);
    let notes: Vec<_> = ws.open.iter().map(|buffer| buffer.view.id).collect();
    let id = open_file(&mut ws, &path);
    ws.close(ws.active).unwrap();
    assert_eq!(
        ws.open
            .iter()
            .map(|buffer| buffer.view.id)
            .collect::<Vec<_>>(),
        notes
    );
    for (n, note) in ws.open[1..].iter().enumerate() {
        assert_eq!(note.page.text, format!("unsaved note {n}"));
        assert!(note.page.info.dirty);
    }
    assert!(ws.editor.get(id).is_err());
    assert!(ws.active < ws.open.len());
    assert_eq!(ws.recently_closed, [path.canonicalize().unwrap()]);
    assert_eq!(fs::read_to_string(path).unwrap(), "saved text");
}

#[test]
fn failed_reopen_keeps_the_path_and_active_draft_without_creating_a_missing_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.txt");
    fs::write(&path, "source").unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let file_id = open_file(&mut ws, &path);
    let canonical = path.canonicalize().unwrap();
    ws.close(ws.active).unwrap();
    edit(&mut ws, "active draft");
    let active_id = ws.open[ws.active].view.id;
    fs::remove_file(&path).unwrap();
    assert!(ws.reopen_at(0).is_err());
    assert!(!path.exists());
    fs::write(&path, b"binary\0data").unwrap();
    assert!(ws.reopen().is_err());
    assert_eq!(ws.recently_closed, [canonical]);
    assert_eq!(ws.open.len(), 1);
    assert_eq!(ws.open[ws.active].view.id, active_id);
    assert_eq!(ws.open[ws.active].page.text, "active draft");

    fs::write(&path, "new source").unwrap();
    ws.reopen_at(0).unwrap();
    assert!(ws.recently_closed.is_empty());
    assert_ne!(ws.open[ws.active].view.id, file_id);
    assert_eq!(ws.open[ws.active].page.text, "new source");
}

#[test]
fn scratchpad_names_are_validated_and_do_not_rename_files() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(ws.name_scratchpad(0, &"x".repeat(81)).is_err());
    assert!(ws.name_scratchpad(0, "line\nbreak").is_err());
    assert!(ws.open[0].view.custom_name.is_none());
    assert_eq!(ws.open[0].view.name, "Untitled");
    let path = directory.path().join("file.txt");
    fs::write(&path, "text").unwrap();
    let id = open_file(&mut ws, &path);
    assert!(ws.name_scratchpad(ws.active, "something else").is_err());
    let buffer = &ws.open[ws.active];
    assert_eq!(buffer.view.id, id);
    assert_eq!(buffer.view.name, "file.txt");
    assert!(buffer.view.custom_name.is_none());
    assert_eq!(
        buffer.page.info.path.as_deref(),
        path.canonicalize().unwrap().to_str()
    );
    assert_eq!(buffer.page.text, "text");
    assert!(!buffer.page.info.dirty);
    assert_eq!(fs::read_to_string(path).unwrap(), "text");
    assert!(!directory.path().join("something else").exists());
}

#[test]
fn unicode_bookmarks_wrap_and_survive_legacy_closed_draft_restore() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "λ first\nsecond\nthird\n");
    ws.open[0].view.head = 2;
    assert!(ws.toggle_bookmark(0).unwrap());
    ws.open[0].view.head = 10;
    assert!(ws.toggle_bookmark(0).unwrap());
    assert_eq!(ws.open[0].view.bookmarks[0].offset, 3);
    assert_eq!(ws.adjacent_bookmark(0, true), Some(3));
    assert_eq!(ws.adjacent_bookmark(0, false), Some(3));
    save_legacy_closed(&ws, 0);
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty());
    assert!(ws.closed.is_empty() && ws.recently_closed.is_empty());
    assert_eq!(ws.open[ws.active].view.bookmarks.len(), 2);
    ws.open[ws.active].view.head = 2;
    assert!(!ws.toggle_bookmark(ws.active).unwrap());
    assert_eq!(ws.open[ws.active].view.bookmarks.len(), 1);
}

#[test]
fn bookmarks_adjust_for_insertion_and_deletion_without_splitting_unicode() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "abc λxyz");
    ws.open[0].view.head = 5;
    ws.toggle_bookmark(0).unwrap();
    assert_eq!(ws.open[0].view.bookmarks[0].offset, 6);
    edit(&mut ws, "++abc λxyz");
    assert_eq!(ws.open[0].view.bookmarks[0].offset, 8);
    edit(&mut ws, "++abc λz");
    assert_eq!(ws.open[0].view.bookmarks[0].offset, 8);
    edit(&mut ws, "z");
    assert_eq!(ws.open[0].view.bookmarks[0].offset, 0);
}

#[test]
fn old_session_without_new_metadata_still_restores() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "old session");
    ws.checkpoint().unwrap();
    drop(ws);
    let path = directory.path().join("session.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let view = json["open"][0]["view"].as_object_mut().unwrap();
    view.remove("customName");
    view.remove("bookmarks");
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty());
    assert_eq!(ws.open[0].page.text, "old session");
    assert!(ws.open[0].view.bookmarks.is_empty());
}

#[test]
fn cpp_and_cuda_extensions_share_the_native_lexer() {
    use hedit::{
        syntax::{highlight_language, Language},
        theme::{Role, Theme},
    };

    let theme = Theme::default();
    let source = "#include <stdio.h>\n";
    for (name, expected) in [
        ("main.c", Language::C),
        ("types.h", Language::C),
        ("code.CPP", Language::Cpp),
        ("detail.hxx", Language::Cpp),
        ("kernel.CU", Language::Cuda),
        ("device.cuh", Language::Cuda),
        ("legacy.mm", Language::ObjectiveC),
    ] {
        let language = Language::detect(name);
        assert_eq!(language, expected, "{name}");
        let layout = highlight_language(source, 12.0, f32::INFINITY, language, &theme);
        assert_eq!(layout.text, source, "{name}");
        let directive = &layout.sections[0];
        assert_eq!(
            &source[directive.byte_range.start.0..directive.byte_range.end.0],
            "#include",
            "{name}"
        );
        assert_eq!(
            directive.format.color,
            theme.color(Role::Preprocessor).color(),
            "{name}"
        );
    }
    assert_eq!(
        hedit::syntax::Language::detect("output.log"),
        hedit::syntax::Language::Log
    );
    assert_eq!(hedit::syntax::Language::detect("main.cpp").label(), "C++");
    assert_eq!(hedit::syntax::Language::detect("kernel.cu").label(), "CUDA");
}

#[test]
fn recently_closed_keeps_the_ten_most_recent_distinct_paths_across_restarts() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut paths = Vec::new();
    for n in 0..55 {
        let path = directory.path().join(format!("saved-{n:02}.txt"));
        fs::write(&path, "saved text").unwrap();
        paths.push(path.canonicalize().unwrap());
        let id = open_file(&mut ws, &path);
        ws.close(ws.active).unwrap();
        assert!(ws.editor.get(id).is_err());
    }
    assert!(ws.closed.is_empty());
    assert_eq!(ws.recently_closed, paths[45..]);
    let mut expected = paths.split_off(45);
    let reopened = expected.remove(2);
    open_file(&mut ws, &reopened);
    assert_eq!(ws.recently_closed, expected);
    ws.close(ws.active).unwrap();
    expected.push(reopened);
    assert_eq!(ws.recently_closed, expected);
    for n in 0..55 {
        assert_eq!(
            fs::read_to_string(directory.path().join(format!("saved-{n:02}.txt"))).unwrap(),
            "saved text"
        );
    }
    ws.checkpoint().unwrap();
    drop(ws);
    let (ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ws.closed.is_empty());
    assert_eq!(ws.recently_closed, expected);
}
