//! Owner-only privacy checks shared by extension storage and recovery journals.
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};
#[cfg(windows)]
mod windows;
pub fn verify(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        if metadata.uid() != rustix::process::geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Private data requires owner-only access.",
            ));
        }
        crate::file_io::reject_extended_acl_grants(file)?;
    }
    #[cfg(windows)]
    windows::verify_file(file)?;
    Ok(())
}

/// Session directories created by older releases can be readable by others.
/// The entries inside them must have their own private access policy.
pub fn verify_state_directory(file: &File) -> io::Result<()> {
    if !file.metadata()?.is_dir() {
        return Err(io::Error::other("Session storage requires a directory."));
    }
    verify_state(file)
}

pub fn verify_state_file(file: &File) -> io::Result<()> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Editor state requires a regular file."));
    }
    verify_state(file)
}

fn verify_state(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        if metadata.uid() != rustix::process::geteuid().as_raw() || metadata.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Session storage must be owned by you and writable only by you.",
            ));
        }
        crate::file_io::reject_extended_acl_grants(file)?;
    }
    #[cfg(windows)]
    windows::verify_state(file)?;
    Ok(())
}

pub fn open_state_directory(path: &Path) -> io::Result<File> {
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
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let directory = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if directory.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("Editor state cannot be a reparse point."));
        }
    }
    verify_state_directory(&directory)?;
    Ok(directory)
}
pub fn temp_directory(parent: &Path, prefix: &str) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};
        builder.permissions(Permissions::from_mode(0o700));
    }
    let directory = builder.tempdir_in(parent)?;
    open_state_directory(directory.path())?;
    Ok(directory)
}

/// Restrict only a newly created empty, host-owned directory before writing data.
/// Existing sensitive directories must be verified, never silently repaired.
pub fn protect_directory(file: &File) -> io::Result<()> {
    if !file.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Private storage requires a directory.",
        ));
    }
    #[cfg(windows)]
    windows::protect_directory(file)?;
    verify(file)
}
