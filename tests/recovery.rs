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
fn an_encoding_save_failure_keeps_edits_and_history_through_recovery() {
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
    document.history(false, 0, revision).unwrap(); // undo the encoding change
    let revision = document.info().revision;
    assert_eq!(
        document.history(false, 0, revision).unwrap().text,
        "café\r\n"
    );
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
    ws.close(0).unwrap();
    ws.checkpoint().unwrap();
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.open[0].page.text, "second unsaved snippet");
    assert!(ws.open[0].page.info.path.is_none());
    ws.reopen().unwrap();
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
    // A restored document starts at revision zero with saved undo history.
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
            if closed {
                ws.close(ws.active).unwrap();
            }
            ws.checkpoint().unwrap();
            drop(ws);
            let manifest = directory.path().join("session.json");
            let mut saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
            let tab = &mut saved[if closed { "closed" } else { "open" }][0];
            let history = &mut tab["document"]["history"];
            if damage == "metadata" {
                history["undo"][0]["size"] = (33 * 1024 * 1024).into();
                fs::write(&manifest, serde_json::to_vec(&saved).unwrap()).unwrap();
            } else {
                let source = history["undo"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find_map(|state| state["pieces"][0]["buffer"].as_str())
                    .unwrap();
                let source = directory.path().join(source);
                if damage == "missing" {
                    fs::remove_file(source).unwrap();
                } else {
                    fs::write(source, "").unwrap();
                }
            }
            let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
            assert!(
                errors.iter().any(|error| error.contains("undo history")),
                "{errors:?}"
            );
            if closed {
                assert_eq!(
                    ws.closed.len(),
                    1,
                    "{damage}: the note must remain on the shelf"
                );
                ws.reopen().unwrap();
            }
            assert_eq!(ws.open[ws.active].page.text, "latest notes λ\n", "{damage}");
            assert!(ws.open[ws.active].page.info.dirty);
            // Future checkpoints must not reattach the damaged history.
            ws.checkpoint().unwrap();
            drop(ws);
            let (ws, errors) = Workspace::restore(directory.path().into()).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(ws.open[ws.active].page.text, "latest notes λ\n");
        }
    }
}

#[test]
fn closed_history_never_evicts_unsaved_snippets_or_blocks_closing() {
    let directory = tempfile::tempdir().unwrap();
    let (mut ws, _) = Workspace::restore(directory.path().into()).unwrap();
    let mut ids = Vec::new();
    for n in 0..75 {
        edit(&mut ws, &format!("snippet {n} λ"));
        ids.push(ws.open[ws.active].view.id);
        ws.close(ws.active).unwrap();
    }
    assert_eq!(ws.closed.len(), 75);
    assert_eq!(ws.open.len(), 1);
    assert!(ws.open[ws.active].page.text.is_empty());
    assert_eq!(ws.closed.iter().map(|v| v.id).collect::<Vec<_>>(), ids);
    ws.checkpoint().unwrap();
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.closed.len(), 75);
    for n in 0..75 {
        ws.reopen_at(0).unwrap();
        assert_eq!(ws.open[ws.active].page.text, format!("snippet {n} λ"));
    }
    assert!(ws.closed.is_empty());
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
    let scan = doc.scan_search("needle", 0, 0).unwrap();
    assert_eq!(scan.count, 1);
    assert_eq!(scan.next_offset, Some(1024 * 1024 - 2));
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
    ws.close(ws.active).unwrap();
    let path = directory.path().join("empty.txt");
    fs::write(&path, "").unwrap();
    let path = path.canonicalize().unwrap();
    let mut doc = Document::open(ws.editor.id(), &path).unwrap();
    let page = doc.page(0).unwrap();
    ws.add(doc, page).unwrap();
    ws.close(ws.active).unwrap();
    assert_eq!(ws.closed.len(), 2);
    ws.checkpoint().unwrap();
    drop(ws);
    let (mut ws, errors) = Workspace::restore(directory.path().join("session")).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ws.closed.len(), 2);
    ws.reopen().unwrap();
    assert_eq!(ws.open[ws.active].page.info.path.as_deref(), path.to_str());
    ws.reopen().unwrap();
    assert_eq!(ws.open[ws.active].page.text, " \n\t");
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
