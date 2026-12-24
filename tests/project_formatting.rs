use hedit::projects;
use std::{fs, path::Path};

fn draft_state(directory: &Path, text: &str) -> projects::State {
    let (workspace, _) = hedit::workspace::Workspace::restore(directory.join("session")).unwrap();
    projects::State {
        tabs: vec![projects::Tab {
            path: None,
            text: Some(text.into()),
            view: workspace.open[0].view.clone(),
            encoding: "UTF-8".into(),
            bom: None,
            baseline: None,
        }],
        ..Default::default()
    }
}

fn configured(root: &Path, relative: &str, defaults: projects::Defaults) -> projects::Formatting {
    projects::formatting(&root.join(relative), "plain", &defaults, None).unwrap()
}

#[test]
fn editorconfig_invalid_child_value_keeps_valid_parent_rule() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(
        d.path().join(".editorconfig"),
        "root = true\n[*]\nindent_style = space\nindent_size = 3\n",
    )
    .unwrap();
    fs::write(src.join(".editorconfig"), "[*]\nindent_size = nonsense\n").unwrap();
    assert_eq!(
        configured(d.path(), "src/notes.txt", projects::Defaults::default()).indent_size,
        Some(3)
    );
}

#[test]
fn editorconfig_can_match_escaped_literal_brackets() {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join(".editorconfig"),
        "root = true\n[file\\[1\\].txt]\nindent_size = 7\n",
    )
    .unwrap();
    assert_eq!(
        configured(d.path(), "file[1].txt", projects::Defaults::default()).indent_size,
        Some(7)
    );
}

#[test]
fn jsonc_comments_do_not_join_separate_number_tokens() {
    let text = r#"{"wrap_width":1/* comment */2}"#;
    assert!(
        hedit::settings::Settings::parse(text).is_err(),
        "invalid separate tokens became the number 12"
    );
}

#[test]
fn settings_editor_applies_the_same_raw_size_limit_as_file_loading() {
    let text = format!("{{}}{}", " ".repeat(hedit::settings::FILE_LIMIT as usize));
    assert!(hedit::settings::Settings::parse(&text).is_err());
}

#[test]
fn a_settings_update_that_exceeds_the_definition_limit_keeps_the_file_intact() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("work.hedit-project");
    let input = format!("{{\"notes\":\"{}\"}}", "x".repeat(1024 * 1024 - 20));
    fs::write(&path, &input).unwrap();
    let baseline = projects::read_project_settings(&path).unwrap();
    let update = serde_json::json!({"formatting": {"indent_size": 4}});
    let error = projects::save_settings(&path, &baseline, &update).unwrap_err();
    assert!(error.contains("1048576-byte limit"), "{error}");
    assert_eq!(fs::read_to_string(path).unwrap(), input);
}

#[test]
fn saveable_project_text_remains_loadable_after_json_escaping() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("work.hedit-project");
    let (workspace, _) = hedit::workspace::Workspace::restore(d.path().join("session")).unwrap();
    let view = workspace.open[0].view.clone();
    let mut second = view.clone();
    second.id += 1;
    let text = "\\".repeat(16 * 1024 * 1024);
    let state = projects::State {
        tabs: vec![
            projects::Tab {
                path: None,
                text: Some(text.clone()),
                view: view.clone(),
                encoding: "UTF-8".into(),
                bom: None,
                baseline: None,
            },
            projects::Tab {
                path: None,
                text: Some(text),
                view: second,
                encoding: "UTF-8".into(),
                bom: None,
                baseline: None,
            },
        ],
        ..Default::default()
    };
    projects::save(&path, &projects::Project::default(), &state).unwrap();
    let (_, restored) = projects::load(&path).unwrap();
    assert_eq!(restored.tabs.len(), state.tabs.len());
    for (saved, restored) in state.tabs.iter().zip(restored.tabs) {
        assert!(
            saved.text == restored.text,
            "workspace text changed on disk"
        );
    }
}

#[test]
fn invalid_project_or_workspace_does_not_replace_the_previous_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("work.hedit-project");
    let companion = projects::workspace_path(&path);
    let mut definition = projects::Project::default();
    let mut state = projects::State::default();
    projects::save(&path, &definition, &state).unwrap();
    let previous = fs::read(&path).unwrap();
    let previous_companion = fs::read(&companion).unwrap();

    definition.settings.languages.insert(
        "rust".into(),
        projects::Formatting {
            indent_size: Some(0),
            ..Default::default()
        },
    );
    assert!(projects::save(&path, &definition, &state).is_err());
    definition.settings.languages.clear();

    let (workspace, _) =
        hedit::workspace::Workspace::restore(directory.path().join("session")).unwrap();
    state.tabs = vec![
        projects::Tab {
            path: None,
            text: Some("unsaved".into()),
            view: workspace.open[0].view.clone(),
            encoding: "UTF-8".into(),
            bom: None,
            baseline: None,
        };
        201
    ];
    assert!(projects::save(&path, &definition, &state).is_err());
    assert!(projects::save_workspace(&path, &state).is_err());
    assert_eq!(fs::read(path).unwrap(), previous);
    assert_eq!(fs::read(companion).unwrap(), previous_companion);
}

#[test]
fn same_stem_projects_reopen_their_own_drafts_after_autosave() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("work.hedit-project");
    let second = directory.path().join("work.custom");
    let project = projects::Project::default();
    projects::save(
        &first,
        &project,
        &draft_state(directory.path(), "first draft"),
    )
    .unwrap();
    projects::save(
        &second,
        &project,
        &draft_state(directory.path(), "second draft"),
    )
    .unwrap();
    projects::save_workspace(&first, &draft_state(directory.path(), "first updated")).unwrap();

    assert_ne!(
        projects::workspace_path(&first),
        projects::workspace_path(&second)
    );
    for (path, text) in [(&first, "first updated"), (&second, "second draft")] {
        let (_, workspace) = projects::load(path).unwrap();
        assert_eq!(workspace.tabs.len(), 1);
        assert_eq!(workspace.tabs[0].text.as_deref(), Some(text));
    }
}

#[test]
fn project_save_and_autosave_leave_an_unrelated_companion_destination_intact() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("work.hedit-project");
    let companion = projects::workspace_path(&path);
    let original_project = b"{}\n";
    let unrelated = br#"{"folders":["."]}"#;
    fs::write(&path, original_project).unwrap();
    fs::write(&companion, unrelated).unwrap();
    let state = draft_state(directory.path(), "keep my draft");

    assert!(projects::save_workspace(&path, &state).is_err());
    assert!(projects::save(&path, &projects::Project::default(), &state).is_err());
    assert_eq!(fs::read(path).unwrap(), original_project);
    assert_eq!(fs::read(companion).unwrap(), unrelated);
}

#[test]
fn a_workspace_file_cannot_be_replaced_or_opened_as_a_project_definition() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("work.hedit-project");
    let project = projects::Project::default();
    let draft = draft_state(directory.path(), "untitled draft");
    projects::save(&path, &project, &draft).unwrap();
    let workspace = projects::workspace_path(&path);
    let original = fs::read(&workspace).unwrap();

    assert!(projects::load(&workspace).is_err());
    assert!(projects::save(&workspace, &project, &draft).is_err());
    assert_eq!(fs::read(workspace).unwrap(), original);
}

#[test]
fn a_new_companion_never_uses_another_projects_legacy_filename() {
    let directory = tempfile::tempdir().unwrap();
    let custom = directory.path().join("work.notes");
    let standard = directory.path().join("work.notes.hedit-project");
    let legacy = standard.with_extension("hedit-workspace");
    let project = projects::Project::default();
    projects::atomic_json(&standard, &project).unwrap();
    projects::atomic_json(&legacy, &draft_state(directory.path(), "legacy draft")).unwrap();
    let original = fs::read(&legacy).unwrap();

    projects::save(
        &custom,
        &project,
        &draft_state(directory.path(), "custom draft"),
    )
    .unwrap();

    assert_ne!(projects::workspace_path(&custom), legacy);
    assert_eq!(fs::read(legacy).unwrap(), original);
}

#[test]
fn a_shared_legacy_workspace_keeps_its_drafts_out_of_both_projects() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("work.hedit-project");
    let second = directory.path().join("work.custom");
    let legacy = first.with_extension("hedit-workspace");
    projects::atomic_json(&first, &projects::Project::default()).unwrap();
    projects::atomic_json(&second, &projects::Project::default()).unwrap();
    projects::atomic_json(&legacy, &draft_state(directory.path(), "unclaimed draft")).unwrap();
    let original = fs::read(&legacy).unwrap();

    for path in [&first, &second] {
        let opened = projects::open_project(path).unwrap();
        assert!(opened.state.is_none());
        assert_eq!(
            opened.legacy_workspace.as_deref(),
            Some(legacy.canonicalize().unwrap().as_path())
        );
        assert!(!projects::workspace_path(path).exists());
    }
    projects::save_workspace(&first, &draft_state(directory.path(), "new first draft")).unwrap();
    assert_eq!(fs::read(&legacy).unwrap(), original);
    assert!(projects::open_project(&second).unwrap().state.is_none());
    let opened = projects::open_project(&first).unwrap();
    assert!(opened.legacy_workspace.is_none());
    assert_eq!(
        opened.state.unwrap().tabs[0].text.as_deref(),
        Some("new first draft")
    );
}

#[test]
fn saving_an_unambiguous_legacy_draft_publishes_separately_and_keeps_the_old_file() {
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("work.hedit-project");
    let legacy = project.with_extension("hedit-workspace");
    projects::atomic_json(&project, &projects::Project::default()).unwrap();
    fs::write(project.with_extension("rs"), "fn work() {}").unwrap();
    projects::atomic_json(&legacy, &draft_state(directory.path(), "legacy draft")).unwrap();
    let original = fs::read(&legacy).unwrap();

    let (_, mut loaded) = projects::load(&project).unwrap();
    assert_eq!(loaded.tabs[0].text.as_deref(), Some("legacy draft"));
    assert!(!projects::workspace_path(&project).exists());
    loaded.tabs[0].text = Some("new draft".into());
    projects::save_workspace(&project, &loaded).unwrap();
    assert_eq!(fs::read(&legacy).unwrap(), original);
    assert_eq!(
        projects::load(&project).unwrap().1.tabs[0].text.as_deref(),
        Some("new draft")
    );

    let companion = projects::workspace_path(&project);
    fs::write(&companion, b"{truncated").unwrap();
    assert!(projects::load(&project).is_err());
    assert!(projects::save_workspace(&project, &loaded).is_err());
    assert_eq!(fs::read(companion).unwrap(), b"{truncated");
    assert_eq!(fs::read(legacy).unwrap(), original);
}
