//! Change tokens for worker-local caches. Unsupported filesystems are uncached.
use std::{fs::File, path::Path};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Version {
    device: u64,
    identity: u128,
    modified: i128,
    changed: i128,
}

#[cfg(unix)]
fn version(metadata: std::fs::Metadata) -> Option<Version> {
    use std::os::unix::fs::MetadataExt;
    let nanos = |seconds, fraction| i128::from(seconds) * 1_000_000_000 + i128::from(fraction);
    let changed = nanos(metadata.ctime(), metadata.ctime_nsec());
    (changed != 0).then(|| Version {
        device: metadata.dev(),
        identity: u128::from(metadata.ino()),
        modified: nanos(metadata.mtime(), metadata.mtime_nsec()),
        changed,
    })
}

#[cfg(unix)]
pub(super) fn file(file: &File) -> Option<Version> {
    version(file.metadata().ok()?)
}

#[cfg(unix)]
pub(super) fn directory(path: &Path) -> Option<Version> {
    let metadata = std::fs::metadata(path).ok()?;
    metadata.is_dir().then(|| version(metadata)).flatten()
}

#[cfg(windows)]
pub(super) fn file(file: &File) -> Option<Version> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_ID_INFO,
    };
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    let handle = file.as_raw_handle();
    // SAFETY: Each information class uses its correctly sized output buffer.
    let available = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        ) != 0
            && GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&mut id as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            ) != 0
    };
    (available && basic.ChangeTime != 0).then_some(Version {
        device: id.VolumeSerialNumber,
        identity: u128::from_le_bytes(id.FileId.Identifier),
        modified: i128::from(basic.LastWriteTime) * 100,
        changed: i128::from(basic.ChangeTime) * 100,
    })
}

#[cfg(windows)]
pub(super) fn directory(path: &Path) -> Option<Version> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
    };
    let handle = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    if !handle.metadata().ok()?.is_dir() {
        return None;
    }
    file(&handle)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn file(_: &File) -> Option<Version> {
    None
}

#[cfg(not(any(unix, windows)))]
pub(super) fn directory(_: &Path) -> Option<Version> {
    None
}
