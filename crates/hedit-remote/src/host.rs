//! Descriptor-relative filesystem access with strict no-symlink validation.
use crate::protocol::{Error, Result, MAX_DOCUMENT};
use rustix::fs::{self as sys, Mode, OFlags};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, Metadata},
    io::{Read, Seek},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        net::UnixStream,
    },
    path::{Component, Path, PathBuf},
};

pub(crate) const ENCODED_DOCUMENT_LIMIT: u64 = MAX_DOCUMENT as u64 * 4;

fn components(path: &Path, absolute: bool) -> Result<Vec<OsString>> {
    if path.is_absolute() != absolute || path.as_os_str().as_bytes().len() > 4096 {
        return Err(Error::Permission);
    }
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::RootDir if absolute => (),
            Component::Normal(x) if !x.as_bytes().contains(&0) => parts.push(x.to_owned()),
            _ => return Err(Error::Permission),
        }
    }
    if parts.is_empty() {
        return Err(Error::Permission);
    }
    Ok(parts)
}

fn open_dir(parent: &File, name: &OsStr) -> Result<File> {
    sys::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| Error::Permission)
}

pub fn absolute_directory(path: &Path) -> Result<File> {
    let mut dir = File::open("/").map_err(|_| Error::Permission)?;
    for part in components(path, true)? {
        dir = open_dir(&dir, &part)?;
    }
    Ok(dir)
}

fn private_acl(file: &File) -> Result<()> {
    hedit_core::file_io::reject_extended_acl_grants(file).map_err(|_| Error::Permission)
}
pub fn private_directory(path: &Path) -> Result<File> {
    private_directory_mode(path, true)
}
pub fn private_directory_mode(path: &Path, durable: bool) -> Result<File> {
    open_private_directory(path, durable, true)
}
pub fn existing_private_directory(path: &Path) -> Result<File> {
    open_private_directory(path, true, false)
}
fn open_private_directory(path: &Path, durable: bool, create: bool) -> Result<File> {
    let mut dir = File::open("/").map_err(|_| Error::Permission)?;
    for part in components(path, true)? {
        let meta = dir.metadata().map_err(|_| Error::Permission)?;
        if meta.uid() != 0 && meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(Error::Permission);
        }
        if meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0 {
            return Err(Error::Permission);
        }
        private_acl(&dir)?;
        if create {
            match sys::mkdirat(&dir, &part, Mode::from_bits_truncate(0o700)) {
                Ok(()) => dir.sync_all().map_err(|_| Error::Storage)?,
                Err(rustix::io::Errno::EXIST) => (),
                Err(_) => return Err(Error::Permission),
            }
        }
        dir = open_dir(&dir, &part)?;
    }
    let meta = dir.metadata().map_err(|_| Error::Permission)?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(Error::Permission);
    }
    private_acl(&dir)?;
    // The journal cannot promise reboot durability on RAM or network storage.
    #[cfg(target_os = "linux")]
    {
        let stat = sys::fstatfs(&dir).map_err(|_| Error::Storage)?;
        // ext2/3/4, XFS, btrfs, ZFS. Other filesystems need explicit validation.
        if durable
            && ![0xef53_u64, 0x58465342, 0x9123683e, 0x2fc12fc1].contains(&(stat.f_type as u64))
        {
            return Err(Error::Unsupported);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let stat = sys::fstatfs(&dir).map_err(|_| Error::Storage)?;
        let name: Vec<u8> = stat
            .f_fstypename
            .iter()
            .take_while(|x| **x != 0)
            .map(|x| *x as u8)
            .collect();
        if durable && name != b"apfs" {
            return Err(Error::Unsupported);
        }
    }
    Ok(dir)
}
pub fn random_id() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub fn workspace_lock(root: &File) -> Result<File> {
    use sha2::{Digest, Sha256};
    let runtime = std::env::temp_dir()
        .canonicalize()
        .map_err(|_| Error::Storage)?
        .join(format!(
            "hedit-remote-{}",
            rustix::process::geteuid().as_raw()
        ));
    let directory = private_directory_mode(&runtime, false)?;
    let m = root.metadata().map_err(|_| Error::Storage)?;
    let key = Sha256::digest([m.dev().to_be_bytes(), m.ino().to_be_bytes()].concat());
    let name = format!(
        "{}.lock",
        key.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let lock = private_file(&directory, &name)?;
    lock.try_lock().map_err(|_| Error::Busy)?;
    Ok(lock)
}
pub fn parent(root: &File, bytes: &[u8]) -> Result<(File, OsString)> {
    let parts = components(&path(bytes)?, false)?;
    let mut directory = root.try_clone().map_err(|_| Error::Storage)?;
    for part in &parts[..parts.len() - 1] {
        directory = open_dir(&directory, part)?;
    }
    Ok((directory, parts.last().ok_or(Error::Permission)?.clone()))
}
pub fn open_source(root: &File, bytes: &[u8]) -> Result<File> {
    open_optional_source(root, bytes)?.ok_or(Error::Permission)
}

pub(crate) fn open_optional_source(root: &File, bytes: &[u8]) -> Result<Option<File>> {
    let parts = components(&path(bytes)?, false)?;
    let mut parent = root.try_clone().map_err(|_| Error::Storage)?;
    for name in &parts[..parts.len() - 1] {
        match sys::openat(
            &parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(directory) => parent = File::from(directory),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(_) => return Err(Error::Permission),
        }
    }
    let name = parts.last().ok_or(Error::Permission)?;
    let file = match sys::openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(Error::Permission),
    };
    if !file.metadata().map_err(|_| Error::Storage)?.is_file() {
        return Err(Error::Permission);
    }
    Ok(Some(file))
}
pub(crate) fn open_encoded(root: &File, bytes: &[u8]) -> Result<(File, std::fs::Metadata)> {
    let file = open_source(root, bytes)?;
    let before = file.metadata().map_err(|_| Error::Storage)?;
    if before.len() > ENCODED_DOCUMENT_LIMIT {
        return Err(Error::Limit);
    }
    Ok((file, before))
}

pub fn read_encoded(root: &File, bytes: &[u8]) -> Result<(String, String, bool, Vec<u8>)> {
    use sha2::{Digest, Sha256};
    let (mut file, before) = open_encoded(root, bytes)?;
    let limit = ENCODED_DOCUMENT_LIMIT;
    let raw =
        hedit_core::file_io::read_bounded(file.try_clone().map_err(|_| Error::Storage)?, limit)
            .map_err(|_| Error::Storage)?;
    file.rewind().map_err(|_| Error::Storage)?;
    let again =
        hedit_core::file_io::read_bounded(file.try_clone().map_err(|_| Error::Storage)?, limit)
            .map_err(|_| Error::Storage)?;
    if stamp(&before) != stamp(&file.metadata().map_err(|_| Error::Storage)?) || raw != again {
        return Err(Error::Conflict);
    }
    let encoding = hedit_core::text_encoding::detect(&raw).to_string();
    let (text, bom) =
        hedit_core::text_encoding::decode(&raw, &encoding).map_err(|_| Error::Unsupported)?;
    if text.len() > crate::protocol::MAX_DOCUMENT {
        return Err(Error::Limit);
    }
    Ok((text, encoding, bom, Sha256::digest(&raw).to_vec()))
}

pub(crate) fn publish_replacement(
    root: &File,
    path: &[u8],
    text: &str,
    encoding: &str,
    bom: bool,
    expected: &[u8],
) -> std::result::Result<[u8; 32], String> {
    use hedit_core::search::check_undo_size;
    use sha2::{Digest, Sha256};

    check_undo_size(text.len() as u64, MAX_DOCUMENT as u64)?;
    let bytes = hedit_core::text_encoding::encode(text, encoding, bom)?;
    check_undo_size(bytes.len() as u64, ENCODED_DOCUMENT_LIMIT)?;
    atomic_save(root, path, &bytes, Some(expected)).map_err(|error| error.to_string())?;
    Ok(Sha256::digest(&bytes).into())
}

pub fn atomic_save(root: &File, path: &[u8], bytes: &[u8], expected: Option<&[u8]>) -> Result<()> {
    atomic_save_with(root, path, bytes, expected, |_, _| Ok(()))
}

pub(crate) fn atomic_save_with(
    root: &File,
    path: &[u8],
    bytes: &[u8],
    expected: Option<&[u8]>,
    before_publish: impl FnOnce(&Metadata, &OsStr) -> Result<()>,
) -> Result<()> {
    use std::io::Write;
    let (directory, name) = parent(root, path)?;
    let old = match sys::openat(
        &directory,
        &name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Some(File::from(fd)),
        Err(rustix::io::Errno::NOENT) => None,
        Err(_) => return Err(Error::Permission),
    };
    let original = match (&old, expected) {
        (Some(file), Some(_)) => {
            let metadata = file.metadata().map_err(|_| Error::Storage)?;
            if !metadata.is_file() || metadata.permissions().readonly() {
                return Err(Error::Permission);
            }
            if metadata.len() > ENCODED_DOCUMENT_LIMIT {
                return Err(Error::Limit);
            }
            Some(stamp(&metadata))
        }
        (None, None) => None,
        _ => return Err(Error::Conflict),
    };
    let temporary = OsString::from(format!(".hedit-{}", random_id()?));
    let mut staged: File = sys::openat(
        &directory,
        &temporary,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map(File::from)
    .map_err(|_| Error::Storage)?;
    let result = (|| {
        if let Some(source) = &old {
            hedit_core::document::copy_permissions(source, &staged)
                .map_err(|_| Error::Permission)?;
        }
        staged.write_all(bytes).map_err(|_| Error::Storage)?;
        staged.sync_all().map_err(|_| Error::Storage)?;
        if let Some(original) = original {
            let fresh = open_source(root, path)?;
            if stamp(&fresh.metadata().map_err(|_| Error::Storage)?) != original {
                return Err(Error::Conflict);
            }
            // Validate the old payload once, after staging. The recorded
            // ctime also covers permission changes during the write.
            let digest =
                hedit_core::file_io::sha256(&fresh, original.2).map_err(|_| Error::Storage)?;
            if expected != Some(digest.as_slice())
                || stamp(&fresh.metadata().map_err(|_| Error::Storage)?) != original
                || stamp(
                    &open_source(root, path)?
                        .metadata()
                        .map_err(|_| Error::Storage)?,
                ) != original
            {
                return Err(Error::Conflict);
            }
        }
        before_publish(&staged.metadata().map_err(|_| Error::Storage)?, &temporary)?;
        if old.is_some() {
            sys::renameat(&directory, &temporary, &directory, &name).map_err(|_| Error::Storage)?;
        } else {
            rename_noreplace(&directory, &temporary, &directory, &name)?;
        }
        directory.sync_all().map_err(|_| Error::Storage)
    })();
    if result.is_err() {
        let _ = sys::unlinkat(&directory, &temporary, sys::AtFlags::empty());
    }
    result
}
pub fn rename_noreplace(from: &File, name: &OsStr, to: &File, target: &OsStr) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        sys::renameat_with(from, name, to, target, sys::RenameFlags::NOREPLACE)
            .map_err(|_| Error::Conflict)
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        let a = CString::new(name.as_bytes()).map_err(|_| Error::Permission)?;
        let b = CString::new(target.as_bytes()).map_err(|_| Error::Permission)?;
        // SAFETY: directory descriptors and NUL-terminated names remain live.
        if unsafe {
            libc::renameatx_np(
                from.as_raw_fd(),
                a.as_ptr(),
                to.as_raw_fd(),
                b.as_ptr(),
                libc::RENAME_EXCL,
            )
        } == 0
        {
            Ok(())
        } else {
            Err(Error::Conflict)
        }
    }
}

pub(crate) fn confirm_save(root: &File, path: &[u8], proof: &[u8]) -> Result<bool> {
    use sha2::{Digest, Sha256};
    let evidence = publication_evidence(proof)?;
    let (Ok(source), Ok((directory, _))) = (open_source(root, path), parent(root, path)) else {
        return Ok(false);
    };
    let before = source.metadata().map_err(|_| Error::Storage)?;
    if evidence.is_some_and(|(identity, _)| !matches_save_identity(identity, &before)) {
        return Ok(false);
    }
    let bytes =
        hedit_core::file_io::read_bounded(source, (crate::protocol::MAX_DOCUMENT * 4) as u64)
            .map_err(|_| Error::Storage)?;
    let Ok(current) =
        open_source(root, path).and_then(|f| f.metadata().map_err(|_| Error::Storage))
    else {
        return Ok(false);
    };
    if stamp(&before) != stamp(&current) || Sha256::digest(&bytes).as_slice() != &proof[..32] {
        return Ok(false);
    }
    directory.sync_all().map_err(|_| Error::Storage)?;
    Ok(true)
}

fn publication_evidence(proof: &[u8]) -> Result<Option<(&[u8], &OsStr)>> {
    if proof.len() == 32 {
        return Ok(None); // A 0.7.x intent only recorded the content digest.
    }
    let temporary = proof.get(48..).ok_or(Error::Corrupt)?;
    let id = temporary.strip_prefix(b".hedit-").ok_or(Error::Corrupt)?;
    if id.len() != 64 || !id.iter().all(u8::is_ascii_hexdigit) {
        return Err(Error::Corrupt);
    }
    Ok(Some((&proof[32..48], OsStr::from_bytes(temporary))))
}

fn matches_save_identity(identity: &[u8], metadata: &Metadata) -> bool {
    identity[..8] == metadata.dev().to_be_bytes() && identity[8..] == metadata.ino().to_be_bytes()
}

pub(crate) fn discard_unpublished_save(root: &File, path: &[u8], proof: &[u8]) -> Result<bool> {
    let Some((identity, temporary)) = publication_evidence(proof)? else {
        return Ok(false);
    };
    let Ok((directory, _)) = parent(root, path) else {
        return Ok(false);
    };
    let staged = match sys::openat(
        &directory,
        temporary,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => File::from(file),
        Err(_) => return Ok(false),
    };
    let metadata = staged.metadata().map_err(|_| Error::Storage)?;
    if !metadata.is_file() || !matches_save_identity(identity, &metadata) {
        return Ok(false);
    }
    sys::unlinkat(&directory, temporary, sys::AtFlags::empty()).map_err(|_| Error::Storage)?;
    directory.sync_all().map_err(|_| Error::Storage)?;
    Ok(true)
}

pub fn private_file(dir: &File, name: &str) -> Result<File> {
    open_private_file(dir, name, OFlags::RDWR | OFlags::CREATE)
}

pub fn existing_private_file(dir: &File, name: &str) -> Result<File> {
    open_private_file(dir, name, OFlags::RDONLY)
}

fn open_private_file(dir: &File, name: &str, flags: OFlags) -> Result<File> {
    let file: File = sys::openat(
        dir,
        name,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::from_bits_truncate(0o600),
    )
    .map(File::from)
    .map_err(|_| Error::Permission)?;
    check_private_file_metadata(&file.metadata().map_err(|_| Error::Permission)?)?;
    private_acl(&file)?;
    Ok(file)
}

pub fn check_private_file_metadata(m: &Metadata) -> Result<()> {
    if !m.is_file()
        || m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o077 != 0
        || m.nlink() != 1
    {
        return Err(Error::Permission);
    }
    Ok(())
}

pub fn path(bytes: &[u8]) -> Result<PathBuf> {
    if bytes.is_empty() || bytes.len() > 4096 || bytes.contains(&0) {
        return Err(Error::Permission);
    }
    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}
pub fn path_or_empty(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

pub(crate) type Stamp = (u64, u64, u64, i64, i64, i64, i64);
pub(crate) fn stamp(m: &Metadata) -> Stamp {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

pub fn read_source(root: &File, bytes: &[u8]) -> Result<String> {
    let parts = components(&path(bytes)?, false)?;
    let mut dir = root.try_clone().map_err(|_| Error::Storage)?;
    for p in &parts[..parts.len() - 1] {
        dir = open_dir(&dir, p)?;
    }
    let mut file: File = sys::openat(
        &dir,
        parts.last().ok_or(Error::Permission)?,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| Error::Permission)?;
    let initial = file.metadata().map_err(|_| Error::Storage)?;
    if !initial.is_file() {
        return Err(Error::Permission);
    }
    if initial.len() > MAX_DOCUMENT as u64 {
        return Err(Error::Limit);
    }
    let mut first = Vec::new();
    (&mut file)
        .take(MAX_DOCUMENT as u64 + 1)
        .read_to_end(&mut first)
        .map_err(|_| Error::Storage)?;
    if first.len() > MAX_DOCUMENT {
        return Err(Error::Limit);
    }
    file.rewind().map_err(|_| Error::Storage)?;
    let mut second = Vec::new();
    (&mut file)
        .take(MAX_DOCUMENT as u64 + 1)
        .read_to_end(&mut second)
        .map_err(|_| Error::Storage)?;
    if stamp(&initial) != stamp(&file.metadata().map_err(|_| Error::Storage)?) || first != second {
        return Err(Error::Conflict);
    }
    String::from_utf8(first).map_err(|_| Error::Unsupported)
}

pub fn verify_peer(stream: &UnixStream) -> Result<()> {
    #[cfg(target_os = "linux")]
    let uid = rustix::net::sockopt::socket_peercred(stream)
        .map_err(|_| Error::Permission)?
        .uid
        .as_raw();
    #[cfg(target_os = "macos")]
    let uid = {
        use std::os::fd::AsRawFd;
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: valid socket descriptor and writable uid/gid storage.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(Error::Permission);
        }
        uid
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(Error::Unsupported);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if uid != rustix::process::geteuid().as_raw() {
        return Err(Error::Permission);
    }
    Ok(())
}
