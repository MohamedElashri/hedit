use hedit::{build, git};
use regex::Regex;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn git_ok(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn build_message_survives_a_missing_optional_column() {
    let found = build::locations_with_regex(
        "notes.c:18: warning message",
        &Regex::new(r"^(.+?):(\d+)(?::(\d+))?: (.*)$").unwrap(),
        Path::new("src"),
        0,
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].column, None);
    assert_eq!(found[0].message, "warning message");
}

#[test]
fn build_regex_keeps_spaces_in_a_captured_filename() {
    let found = build::locations_with_regex(
        " notes.c :18:2: warning",
        &Regex::new(r"^(.+?):(\d+):(\d+): (.*)$").unwrap(),
        Path::new("src"),
        0,
    );
    assert_eq!(found[0].file, Path::new("src").join(" notes.c "));
}

#[cfg(unix)]
#[test]
fn git_root_name_can_end_in_a_literal_carriage_return() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("repository\r");
    fs::create_dir(&root).unwrap();
    git_ok(&root, &["init", "-q"]);
    assert_eq!(
        git::Git::default().discover(&root).unwrap(),
        root.canonicalize().unwrap()
    );
}

#[test]
fn untracked_text_diff_marks_a_missing_final_newline() {
    let d = tempfile::tempdir().unwrap();
    git_ok(d.path(), &["init", "-q"]);
    fs::write(d.path().join("new.txt"), "abc").unwrap();
    let diff = git::Git::default()
        .diff(
            d.path(),
            &git::Selection {
                path: PathBuf::from("new.txt"),
                kind: git::DiffKind::Untracked,
                original: None,
            },
        )
        .unwrap();
    assert_eq!(diff.additions, 1);
    assert!(
        diff.patch.contains("No newline at end of file"),
        "{}",
        diff.patch
    );
}
#[test]
fn nvcc_diagnostics_resolve_paths_containing_parentheses() {
    let systems = hedit::build::defaults();
    let system = systems
        .iter()
        .find(|system| system.name.starts_with("CUDA"))
        .unwrap();
    let rows = hedit::build::locations_with_regex(
        "results (draft)/kernel.cu(12): error: expected ;",
        &Regex::new(&system.file_regex).unwrap(),
        std::path::Path::new("."),
        0,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].file,
        std::path::Path::new("./results (draft)/kernel.cu")
    );
    assert_eq!(rows[0].line, 12);
}

#[test]
fn gcc_diagnostics_without_a_column_keep_the_location_and_message() {
    let systems = hedit::build::defaults();
    let system = systems
        .iter()
        .find(|system| system.name == "C (gcc)")
        .unwrap();
    let rows = hedit::build::locations_with_regex(
        "src/main.c:27: warning: missing include",
        &Regex::new(&system.file_regex).unwrap(),
        std::path::Path::new("."),
        0,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].line, 27);
    assert_eq!(rows[0].column, None);
    assert_eq!(rows[0].message, "warning: missing include");
}

#[test]
fn colored_diagnostics_do_not_include_display_codes_in_paths_or_messages() {
    let system = build::defaults()
        .into_iter()
        .find(|system| system.name == "C (gcc)")
        .unwrap();
    let rows = hedit::build::locations_with_regex(
        "\x1b[01msrc/main.c:2:3:\x1b[m \x1b[31merror:\x1b[m bad",
        &Regex::new(&system.file_regex).unwrap(),
        std::path::Path::new("."),
        0,
    );
    assert_eq!(
        rows,
        [build::Location {
            output_line: 0,
            file: PathBuf::from("./src/main.c"),
            line: 2,
            column: Some(3),
            message: "error: bad".into(),
        }]
    );
}
