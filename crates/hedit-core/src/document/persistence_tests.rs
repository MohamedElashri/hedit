use super::*;

#[test]
fn large_save_preserves_bom_and_disjoint_disk_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.txt");
    let mut bytes = b"\xef\xbb\xbf".to_vec();
    bytes.extend_from_slice("ab\n".repeat(750_000).as_bytes());
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    let at = IO_SIZE + 1;
    doc.replace(at, at + 2, "\u{20ac}".into(), 0).unwrap();
    doc.save(None).unwrap();
    let start = at as usize + 3;
    bytes.splice(start..start + 2, "\u{20ac}".bytes());
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn large_save_rejects_late_nul_without_publishing_or_losing_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.txt");
    let mut bytes = vec![b'a'; SMALL_LIMIT as usize];
    bytes.push(0);
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    doc.replace(0, 0, "edit".into(), 0).unwrap();
    assert!(doc.save(None).err().unwrap().contains("NUL"));
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert!(doc.info().dirty);
    assert_eq!(doc.read_range(0, 4).unwrap(), b"edit");
    doc.history(false, 0, doc.revision()).unwrap();
    assert!(!doc.info().dirty);
}

#[test]
fn recovery_checks_every_range_even_when_reusing_a_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.txt");
    fs::write(&path, "ab\n".repeat(750_000)).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    doc.replace(1, 1, "edit".into(), 0).unwrap();
    let mut saved = doc
        .snapshot(dir.path(), Path::new(""), &mut SnapshotSources::default())
        .unwrap();
    let recovered = Document::recover(2, &saved, dir.path()).unwrap();
    assert_eq!(recovered.read_range(0, 7).unwrap(), b"aeditb\n");
    let pieces = saved.pieces.as_mut().unwrap();
    assert_eq!(pieces[0].buffer, pieces[2].buffer);
    pieces[2].start += 1;
    assert!(Document::recover(2, &saved, dir.path()).is_err());
}

#[test]
fn failed_attachment_preserves_live_and_history_sources_until_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.txt");
    fs::write(&path, "ab\n".repeat(750_000)).unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    doc.replace(1, 1, "edit".into(), 0).unwrap();
    let saved = doc
        .snapshot(dir.path(), Path::new(""), &mut SnapshotSources::default())
        .unwrap();
    // Restore both the original and the insertion as independent disk sources.
    let mut doc = Document::recover(2, &saved, dir.path()).unwrap();
    doc.replace(0, 0, "1".into(), 0).unwrap();
    doc.replace(0, 0, "2".into(), 1).unwrap();
    doc.history(false, 0, 2).unwrap();
    let copy = tempfile::tempdir().unwrap();
    let mut sources = SnapshotSources::default();
    let pending = doc
        .snapshot(copy.path(), Path::new(""), &mut sources)
        .unwrap();
    let paths = pending.pieces.unwrap();
    let second = copy.path().join(&paths[2].buffer);
    let hidden = copy.path().join("missing");
    fs::rename(&second, &hidden).unwrap();
    let original = |pieces: &[Piece]| {
        pieces
            .iter()
            .find_map(|piece| match &piece.source {
                Source::Disk(file, _) => Some(Arc::clone(file)),
                _ => None,
            })
            .unwrap()
    };
    let first = original(&doc.pieces);
    assert!(sources.protect(&mut doc, copy.path()).is_err());
    for pieces in [&doc.pieces, &doc.undo[0].pieces, &doc.redo[0].pieces] {
        assert!(Arc::ptr_eq(&first, &original(pieces)));
    }
    fs::rename(&hidden, &second).unwrap();
    sources.protect(&mut doc, copy.path()).unwrap();
    fs::write(dir.path().join(saved.buffers().next().unwrap()), "changed").unwrap();
    assert_eq!(doc.read_range(0, 8).unwrap(), b"1aeditb\n");
    assert!(doc
        .history(true, 0, doc.revision())
        .unwrap()
        .text
        .starts_with("21aeditb\n"));
    assert!(doc
        .history(false, 0, doc.revision())
        .unwrap()
        .text
        .starts_with("1aeditb\n"));
    assert!(doc
        .history(false, 0, doc.revision())
        .unwrap()
        .text
        .starts_with("aeditb\n"));
}
