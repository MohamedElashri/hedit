//! Recoverable publication for a save approved against exact disk bytes.
use super::{
    err, matches_entry, move_without_replacing, staging_directory_with_prefix, sync_directory,
    sync_rename, Stamp, CONFLICT,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile, TempDir};

const STAGE_PREFIX: &str = ".hedit-reviewed-save-";
const MARKER_PREFIX: &str = ".hedit-review-";
const CANDIDATE: &str = "candidate";
const PREVIOUS: &str = "previous";
const ARCHIVED_RECORD: &str = "record.json";
const VERSION: u8 = 1;
const RECORD_LIMIT: u64 = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    target: OsString,
    stage: String,
    expected: Stamp,
    expected_digest: [u8; 32],
    written: Stamp,
    written_digest: [u8; 32],
    #[cfg(windows)]
    staged_file_id: Option<(u32, u64)>,
}

impl Record {
    fn matches_written(&self, path: &Path) -> bool {
        #[cfg(windows)]
        {
            // NTFS can transfer a former entry's creation time to its replacement.
            // Read the volume/file ID and hash the same handle across publication.
            let Some(expected) = self.staged_file_id else {
                return false;
            };
            if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
                return false;
            }
            let Ok(file) = crate::file_io::open_regular(path) else {
                return false;
            };
            staged_file_id(&file) == Some(expected)
                && file
                    .metadata()
                    .is_ok_and(|metadata| metadata.len() == self.written.size)
                && crate::file_io::sha256(file, self.written.size)
                    .is_ok_and(|digest| digest == self.written_digest)
        }
        #[cfg(not(windows))]
        matches_entry(path, &self.written, Some(&self.written_digest))
    }
}

struct Transaction {
    marker: PathBuf,
    lock: MarkerLock,
    stage: PathBuf,
    record: Record,
}

enum Settlement {
    Resolved,
    Preserved,
}

pub(in crate::document) fn staging_directory(parent: &Path) -> io::Result<TempDir> {
    let stage = staging_directory_with_prefix(parent, STAGE_PREFIX)?;
    crate::private_io::protect_directory(&open_directory(stage.path())?)?;
    Ok(stage)
}

pub(in crate::document) fn candidate(directory: &Path) -> io::Result<NamedTempFile> {
    Builder::new()
        .prefix(CANDIDATE)
        .rand_bytes(0)
        .tempfile_in(directory)
}

fn open_directory(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::DIRECTORY | OFlags::NOFOLLOW).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, WRITE_DAC,
        };
        options
            .access_mode(FILE_GENERIC_READ | WRITE_DAC)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_dir() {
        return Err(io::Error::other(
            "The reviewed save folder is no longer a directory.",
        ));
    }
    Ok(file)
}

fn marker_path(target: &Path) -> Result<PathBuf, String> {
    let name = target
        .file_name()
        .ok_or("Invalid reviewed save filename.")?;
    let digest = Sha256::digest(name.as_encoded_bytes());
    let hex = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(target.with_file_name(format!("{MARKER_PREFIX}{hex}")))
}

fn is_marker(name: &str) -> bool {
    name.strip_prefix(MARKER_PREFIX).is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

pub(in crate::document) fn is_artifact(name: &str) -> bool {
    is_marker(name) || name.starts_with(STAGE_PREFIX)
}

fn open_marker(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::other(
            "The reviewed save record is not a regular file.",
        ));
    }
    crate::private_io::verify(&file)?;
    Ok(file)
}

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn staged_file_id(file: &File) -> Option<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle is borrowed from a live file and the output is writable.
    let success =
        unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut information) };
    let index = u64::from(information.nFileIndexHigh) << 32 | u64::from(information.nFileIndexLow);
    (success != 0 && index != 0).then_some((information.dwVolumeSerialNumber, index))
}

struct MarkerLock(File);

impl Drop for MarkerLock {
    fn drop(&mut self) {
        // A child between fork and exec can still hold the file description.
        // Release even when a listing returns before creating a transaction.
        let _ = self.0.unlock();
    }
}

impl Transaction {
    fn begin(target: &Path, directory: TempDir, record: Record) -> Result<Self, String> {
        let marker = marker_path(target)?;
        let mut file = NamedTempFile::new_in(directory.path()).map_err(err)?;
        crate::private_io::verify(file.as_file()).map_err(err)?;
        serde_json::to_writer(&mut file, &record).map_err(err)?;
        file.flush().map_err(err)?;
        file.as_file().try_lock().map_err(err)?;
        file.as_file().sync_all().map_err(err)?;
        let lock = MarkerLock(file.persist_noclobber(&marker).map_err(err)?);
        let stage = directory.keep();
        let transaction = Self {
            marker,
            lock,
            stage,
            record,
        };
        sync_rename(target, &transaction.stage)
            .map_err(|error| transaction.recovery_error(error))?;
        Ok(transaction)
    }

    fn recovery_error(&self, cause: impl std::fmt::Display) -> String {
        format!(
            "Cannot settle reviewed save: {cause}. Save copies are available in {}.",
            self.stage.display()
        )
    }

    fn settle(&self, target: &Path, missing_only: bool) -> Result<(), String> {
        match self.settle_inner(target, missing_only) {
            Ok(Settlement::Resolved) => Ok(()),
            Ok(Settlement::Preserved) => Err(format!(
                "Earlier save copies are available in {}. Retry to proceed with the current path.",
                self.stage.display()
            )),
            Err(error) => Err(self.recovery_error(error)),
        }
    }

    fn can_discover(&self) -> bool {
        let previous = self.stage.join(PREVIOUS);
        if !fs::symlink_metadata(previous).is_ok_and(|entry| entry.is_file()) {
            return false;
        }
        #[cfg(windows)]
        {
            self.record.staged_file_id.is_some()
        }
        #[cfg(not(windows))]
        self.record.written.identity.is_some()
    }

    fn settle_inner(&self, target: &Path, missing_only: bool) -> io::Result<Settlement> {
        if present(&self.stage.join(ARCHIVED_RECORD))? {
            // An archived operation is terminal even if the public name has
            // disappeared since the conflict. It cannot restore either copy.
            return self.preserve_alongside_target(target, missing_only);
        }
        let candidate = self.stage.join(CANDIDATE);
        let previous = self.stage.join(PREVIOUS);
        let has_target = present(target)?;
        let has_previous = present(&previous)?;
        let has_unpublished_candidate = self.record.matches_written(&candidate);

        if has_target && has_previous {
            // A no-clobber move may briefly retain both links to the candidate.
            // Prove publication by file identity and bytes, not by which names remain.
            if !self.record.matches_written(target)
                || !matches_entry(
                    &previous,
                    &self.record.expected,
                    Some(&self.record.expected_digest),
                )
            {
                return self.preserve_alongside_target(target, missing_only);
            }
        } else if has_unpublished_candidate && has_previous {
            // Before publication, the public name can be absent while the original
            // is in escrow. A later writer keeps its public path if it won this race.
            if let Err(error) = move_without_replacing(&previous, target) {
                if present(target)? && present(&previous)? {
                    return self.preserve_alongside_target(target, missing_only);
                }
                return Err(error);
            }
        } else if !has_target || !has_unpublished_candidate {
            return Err(io::Error::other(
                "the remaining entries do not identify a safe outcome",
            ));
        }

        self.finish_record(target, false)?;
        // The outcome is durable. Delete only the entries created by this save.
        if has_unpublished_candidate {
            let _ = fs::remove_file(candidate);
        }
        if has_target && has_previous {
            let _ = fs::remove_file(previous);
        }
        let _ = fs::remove_dir(&self.stage);
        Ok(Settlement::Resolved)
    }

    fn preserve_alongside_target(
        &self,
        target: &Path,
        missing_only: bool,
    ) -> io::Result<Settlement> {
        if missing_only {
            // Directory listing cannot communicate the recovery location.
            return Err(io::Error::other(
                "both the public file and a displaced copy exist",
            ));
        }
        self.finish_record(target, true)?;
        Ok(Settlement::Preserved)
    }

    fn finish_record(&self, target: &Path, preserve: bool) -> io::Result<()> {
        sync_rename(target, &self.stage)?;
        let marker_stamp =
            Stamp::from_metadata(&self.lock.0.metadata()?).map_err(io::Error::other)?;
        if !matches_entry(&self.marker, &marker_stamp, None) {
            return Err(io::Error::other("the reviewed save record changed"));
        }
        if preserve {
            let archived = self.stage.join(ARCHIVED_RECORD);
            if !matches_entry(&archived, &marker_stamp, None) {
                move_without_replacing(&self.marker, &archived)?;
            } else {
                // A no-clobber move may have created the archival link before
                // interruption. Sync that link before retiring the live name.
                sync_directory(&self.stage)?;
                fs::remove_file(&self.marker)?;
            }
            sync_rename(target, &self.stage)
        } else {
            fs::remove_file(&self.marker)?;
            sync_directory(target.parent().expect("reviewed save target has a parent"))
        }
    }
}

pub(in crate::document) fn recover(target: &Path) -> Result<(), String> {
    recover_marker(marker_path(target)?, false).map(|_| ())
}

/// Directory listing only restores files that disappeared into escrow.
pub(in crate::document) fn recover_missing_entry(
    marker: PathBuf,
) -> Result<Option<PathBuf>, String> {
    if marker
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_marker)
    {
        recover_marker(marker, true)
    } else {
        Ok(None)
    }
}

fn recover_marker(marker: PathBuf, missing_only: bool) -> Result<Option<PathBuf>, String> {
    let lock = match open_marker(&marker) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Cannot open reviewed save record {}: {error}",
                marker.display()
            ))
        }
    };
    recover_open_marker(marker, missing_only, lock)
}

fn recover_open_marker(
    marker: PathBuf,
    missing_only: bool,
    lock: File,
) -> Result<Option<PathBuf>, String> {
    lock.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => "A reviewed save is in progress.".into(),
        fs::TryLockError::Error(error) => err(error),
    })?;
    let lock = MarkerLock(lock);
    let marker_stamp = Stamp::from_metadata(&lock.0.metadata().map_err(err)?)?;
    if !matches_entry(&marker, &marker_stamp, None) {
        // The live owner may have completed the transaction after we opened
        // its lock file. Never use a record that no longer owns this name.
        if !present(&marker).map_err(err)? {
            return Ok(None);
        }
        return Err("The reviewed save record changed. Try again.".into());
    }
    let bytes = crate::file_io::read_bounded(lock.0.try_clone().map_err(err)?, RECORD_LIMIT)
        .map_err(err)?;
    let record: Record = serde_json::from_slice(&bytes).map_err(err)?;
    if record.version != VERSION
        || !record
            .stage
            .strip_prefix(STAGE_PREFIX)
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
    {
        return Err("Invalid reviewed save record.".into());
    }
    let name = Path::new(&record.target);
    if name.file_name() != Some(record.target.as_os_str())
        || name.to_str().is_some_and(is_artifact)
        || (cfg!(windows) && record.target.as_encoded_bytes().contains(&b':'))
    {
        return Err("Invalid reviewed save destination.".into());
    }
    let target = marker.with_file_name(&record.target);
    if marker_path(&target)? != marker {
        return Err("The reviewed save record belongs to a different file.".into());
    }
    if missing_only
        && (present(&target).map_err(err)?
            || record.written.size > crate::search::REPLACEMENT_PREVIEW_LIMIT as u64 + 3)
    {
        return Ok(None);
    }
    let stage = marker.with_file_name(&record.stage);
    let transaction = Transaction {
        marker,
        lock,
        stage,
        record,
    };
    open_directory(&transaction.stage)
        .and_then(|directory| crate::private_io::verify(&directory))
        .map_err(|error| transaction.recovery_error(error))?;
    if missing_only && !transaction.can_discover() {
        return Ok(None);
    }
    transaction.settle(&target, missing_only)?;
    Ok(Some(target))
}

pub(in crate::document) fn replace(
    candidate: NamedTempFile,
    directory: TempDir,
    target: &Path,
    expected: &Stamp,
    expected_digest: [u8; 32],
    written_digest: [u8; 32],
) -> Result<File, String> {
    let name = target
        .file_name()
        .ok_or("Invalid reviewed save filename.")?;
    if name.to_str().is_some_and(is_artifact) {
        return Err("A reviewed save cannot replace a recovery artifact.".into());
    }
    let stage = directory
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid reviewed save folder name.")?
        .to_owned();
    let written = Stamp::from_metadata(&candidate.as_file().metadata().map_err(err)?)?;
    #[cfg(windows)]
    let file_id = staged_file_id(candidate.as_file()).ok_or(
        "The destination filesystem did not provide a file identity for the reviewed save.",
    )?;
    let (file, mut path) = candidate.into_parts();
    path.disable_cleanup(true);
    let record = Record {
        version: VERSION,
        target: name.to_owned(),
        stage,
        expected: expected.clone(),
        expected_digest,
        written,
        written_digest,
        #[cfg(windows)]
        staged_file_id: Some(file_id),
    };
    let transaction = Transaction::begin(target, directory, record)?;
    let previous = transaction.stage.join(PREVIOUS);
    if let Err(error) = fs::rename(target, &previous) {
        transaction.settle(target, false)?;
        return Err(err(error));
    }
    if !matches_entry(&previous, expected, Some(&expected_digest)) {
        transaction.settle(target, false)?;
        return Err(CONFLICT.into());
    }
    // Escrow is durable and verified before the public name can point at the edit.
    sync_rename(target, &transaction.stage).map_err(|error| transaction.recovery_error(error))?;
    if let Err(error) = move_without_replacing(&path, target) {
        transaction.settle(target, false)?;
        return Err(err(error));
    }
    transaction.settle(target, false)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    fn interrupted_save(root: &Path) -> (PathBuf, Transaction) {
        let target = root.join("notes.txt");
        fs::write(&target, b"reviewed text").unwrap();
        let stage = staging_directory(root).unwrap();
        let mut incoming = candidate(stage.path()).unwrap();
        incoming.write_all(b"editor text").unwrap();
        incoming.as_file().sync_all().unwrap();
        let (_file, mut incoming) = incoming.into_parts();
        incoming.disable_cleanup(true);
        let record = Record {
            version: VERSION,
            target: target.file_name().unwrap().to_owned(),
            stage: stage
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
            expected: Stamp::read(&target).unwrap(),
            expected_digest: Sha256::digest(b"reviewed text").into(),
            written: Stamp::read(&incoming).unwrap(),
            written_digest: Sha256::digest(b"editor text").into(),
            #[cfg(windows)]
            staged_file_id: staged_file_id(&_file),
        };
        let transaction = Transaction::begin(&target, stage, record).unwrap();
        (target, transaction)
    }

    #[cfg(unix)]
    #[test]
    fn inherited_descriptor_does_not_extend_a_finished_save_lock() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        let inherited = transaction.lock.0.try_clone().unwrap();
        assert!(recover(&target).unwrap_err().contains("in progress"));
        drop(transaction);
        recover(&target).unwrap();
        assert!(!marker_path(&target).unwrap().exists());
        drop(inherited);
    }

    #[cfg(unix)]
    #[test]
    fn listing_a_present_target_releases_the_lock_before_reopen() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        drop(transaction);
        let marker = marker_path(&target).unwrap();
        let file = open_marker(&marker).unwrap();
        let inherited = file.try_clone().unwrap();
        assert!(recover_open_marker(marker.clone(), true, file)
            .unwrap()
            .is_none());
        assert!(marker.exists());
        recover(&target).unwrap();
        assert!(!marker.exists());
        assert_eq!(fs::read(target).unwrap(), b"reviewed text");
        drop(inherited);
    }

    #[test]
    fn recovery_restores_an_interrupted_escrow_before_open_or_new() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        fs::write(&target, b"newer text").unwrap();
        fs::rename(&target, transaction.stage.join(PREVIOUS)).unwrap();
        sync_rename(&target, &transaction.stage).unwrap();
        let stage = transaction.stage.clone();
        drop(transaction);

        assert!(!target.exists());
        let doc = Document::open_or_new(1, &target).unwrap();
        assert_eq!(doc.text(32).unwrap(), "newer text");
        assert_eq!(fs::read(&target).unwrap(), b"newer text");
        assert!(!marker_path(&target).unwrap().exists());
        assert!(!stage.exists());
    }

    #[test]
    fn listing_recovers_a_missing_file_after_the_save_owner_has_exited() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        fs::rename(&target, transaction.stage.join(PREVIOUS)).unwrap();
        sync_rename(&target, &transaction.stage).unwrap();
        let listing = crate::folder::read_directory(root.path().to_owned()).unwrap();
        assert!(listing.entries.is_empty());
        let files = crate::search::walk(
            &[root.path().to_owned()],
            "",
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        assert!(files.is_empty());
        drop(transaction);

        let listing = crate::folder::read_directory(root.path().to_owned()).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "notes.txt");
        assert_eq!(fs::read(target).unwrap(), b"reviewed text");
    }

    #[test]
    fn listing_does_not_replay_a_record_that_names_a_different_file() {
        let root = tempfile::tempdir().unwrap();
        let (target, mut transaction) = interrupted_save(root.path());
        fs::rename(&target, transaction.stage.join(PREVIOUS)).unwrap();
        transaction.record.target = "different.txt".into();
        let marker = transaction.marker.clone();
        let stage = transaction.stage.clone();
        let bytes = serde_json::to_vec(&transaction.record).unwrap();
        drop(transaction);
        fs::write(&marker, bytes).unwrap();

        assert!(crate::folder::read_directory(root.path().to_owned())
            .unwrap()
            .entries
            .is_empty());
        assert!(!root.path().join("different.txt").exists());
        assert!(!target.exists());
        assert_eq!(fs::read(stage.join(PREVIOUS)).unwrap(), b"reviewed text");
    }

    #[test]
    fn recovery_keeps_the_public_file_and_escrow_when_a_later_writer_won() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        let previous = transaction.stage.join(PREVIOUS);
        fs::rename(&target, &previous).unwrap();
        fs::write(&target, b"later text").unwrap();
        sync_rename(&target, &transaction.stage).unwrap();
        let stage = fs::canonicalize(&transaction.stage).unwrap();
        drop(transaction);

        let listing = crate::folder::read_directory(root.path().to_owned()).unwrap();
        assert_eq!(listing.entries[0].name, "notes.txt");
        assert!(marker_path(&target).unwrap().exists());

        let error = Document::open(1, &target).err().unwrap();
        assert!(error.contains(&stage.display().to_string()), "{error}");
        assert_eq!(fs::read(&target).unwrap(), b"later text");
        assert_eq!(fs::read(&previous).unwrap(), b"reviewed text");
        assert!(!marker_path(&target).unwrap().exists());
        assert!(stage.join(ARCHIVED_RECORD).is_file());

        let mut document = Document::open(1, &target).unwrap();
        let original = document.info();
        document
            .replace(
                0,
                original.size,
                "edited later text".into(),
                original.revision,
            )
            .unwrap();
        document.save(None).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"edited later text");

        fs::remove_file(&target).unwrap();
        Document::open_or_new(2, &target).unwrap();
        assert!(!target.exists());
        assert_eq!(fs::read(previous).unwrap(), b"reviewed text");
    }

    #[test]
    fn archived_record_never_replays_even_if_its_active_link_survives() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        let previous = transaction.stage.join(PREVIOUS);
        fs::rename(&target, &previous).unwrap();
        let archived = transaction.stage.join(ARCHIVED_RECORD);
        fs::hard_link(&transaction.marker, &archived).unwrap();
        sync_rename(&target, &transaction.stage).unwrap();
        drop(transaction);

        assert!(Document::open_or_new(1, &target)
            .err()
            .unwrap()
            .contains("copies"));
        assert!(!marker_path(&target).unwrap().exists());
        assert!(archived.is_file());
        assert!(!target.exists());
        assert_eq!(fs::read(previous).unwrap(), b"reviewed text");
    }

    #[test]
    fn recovery_accepts_only_a_proven_publication_and_skips_a_live_transaction() {
        let root = tempfile::tempdir().unwrap();
        let (target, transaction) = interrupted_save(root.path());
        let stage = transaction.stage.clone();

        let error = Document::open(1, &target).err().unwrap();
        assert!(error.contains("in progress"), "{error}");
        fs::rename(&target, stage.join(PREVIOUS)).unwrap();
        sync_rename(&target, &stage).unwrap();
        move_without_replacing(&stage.join(CANDIDATE), &target).unwrap();
        drop(transaction);

        assert_eq!(
            Document::open(1, &target).unwrap().text(32).unwrap(),
            "editor text"
        );
        assert!(!marker_path(&target).unwrap().exists());
        assert!(!stage.exists());
    }

    #[test]
    fn a_review_conflict_keeps_the_displaced_file_at_its_original_path() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("notes.txt");
        fs::write(&path, b"outside").unwrap();
        let stamp = Stamp::read(&path).unwrap();
        let directory = staging_directory(root.path()).unwrap();
        let mut staged = candidate(directory.path()).unwrap();
        staged.write_all(b"editor text").unwrap();
        staged.as_file().sync_all().unwrap();

        let result = replace(
            staged,
            directory,
            &path,
            &stamp,
            Sha256::digest(b"preview").into(),
            Sha256::digest(b"editor text").into(),
        );
        assert!(result.unwrap_err().contains(CONFLICT));
        assert_eq!(fs::read(&path).unwrap(), b"outside");
        assert!(!marker_path(&path).unwrap().exists());
    }
}
