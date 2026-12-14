use hedit::folder::fuzzy_match;

#[test]
fn fuzzy_matching_keeps_character_positions_when_lowercase_expands() {
    for (text, query, positions) in [
        ("İ", "İ", vec![0]),
        ("ΟΣ", "ΟΣ", vec![0, 1]),
        ("İşlem", "İş", vec![0, 1]),
        ("Open İşlem", "İş", vec![5, 6]),
        ("İşlem", "i\u{307}ş", vec![0, 1]),
        ("İşlem", "i", vec![0]),
    ] {
        let (_, found) = fuzzy_match(text, query).expect("a word must match its own spelling");
        assert_eq!(found, positions, "{text}: {query}");
    }
    assert!(fuzzy_match("İşlem", "İx").is_none());
}
#[test]
fn go_to_file_matches_greek_sigma_across_case_and_word_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ΟΣΑ.txt"), "").unwrap();
    let found = hedit::folder::quick_open(dir.path().to_owned(), "ΟΣ").unwrap();
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].name, "ΟΣΑ.txt");
}
