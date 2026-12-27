//! Portable project definitions, personal workspace snapshots and formatting rules.
pub use hedit_core::project_tasks::Task;
use hedit_core::project_tasks::{validate_tasks, DEFINITION_LIMIT as PROJECT_LIMIT};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, BufWriter, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Formatting {
    pub indent_style: Option<String>,
    pub indent_size: Option<u8>,
    pub end_of_line: Option<String>,
    pub insert_final_newline: Option<bool>,
    pub trim_trailing_whitespace: Option<bool>,
    pub charset: Option<String>,
}
impl Formatting {
    pub fn overlay(&mut self, other: &Self) {
        macro_rules! overlay {($($field:ident),*)=>{$(if other.$field.is_some(){self.$field=other.$field.clone();})*};}
        overlay!(
            indent_style,
            indent_size,
            end_of_line,
            insert_final_newline,
            trim_trailing_whitespace,
            charset
        );
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.indent_size.is_some_and(|n| !(1..=8).contains(&n)) {
            return Err("Indent size must be 1–8.".into());
        }
        if self
            .indent_style
            .as_deref()
            .is_some_and(|s| !matches!(s, "tabs" | "spaces" | "tab" | "space"))
        {
            return Err("Indent style must be spaces or tabs.".into());
        }
        if self
            .end_of_line
            .as_deref()
            .is_some_and(|s| !matches!(s, "lf" | "crlf"))
        {
            return Err("Line ending must be lf or crlf.".into());
        }
        if self
            .charset
            .as_deref()
            .is_some_and(|s| s != "utf-8-bom" && crate::text_encoding::canonical(s).is_err())
        {
            return Err("Unknown character encoding.".into());
        }
        Ok(())
    }
}
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub formatting: Formatting,
    pub languages: BTreeMap<String, Formatting>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub folders: Vec<PathBuf>,
    pub settings: Defaults,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<Task>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Tab {
    pub path: Option<PathBuf>,
    pub text: Option<String>,
    pub view: crate::session::TabView,
    pub encoding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bom: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<crate::document::DraftBaseline>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub pane_mode: u8,
    pub secondary: Option<usize>,
    pub wrap: bool,
    pub font_size: f32,
    pub pane_views: Option<serde_json::Value>,
}

pub struct OpenedProject {
    pub path: PathBuf,
    pub project: Project,
    pub state: Option<State>,
    pub legacy_workspace: Option<PathBuf>,
}

// A 32 MiB workspace can grow to 192 MiB when JSON escapes control
// characters. Reserve additional space for tab and pane metadata.
const WORKSPACE_LIMIT: u64 = 256 * 1024 * 1024;
const WORKSPACE_VERSION: u32 = 1;
const WORKSPACE_SUFFIX: &str = ".hedit-workspace.json";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceFile<T> {
    hedit_workspace: u32,
    state: T,
}

fn validate_project(project: &Project) -> Result<(), String> {
    validate_tasks(&project.tasks)?;
    project.settings.formatting.validate()?;
    for formatting in project.settings.languages.values() {
        formatting.validate()?;
    }
    Ok(())
}

fn validate_workspace(state: &State) -> Result<(), String> {
    if state.tabs.len() > 200
        || state.tabs.iter().any(|tab| {
            tab.text
                .as_ref()
                .is_some_and(|text| text.len() > 16 * 1024 * 1024)
        })
    {
        return Err("Project workspace exceeds supported tab/text limits.".into());
    }
    Ok(())
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Write bounded JSON to a synced temporary file beside its destination.
pub fn prepare_json(
    path: &Path,
    value: &impl Serialize,
    limit: u64,
) -> Result<tempfile::NamedTempFile, String> {
    let temp =
        tempfile::NamedTempFile::new_in(parent_directory(path)).map_err(|e| e.to_string())?;
    write_staged_json(temp, path, value, limit)
}

fn prepare_definition(
    path: &Path,
    value: &impl Serialize,
) -> Result<tempfile::NamedTempFile, String> {
    #[cfg(windows)]
    {
        // std::fs::rename does not clear the Windows temporary attribute.
        let stage = tempfile::Builder::new()
            .make_in(parent_directory(path), |file| {
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .open(file)
            })
            .map_err(|error| error.to_string())?;
        write_staged_json(stage, path, value, PROJECT_LIMIT)
    }
    #[cfg(not(windows))]
    prepare_json(path, value, PROJECT_LIMIT)
}

fn write_staged_json(
    mut temp: tempfile::NamedTempFile,
    path: &Path,
    value: &impl Serialize,
    limit: u64,
) -> Result<tempfile::NamedTempFile, String> {
    {
        let mut writer = BufWriter::new(&mut temp);
        serde_json::to_writer_pretty(&mut writer, value).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
    }
    if temp.as_file().metadata().map_err(|e| e.to_string())?.len() > limit {
        return Err(format!(
            "{} exceeds its {limit}-byte limit.",
            path.display()
        ));
    }
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    Ok(temp)
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    prepare_json(path, value, u64::MAX)?
        .persist(path)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
/// Read a UTF-8 text file of at most `limit` bytes.
pub fn read_text(path: &Path, limit: u64) -> Result<String, String> {
    String::from_utf8(read_bytes(path, limit)?).map_err(|e| e.to_string())
}
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T, String> {
    serde_json::from_slice(&read_bytes(path, limit)?).map_err(|e| e.to_string())
}
pub(crate) fn read_json_stream<T: serde::de::DeserializeOwned>(
    file: &File,
    limit: u64,
    limit_error: &str,
) -> Result<T, String> {
    if file.metadata().map_err(|e| e.to_string())?.len() > limit {
        return Err(limit_error.into());
    }
    let mut reader = BufReader::new(file.take(limit + 1));
    let parsed = serde_json::from_reader(&mut reader);
    if reader.get_ref().limit() == 0 {
        return Err(limit_error.into());
    }
    parsed.map_err(|e| e.to_string())
}
fn read_bytes(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = crate::file_io::open_regular(path).map_err(|e| e.to_string())?;
    crate::file_io::read_bounded(file, limit).map_err(|e| e.to_string())
}
pub fn workspace_path(project: &Path) -> PathBuf {
    let mut name = project.as_os_str().to_owned();
    name.push(WORKSPACE_SUFFIX);
    name.into()
}

fn legacy_workspace_path(project: &Path) -> PathBuf {
    let reserved_extension = project
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("hedit-workspace"));
    if !reserved_extension {
        return project.with_extension("hedit-workspace");
    }
    let mut distinct = project.as_os_str().to_owned();
    distinct.push(".hedit-workspace");
    distinct.into()
}

fn open_workspace(path: &Path) -> Result<Option<File>, String> {
    match crate::file_io::open_regular_nofollow(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

// The version is the first field of WorkspaceFile. Read just that field when
// checking a destination so each autosave need not parse the previous drafts.
fn workspace_version(reader: impl Read) -> std::io::Result<Option<u32>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Header {
        hedit_workspace: u32,
    }
    let mut field = Vec::new();
    BufReader::new(reader)
        .take(128)
        .read_until(b',', &mut field)?;
    if field.pop() != Some(b',') {
        return Ok(None);
    }
    field.push(b'}');
    Ok(serde_json::from_slice::<Header>(&field)
        .ok()
        .map(|header| header.hedit_workspace))
}

fn check_workspace_destination(path: &Path) -> Result<bool, String> {
    let Some(file) = open_workspace(path)? else {
        return Ok(false);
    };
    if workspace_version(file).map_err(|error| error.to_string())? == Some(WORKSPACE_VERSION) {
        return Ok(true);
    }
    Err(format!("The project workspace path {} contains an unrelated or unsupported file. Its contents were preserved.", path.display()))
}

fn stage_workspace(path: &Path, state: &State) -> Result<tempfile::NamedTempFile, String> {
    validate_workspace(state)?;
    prepare_json(
        path,
        &WorkspaceFile {
            hedit_workspace: WORKSPACE_VERSION,
            state,
        },
        WORKSPACE_LIMIT,
    )
}

fn publish_workspace(
    stage: tempfile::NamedTempFile,
    path: &Path,
    replace: bool,
) -> Result<(), String> {
    if replace {
        stage.persist(path)
    } else {
        stage.persist_noclobber(path)
    }
    .map_err(|error| error.to_string())?;
    crate::session::sync_directory(parent_directory(path))
}

pub fn save_workspace(project: &Path, state: &State) -> Result<(), String> {
    save_workspace_at(&workspace_path(project), state)
}

fn save_workspace_at(path: &Path, state: &State) -> Result<(), String> {
    let stage = stage_workspace(path, state)?;
    let replace = check_workspace_destination(path)?;
    publish_workspace(stage, path, replace)
}

fn session_workspace_path(project: &Path, store: &crate::session::SessionStore) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(project.as_os_str().as_encoded_bytes());
    store
        .directory()
        .join(format!("project-{}.json", hex::encode(digest)))
}

pub fn save_workspace_for_session(
    project: &Path,
    state: &State,
    store: &crate::session::SessionStore,
) -> Result<(), String> {
    // Keep recovery writable if the project definition has since disappeared.
    // App callers retain the canonical project path after opening or saving.
    save_workspace_at(&session_workspace_path(project, store), state)
}

pub fn save_for_session(
    path: &Path,
    mut project: Project,
    state: &State,
    store: &crate::session::SessionStore,
    source: Option<&Path>,
) -> Result<PathBuf, String> {
    let parent = parent_directory(path)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let destination = parent.join(path.file_name().ok_or("Project needs a filename.")?);
    // Explorer stores canonical folder paths. Compare them against the same
    // canonical parent used to write the project file.
    for folder in &mut project.folders {
        if let Ok(relative) = folder
            .strip_prefix(&parent)
            .or_else(|_| folder.strip_prefix(parent_directory(path)))
        {
            *folder = relative.to_path_buf();
        }
    }
    let source = if source == Some(path) {
        Some(destination.as_path())
    } else {
        source
    };
    save_at(
        &destination,
        &project,
        state,
        &session_workspace_path(&destination, store),
        source,
    )?;
    Ok(destination)
}

pub fn save(path: &Path, project: &Project, state: &State) -> Result<(), String> {
    save_at(path, project, state, &workspace_path(path), None)
}

fn save_at(
    path: &Path,
    project: &Project,
    state: &State,
    state_path: &Path,
    source: Option<&Path>,
) -> Result<(), String> {
    validate_project(project)?;
    let existing = lock_definition(path)?;
    if path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(WORKSPACE_SUFFIX)
    }) {
        if let Some(file) = open_workspace(path)? {
            if workspace_version(file)
                .map_err(|error| error.to_string())?
                .is_some()
            {
                return Err(format!(
                    "{} is another project's workspace file.",
                    path.display()
                ));
            }
        }
    }
    let original = match source {
        Some(source) if source == path => {
            existing.as_ref().map(read_definition_bytes).transpose()?
        }
        Some(source) => open_workspace(source)?
            .as_ref()
            .map(read_definition_bytes)
            .transpose()?,
        None => None,
    };
    // The Settings editor has its own save path. Carry the entire saved
    // settings object through a workspace save, including unrecognized keys.
    let definition = if let Some(original) = &original {
        let mut definition: serde_json::Value =
            serde_json::from_slice(original).map_err(|error| error.to_string())?;
        let object = definition
            .as_object_mut()
            .ok_or("The project must be a JSON object.")?;
        let folders = serde_json::to_value(&project.folders).map_err(|error| error.to_string())?;
        object.insert("folders".into(), folders);
        if project.tasks.is_empty() {
            object.remove("tasks");
        } else {
            let tasks = serde_json::to_value(&project.tasks).map_err(|error| error.to_string())?;
            object.insert("tasks".into(), tasks);
        }
        prepare_definition(path, &definition)?
    } else {
        prepare_definition(path, project)?
    };
    let workspace = stage_workspace(state_path, state)?;
    let replace = check_workspace_destination(state_path)?;
    // The companion is independently recoverable. Keep the previous one
    // until publishing the definition has succeeded.
    if let Some(file) = &existing {
        if let Some(original) = original.as_ref().filter(|_| source == Some(path)) {
            if read_definition_bytes(file)?.as_slice() != original {
                return Err("The project file changed on disk while saving.".into());
            }
        }
        check_definition_identity(path, file)?;
        publish_definition(definition, path)?;
    } else {
        definition
            .persist_noclobber(path)
            .map_err(|error| error.to_string())?;
        crate::session::sync_directory(parent_directory(path))?;
    }
    publish_workspace(workspace, state_path, replace)
        .map_err(|e| format!("Project saved. Could not save its workspace snapshot: {e}"))?;
    Ok(())
}

fn publish_file(stage: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
    stage.persist(path).map_err(|e| e.to_string())?;
    crate::session::sync_directory(parent_directory(path))
}

#[cfg(windows)]
fn publish_definition(mut stage: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
    // Rust falls back to a rename that allows replacement with an open
    // destination. Keep the definition lock held throughout publication.
    std::fs::rename(stage.path(), path).map_err(|error| error.to_string())?;
    stage.disable_cleanup(true);
    crate::session::sync_directory(parent_directory(path))
}

#[cfg(not(windows))]
fn publish_definition(stage: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
    publish_file(stage, path)
}

pub(crate) fn write_durable(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut stage = tempfile::NamedTempFile::new_in(parent_directory(path))
        .map_err(|error| error.to_string())?;
    stage.write_all(bytes).map_err(|error| error.to_string())?;
    stage
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    publish_file(stage, path)
}

pub fn read_project_settings(path: &Path) -> Result<serde_json::Value, String> {
    let definition: serde_json::Value = read_json(path, PROJECT_LIMIT)?;
    Ok(definition
        .get("settings")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

fn check_definition_identity(path: &Path, file: &File) -> Result<(), String> {
    let current = crate::file_io::open_regular_nofollow(path).map_err(|error| error.to_string())?;
    let identity = |file| {
        hedit_broker::workspace::local_file_identity(file).map_err(|error| error.to_string())
    };
    if identity(file)? != identity(&current)? {
        return Err("The project file changed on disk while saving.".into());
    }
    Ok(())
}

fn lock_definition(path: &Path) -> Result<Option<File>, String> {
    let Some(file) = open_workspace(path)? else {
        return Ok(None);
    };
    crate::file_io::lock_with_timeout(&file, std::time::Duration::from_millis(250))
        .map_err(|error| format!("Could not lock the project file: {error}"))?;
    check_definition_identity(path, &file)?;
    Ok(Some(file))
}

fn read_definition_bytes(file: &File) -> Result<Vec<u8>, String> {
    let mut reader = file.try_clone().map_err(|error| error.to_string())?;
    reader.rewind().map_err(|error| error.to_string())?;
    crate::file_io::read_bounded(reader, PROJECT_LIMIT).map_err(|error| error.to_string())
}

pub fn save_settings(
    path: &Path,
    expected: &serde_json::Value,
    settings: &serde_json::Value,
) -> Result<(), String> {
    let file = lock_definition(path)?.ok_or("The project file no longer exists.")?;
    let original = read_definition_bytes(&file)?;
    let mut definition: serde_json::Value =
        serde_json::from_slice(&original).map_err(|error| error.to_string())?;
    let changed = || {
        "Project settings changed on disk. Reload the saved values before applying this draft."
            .to_owned()
    };
    if definition
        .get("settings")
        .unwrap_or(&serde_json::Value::Null)
        != expected
    {
        return Err(changed());
    }
    definition
        .as_object_mut()
        .ok_or("The project must be a JSON object.")?
        .insert("settings".into(), settings.clone());
    let project: Project =
        serde_json::from_value(definition.clone()).map_err(|error| error.to_string())?;
    validate_project(&project)?;
    let stage = prepare_definition(path, &definition)?;
    if read_definition_bytes(&file)? != original {
        return Err(changed());
    }
    check_definition_identity(path, &file)?;
    publish_definition(stage, path)
}

#[cfg(test)]
#[test]
fn saving_project_settings_preserves_an_open_reader_of_the_previous_definition() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("demo.hedit-project");
    let original = br#"{"settings": {"formatting": {"indent_size": 2}}, "name": "demo"}"#;
    std::fs::write(&path, original).unwrap();
    let previous = crate::file_io::open_regular_nofollow(&path).unwrap();

    let baseline = serde_json::json!({"formatting": {"indent_size": 2}});
    let updated = serde_json::json!({"formatting": {"indent_size": 4}});
    save_settings(&path, &baseline, &updated).unwrap();

    let saved: serde_json::Value = read_json(&path, PROJECT_LIMIT).unwrap();
    assert_eq!(saved["settings"], updated);
    assert_eq!(saved["name"], "demo");
    assert_eq!(
        crate::file_io::read_bounded(previous, PROJECT_LIMIT).unwrap(),
        original.as_slice()
    );
}

pub fn load(path: &Path) -> Result<(Project, State), String> {
    let (project, state) = load_with_workspace(path)?;
    Ok((project, state.unwrap_or_default()))
}

pub fn load_definition(path: &Path) -> Result<Project, String> {
    let bytes = read_bytes(path, PROJECT_LIMIT)?;
    if workspace_version(bytes.as_slice())
        .map_err(|error| error.to_string())?
        .is_some()
    {
        return Err(format!(
            "{} is a workspace file. Open its project definition instead.",
            path.display()
        ));
    }
    let mut project: Project = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    validate_project(&project)?;
    let parent = parent_directory(path);
    for folder in &mut project.folders {
        if folder.is_relative() {
            *folder = parent.join(&*folder);
        }
        *folder =
            std::fs::canonicalize(&*folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        if !folder.is_dir() {
            return Err("Project roots must be folders.".into());
        }
    }
    let mut seen = std::collections::HashSet::new();
    project.folders.retain(|folder| seen.insert(folder.clone()));
    Ok(project)
}

pub fn load_with_workspace(path: &Path) -> Result<(Project, Option<State>), String> {
    let loaded = open_project(path)?;
    Ok((loaded.project, loaded.state))
}

fn legacy_workspace_is_shared(project: &Path, legacy: &Path, file: &File) -> Result<bool, String> {
    use hedit_broker::workspace::local_file_identity;
    let legacy_identity = local_file_identity(file).ok();
    for entry in std::fs::read_dir(parent_directory(project)).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if project.file_name() == Some(name.as_os_str())
            || legacy.file_name() == Some(name.as_os_str())
            || entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_dir()
        {
            continue;
        }
        let candidate = entry.path();
        let companion = legacy_workspace_path(&candidate);
        let (Some(candidate_name), Some(legacy_name)) = (companion.file_name(), legacy.file_name())
        else {
            continue;
        };
        if candidate_name != legacy_name {
            if candidate_name.as_encoded_bytes().is_ascii()
                && legacy_name.as_encoded_bytes().is_ascii()
                && !candidate_name.eq_ignore_ascii_case(legacy_name)
            {
                continue;
            }
            // Check the actual file when case or Unicode spelling differs.
            let Some(other) = open_workspace(&companion).ok().flatten() else {
                continue;
            };
            if let (Some(expected), Ok(actual)) = (legacy_identity, local_file_identity(&other)) {
                if actual != expected {
                    continue;
                }
            }
        }
        if candidate.canonicalize().ok().as_deref() == Some(project) {
            continue;
        }
        if candidate
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("hedit-project"))
        {
            if let Ok(file) = crate::file_io::open_regular(&candidate) {
                let bytes = crate::file_io::read_bounded(file, PROJECT_LIMIT);
                if bytes.is_ok_and(|bytes| {
                    workspace_version(bytes.as_slice()).ok().flatten().is_some()
                        || serde_json::from_slice::<Project>(&bytes).is_err()
                }) {
                    // A plain source file sharing the stem does not claim a workspace.
                    continue;
                }
            }
        }
        return Ok(true);
    }
    Ok(false)
}

fn read_legacy_workspace(file: File) -> Result<Option<State>, String> {
    if file.metadata().map_err(|error| error.to_string())?.len() <= PROJECT_LIMIT {
        let bytes =
            crate::file_io::read_bounded(file, PROJECT_LIMIT).map_err(|error| error.to_string())?;
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if ["folders", "settings", "tasks"]
            .iter()
            .any(|key| value.get(key).is_some())
        {
            // Older versions also allowed a definition ending in .hedit-workspace.
            return Ok(None);
        }
        return serde_json::from_value(value)
            .map(Some)
            .map_err(|error| error.to_string());
    }
    read_json_stream(
        &file,
        WORKSPACE_LIMIT,
        "Project workspace exceeds its file size limit.",
    )
    .map(Some)
}

pub fn open_project(path: &Path) -> Result<OpenedProject, String> {
    open_project_with_store(path, None)
}

pub fn open_project_for_session(
    path: &Path,
    store: &crate::session::SessionStore,
) -> Result<OpenedProject, String> {
    open_project_with_store(path, Some(store))
}

fn open_project_with_store(
    path: &Path,
    store: Option<&crate::session::SessionStore>,
) -> Result<OpenedProject, String> {
    let path = path.canonicalize().map_err(|error| error.to_string())?;
    let project = load_definition(&path)?;
    const LIMIT_ERROR: &str = "Project workspace exceeds its file size limit.";
    let mut legacy_workspace = None;
    let private = store
        .map(|store| open_workspace(&session_workspace_path(&path, store)))
        .transpose()?
        .flatten();
    let companion = match private {
        Some(file) => Some(file),
        None => open_workspace(&workspace_path(&path))?,
    };
    let state = if let Some(file) = companion {
        let workspace: WorkspaceFile<State> =
            read_json_stream(&file, WORKSPACE_LIMIT, LIMIT_ERROR)?;
        if workspace.hedit_workspace != WORKSPACE_VERSION {
            return Err("Unrecognized project workspace format.".into());
        }
        Some(workspace.state)
    } else {
        let legacy = legacy_workspace_path(&path);
        if let Some(file) = open_workspace(&legacy)? {
            if legacy_workspace_is_shared(&path, &legacy, &file).unwrap_or(true) {
                legacy_workspace = Some(legacy);
                None
            } else {
                read_legacy_workspace(file)?
            }
        } else {
            None
        }
    };
    if let Some(state) = &state {
        validate_workspace(state)?;
    }
    Ok(OpenedProject {
        path,
        project,
        state,
        legacy_workspace,
    })
}

/// The saved scope responsible for one resolved formatting property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormattingSource {
    User,
    UserLanguage,
    Project,
    ProjectLanguage,
    EditorConfig {
        path: PathBuf,
        property: &'static str,
        unset: bool,
    },
}
pub type FormattingSources = BTreeMap<&'static str, FormattingSource>;
pub struct ResolvedFormatting {
    pub formatting: Formatting,
    pub sources: FormattingSources,
}
fn record_sources(sources: &mut FormattingSources, value: &Formatting, source: FormattingSource) {
    macro_rules! record { ($($field:ident),*) => {$(if value.$field.is_some() { sources.insert(stringify!($field), source.clone()); })*}; }
    record!(
        indent_style,
        indent_size,
        end_of_line,
        insert_final_newline,
        trim_trailing_whitespace,
        charset
    );
}
/// Resolve without collecting provenance on ordinary editor open/save paths.
pub fn formatting(
    path: &Path,
    language: &str,
    defaults: &Defaults,
    project: Option<&Defaults>,
) -> Result<Formatting, String> {
    resolve_formatting(path, language, defaults, project, None)
}
/// Settings inspectors request provenance explicitly and use the same cascade.
pub fn resolved_formatting(
    path: &Path,
    language: &str,
    defaults: &Defaults,
    project: Option<&Defaults>,
) -> Result<ResolvedFormatting, String> {
    let mut sources = FormattingSources::new();
    let formatting = resolve_formatting(path, language, defaults, project, Some(&mut sources))?;
    Ok(ResolvedFormatting {
        formatting,
        sources,
    })
}
fn resolve_formatting(
    path: &Path,
    language: &str,
    defaults: &Defaults,
    project: Option<&Defaults>,
    mut sources: Option<&mut FormattingSources>,
) -> Result<Formatting, String> {
    let mut format = defaults.formatting.clone();
    if let Some(sources) = sources.as_deref_mut() {
        record_sources(sources, &format, FormattingSource::User);
    }
    if let Some(p) = defaults.languages.get(language) {
        format.overlay(p);
        if let Some(sources) = sources.as_deref_mut() {
            record_sources(sources, p, FormattingSource::UserLanguage);
        }
    }
    if let Some(p) = project {
        format.overlay(&p.formatting);
        if let Some(sources) = sources.as_deref_mut() {
            record_sources(sources, &p.formatting, FormattingSource::Project);
        }
        if let Some(f) = p.languages.get(language) {
            format.overlay(f);
            if let Some(sources) = sources.as_deref_mut() {
                record_sources(sources, f, FormattingSource::ProjectLanguage);
            }
        }
    }
    let mut configs = Vec::new();
    for parent in path.ancestors().skip(1) {
        let config = parent.join(".editorconfig");
        if !config.exists() {
            continue;
        }
        let text =
            read_text(&config, 256 * 1024).map_err(|e| format!("{}: {e}", config.display()))?;
        let text = text
            .strip_prefix('\u{feff}')
            .map(str::to_owned)
            .unwrap_or(text);
        let root = text
            .lines()
            .take_while(|l| !l.trim().starts_with('['))
            .filter_map(|line| line.split_once('='))
            .filter(|(key, _)| key.trim().eq_ignore_ascii_case("root"))
            .last()
            .is_some_and(|(_, value)| value.trim().eq_ignore_ascii_case("true"));
        configs.push((parent.to_path_buf(), text));
        if root {
            break;
        }
    }
    let width = |value: &str| value.parse::<u8>().ok().filter(|n| (1..=8).contains(n));
    let mut values = BTreeMap::new();
    let mut origins = sources.is_some().then(BTreeMap::<String, PathBuf>::new);
    for (parent, text) in configs.into_iter().rev() {
        let relative = path.strip_prefix(&parent).unwrap_or(path).to_string_lossy();
        #[cfg(windows)]
        let relative = relative.replace('\\', "/");
        let mut applies = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with(['#', ';']) || line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let pattern = &line[1..line.len() - 1];
                let target = if pattern.contains('/') {
                    &relative[..]
                } else {
                    relative.rsplit('/').next().unwrap_or(&relative)
                };
                applies = editor_glob(pattern.trim_start_matches('/'), target);
                continue;
            }
            if applies {
                if let Some((k, v)) = line.split_once('=') {
                    let key = k.trim().to_lowercase();
                    let value = v.trim().to_lowercase();
                    let supported = value == "unset"
                        || match key.as_str() {
                            "indent_size" => value == "tab" || width(&value).is_some(),
                            "tab_width" => width(&value).is_some(),
                            "indent_style" => matches!(value.as_str(), "tab" | "space"),
                            "end_of_line" => matches!(value.as_str(), "lf" | "crlf"),
                            "insert_final_newline" | "trim_trailing_whitespace" => {
                                matches!(value.as_str(), "true" | "false")
                            }
                            "charset" => matches!(
                                value.as_str(),
                                "latin1" | "utf-8" | "utf-8-bom" | "utf-16be" | "utf-16le"
                            ),
                            _ => false,
                        };
                    if !supported {
                        continue;
                    }
                    if let Some(origins) = &mut origins {
                        origins.insert(key.clone(), parent.join(".editorconfig"));
                    }
                    values.insert(key, value);
                }
            }
        }
    }
    macro_rules! origin {
        ($field:literal,$property:literal,$unset:expr) => {
            if let (Some(sources), Some(origins)) = (sources.as_deref_mut(), origins.as_ref()) {
                if let Some(path) = origins.get($property) {
                    sources.insert(
                        $field,
                        FormattingSource::EditorConfig {
                            path: path.clone(),
                            property: $property,
                            unset: $unset,
                        },
                    );
                }
            }
        };
    }
    // Resolve dependent indentation values after the complete cascade. A child
    // tab_width must also affect an inherited indent_size = tab.
    match values.get("indent_size").map(String::as_str) {
        Some("unset") => {
            format.indent_size = None;
            origin!("indent_size", "indent_size", true);
        }
        Some("tab") | None => {
            if let Some(value) = values.get("tab_width").and_then(|value| width(value)) {
                format.indent_size = Some(value);
                origin!("indent_size", "tab_width", false);
            }
        }
        Some(_) => {
            if let Some(value) = values.get("indent_size").and_then(|value| width(value)) {
                format.indent_size = Some(value);
                origin!("indent_size", "indent_size", false);
            }
        }
    }
    for (key, value) in values {
        // EditorConfig plugins ignore unsupported values. Project JSON is
        // validated separately and still reports configuration errors.
        match (key.as_str(), value.as_str()) {
            ("indent_style", "tab") => {
                origin!("indent_style", "indent_style", false);
                format.indent_style = Some("tabs".into());
            }
            ("indent_style", "space") => {
                origin!("indent_style", "indent_style", false);
                format.indent_style = Some("spaces".into());
            }
            ("indent_style", "unset") => {
                origin!("indent_style", "indent_style", true);
                format.indent_style = None;
            }
            ("end_of_line", "lf" | "crlf") => {
                origin!("end_of_line", "end_of_line", false);
                format.end_of_line = Some(value);
            }
            ("end_of_line", "unset") => {
                origin!("end_of_line", "end_of_line", true);
                format.end_of_line = None;
            }
            ("insert_final_newline", "true" | "false") => {
                origin!("insert_final_newline", "insert_final_newline", false);
                format.insert_final_newline = Some(value == "true");
            }
            ("insert_final_newline", "unset") => {
                origin!("insert_final_newline", "insert_final_newline", true);
                format.insert_final_newline = None;
            }
            ("trim_trailing_whitespace", "true" | "false") => {
                origin!(
                    "trim_trailing_whitespace",
                    "trim_trailing_whitespace",
                    false
                );
                format.trim_trailing_whitespace = Some(value == "true");
            }
            ("trim_trailing_whitespace", "unset") => {
                origin!("trim_trailing_whitespace", "trim_trailing_whitespace", true);
                format.trim_trailing_whitespace = None;
            }
            ("charset", "latin1") => {
                origin!("charset", "charset", false);
                format.charset = Some("ISO-8859-1".into());
            }
            ("charset", "utf-8" | "utf-8-bom" | "utf-16be" | "utf-16le") => {
                origin!("charset", "charset", false);
                format.charset = Some(value);
            }
            ("charset", "unset") => {
                origin!("charset", "charset", true);
                format.charset = None;
            }
            _ => (),
        }
    }
    format.validate()?;
    Ok(format)
}
fn editor_glob(pattern: &str, text: &str) -> bool {
    // Expand ranges to the numeric spellings present in this path. A large
    // range costs the same as a small one and never enumerates the interval.
    static RANGE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\\.|\[(?:\\.|[^\\\]])*\]|\{(-?[0-9]+)\.\.(-?[0-9]+)\}").unwrap()
    });
    let mut rewritten = String::new();
    let mut end = 0;
    for range in RANGE.captures_iter(pattern) {
        let whole = range.get(0).unwrap();
        let (Some(first), Some(last)) = (range.get(1), range.get(2)) else {
            continue;
        };
        let (Ok(first), Ok(last)) = (first.as_str().parse::<i64>(), last.as_str().parse::<i64>())
        else {
            return false;
        };
        if first >= last {
            return false;
        }
        let mut choices = std::collections::BTreeSet::new();
        for (start, ch) in text.char_indices() {
            if !ch.is_ascii_digit() && ch != '-' {
                continue;
            }
            let digits = start + usize::from(ch == '-');
            for (index, digit) in text[digits..].bytes().take(19).enumerate() {
                if !digit.is_ascii_digit() {
                    break;
                }
                let candidate = &text[start..digits + index + 1];
                if candidate
                    .parse::<i64>()
                    .is_ok_and(|n| (first..=last).contains(&n))
                {
                    choices.insert(candidate);
                }
            }
        }
        rewritten.push_str(&pattern[end..whole.start()]);
        if choices.is_empty() {
            // This branch cannot match a filename. Preserve other branches
            // of a surrounding brace alternative.
            rewritten.push('\0');
        } else if choices.len() == 1 {
            rewritten.push_str(choices.first().unwrap());
        } else {
            rewritten.push('{');
            rewritten.push_str(&choices.into_iter().collect::<Vec<_>>().join(","));
            rewritten.push('}');
        }
        end = whole.end();
    }
    let pattern = if end == 0 {
        pattern
    } else {
        rewritten.push_str(&pattern[end..]);
        &rewritten
    };
    crate::search::glob_escaped(pattern, text)
        || pattern
            .strip_prefix("**/")
            .is_some_and(|p| crate::search::glob_escaped(p, text))
}
pub fn clean(text: &str, format: &Formatting, eol: &str) -> String {
    let mut text = if format.trim_trailing_whitespace == Some(true) {
        text.split_inclusive('\n')
            .map(|line| {
                let (content, ending) = if let Some(t) = line.strip_suffix("\r\n") {
                    (t, "\r\n")
                } else if let Some(t) = line.strip_suffix('\n') {
                    (t, "\n")
                } else {
                    (line, "")
                };
                content.trim_end_matches([' ', '\t']).to_owned() + ending
            })
            .collect::<String>()
    } else {
        text.to_owned()
    };
    if format.insert_final_newline == Some(true) && !text.is_empty() && !text.ends_with('\n') {
        text.push_str(if eol == "CRLF" { "\r\n" } else { "\n" });
    }
    text
}

#[cfg(test)]
mod provenance_tests {
    use super::*;
    #[test]
    fn sources_follow_language_project_editorconfig_and_unset_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("src");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(dir.path().join(".editorconfig"),"root = true\n[*]\nindent_size = tab\ntab_width = 6\ntrim_trailing_whitespace = unset\n").unwrap();
        std::fs::write(
            child.join(".editorconfig"),
            "[*]\ntab_width = 8\nend_of_line = crlf\ncharset = unsupported\n",
        )
        .unwrap();
        let mut user = Defaults {
            formatting: Formatting {
                indent_style: Some("tabs".into()),
                indent_size: Some(2),
                trim_trailing_whitespace: Some(true),
                charset: Some("utf-8".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        user.languages.insert(
            "rust".into(),
            Formatting {
                insert_final_newline: Some(true),
                ..Default::default()
            },
        );
        let mut project = Defaults {
            formatting: Formatting {
                indent_size: Some(4),
                ..Default::default()
            },
            ..Default::default()
        };
        project.languages.insert(
            "rust".into(),
            Formatting {
                indent_style: Some("spaces".into()),
                trim_trailing_whitespace: Some(false),
                ..Default::default()
            },
        );
        let path = child.join("main.rs");
        let result = resolved_formatting(&path, "rust", &user, Some(&project)).unwrap();
        assert_eq!(result.formatting.indent_size, Some(8));
        assert_eq!(result.formatting.indent_style.as_deref(), Some("spaces"));
        assert_eq!(result.formatting.trim_trailing_whitespace, None);
        assert_eq!(result.formatting.insert_final_newline, Some(true));
        assert_eq!(result.formatting.end_of_line.as_deref(), Some("crlf"));
        assert_eq!(result.formatting.charset.as_deref(), Some("utf-8"));
        assert_eq!(
            result.sources["indent_style"],
            FormattingSource::ProjectLanguage
        );
        assert_eq!(
            result.sources["insert_final_newline"],
            FormattingSource::UserLanguage
        );
        assert_eq!(result.sources["charset"], FormattingSource::User);
        assert_eq!(
            result.sources["indent_size"],
            FormattingSource::EditorConfig {
                path: child.join(".editorconfig"),
                property: "tab_width",
                unset: false
            }
        );
        assert_eq!(
            result.sources["trim_trailing_whitespace"],
            FormattingSource::EditorConfig {
                path: dir.path().join(".editorconfig"),
                property: "trim_trailing_whitespace",
                unset: true
            }
        );
        assert_eq!(
            formatting(&path, "rust", &user, Some(&project)).unwrap(),
            result.formatting
        );
    }
}
