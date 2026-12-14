use hedit::{document::Document, projects};
use std::fs;

#[test]
fn leading_bom_character_cannot_silently_disappear_on_save_and_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    fs::write(&path, "original").unwrap();
    let mut document = Document::open(1, &path).unwrap();
    document.replace(0, 8, "\u{feff}typed".into(), 0).unwrap();
    assert!(document.save(None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "original");
    assert!(document.info().dirty);
    assert_eq!(document.text(1024).unwrap(), "\u{feff}typed");
    document.set_bom(true).unwrap();
    document.save(None).unwrap();
    assert_eq!(
        Document::open(2, &path).unwrap().text(1024).unwrap(),
        "\u{feff}typed"
    );
}

#[test]
fn shift_jis_does_not_save_a_yen_sign_as_a_backslash() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    fs::write(&path, "original").unwrap();
    let mut document = Document::open_with_encoding(1, &path, "Shift_JIS").unwrap();
    document.replace(0, 8, "¥".into(), 0).unwrap();
    assert!(document.save(None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "original");
    assert!(document.info().dirty);
    assert_eq!(document.text(1024).unwrap(), "¥");
    document.set_encoding("UTF-8").unwrap();
    document.save(None).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "¥");
}

#[test]
fn registered_latin1_alias_uses_iso_8859_1_instead_of_windows_1252() {
    let (text, _) = hedit::text_encoding::decode(&[0x80], "ISO_8859-1:1987").unwrap();
    assert_eq!(text, "\u{80}");
    assert_eq!(
        hedit::text_encoding::encode(&text, "ISO_8859-1:1987", false).unwrap(),
        [0x80]
    );
}

#[test]
fn a_normal_document_edit_cannot_save_text_that_cannot_reopen() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("notes.txt");
    let mut doc = Document::empty(7);
    if doc.replace(0, 0, "before\0after".into(), 0).is_err()
        || doc.save(Some(path.clone())).is_err()
    {
        return;
    }
    let reopened = Document::open(8, &path).unwrap();
    assert_eq!(reopened.text(1024).unwrap(), "before\0after");
}

#[test]
fn accepted_configured_encoding_round_trips_its_own_output() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("notes.txt");
    let mut doc = Document::empty(7);
    doc.replace(0, 0, "café".into(), 0).unwrap();
    let configured = projects::Formatting {
        charset: Some("iso-2022-kr".into()),
        ..Default::default()
    };
    if configured.validate().is_err()
        || doc
            .set_encoding(configured.charset.as_deref().unwrap())
            .is_err()
    {
        return;
    }
    doc.save(Some(path.clone())).unwrap();
    let label = doc.info().encoding;
    let reopened = Document::open_with_encoding(8, &path, &label).unwrap();
    assert_eq!(reopened.text(1024).unwrap(), "café");
}

#[test]
fn replacing_a_paged_file_with_identical_text_keeps_it_clean() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("large.txt");
    fs::write(
        &path,
        format!("needle\n{}", "long filler line\n".repeat(130_000)),
    )
    .unwrap();
    let mut doc = Document::open(1, &path).unwrap();
    assert!(doc.info().paged && !doc.info().dirty);
    let revision = doc.revision();
    let (_, count) = doc
        .replace_all("needle", "needle", revision, |_, _| {})
        .unwrap();
    assert_eq!(count, 1);
    assert!(!doc.info().dirty);
    assert_eq!(doc.revision(), revision);
}
