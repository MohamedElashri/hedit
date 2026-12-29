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
fn latin1_aliases_use_iso_8859_1_instead_of_windows_1252() {
    for (decode_label, encode_label) in [
        ("ISO_8859-1:1987", "ISO_8859-1:1987"),
        (" latin1 ", "\tISO-8859-1 "),
    ] {
        let (text, bom) = hedit::text_encoding::decode(&[0x80], decode_label).unwrap();
        assert_eq!(text, "\u{80}", "{decode_label:?}");
        assert!(!bom);
        assert_eq!(
            hedit::text_encoding::encode(&text, encode_label, false).unwrap(),
            [0x80],
            "{encode_label:?}"
        );
    }
}

#[test]
fn a_nul_edit_leaves_the_existing_draft_intact() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    let mut document = Document::empty(7);
    document.replace(0, 0, "draft".into(), 0).unwrap();
    let revision = document.revision();

    assert!(document
        .replace(0, 5, "before\0after".into(), revision)
        .is_err());
    assert_eq!(document.revision(), revision);
    assert_eq!(document.text(1024).unwrap(), "draft");
    assert!(document.info().dirty);
    assert!(document.info().path.is_none());

    document.save(Some(path.clone())).unwrap();
    let reopened = Document::open(8, &path).unwrap();
    assert_eq!(reopened.text(1024).unwrap(), "draft");
}

#[test]
fn unsupported_encoding_is_rejected_and_a_supported_one_round_trips() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes.txt");
    let mut document = Document::empty(7);
    document.replace(0, 0, "caf\u{e9}".into(), 0).unwrap();
    let revision = document.revision();
    let configured = projects::Formatting {
        charset: Some("iso-2022-kr".into()),
        ..Default::default()
    };
    assert!(configured.validate().is_err());
    assert!(document.set_encoding("iso-2022-kr").is_err());
    assert_eq!(document.revision(), revision);
    assert_eq!(document.info().encoding, "UTF-8");
    assert_eq!(document.text(1024).unwrap(), "caf\u{e9}");

    let configured = projects::Formatting {
        charset: Some("windows-1252".into()),
        ..Default::default()
    };
    configured.validate().unwrap();
    document
        .set_encoding(configured.charset.as_deref().unwrap())
        .unwrap();
    document.save(Some(path.clone())).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"caf\xe9");
    let reopened = Document::open_with_encoding(8, &path, &document.info().encoding).unwrap();
    assert_eq!(reopened.text(1024).unwrap(), "caf\u{e9}");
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
