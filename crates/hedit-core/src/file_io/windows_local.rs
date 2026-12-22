//! Open ordinary files and directory metadata without traversing reparse points.
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            NtCreateFile, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
            FILE_SYNCHRONOUS_IO_NONALERT,
        },
    },
    Win32::{
        Foundation::{
            RtlNtStatusToDosError, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
            STATUS_REPARSE_POINT_ENCOUNTERED, UNICODE_STRING,
        },
        Storage::FileSystem::{
            GetFinalPathNameByHandleW, QueryDosDeviceW, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Choose an ordinary file on a local volume without redirected paths.",
    )
}

fn local_device(drive: u8) -> io::Result<Vec<u16>> {
    let name = [u16::from(drive), u16::from(b':'), 0];
    let mut mappings = [0u16; 4096];
    // SAFETY: name is terminated and the output buffer is writable for its declared length.
    let length =
        unsafe { QueryDosDeviceW(name.as_ptr(), mappings.as_mut_ptr(), mappings.len() as u32) }
            as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let mapping = mappings[..length]
        .split(|unit| *unit == 0)
        .next()
        .ok_or_else(denied)?;
    let device = String::from_utf16(mapping).map_err(|_| denied())?;
    // The first entry is the current DOS mapping. Pin its local volume name in
    // the native path so a concurrent drive remap cannot redirect the file open.
    let local = [
        r"\Device\HarddiskVolume",
        r"\Device\CdRom",
        r"\Device\Floppy",
    ]
    .into_iter()
    .any(|prefix| {
        device.strip_prefix(prefix).is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
        })
    });
    if !local {
        return Err(denied());
    }
    Ok(mapping.to_vec())
}

pub fn open_local_regular(path: &Path) -> io::Result<File> {
    open_local(path, FILE_GENERIC_READ, FILE_NON_DIRECTORY_FILE)
}

/// Resolve an ordinary local directory from a metadata-only, no-reparse handle.
pub fn local_directory_path(path: &Path) -> io::Result<PathBuf> {
    let file = open_local(
        path,
        FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        FILE_DIRECTORY_FILE,
    )?;
    local_path_from_handle(&file)
}

fn open_local(path: &Path, access: u32, kind: u32) -> io::Result<File> {
    // This Windows path normalization is lexical and does not open the target.
    let absolute = std::path::absolute(path)?;
    let mut components = absolute.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(denied());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(denied());
    };
    if components.next() != Some(Component::RootDir) {
        return Err(denied());
    }
    let mut parts = Vec::new();
    for component in components {
        match component {
            Component::Normal(name) => parts.push(name),
            Component::CurDir => (),
            Component::ParentDir if parts.pop().is_some() => (),
            _ => return Err(denied()),
        }
    }
    if parts.is_empty() && kind != FILE_DIRECTORY_FILE {
        return Err(denied());
    }
    let mut native_path = local_device(drive)?;
    if parts.is_empty() {
        native_path.push(u16::from(b'\\'));
    }
    for part in parts {
        native_path.push(u16::from(b'\\'));
        for unit in part.encode_wide() {
            if matches!(unit, 0 | 47 | 58 | 92) {
                return Err(denied());
            }
            native_path.push(unit);
        }
    }
    let length = u16::try_from(native_path.len() * size_of::<u16>()).map_err(|_| denied())?;
    let mut name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: native_path.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        ObjectName: &mut name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut file = ptr::null_mut();
    let mut result = IO_STATUS_BLOCK::default();
    // SAFETY: this synchronous call owns its output handle and borrows valid
    // input buffers. The kernel refuses reparses throughout the path.
    let status = unsafe {
        NtCreateFile(
            &mut file,
            access,
            &attributes,
            &mut result,
            ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            kind | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if status == STATUS_REPARSE_POINT_ENCOUNTERED {
        return Err(denied());
    }
    if status < 0 {
        // SAFETY: this translates the status code returned by NtCreateFile.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    // SAFETY: on success NtCreateFile transfers an owned file handle.
    let file = unsafe { File::from_raw_handle(file) };
    let metadata = file.metadata()?;
    let expected_kind = if kind == FILE_DIRECTORY_FILE {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !expected_kind || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(denied());
    }
    Ok(file)
}

/// Read the resolved local path without reopening the named path.
pub fn local_path_from_handle(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: the file handle is live and the output buffer covers its stated length.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= buffer.len() {
        return Err(denied());
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..len]).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::symlink_file};

    #[test]
    fn a_local_volume_opens_regular_files_and_rejects_reparse_points() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notes.png");
        fs::write(&path, b"local fixture").unwrap();
        let file = open_local_regular(&path).unwrap();
        assert_eq!(
            crate::file_io::read_bounded(file, 32).unwrap(),
            b"local fixture"
        );

        let link = directory.path().join("image.png");
        match symlink_file(&path, &link) {
            Ok(()) => assert_eq!(
                open_local_regular(&link).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            ),
            Err(error) if error.raw_os_error() == Some(1314) => {
                eprintln!("Skipped the file symlink check because this account cannot create symlinks. The directory junction test covers reparse rejection without this privilege.");
            }
            Err(error) => panic!("could not create fixture link: {error}"),
        }
    }

    #[test]
    fn a_local_volume_rejects_files_reached_through_a_directory_junction() {
        let directory = tempfile::tempdir().unwrap();
        let real = directory.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("notes.png"), b"local fixture").unwrap();
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J", "linked", "real"])
            .current_dir(directory.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "could not create fixture junction: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let junction = directory.path().join("linked");
        let through_junction = junction.join("notes.png");
        assert_eq!(fs::read(&through_junction).unwrap(), b"local fixture");
        let result = open_local_regular(&through_junction);
        fs::remove_dir(&junction).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
}
