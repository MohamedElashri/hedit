use hedit::{
    document::{Document, PAGE_SIZE, SMALL_LIMIT},
    session::SessionView,
    workspace::{splice, Workspace},
    Editor,
};
use std::{fs, io::Write};

#[test]
fn an_empty_ssh_manifest_has_no_content_to_hydrate() {
    let mut document = Document::remote_manifest(
        1,
        "hedit-ssh://empty-manifest/empty.ipynb".into(),
        0,
        7,
        false,
        "UTF-8".into(),
        false,
    )
    .unwrap();
    assert!(document.unloaded_page().is_none());
    let page = document.page(0).unwrap();
    assert_eq!(page.info.revision, 7);
    assert!(page.text.is_empty());
}

fn edit(workspace: &mut Workspace, text: &str) {
    let index = workspace.active;
    let old = workspace.open[index].page.text.clone();
    workspace.open[index].page.text = text.to_owned();
    workspace.edit(index, &old).unwrap();
}

#[test]
fn an_encoding_save_failure_recovers_edits_with_fresh_undo() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy.txt");
    let original = hedit::text_encoding::encode("café\r\n", "windows-1252", false).unwrap();
    fs::write(&path, &original).unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let mut document =
        Document::open_with_encoding(workspace.editor.id(), &path, "windows-1252").unwrap();
    let page = document.page(0).unwrap();
    workspace.add(document, page).unwrap();
    edit(&mut workspace, "café λ\r\n");
    let shared = workspace
        .editor
        .get(workspace.open[workspace.active].view.id)
        .unwrap();
    assert!(shared.lock().unwrap().save(None).is_err());
    assert!(shared.lock().unwrap().info().dirty);
    assert_eq!(fs::read(&path).unwrap(), original);
    workspace.checkpoint().unwrap();
    drop(shared);
    drop(workspace);
    let (workspace, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let shared = workspace
        .editor
        .get(workspace.open[workspace.active].view.id)
        .unwrap();
    let mut document = shared.lock().unwrap();
    assert_eq!(document.text(1024).unwrap(), "café λ\r\n");
    assert!(document.info().dirty);
    document.set_encoding("UTF-8").unwrap();
    document.save(None).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "café λ\r\n");
    let revision = document.info().revision;
    let page = document.history(false, 0, revision).unwrap();
    assert_eq!(page.info.encoding, "windows-1252");
    assert!(page.info.dirty);
    let revision = document.info().revision;
    let page = document.history(false, 0, revision).unwrap();
    assert_eq!(page.text, "café λ\r\n");
    assert_eq!(page.info.revision, revision);
}

#[test]
fn untitled_and_closed_buffers_survive_restarts_and_keep_selection() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "notes kept for days\nαβγ\n");
    ws.open[0].view.anchor = 3;
    ws.open[0].view.head = 7;
    ws.new_buffer().unwrap();
    edit(&mut ws, "second unsaved snippet");
    let mut legacy = ws.view();
    legacy.closed.push(legacy.open.remove(0));
    ws.store.save(&ws.editor, legacy).unwrap();
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[0].page.text, "second unsaved snippet");
    assert!(ws.open[0].page.info.path.is_none());
    assert!(ws.closed.is_empty());
    ws.active = 1;
    assert_eq!(ws.open[ws.active].page.text, "notes kept for days\nαβγ\n");
    assert_eq!(
        (ws.open[ws.active].view.anchor, ws.open[ws.active].view.head),
        (3, 7)
    );
}

#[test]
fn restoring_legacy_untitled_labels_uses_the_current_open_tabs() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    ws.new_buffer().unwrap();
    ws.new_buffer().unwrap();
    ws.name_scratchpad(2, "Untitled 99").unwrap();
    edit(&mut ws, "Recovered draft");
    let mut session = ws.view();
    session.open[0].name = "Untitled 527".into();
    session.open[1].name = "Untitled 612".into();
    let first = session.open[0].id;
    let second = session.open[1].id;
    ws.store.save(&ws.editor, session).unwrap();
    drop(ws);

    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[0].view.name, "Untitled 1");
    assert_eq!(ws.open[1].view.name, "Untitled 2");
    assert_eq!(ws.open[2].view.name, "Untitled 99");
    assert_eq!(ws.open[2].page.text, "Recovered draft");
    assert_eq!(ws.open[1].view.id, second);
    ws.close(1).unwrap();
    assert_eq!(ws.open[0].view.name, "Untitled");
    assert_eq!(ws.open[0].view.id, first);
}

#[test]
fn discarding_restored_edits_does_not_reuse_old_checkpoint_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    fs::write(&path, "original\n").unwrap();
    let session = directory.path().join("session");
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(0).unwrap();
    ws.add(doc, page).unwrap();
    edit(&mut ws, "saved edits\n");
    let id = ws.open[ws.active].view.id;
    ws.open[ws.active].page.info = ws
        .editor
        .get(id)
        .unwrap()
        .lock()
        .unwrap()
        .save(None)
        .unwrap();
    ws.checkpoint().unwrap();
    drop(ws);

    let (mut ws, errors) = Workspace::restore(session.clone()).unwrap();
    assert!(errors.is_empty());
    // The clean checkpoint must not retain an undo copy of the saved text.
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(session.join("session.json")).unwrap()).unwrap();
    let saved = &manifest["open"][ws.active]["document"];
    assert_eq!(
        saved["path"],
        path.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(saved["buffer"].is_null() && saved["pieces"].is_null());
    assert!(saved.get("history").is_none());
    ws.checkpoint().unwrap();
    edit(&mut ws, "discard these edits\n");
    let shared = ws.editor.get(ws.open[ws.active].view.id).unwrap();
    let page = shared.lock().unwrap().discard_changes().unwrap();
    ws.open[ws.active].set_page(page);
    ws.checkpoint().unwrap();
    drop(shared);
    drop(ws);

    let (ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty());
    let shared = ws.editor.get(ws.open[ws.active].view.id).unwrap();
    let mut doc = shared.lock().unwrap();
    let revision = doc.info().revision;
    assert_eq!(
        doc.history(false, 0, revision).unwrap().text,
        "saved edits\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "saved edits\n");
}

#[test]
fn legacy_clean_copies_only_become_drafts_when_the_original_is_unavailable_or_changed() {
    for change in ["unchanged", "changed", "missing"] {
        let directory = tempfile::tempdir().unwrap();
        let session = directory.path().join("session");
        let path = directory.path().join("saved.txt");
        fs::write(&path, "original text").unwrap();
        let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
        let mut doc = Document::open(ws.editor.id(), &path).unwrap();
        // Produce an independent recovery source with the original disk stamp.
        doc.preserve_as_unsaved().unwrap();
        let page = doc.page(0).unwrap();
        ws.add(doc, page).unwrap();
        ws.checkpoint().unwrap();
        let index = ws.active;
        drop(ws);
        let manifest = session.join("session.json");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        let record = &mut saved["open"][index]["document"];
        assert!(record["buffer"].is_string());
        record["dirty"] = false.into();
        record["history"] = serde_json::json!({
            "undo": [], "redo": [], "version": 1, "saved_version": 1
        });
        fs::write(&manifest, serde_json::to_vec(&saved).unwrap()).unwrap();
        match change {
            "changed" => fs::write(&path, "newer disk text").unwrap(),
            "missing" => fs::remove_file(&path).unwrap(),
            _ => {}
        }

        let dirty = change != "unchanged";
        for _ in 0..2 {
            let (ws, errors) = Workspace::restore(session.clone()).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            let page = &ws.open[ws.active].page;
            assert_eq!(page.text, "original text");
            assert_eq!(page.info.dirty, dirty);
            if dirty {
                let shared = ws.editor.get(page.info.id).unwrap();
                let mut doc = shared.lock().unwrap();
                assert!(doc.save(None).is_err());
                assert_eq!(doc.text(1024).unwrap(), "original text");
            }
            ws.checkpoint().unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
            let record = &saved["open"][ws.active]["document"];
            assert_eq!(record["dirty"], dirty);
            assert_eq!(record["buffer"].is_string(), dirty);
            assert!(record.get("history").is_none());
        }
        match change {
            "changed" => assert_eq!(fs::read_to_string(path).unwrap(), "newer disk text"),
            "missing" => assert!(!path.exists()),
            _ => assert_eq!(fs::read_to_string(path).unwrap(), "original text"),
        }
    }
}

#[test]
fn failed_discard_keeps_edits_and_undo_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    fs::write(&path, "original\n").unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    let info = doc
        .replace(0, doc.info().size, "edited\n".into(), 0)
        .unwrap();
    fs::remove_file(path).unwrap();
    assert!(doc.discard_changes().is_err());
    assert_eq!(doc.page(0).unwrap().text, "edited\n");
    assert_eq!(doc.info().revision, info.revision);
    assert!(doc.info().dirty);
    assert_eq!(
        doc.history(false, 0, info.revision).unwrap().text,
        "original\n"
    );
}

#[test]
fn second_process_cannot_write_the_same_session() {
    let directory = tempfile::tempdir().unwrap();
    let (ws, _) = Workspace::restore(directory.path().into()).unwrap();
    ws.checkpoint().unwrap();
    assert!(Workspace::restore(directory.path().into()).is_err());
    drop(ws);
    assert!(Workspace::restore(directory.path().into()).is_ok());
}

#[test]
fn session_restore_rejects_a_hard_linked_lock() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("notes.txt");
    fs::write(&original, b"keep these bytes").unwrap();
    fs::hard_link(&original, directory.path().join("session.lock")).unwrap();

    assert!(Workspace::restore(directory.path().into()).is_err());
    assert_eq!(fs::read(original).unwrap(), b"keep these bytes");
    assert!(!directory.path().join("session.json").exists());
}

#[test]
fn invalid_checkpoint_leaves_previous_manifest_intact() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "checkpointed");
    ws.checkpoint().unwrap();
    let previous = fs::read(directory.path().join("session.json")).unwrap();
    let mut view = ws.view();
    view.open.push(view.open[0].clone());
    assert!(ws.store.save(&ws.editor, view).is_err());
    assert_eq!(
        fs::read(directory.path().join("session.json")).unwrap(),
        previous
    );
}

#[test]
fn session_checkpoint_and_archive_leave_unrelated_buffer_directories_alone() {
    let directory = tempfile::tempdir().unwrap();
    let unrelated = directory.path().join("buffers-backup");
    fs::create_dir(&unrelated).unwrap();
    let notes = unrelated.join("notes.txt");
    fs::write(&notes, "kept in the original directory").unwrap();

    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "a recovery buffer");
    ws.checkpoint().unwrap();
    assert!(notes.exists());
    drop(ws);

    fs::write(directory.path().join("session.json"), "invalid").unwrap();
    let (_, warnings) = Workspace::restore(directory.path().into()).unwrap();
    assert!(!warnings.is_empty());
    assert_eq!(
        fs::read_to_string(notes).unwrap(),
        "kept in the original directory"
    );
}

#[test]
fn an_unrelated_archive_directory_with_a_non_marker_does_not_move_the_live_session() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "live draft");
    ws.checkpoint().unwrap();
    drop(ws);

    let unrelated = directory.path().join("preserved-notes");
    fs::create_dir_all(unrelated.join("preserving")).unwrap();
    let (ws, warnings) = Workspace::restore(directory.path().into()).unwrap();

    assert!(warnings.is_empty());
    assert_eq!(ws.open[0].page.text, "live draft");
    assert!(unrelated.join("preserving").is_dir());
    assert!(!unrelated.join("session.json").exists());
}

#[cfg(unix)]
#[test]
fn a_dangling_session_manifest_is_archived_without_creating_its_target() {
    let directory = tempfile::tempdir().unwrap();
    let manifest = directory.path().join("session.json");
    let target = directory.path().join("missing-manifest");
    std::os::unix::fs::symlink(&target, &manifest).unwrap();

    let (ws, warnings) = Workspace::restore(directory.path().into()).unwrap();
    assert!(!warnings.is_empty());
    ws.checkpoint().unwrap();
    assert!(fs::symlink_metadata(&manifest).unwrap().is_file());
    assert!(!target.exists());
}

#[test]
fn corrupt_latest_manifest_falls_back_without_deleting_newer_buffers() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "previous generation");
    ws.checkpoint().unwrap();
    edit(&mut ws, "latest generation");
    ws.checkpoint().unwrap();
    fs::write(directory.path().join("session.json"), "{broken").unwrap();
    drop(ws);
    let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(!errors.is_empty());
    assert_eq!(ws.open[0].page.text, "previous generation");
    ws.checkpoint().unwrap();
    let generations: Vec<_> = fs::read_dir(directory.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("buffers-"))
        .collect();
    assert!(generations
        .iter()
        .flat_map(|g| fs::read_dir(g.path()).unwrap().flatten())
        .any(|e| fs::read_to_string(e.path()).is_ok_and(|s| s == "latest generation")));
}

#[test]
fn fallback_restores_the_backup_when_the_primary_manifest_is_a_directory() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "previous generation");
    ws.checkpoint().unwrap();
    edit(&mut ws, "latest generation");
    ws.checkpoint().unwrap();
    drop(ws);

    let primary = directory.path().join("session.json");
    fs::rename(&primary, directory.path().join("saved-latest.json")).unwrap();
    fs::create_dir(&primary).unwrap();
    fs::write(primary.join("notes.txt"), "preserve this entry").unwrap();

    let (ws, warnings) = Workspace::restore(directory.path().into()).unwrap();
    assert!(warnings
        .iter()
        .any(|message| message.contains("previous checkpoint")));
    assert_eq!(ws.open[0].page.text, "previous generation");
    let mut archives = fs::read_dir(directory.path().join("preserved-manifests")).unwrap();
    let archived = archives.next().unwrap().unwrap().path();
    assert!(archives.next().is_none());
    assert_eq!(
        fs::read_to_string(archived.join("session.json").join("notes.txt")).unwrap(),
        "preserve this entry"
    );
    ws.checkpoint().unwrap();
    assert!(primary.is_file());
}

#[test]
fn checkpoint_keeps_the_previous_manifest_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "previous generation");
    ws.checkpoint().unwrap();

    let primary = directory.path().join("session.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&primary).unwrap()).unwrap();
    manifest["additionalMetadata"] = serde_json::json!({"note": "kept for recovery"});
    let previous = serde_json::to_vec_pretty(&manifest).unwrap();
    fs::write(&primary, &previous).unwrap();

    edit(&mut ws, "latest generation");
    ws.checkpoint().unwrap();
    let backup = fs::read(directory.path().join("session.previous.json")).unwrap();
    assert!(backup == previous, "backup changed the original manifest");
}

#[test]
fn corrupt_only_manifest_is_archived_with_its_buffers() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "rescue me");
    ws.checkpoint().unwrap();
    drop(ws);
    let manifest = directory.path().join("session.json");
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let buffer = saved["open"][0]["document"]["buffer"].as_str().unwrap();
    fs::write(&manifest, "invalid").unwrap();
    let (_, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(!errors.is_empty());
    let archive = fs::read_dir(directory.path())
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("preserved-"))
        .unwrap();
    assert_eq!(
        fs::read(archive.path().join("session.json")).unwrap(),
        b"invalid"
    );
    assert_eq!(fs::read(archive.path().join(buffer)).unwrap(), b"rescue me");
}

#[test]
fn missing_recovery_buffer_is_retained_in_future_manifests() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "not silently forgotten");
    ws.checkpoint().unwrap();
    drop(ws);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.path().join("session.json")).unwrap()).unwrap();
    let path = manifest["open"][0]["document"]["buffer"].as_str().unwrap();
    fs::remove_file(directory.path().join(path)).unwrap();
    let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(!errors.is_empty());
    ws.checkpoint().unwrap();
    let updated: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.path().join("session.json")).unwrap()).unwrap();
    assert!(updated["open"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tab| tab["document"]["buffer"].as_str() == Some(path)));
}

#[test]
fn damaged_undo_history_does_not_hide_intact_open_or_closed_notes() {
    for closed in [false, true] {
        for damage in ["missing", "truncated", "metadata"] {
            let directory = tempfile::tempdir().unwrap();
            let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
            edit(&mut ws, "earlier text");
            edit(&mut ws, "latest notes λ\n");
            let mut view = ws.view();
            if closed {
                view.closed.push(view.open.remove(ws.active));
            }
            ws.store.save(&ws.editor, view).unwrap();
            drop(ws);
            let manifest = directory.path().join("session.json");
            let mut saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
            let tab = &mut saved[if closed { "closed" } else { "open" }][0];
            let buffer = tab["document"]["buffer"].as_str().unwrap();
            let source = std::path::Path::new(buffer).with_file_name("earlier.txt");
            let size = if damage == "metadata" {
                33 * 1024 * 1024
            } else {
                12
            };
            if damage != "missing" {
                fs::write(
                    directory.path().join(&source),
                    if damage == "truncated" {
                        ""
                    } else {
                        "earlier text"
                    },
                )
                .unwrap();
            }
            tab["document"]["history"] = serde_json::json!({
                "undo":[{"pieces":[{"buffer":source,"start":0,"len":12}],
                    "size":size,"version":1,"offset":0,"eol":"LF","encoding":"UTF-8","bom":false}],
                "redo":[],"version":2,"saved_version":0
            });
            fs::write(&manifest, serde_json::to_vec(&saved).unwrap()).unwrap();
            let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            assert!(ws.closed.is_empty());
            assert_eq!(ws.open.len(), 1);
            assert_eq!(ws.open[ws.active].page.text, "latest notes λ\n", "{damage}");
            assert!(ws.open[ws.active].page.info.dirty);
            // Future checkpoints must not reattach the damaged history.
            ws.checkpoint().unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
            assert!(saved["open"][0]["document"].get("history").is_none());
            drop(ws);
            let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(ws.open[ws.active].page.text, "latest notes λ\n");
        }
    }
}

#[test]
fn legacy_closed_history_restores_all_snippets_once_as_open_tabs() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    for n in 0..75 {
        edit(&mut ws, &format!("snippet {n} \u{03bb}"));
        ws.new_buffer().unwrap();
    }
    let mut view = ws.view();
    view.closed.extend(view.open.drain(..75));
    ws.store.save(&ws.editor, view).unwrap();
    drop(ws);
    for _ in 0..2 {
        let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(ws.open.len(), 76);
        assert!(ws.open[ws.active].page.text.is_empty());
        for n in 0..75 {
            assert_eq!(ws.open[n + 1].page.text, format!("snippet {n} \u{03bb}"));
        }
        assert!(ws.closed.is_empty());
        assert!(ws.recently_closed.is_empty());
        ws.checkpoint().unwrap();
    }
}

#[test]
fn small_buffer_has_backend_undo_and_redo_and_tracks_saved_state() {
    let directory = tempfile::tempdir().unwrap();
    let mut doc = Document::empty(1);
    doc.replace(0, 0, "abc".into(), 0).unwrap();
    doc.save(Some(directory.path().join("note.txt"))).unwrap();
    let rev = doc.info().revision;
    doc.replace(1, 2, "λ".into(), rev).unwrap();
    let page = doc.history(false, 0, doc.info().revision).unwrap();
    assert_eq!(page.text, "abc");
    assert!(!page.info.dirty);
    let page = doc.history(true, 0, doc.info().revision).unwrap();
    assert_eq!(page.text, "aλc");
    assert!(page.info.dirty);
}

#[test]
fn a_stale_widget_hint_preserves_edits_outside_the_hinted_range() {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    workspace.open[0].page.text = "abcde".into();
    workspace.edit(0, "").unwrap();
    workspace.open[0].page.text = "XbYdZ".into();
    workspace
        .edit_with_splice(0, "abcde", None, Some((2, 3, 3)))
        .unwrap();
    let document = workspace.editor.get(workspace.open[0].view.id).unwrap();
    assert_eq!(document.lock().unwrap().page(0).unwrap().text, "XbYdZ");
}

#[test]
fn editing_identical_text_does_not_dirty_a_buffer_or_create_a_revision() {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    let revision = workspace.open[0].page.info.revision;
    workspace.edit(0, "").unwrap();
    assert_eq!(workspace.open[0].page.info.revision, revision);
    assert!(!workspace.open[0].page.info.dirty);
}

#[test]
fn block_comparison_preserves_exact_utf8_splices_across_alignment_boundaries() {
    let old = "line 🦀 שלום\r\n".repeat(100);
    let positions: Vec<_> = old
        .char_indices()
        .map(|(i, _)| i)
        .chain([old.len()])
        .collect();
    for a in (0..positions.len()).step_by(17) {
        for length in [0, 1, 7, 64, 127] {
            let b = (a + length).min(positions.len() - 1);
            for insertion in ["", "x", "🦀\r\nשלום"] {
                let mut new = old.clone();
                new.replace_range(positions[a]..positions[b], insertion);
                let (start, end, inserted) = splice(&old, &new);
                let mut result = old.clone();
                result.replace_range(start..end, inserted);
                assert_eq!(result, new);
                // Compare the original scalar reference, including minimality.
                let mut prefix = old
                    .bytes()
                    .zip(new.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
                    prefix -= 1;
                }
                let mut suffix = old[prefix..]
                    .bytes()
                    .rev()
                    .zip(new[prefix..].bytes().rev())
                    .take_while(|(a, b)| a == b)
                    .count();
                while !old.is_char_boundary(old.len() - suffix)
                    || !new.is_char_boundary(new.len() - suffix)
                {
                    suffix -= 1;
                }
                assert_eq!(
                    (start, end, inserted),
                    (prefix, old.len() - suffix, &new[prefix..new.len() - suffix])
                );
            }
        }
    }
}

#[test]
fn minimal_splices_do_not_split_unicode_scalars() {
    for (old, new) in [
        ("αβγ", "αδγ"),
        ("🐈 old", "🐈 new"),
        ("é", "ê"),
        ("", "hello"),
        ("delete", ""),
        ("same", "same"),
    ] {
        let (start, end, replacement) = splice(old, new);
        let mut actual = old.to_owned();
        actual.replace_range(start..end, replacement);
        assert_eq!(actual, new);
    }
}

#[test]
fn stale_edits_and_external_changes_cannot_overwrite_data() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.log");
    fs::write(&path, "original\n").unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    doc.replace(0, 0, "notes ".into(), 0).unwrap();
    assert!(doc.replace(0, 0, "stale".into(), 0).is_err());
    fs::write(&path, "new external content\n").unwrap();
    assert!(doc.save(None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "new external content\n");
    doc.save(Some(directory.path().join("rescued.log")))
        .unwrap();
    assert_eq!(
        fs::read_to_string(directory.path().join("rescued.log")).unwrap(),
        "notes original\n"
    );
}

#[test]
fn new_named_buffer_does_not_clobber_a_file_created_later() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("new.txt");
    let mut doc = Document::open_or_new(1, &path).unwrap();
    doc.replace(0, 0, "mine".into(), 0).unwrap();
    fs::write(&path, "theirs").unwrap();
    assert!(doc.save(None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
}

#[test]
fn atomic_save_preserves_bom_crlf_and_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("windows.log");
    fs::write(&path, b"\xef\xbb\xbffirst\r\nsecond\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let mut doc = Document::open(1, &path).unwrap();
    assert_eq!(doc.info().eol, "CRLF");
    doc.replace(0, 5, "edited".into(), 0).unwrap();
    doc.save(None).unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        b"\xef\xbb\xbfedited\r\nsecond\r\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}

#[test]
fn multi_gigabyte_open_uses_bounded_pages() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("huge.log");
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(&vec![b'a'; 1024 * 1024]).unwrap();
    file.set_len(3 * 1024 * 1024 * 1024).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    let page = doc.page(0).unwrap();
    assert!(page.info.paged);
    assert_eq!(page.info.size, 3 * 1024 * 1024 * 1024);
    assert_eq!(page.text.len(), PAGE_SIZE as usize);
    assert!(page.text.bytes().all(|byte| byte == b'a'));
    let (first, cursor) = doc.page_at_location(1, 1).unwrap();
    assert_eq!((first.start, cursor), (0, 0));
    assert_eq!(first.text, page.text);
}

#[test]
fn opening_a_deep_location_maps_utf16_to_a_bounded_page_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.txt");
    let mut file = fs::File::create(&path).unwrap();
    let prefix = "log line\r\n".repeat(300_000);
    file.write_all(prefix.as_bytes()).unwrap();
    file.write_all("a\u{1d11e}b\r\n".as_bytes()).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    let (page, cursor) = doc.page_at_location(300_001, 4).unwrap();
    assert!(page.start > 0);
    assert!(page.text.len() as u64 <= PAGE_SIZE);
    assert_eq!(page.text.chars().nth(cursor), Some('b'));
    assert_eq!(page.cursor_at(prefix.len() as u64 + 5).unwrap(), cursor);
    assert!(page.cursor_at(prefix.len() as u64 + 2).is_err());
    assert!(page.cursor_at(page.start - 1).is_err());
    assert!(page.cursor_at(page.end + 1).is_err());
    assert!(doc.page_at_location(0, 1).is_err());
}

#[test]
fn failed_read_while_locating_an_undo_cursor_keeps_the_edit_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad-tail.txt");
    let mut bytes = vec![b'a'; SMALL_LIMIT as usize + 1];
    bytes[PAGE_SIZE as usize + 8] = 0xff;
    fs::write(&path, bytes).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    let revision = doc
        .replace(0, 0, "edit".into(), doc.revision())
        .unwrap()
        .revision;
    let error = doc
        .history_at_cursor(false, 0, revision, PAGE_SIZE as usize + 1)
        .err()
        .expect("bad second page");
    assert!(error.contains("UTF-8"), "{error}");
    assert_eq!(doc.revision(), revision);
    assert!(doc.page(0).unwrap().text.starts_with("edit"));
    let undo = doc.history(false, 0, revision).unwrap();
    assert!(!undo.info.dirty);
    assert!(undo.text.starts_with("aaaa"));
}

#[test]
fn paged_undo_restores_the_page_that_owns_the_selection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.log");
    fs::write(&path, "0123456789abcdef".repeat(200_000)).unwrap();
    let (mut ws, _) = Workspace::restore(dir.path().join("session")).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(PAGE_SIZE).unwrap();
    assert!(page.info.paged);
    let original = page.text.clone();
    let id = doc.id;
    ws.add(doc, page).unwrap();
    let mut edited = original.clone();
    edited.replace_range(edited.len() - 8.., "x");
    edit(&mut ws, &edited);

    let shared = ws.editor.get(id).unwrap();
    let mut doc = shared.lock().unwrap();
    let revision = doc.revision();
    assert_eq!(doc.history_splice(false).unwrap().start, 2 * PAGE_SIZE - 8);
    let undo = doc.history(false, PAGE_SIZE, revision).unwrap();
    assert_eq!(undo.start, PAGE_SIZE);
    assert_eq!(undo.text, original);
    assert!(!undo.info.dirty);
    let redo = doc.history(true, undo.start, undo.info.revision).unwrap();
    assert_eq!(redo.start, PAGE_SIZE);
    assert!(redo.text.starts_with(&edited));
    assert_eq!(redo.info.size, undo.info.size - 7);
    assert!(redo.info.dirty);
}

#[test]
fn paged_redo_reuses_the_backup_source_but_only_while_it_exists() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let path = dir.path().join("large.log");
    let original = "test\n".repeat(500_000);
    fs::write(&path, &original).unwrap();
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(0).unwrap();
    let id = doc.id;
    ws.add(doc, page).unwrap();
    let mut edited = ws.open[ws.active].page.text.clone();
    edited.insert_str(0, "added\n");
    edit(&mut ws, &edited);
    let disk_buffer = || {
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(session.join("session.json")).unwrap()).unwrap();
        let pieces = &manifest["open"][1]["document"]["pieces"];
        assert_eq!(pieces[1]["len"], original.len());
        session.join(pieces[1]["buffer"].as_str().unwrap())
    };
    let history = |ws: &mut Workspace, redo| {
        let shared = ws.editor.get(id).unwrap();
        let mut doc = shared.lock().unwrap();
        let revision = doc.revision();
        let page = doc.history(redo, 0, revision).unwrap();
        drop(doc);
        assert_eq!(page.info.dirty, redo);
        ws.open[ws.active].set_page(page);
        ws.checkpoint().unwrap();
    };
    ws.checkpoint().unwrap();
    let first = disk_buffer();
    history(&mut ws, false);
    assert!(first.exists());
    history(&mut ws, true);
    assert_eq!(disk_buffer(), first);

    // Two clean checkpoints rotate the private source out of both manifests.
    history(&mut ws, false);
    ws.checkpoint().unwrap();
    history(&mut ws, true);
    assert_ne!(disk_buffer(), first);
    // The open handle can still read the right bytes even if the private
    // path is replaced by a different file of the same size.
    #[cfg(unix)]
    {
        let cached = disk_buffer();
        history(&mut ws, false);
        fs::rename(&cached, dir.path().join("moved")).unwrap();
        fs::write(&cached, "x".repeat(original.len())).unwrap();
        history(&mut ws, true);
        assert_ne!(disk_buffer(), cached);
    }
    drop(ws);
    fs::write(&path, "changed externally").unwrap();
    let (ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let doc = ws.editor.get(ws.open[ws.active].view.id).unwrap();
    let restored = doc.lock().unwrap().text(original.len() as u64 + 6).unwrap();
    assert!(restored.strip_prefix("added\n") == Some(original.as_str()));
}

#[test]
fn saved_paged_file_reopens_from_disk_without_copying_live_undo() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.log");
    let session = dir.path().join("session");
    fs::write(&path, "original\n".repeat(300_000)).unwrap();
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    doc.replace(0, 8, "edited".into(), 0).unwrap();
    doc.save(None).unwrap();
    let page = doc.page(0).unwrap();
    assert!(page.info.paged && !page.info.dirty);
    let id = doc.id;
    ws.add(doc, page).unwrap();
    ws.checkpoint().unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(session.join("session.json")).unwrap()).unwrap();
    let saved = &manifest["open"][1]["document"];
    assert_eq!(saved["paged"], true);
    assert!(saved["buffer"].is_null() && saved["pieces"].is_null() && saved["history"].is_null());
    {
        let shared = ws.editor.get(id).unwrap();
        let mut doc = shared.lock().unwrap();
        let revision = doc.revision();
        assert!(doc
            .history(false, 0, revision)
            .unwrap()
            .text
            .starts_with("original\n"));
    }
    drop(ws);
    fs::write(&path, "changed after exit\n").unwrap();
    let (ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[ws.active].page.text, "changed after exit\n");
}

#[test]
fn invalidated_page_edit_is_rescued_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session");
    let path = dir.path().join("large.log");
    fs::write(&path, "record\n".repeat(400_000)).unwrap();
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(PAGE_SIZE).unwrap();
    let old = page.text.clone();
    ws.add(doc, page).unwrap();
    let index = ws.active;
    ws.open[index].page.text.insert_str(0, "my edit\n");
    ws.open[index].pending_selection = Some(vec![]);
    fs::write(&path, "external change").unwrap();
    let warning = ws.commit_page_edit(index, old.clone(), None).unwrap();
    assert!(warning.is_some());
    assert_eq!(ws.open[index].page.text, old);
    assert!(ws.open[index].pending_selection.is_none());
    assert_ne!(ws.active, index);
    assert!(ws.open[ws.active].page.info.path.is_none());
    ws.checkpoint().unwrap();
    drop(ws);
    let (ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[ws.active].page.text, format!("my edit\n{old}"));
    assert_eq!(fs::read_to_string(path).unwrap(), "external change");
}

#[test]
fn paged_edits_recover_even_after_original_file_disappears() {
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("session");
    let path = directory.path().join("big.log");
    let mut content = "log record\n".repeat(SMALL_LIMIT as usize / 10 + 100);
    content.push_str("last record\n");
    fs::write(&path, &content).unwrap();
    let (mut ws, _) = Workspace::restore(session.clone()).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(0).unwrap();
    ws.add(doc, page).unwrap();
    let mut edited = ws.open[ws.active].page.text.clone();
    edited.insert_str(0, "kept\n");
    edit(&mut ws, &edited);
    ws.checkpoint().unwrap();
    fs::remove_file(path).unwrap();
    drop(ws);
    let (ws, errors) = Workspace::restore(session).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let buffer = &ws.open[ws.active];
    assert!(buffer.page.text.starts_with("kept\n"));
    let size = content.len() as u64 + 5;
    assert_eq!(buffer.page.info.size, size);
    let document = ws.editor.get(buffer.view.id).unwrap();
    let recovered = document.lock().unwrap().text(size).unwrap();
    assert!(
        recovered.strip_prefix("kept\n") == Some(content.as_str()),
        "every page must retain the original text after the recovered edit"
    );
}

#[test]
fn rejects_binary_and_malformed_encodings() {
    let directory = tempfile::tempdir().unwrap();
    for bytes in [vec![0, 1, 2], vec![0xff, 0xfe, 1], vec![0xff, b'a']] {
        let path = directory.path().join("binary");
        fs::write(&path, bytes).unwrap();
        assert!(Document::open(1, &path).is_err());
    }
}

#[test]
fn global_search_finds_a_match_crossing_io_boundary() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("search.log");
    let mut text = "x".repeat(1024 * 1024 - 2);
    text.push_str("needle");
    text.push_str(&"x".repeat(1024 * 1024 + 10));
    fs::write(&path, text).unwrap();
    let doc = Document::open(1, &path).unwrap();
    let offset = 1024 * 1024 - 2;
    assert_eq!(
        doc.find_literal("needle", 0, false, || false).unwrap(),
        Some((offset, 1))
    );
    assert_eq!(
        doc.find_literal("needle", offset + 6, true, || false)
            .unwrap(),
        Some((offset, 1))
    );
}

#[test]
fn session_rejects_recovery_path_traversal() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    edit(&mut ws, "test");
    ws.checkpoint().unwrap();
    drop(ws);
    let path = directory.path().join("session.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["open"][0]["document"]["buffer"] = "../../secret".into();
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let (_, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors
        .iter()
        .any(|e| e.contains("Invalid session buffer path")));
}

#[test]
fn save_before_restore_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = hedit::session::SessionStore::new(directory.path().into());
    let editor = Editor::default();
    assert!(store
        .save(
            &editor,
            SessionView {
                pane_views: None,
                project_path: None,
                recently_closed: vec![],
                open: vec![],
                closed: vec![],
                active: None,
                secondary: None,
                folder: None,
                folders: vec![]
            }
        )
        .is_err());
}

#[test]
fn an_externally_growing_clean_log_does_not_block_scratch_recovery() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("growing.log");
    fs::write(&path, "record\n".repeat(SMALL_LIMIT as usize / 7 + 100)).unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(0).unwrap();
    ws.add(doc, page).unwrap();
    ws.checkpoint().unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"new record\n")
        .unwrap();
    ws.new_buffer().unwrap();
    edit(&mut ws, "scratch text");
    ws.checkpoint().unwrap();
    drop(ws);
    let (ws, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[ws.active].page.text, "scratch text");
}

#[test]
fn crash_writer_fixture() {
    let Some(directory) = std::env::var_os("HEDIT_TEST_CRASH_DIRECTORY") else {
        return;
    };
    let (mut ws, _) = Workspace::restore(directory.into()).unwrap();
    edit(&mut ws, "checkpoint survives a killed process");
    ws.checkpoint().unwrap();
    println!("checkpoint complete");
    std::io::stdout().flush().unwrap();
    loop {
        std::thread::park();
    }
}

#[test]
fn checkpoint_survives_actual_process_kill() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    let directory = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_writer_fixture", "--nocapture"])
        .env("HEDIT_TEST_CRASH_DIRECTORY", directory.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let reader = BufReader::new(child.stdout.take().unwrap());
    let mut checkpointed = false;
    for line in reader.lines().take(20) {
        if line.unwrap().contains("checkpoint complete") {
            checkpointed = true;
            break;
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(checkpointed);
    let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty());
    assert_eq!(ws.open[0].page.text, "checkpoint survives a killed process");
}

#[cfg(target_os = "linux")]
#[test]
fn failed_display_start_does_not_rotate_an_unchanged_local_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(dir.path().into()).unwrap();
    edit(&mut ws, "previous");
    ws.checkpoint().unwrap();
    edit(&mut ws, "latest");
    ws.checkpoint().unwrap();
    drop(ws);
    let previous = fs::read(dir.path().join("session.previous.json")).unwrap();
    let latest = fs::read(dir.path().join("session.json")).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_hedit"))
        .arg("--session-dir")
        .arg(dir.path())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(fs::read(dir.path().join("session.json")).unwrap(), latest);
    assert_eq!(
        fs::read(dir.path().join("session.previous.json")).unwrap(),
        previous
    );
    let (ws, errors) = Workspace::restore(dir.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[ws.active].page.text, "latest");
}

#[cfg(target_os = "linux")]
#[test]
fn stdin_is_preserved_when_native_window_startup_fails() {
    use std::process::{Command, Stdio};
    let directory = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hedit"))
        .args(["--session-dir", directory.path().to_str().unwrap(), "-"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"stdin must survive a display error\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(
        !output.stderr.is_empty(),
        "startup errors must reach the terminal"
    );
    let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty());
    assert_eq!(
        ws.open[ws.active].page.text,
        "stdin must survive a display error\n"
    );
}

#[test]
fn closing_blank_untitled_tabs_skips_the_shelf_but_preserves_whitespace_and_disk_files() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().join("session")).unwrap();
    for _ in 0..60 {
        ws.new_buffer().unwrap();
        let id = ws.open[ws.active].view.id;
        edit(&mut ws, "temporary text");
        edit(&mut ws, "");
        ws.close(ws.active).unwrap();
        assert!(ws.closed.is_empty());
        assert!(ws.editor.get(id).is_err());
    }
    edit(&mut ws, " \n\t");
    assert!(ws.close(ws.active).is_err());
    let path = directory.path().join("empty.txt");
    fs::write(&path, "").unwrap();
    let path = path.canonicalize().unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(0).unwrap();
    ws.add(doc, page).unwrap();
    ws.close(ws.active).unwrap();
    assert!(ws.closed.is_empty());
    assert_eq!(ws.recently_closed, std::slice::from_ref(&path));
    ws.checkpoint().unwrap();
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ws.closed.is_empty());
    assert_eq!(ws.recently_closed, std::slice::from_ref(&path));
    ws.reopen().unwrap();
    assert_eq!(ws.open[ws.active].page.info.path.as_deref(), path.to_str());
    assert!(ws.recently_closed.is_empty());
    assert_eq!(ws.open[0].page.text, " \n\t");
}

#[test]
fn older_sessions_drop_shelved_blank_untitled_tabs_without_touching_open_notes() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    ws.new_buffer().unwrap();
    edit(&mut ws, "keep this unsaved note");
    let mut view = ws.view();
    view.closed.push(view.open.remove(0));
    ws.store.save(&ws.editor, view).unwrap();
    drop(ws);
    let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ws.closed.is_empty());
    assert_eq!(ws.open[ws.active].page.text, "keep this unsaved note");
    ws.checkpoint().unwrap();
}
