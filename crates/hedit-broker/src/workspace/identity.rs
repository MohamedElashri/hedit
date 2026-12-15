//! Native identity only; path policy and all broker semantics are shared.
use super::*;
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub volume: u64,
    #[serde(with = "file_id")]
    pub file: u128,
}
mod file_id {
    pub fn serialize<S: serde::Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{value:032x}"))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<u128, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(decoder)?;
        if value.len() != 32
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(serde::de::Error::custom("invalid physical file identity"));
        }
        u128::from_str_radix(&value, 16).map_err(serde::de::Error::custom)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub identity: Identity,
    pub bytes: u64,
    pub changed: i128,
    pub modified: i128,
}
#[cfg(unix)]
fn stamp(metadata: &std::fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    Stamp {
        identity: Identity {
            volume: metadata.dev(),
            file: u128::from(metadata.ino()),
        },
        bytes: metadata.len(),
        changed: i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec()),
        modified: i128::from(metadata.mtime()) * 1_000_000_000 + i128::from(metadata.mtime_nsec()),
    }
}
pub(crate) fn directory(directory: &Dir) -> io::Result<Identity> {
    directory_file(&directory.try_clone()?.into_std_file())
}

pub(crate) fn directory_file(file: &std::fs::File) -> io::Result<Identity> {
    #[cfg(unix)]
    {
        let metadata = file.metadata()?;
        if !metadata.is_dir() {
            return Err(denied());
        }
        Ok(stamp(&metadata).identity)
    }
    #[cfg(windows)]
    {
        let (stamp, attributes, _) = windows(file)?;
        if attributes & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(denied());
        }
        Ok(stamp.identity)
    }
}

#[cfg(unix)]
pub(crate) fn pin_local_directory(path: &Path) -> io::Result<std::fs::File> {
    Dir::open_ambient_dir(path, ambient_authority()).map(Dir::into_std_file)
}

#[cfg(windows)]
pub(crate) fn pin_local_directory(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    // A cap-std directory capability intentionally prevents renames on
    // Windows. This metadata-only handle must let the directory move so the
    // grant can observe a replacement instead of blocking it.
    std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}
pub(crate) fn regular(file: &File) -> io::Result<Stamp> {
    let (stamp, links) = regular_descriptor(&file.try_clone()?.into_std())?;
    if links != 1 {
        return Err(denied());
    }
    Ok(stamp)
}
/// Host-selected image sources may have aliases; scoped workspace/private
/// reads still require a single link through regular(). No authority is granted.
pub(crate) fn regular_descriptor(file: &std::fs::File) -> io::Result<(Stamp, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(denied());
        }
        Ok((stamp(&metadata), metadata.nlink()))
    }
    #[cfg(windows)]
    {
        let (stamp, attributes, links) = windows(file)?;
        if attributes & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Err(denied());
        }
        Ok((stamp, u64::from(links)))
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn local_viewer_file(file: &std::fs::File) -> io::Result<bool> {
    let filesystem = rustix::fs::fstatfs(file)?.f_type;
    // FUSE can represent arbitrary remote transports. Decline it along with
    // standard remote filesystem types for this local-file-only feature.
    Ok(!matches!(
        filesystem as u64,
        0x6969 | 0xFF53_4D42 | 0xFE53_4D42 | 0x517B | 0x0102_1997 | 0x6573_5546
    ))
}

#[cfg(target_os = "macos")]
pub(crate) fn local_viewer_file(file: &std::fs::File) -> io::Result<bool> {
    use std::{mem::MaybeUninit, os::fd::AsRawFd};
    let mut info = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the live descriptor is borrowed and the successful call fills info.
    if unsafe { libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { info.assume_init() }.f_flags & libc::MNT_LOCAL as u32 != 0)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(crate) fn local_viewer_file(_: &std::fs::File) -> io::Result<bool> {
    Ok(false)
}
#[cfg(windows)]
fn windows(file: &std::fs::File) -> io::Result<(Stamp, u32, u32)> {
    use std::{mem, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let handle = file.as_raw_handle();
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    let mut standard = FILE_STANDARD_INFO::default();
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(denied());
    }
    for (class, pointer, size) in [
        (
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            mem::size_of_val(&basic),
        ),
        (
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            mem::size_of_val(&id),
        ),
        (
            FileStandardInfo,
            (&mut standard as *mut FILE_STANDARD_INFO).cast(),
            mem::size_of_val(&standard),
        ),
    ] {
        if unsafe { GetFileInformationByHandleEx(handle, class, pointer, size as u32) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    if basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || standard.DeletePending != 0
        || standard.EndOfFile < 0
    {
        return Err(denied());
    }
    Ok((
        Stamp {
            identity: Identity {
                volume: id.VolumeSerialNumber,
                file: u128::from_le_bytes(id.FileId.Identifier),
            },
            bytes: standard.EndOfFile as u64,
            changed: i128::from(basic.ChangeTime) * 100,
            modified: i128::from(basic.LastWriteTime) * 100,
        },
        basic.FileAttributes,
        standard.NumberOfLinks,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_width_native_file_identities_round_trip_without_json_number_precision_loss() {
        let identity = Identity {
            volume: u64::MAX,
            file: u128::MAX - 42,
        };
        let value = serde_json::to_value(identity).unwrap();
        assert_eq!(value["file"], "ffffffffffffffffffffffffffffffd5");
        assert_eq!(
            serde_json::from_value::<Identity>(value.clone()).unwrap(),
            identity
        );
        for file in [
            serde_json::json!(42),
            serde_json::json!("ff"),
            serde_json::json!("F".repeat(32)),
            serde_json::json!("g".repeat(32)),
        ] {
            let mut value = value.clone();
            value["file"] = file;
            assert!(serde_json::from_value::<Identity>(value).is_err());
        }
    }
}
