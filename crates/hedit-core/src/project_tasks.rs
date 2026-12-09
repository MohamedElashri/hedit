//! Portable project tasks shared by the editor and SSH helper.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const DEFINITION_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub name: String,
    pub shell_cmd: String,
    #[serde(default, skip_serializing_if = "empty_working_directory")]
    pub working_dir: PathBuf,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_regex: String,
}

fn empty_working_directory(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

pub fn validate_tasks(tasks: &[Task]) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    if tasks.len() > 64 {
        return Err("Declare at most 64 project tasks.".into());
    }
    for task in tasks {
        if task.name.is_empty()
            || task.name.len() > 80
            || task.name.trim() != task.name
            || task.name.chars().any(char::is_control)
            || !names.insert(&task.name)
            || task.shell_cmd.trim().is_empty()
            || task.shell_cmd.len() > 8192
            || task.shell_cmd.contains('\0')
            || task.working_dir.components().any(|part| {
                !matches!(
                    part,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            })
            || task.file_regex.len() > 4096
            || (!task.file_regex.is_empty() && regex::Regex::new(&task.file_regex).is_err())
        {
            return Err(format!("Invalid project task {:?}. Use a unique name, shell command, project-relative folder and optional diagnostic regex.", task.name));
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Catalog {
    pub tasks: Vec<Task>,
    pub digest: [u8; 32],
}

pub fn parse_definition(bytes: &[u8]) -> Result<Catalog, String> {
    #[derive(Deserialize)]
    struct Definition {
        #[serde(default)]
        tasks: Vec<Task>,
    }
    let definition: Definition =
        serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    validate_tasks(&definition.tasks)?;
    Ok(Catalog {
        tasks: definition.tasks,
        digest: Sha256::digest(bytes).into(),
    })
}
