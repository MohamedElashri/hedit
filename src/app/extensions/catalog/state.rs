//! Private command storage is bound to a persistent approval token, never a path from Lua.
use super::{manifest::LuaPlugin, permissions::open_leaf};
use crate::plugin_runtime::sdk::Storage;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};
#[cfg(windows)]
mod windows;
const DIRECTORY: &str = "extensions-state";
const MAX_BYTES: u64 = 32 * 1024;
const MAX_BUCKETS: usize = 512;
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    values: Storage,
}
fn regular_directory(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return false;
        }
    }
    metadata.is_dir() && !metadata.file_type().is_symlink()
}
fn open_directory(path: &Path, created: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(
            (rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW).bits() as i32,
        );
    }
    #[cfg(windows)]
    windows::directory_access(&mut options, created);
    let directory = options.open(path)?;
    if !regular_directory(&directory.metadata()?) {
        return Err(io::Error::other(
            "Private storage requires a regular directory.",
        ));
    }
    if created {
        hedit_core::private_io::protect_directory(&directory)?;
    } else {
        hedit_core::private_io::verify(&directory)?;
    }
    Ok(directory)
}

fn directory(config: &Path, create: bool) -> io::Result<PathBuf> {
    let path = config.join(DIRECTORY);
    match open_directory(&path, false) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(&path) {
                Ok(()) => open_directory(&path, true)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    open_directory(&path, false)?
                }
                Err(error) => return Err(error),
            };
        }
        Err(error) => return Err(error),
    }
    Ok(path)
}
fn owner(plugin: &LuaPlugin) -> Result<String, String> {
    if !plugin.storage {
        return Err("This command has no private storage permission.".into());
    }
    plugin
        .approval_id()
        .ok_or_else(|| "Private storage requires persistent command approval.".into())
}
pub(in crate::app::extensions) fn read_state(
    config: &Path,
    plugin: &LuaPlugin,
) -> Result<Storage, String> {
    let owner = owner(plugin)?;
    let path = match directory(config, false) {
        Ok(path) => path.join(format!("{owner}.json")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Storage::default()),
        Err(error) => return Err(error.to_string()),
    };
    let file = match open_leaf(&path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Storage::default()),
        Err(error) => return Err(error.to_string()),
    };
    hedit_core::private_io::verify(&file).map_err(|e| e.to_string())?;
    let bytes = hedit_core::file_io::read_bounded(file, MAX_BYTES).map_err(|e| e.to_string())?;
    let stored: Stored =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid private command storage.")?;
    if stored.version != 1 {
        return Err("Unsupported private storage version.".into());
    }
    stored.values.validate().map_err(|e| e.to_string())?;
    Ok(stored.values)
}
/// Caller retains the authorization lock through this atomic file update.
pub(in crate::app::extensions) fn write_state(
    config: &Path,
    plugin: &LuaPlugin,
    values: &Storage,
) -> Result<(), String> {
    values.validate().map_err(|e| e.to_string())?;
    let owner = owner(plugin)?;
    let root = directory(config, true).map_err(|e| e.to_string())?;
    let path = root.join(format!("{owner}.json"));
    if !path.exists()
        && fs::read_dir(&root)
            .map_err(|e| e.to_string())?
            .take(MAX_BUCKETS)
            .count()
            >= MAX_BUCKETS
    {
        return Err("Too many private storage buckets.".into());
    }
    match open_leaf(&path, OpenOptions::new().read(true)) {
        Ok(file) => hedit_core::private_io::verify(&file).map_err(|e| e.to_string())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    hedit::projects::atomic_json(
        &path,
        &Stored {
            version: 1,
            values: values.clone(),
        },
    )
}
/// Run after replacing grant storage, while the extension policy lock is held.
pub(super) fn prune(config: &Path, active: &BTreeSet<String>) -> Result<(), String> {
    let path = match directory(config, false) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let mut files = Vec::new();
    for (count, entry) in entries.take(MAX_BUCKETS + 1).enumerate() {
        let entry = entry.map_err(|e| e.to_string())?;
        if count == MAX_BUCKETS {
            return Err("Too many private storage buckets.".into());
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err("Invalid private storage filename.".into());
        };
        if name.starts_with(".tmp") {
            continue;
        }
        let token = name
            .strip_suffix(".json")
            .filter(|t| {
                t.len() == 32
                    && t.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            .ok_or("Invalid private storage filename.")?;
        if !active.contains(token) {
            files.push(entry.path());
        }
    }
    for file in files {
        fs::remove_file(file).map_err(|e| e.to_string())?;
    }
    Ok(())
}
