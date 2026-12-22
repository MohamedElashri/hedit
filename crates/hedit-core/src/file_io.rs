//! Regular-file reads that cannot wait for pipe writers or exceed a byte limit.
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    path::Path,
};

#[cfg(windows)]
mod windows_local;
#[cfg(windows)]
pub use windows_local::{local_directory_path, local_path_from_handle, open_local_regular};

pub fn open_regular(path: &Path) -> io::Result<File> {
    open_regular_with(path, OpenOptions::new().read(true), true)
}

/// Open a regular file without following a link in its final component.
pub fn open_regular_nofollow(path: &Path) -> io::Result<File> {
    open_regular_with(path, OpenOptions::new().read(true), false)
}

/// Open the final component without following links and deny replacement or
/// writes while held on Windows.
pub fn open_pinned_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        options.share_mode(FILE_SHARE_READ);
    }
    open_regular_with(path, &mut options, false)
}

/// Keep the verified native image bound to launch on Linux. Script and other
/// platform callers must retain their separate path validation.
pub fn command_for_pinned_file(path: &Path, file: &File) -> std::process::Command {
    use std::process::Command;
    #[cfg(target_os = "linux")]
    {
        use std::{
            os::fd::AsRawFd,
            os::unix::{fs::FileExt, process::CommandExt},
        };
        let mut magic = [0; 4];
        let descriptor = std::path::PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        if file
            .read_at(&mut magic, 0)
            .is_ok_and(|size| size == magic.len())
            && magic == *b"\x7fELF"
            && descriptor.exists()
        {
            let mut command = Command::new(descriptor);
            command.arg0(path);
            return command;
        }
    }
    let _ = file;
    Command::new(path)
}

/// Open or create an append-only regular file without following a final symlink.
pub fn open_append_regular_nofollow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    open_private_regular(path, &mut options)
}

/// Open a session lock for exclusive locking, creating it only if requested.
pub fn open_regular_lock(path: &Path, create: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(create);
    open_private_regular(path, &mut options)
}

fn open_private_regular(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    open_regular_with(path, options, false)
}

fn open_regular_with(path: &Path, options: &mut OpenOptions, follow: bool) -> io::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        let mut flags = OFlags::NONBLOCK;
        flags.set(OFlags::NOFOLLOW, !follow);
        options.custom_flags(flags.bits() as i32);
    }
    #[cfg(windows)]
    if !follow {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    let regular = metadata.is_file();
    #[cfg(windows)]
    let regular = {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        regular && (follow || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    };
    if !regular {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular file.",
        ));
    }
    Ok(file)
}

pub fn read_bounded(file: File, limit: u64) -> io::Result<Vec<u8>> {
    if file.metadata()?.len() > limit {
        return Err(size_limit(limit));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(size_limit(limit));
    }
    Ok(bytes)
}

pub fn sha256(input: impl Read, limit: u64) -> io::Result<[u8; 32]> {
    let mut input = input.take(limit.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(hasher.finalize().into());
        }
        if input.limit() == 0 {
            return Err(size_limit(limit));
        }
        hasher.update(&buffer[..count]);
    }
}

fn size_limit(limit: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("File exceeds the {limit}-byte limit."),
    )
}

/// Acquire an exclusive lock with a bounded wait for transient owners.
pub fn lock_with_timeout(
    file: &File,
    timeout: std::time::Duration,
) -> Result<(), std::fs::TryLockError> {
    lock_retry(file, timeout, File::try_lock)
}

/// Shared disclosure guards permit concurrent readers while policy changes stay exclusive.
pub fn lock_shared_with_timeout(
    file: &File,
    timeout: std::time::Duration,
) -> Result<(), std::fs::TryLockError> {
    lock_retry(file, timeout, File::try_lock_shared)
}
fn lock_retry(
    file: &File,
    timeout: std::time::Duration,
    attempt: impl Fn(&File) -> Result<(), std::fs::TryLockError>,
) -> Result<(), std::fs::TryLockError> {
    let started = std::time::Instant::now();
    loop {
        match attempt(file) {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(std::fs::TryLockError::WouldBlock);
                }
                std::thread::sleep(remaining.min(std::time::Duration::from_millis(5)));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Reject macOS extended ACL grants that can bypass private Unix mode bits.
/// Deny entries are harmless. Other platforms must separately enforce their
/// mode/ACL policy; this check alone never establishes ownership or privacy.
pub fn reject_extended_acl_grants(file: &File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::c_void, os::fd::AsRawFd};
        unsafe extern "C" {
            fn acl_get_fd(fd: std::ffi::c_int) -> *mut c_void;
            fn acl_get_entry(
                acl: *mut c_void,
                index: std::ffi::c_int,
                entry: *mut *mut c_void,
            ) -> std::ffi::c_int;
            fn acl_get_tag_type(entry: *mut c_void, tag: *mut std::ffi::c_int) -> std::ffi::c_int;
            fn acl_free(acl: *mut c_void) -> std::ffi::c_int;
        }
        struct Acl(*mut c_void);
        impl Drop for Acl {
            fn drop(&mut self) {
                /* SAFETY: allocated by acl_get_fd, freed exactly once. */
                unsafe {
                    acl_free(self.0);
                }
            }
        }
        // SAFETY: the file descriptor is live; the returned ACL is independently owned.
        let raw = unsafe { acl_get_fd(file.as_raw_fd()) };
        if raw.is_null() {
            return if std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Private files cannot have extended ACL grants.",
                ))
            };
        }
        let acl = Acl(raw);
        let mut index = 0; // ACL_FIRST_ENTRY, then ACL_NEXT_ENTRY (-1).
        loop {
            let mut entry = std::ptr::null_mut();
            // SAFETY: the ACL and output pointer remain valid during this call.
            let found = unsafe { acl_get_entry(acl.0, index, &mut entry) };
            if found == -1 {
                break;
            }
            if found != 0 || entry.is_null() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Private files cannot have extended ACL grants.",
                ));
            }
            let mut tag = 0;
            // SAFETY: entry belongs to the live ACL; tag points to writable storage.
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 || tag != 2 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Private files cannot have extended ACL grants.",
                ));
            } // ACL_EXTENDED_DENY.
            index = -1;
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = file;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[cfg(unix)]
    #[test]
    fn regular_open_can_reject_the_final_symlink_without_disabling_existing_readers() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.txt");
        let link = directory.path().join("link.txt");
        std::fs::write(&target, b"sample text").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(open_regular_nofollow(&link).is_err());
        assert_eq!(
            read_bounded(open_regular(&link).unwrap(), 11).unwrap(),
            b"sample text"
        );
        assert_eq!(
            read_bounded(open_regular_nofollow(&target).unwrap(), 11).unwrap(),
            b"sample text"
        );
    }

    #[test]
    fn lock_open_preserves_existing_bytes_and_only_creates_on_request() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.lock");
        assert_eq!(
            open_regular_lock(&path, false).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        drop(open_regular_lock(&path, true).unwrap());
        std::fs::write(&path, b"existing bytes").unwrap();

        let lock = open_regular_lock(&path, true).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(read_bounded(lock, 64).unwrap(), b"existing bytes");
    }

    #[test]
    fn lock_waits_for_a_transient_owner() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.lock");
        let held = File::create(&path).unwrap();
        held.lock().unwrap();
        let next = File::options().read(true).write(true).open(&path).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            drop(held);
        });
        lock_with_timeout(&next, Duration::from_secs(2)).unwrap();
        release.join().unwrap();
    }

    #[test]
    fn timeout_preserves_the_existing_owner_and_allows_a_later_retry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.lock");
        let held = File::create(&path).unwrap();
        held.lock().unwrap();
        let next = File::options().read(true).write(true).open(&path).unwrap();
        assert!(matches!(
            lock_with_timeout(&next, Duration::from_millis(25)),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        assert!(matches!(
            next.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        // Release explicitly before testing a zero-wait retry. Parallel native
        // tests may temporarily inherit the open description while spawning.
        held.unlock().unwrap();
        drop(held);
        lock_with_timeout(&next, Duration::ZERO).unwrap();
    }
    #[test]
    #[cfg(target_os = "macos")]
    fn private_acl_rejects_grants_even_with_private_modes_and_allows_denies() {
        use std::os::unix::fs::PermissionsExt;
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(reject_extended_acl_grants(file.as_file()).is_ok());
        for (entry, permitted) in [
            ("everyone deny write", true),
            (
                "everyone allow read,readattr,readextattr,readsecurity",
                false,
            ),
        ] {
            assert!(std::process::Command::new("/bin/chmod")
                .args(["+a", entry])
                .arg(file.path())
                .status()
                .unwrap()
                .success());
            assert_eq!(
                file.as_file().metadata().unwrap().permissions().mode() & 0o077,
                0
            );
            assert_eq!(
                reject_extended_acl_grants(file.as_file()).is_ok(),
                permitted
            );
        }
    }
}
