use hedit::{folder, search};
use std::{collections::HashMap, fs, path::PathBuf, sync::atomic::AtomicBool};

fn search_files(
    root: PathBuf,
    filter: &str,
    open: HashMap<PathBuf, String>,
) -> Result<search::Results, String> {
    search::folders(
        &[root],
        filter,
        "needle",
        None,
        &search::Options::default(),
        &open,
        &AtomicBool::new(false),
    )
}

#[test]
fn brace_glob_filter_keeps_commas_inside_alternatives() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("notes.rs"), "needle").unwrap();
    fs::write(d.path().join("notes.md"), "needle").unwrap();
    fs::write(d.path().join("notes.txt"), "needle").unwrap();
    let results = search_files(d.path().into(), "*.{rs,md}", HashMap::new()).unwrap();
    let paths: Vec<_> = results
        .hits
        .iter()
        .map(|hit| hit.path.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(paths, ["notes.md", "notes.rs"]);
}

#[test]
fn unsaved_named_files_honor_git_info_exclude() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    assert!(std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&root)
        .status()
        .unwrap()
        .success());
    fs::write(root.join(".git/info/exclude"), "ignored-*.txt\n").unwrap();
    fs::write(root.join("ignored-disk.txt"), "needle").unwrap();
    let included_disk = root.join("included-disk.txt");
    let included_draft = root.join("included-draft.txt");
    fs::write(&included_disk, "needle").unwrap();
    let control = search_files(root.clone(), "*.txt", HashMap::new()).unwrap();
    assert_eq!(control.hits.len(), 1);
    assert_eq!(control.hits[0].path, included_disk);
    let results = search_files(
        root.clone(),
        "*.txt",
        HashMap::from([
            (root.join("ignored-draft.txt"), "needle".into()),
            (included_draft.clone(), "needle".into()),
        ]),
    )
    .unwrap();
    assert_eq!(
        results
            .hits
            .iter()
            .map(|hit| hit.path.as_path())
            .collect::<Vec<_>>(),
        [included_disk.as_path(), included_draft.as_path()]
    );
}

#[test]
fn folder_named_like_workspace_state_remains_searchable() {
    let d = tempfile::tempdir().unwrap();
    let nested = d.path().join("archive.hedit-workspace");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("notes.txt"), "needle").unwrap();
    assert!(folder::read_directory(d.path().into())
        .unwrap()
        .entries
        .iter()
        .any(|e| e.name == "archive.hedit-workspace"));
    let results = search_files(d.path().into(), "*.txt", HashMap::new()).unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(
        results.hits[0].path,
        nested.join("notes.txt").canonicalize().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn unreadable_subfolders_contribute_to_skipped_results() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let locked = d.path().join("restricted");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("notes.txt"), "needle").unwrap();
    let ordinary = d.path().join("ordinary.txt");
    fs::write(&ordinary, "needle").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let read_error = fs::read_dir(&locked).err().map(|error| error.kind());
    let results = search_files(d.path().into(), "*.txt", HashMap::new());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(read_error, Some(std::io::ErrorKind::PermissionDenied));
    let results = results.unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].path, ordinary.canonicalize().unwrap());
    assert_eq!(results.skipped, 1);
}

#[test]
fn selection_search_does_not_let_an_unselected_match_block_a_selected_match() {
    let options = search::Options::default();
    let hits = search::matches("aaa", "aa", &options, 1..3).unwrap();
    let replaced = search::replace("aaa", "aa", "x", &options, 1..3).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0], 1..3);
    assert_eq!(replaced, ("ax".into(), 1));
}
#[test]
fn whole_word_search_accepts_a_trailing_verbose_pattern_comment() {
    let options = hedit::search::Options {
        regex: true,
        whole_word: true,
        ..Default::default()
    };
    assert_eq!(
        hedit::search::matches("cat cats", "(?x) cat # animal", &options, 0..8).unwrap(),
        std::slice::from_ref(&(0..3))
    );
}

#[test]
fn replacing_cached_capture_spans_rejects_a_match_at_a_different_location() {
    let regex = hedit::search::Options {
        regex: true,
        ..Default::default()
    }
    .compile("(cat)")
    .unwrap();
    for (text, span) in [("dog cat", 0..3), ("cat", 0..2)] {
        assert!(hedit::search::replace_matches(
            text,
            "[$1]",
            Some(&regex),
            std::slice::from_ref(&span),
            100
        )
        .is_err());
    }
}
