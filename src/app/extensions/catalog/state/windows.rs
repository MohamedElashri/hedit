//! Only initialization needs permission to set the directory ACL.
pub(super) fn directory_access(options: &mut std::fs::OpenOptions, created: bool) {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let access = FILE_GENERIC_READ | if created { WRITE_DAC } else { 0 };
    options
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
}
