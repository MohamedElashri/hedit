//! Workspace filesystem capabilities use pinned directory descriptors.
use crate::{
    host,
    protocol::{self, Error, Result},
};
use hedit_core::{
    backend::{FsQuery, SourceSnapshot, TaskReply},
    folder::{FolderEntry, FolderListing, QuickOpen},
    search,
    wire_path::WirePath,
};
use rustix::fs::{self as fs, AtFlags, FileType, Mode, OFlags};
use std::{
    borrow::Cow,
    ffi::OsString,
    fs::File,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const PATH_LIMIT: usize = 4096;
const LISTING_LIMIT: usize = 2002;

pub struct Files {
    pub root: File,
    pub path: PathBuf,
    pub state: PathBuf,
}
impl Files {
    pub fn relative(path: &Path) -> Result<Vec<u8>> {
        if path.is_absolute() {
            return Err(Error::Permission);
        }
        let mut out = Vec::new();
        for part in path.components() {
            match part {
                std::path::Component::CurDir => (),
                std::path::Component::Normal(name) => {
                    if !out.is_empty() {
                        out.push(b'/')
                    }
                    out.extend_from_slice(name.as_bytes());
                }
                _ => return Err(Error::Permission),
            }
        }
        if out.len() > PATH_LIMIT || out.contains(&0) {
            return Err(Error::Permission);
        }
        Ok(out)
    }
    pub fn actual(&self, path: &Path) -> Result<PathBuf> {
        Ok(self.path.join(host::path_or_empty(&Self::relative(path)?)))
    }
    pub fn directory(&self, path: &Path) -> Result<File> {
        let bytes = Self::relative(path)?;
        if bytes.is_empty() {
            return self.root.try_clone().map_err(|_| Error::Storage);
        }
        let (parent, name) = host::parent(&self.root, &bytes)?;
        fs::openat(
            &parent,
            &name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|_| Error::Permission)
    }
    fn directory_entries(
        &self,
        path: &Path,
    ) -> Result<impl Iterator<Item = Result<Option<(OsString, bool)>>>> {
        let dir = self.directory(path)?;
        let reader = fs::Dir::read_from(&dir).map_err(|_| Error::Storage)?;
        Ok(reader.map(move |entry| {
            let entry = entry.map_err(|_| Error::Storage)?;
            let bytes = entry.file_name().to_bytes();
            if bytes == b"." || bytes == b".." {
                return Ok(None);
            }
            let stat = fs::statat(&dir, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|_| Error::Storage)?;
            let kind = FileType::from_raw_mode(stat.st_mode);
            if !matches!(kind, FileType::RegularFile | FileType::Directory) {
                return Ok(None);
            }
            let directory = kind == FileType::Directory;
            if hedit_core::folder::excluded(&String::from_utf8_lossy(bytes), directory) {
                return Ok(None);
            }
            Ok(Some((OsString::from_vec(bytes.to_vec()), directory)))
        }))
    }
    fn listing(&self, path: &Path) -> Result<FolderListing<WirePath>> {
        let mut entries = Vec::new();
        let mut truncated = false;
        for (index, entry) in self.directory_entries(path)?.enumerate() {
            if index >= LISTING_LIMIT {
                truncated = true;
                break;
            }
            let Some((name, directory)) = entry? else {
                continue;
            };
            entries.push(FolderEntry {
                name: name.to_string_lossy().into_owned(),
                path: WirePath(self.actual(&path.join(name))?),
                is_directory: directory,
                is_symlink: false,
            });
        }
        entries.sort_by_cached_key(|e| (!e.is_directory, e.name.to_lowercase()));
        let actual = self.actual(path)?;
        Ok(FolderListing {
            name: actual
                .file_name()
                .unwrap_or(actual.as_os_str())
                .to_string_lossy()
                .into_owned(),
            path: WirePath(actual),
            entries,
            truncated,
            unsupported_names: false,
        })
    }
    fn walk(
        &self,
        roots: &[PathBuf],
        filter: Option<&search::RemoteFilenameFilter>,
        cancel: &AtomicBool,
    ) -> Result<(Vec<PathBuf>, bool)> {
        let mut queue = roots.to_vec();
        let mut files = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut visited = 0;
        let mut path_bytes = roots
            .iter()
            .map(|root| root.as_os_str().len())
            .sum::<usize>();
        let mut truncated = false;
        'walk: while let Some(path) = queue.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            if visited >= 60000 || Instant::now() > deadline {
                truncated = true;
                break;
            }
            visited += 1;
            let entries = match self.directory_entries(&path) {
                Ok(v) => v,
                Err(_) => continue,
            };
            for (index, entry) in entries.enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Unavailable);
                }
                if filter.is_none() && index >= LISTING_LIMIT {
                    truncated = true;
                    break;
                }
                if visited >= 60000 || Instant::now() > deadline {
                    truncated = true;
                    break 'walk;
                }
                visited += usize::from(filter.is_some());
                let Ok(Some((name, is_directory))) = entry else {
                    continue;
                };
                let relative = path.join(name);
                let bytes = relative.as_os_str().as_bytes();
                if bytes.len() > PATH_LIMIT {
                    truncated = true;
                    continue;
                }
                if !is_directory && filter.is_some_and(|filter| !filter.matches(bytes)) {
                    continue;
                }
                path_bytes = path_bytes.saturating_add(bytes.len());
                if path_bytes > 8 * 1024 * 1024 || files.len() >= 30000 {
                    truncated = true;
                    break 'walk;
                }
                if is_directory {
                    queue.push(relative)
                } else {
                    files.push(relative)
                }
            }
        }
        files.sort();
        Ok((files, truncated))
    }
    fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>> {
        let file = host::open_source(&self.root, &Self::relative(path)?)?;
        hedit_core::file_io::read_bounded(file, limit.min(32 * 1024 * 1024))
            .map_err(|_| Error::Limit)
    }

    pub fn task_catalog(&self, path: &Path) -> Result<hedit_core::project_tasks::Catalog> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("hedit-project"))
        {
            return Err(Error::Permission);
        }
        let bytes = self.read(path, hedit_core::project_tasks::DEFINITION_LIMIT)?;
        hedit_core::project_tasks::parse_definition(&bytes).map_err(|_| Error::Unsupported)
    }
    fn create(&self, path: &Path, name: &str, directory: bool) -> Result<PathBuf> {
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
            return Err(Error::Permission);
        }
        let parent = self.directory(path)?;
        if directory {
            fs::mkdirat(&parent, name, Mode::from_bits_truncate(0o700))
                .map_err(|_| Error::Conflict)?;
        } else {
            let file: File = fs::openat(
                &parent,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map(File::from)
            .map_err(|_| Error::Conflict)?;
            file.sync_all().map_err(|_| Error::Storage)?;
        }
        parent.sync_all().map_err(|_| Error::Storage)?;
        self.actual(&path.join(name))
    }
    fn move_entry(&self, path: &Path, target: &Path) -> Result<PathBuf> {
        let from = Self::relative(path)?;
        let to = Self::relative(target)?;
        let (parent, name) = host::parent(&self.root, &from)?;
        let (next, base) = host::parent(&self.root, &to)?;
        let stat =
            fs::statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| Error::Permission)?;
        if !matches!(
            FileType::from_raw_mode(stat.st_mode),
            FileType::Directory | FileType::RegularFile
        ) {
            return Err(Error::Permission);
        }
        host::rename_noreplace(&parent, &name, &next, &base)?;
        parent.sync_all().map_err(|_| Error::Storage)?;
        next.sync_all().map_err(|_| Error::Storage)?;
        self.actual(target)
    }
    pub fn call(
        &self,
        path: &Path,
        query: FsQuery,
        cancel: &AtomicBool,
    ) -> std::result::Result<TaskReply, String> {
        let run = (|| -> Result<TaskReply> {
            Ok(match query {
                FsQuery::List => TaskReply::FolderListing(self.listing(path)?),
                FsQuery::QuickOpen { roots, query } => {
                    let (paths, walk_truncated) = self.walk(&roots, None, cancel)?;
                    let mut matches = paths
                        .into_iter()
                        .filter_map(|p| {
                            hedit_core::folder::fuzzy_score(&p.to_string_lossy(), &query)
                                .map(|score| (score, p))
                        })
                        .collect::<Vec<_>>();
                    matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
                    let truncated = walk_truncated || matches.len() > 2000;
                    matches.truncate(2000);
                    let entries = matches
                        .into_iter()
                        .map(|(_, p)| {
                            Ok(FolderEntry {
                                name: p.to_string_lossy().into_owned(),
                                path: WirePath(self.actual(&p)?),
                                is_directory: false,
                                is_symlink: false,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    TaskReply::QuickOpen(QuickOpen {
                        entries,
                        truncated,
                        skipped_directories: 0,
                    })
                }
                FsQuery::Entry => {
                    let bytes = Self::relative(path)?;
                    if bytes.is_empty() {
                        let _ = self.directory(path)?;
                    } else {
                        let (p, n) = host::parent(&self.root, &bytes)?;
                        let stat = fs::statat(&p, &n, AtFlags::SYMLINK_NOFOLLOW)
                            .map_err(|_| Error::Permission)?;
                        if !matches!(
                            FileType::from_raw_mode(stat.st_mode),
                            FileType::RegularFile | FileType::Directory
                        ) {
                            return Err(Error::Permission);
                        }
                    }
                    TaskReply::Path(self.actual(path)?)
                }
                FsQuery::Read { limit } => TaskReply::Bytes(self.read(path, limit)?),
                FsQuery::SourceSnapshot => {
                    let (text, _, _, digest) =
                        host::read_encoded(&self.root, &Self::relative(path)?)?;
                    TaskReply::SourceSnapshot(SourceSnapshot {
                        text,
                        digest: digest.try_into().map_err(|_| Error::Protocol)?,
                    })
                }
                FsQuery::ProjectTasks => TaskReply::ProjectTasks(self.task_catalog(path)?),
                FsQuery::NotebookOutline { .. }
                | FsQuery::NotebookProjection { .. }
                | FsQuery::NotebookRange { .. } => return Err(Error::Unsupported),
                FsQuery::Create { name, directory } => {
                    TaskReply::Path(self.create(path, &name, directory)?)
                }
                FsQuery::Rename(name) => {
                    if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
                        return Err(Error::Permission);
                    }
                    TaskReply::Path(
                        self.move_entry(path, &path.parent().unwrap_or(Path::new("")).join(name))?,
                    )
                }
                FsQuery::Move(target) => TaskReply::Path(self.move_entry(path, &target)?),
                FsQuery::Duplicate(target) => {
                    let bytes = self.read(path, 32 * 1024 * 1024)?;
                    host::atomic_save(&self.root, &Self::relative(&target)?, &bytes, None)?;
                    TaskReply::Done(())
                }
                FsQuery::DuplicateSibling(name) => {
                    if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
                        return Err(Error::Permission);
                    }
                    let target = path.parent().unwrap_or(Path::new("")).join(name);
                    let bytes = self.read(path, 32 * 1024 * 1024)?;
                    host::atomic_save(&self.root, &Self::relative(&target)?, &bytes, None)?;
                    TaskReply::Path(self.actual(&target)?)
                }
                FsQuery::Trash => {
                    let (parent, name) = host::parent(&self.root, &Self::relative(path)?)?;
                    let trash = host::private_directory(&self.state.join("trash"))?;
                    host::rename_noreplace(
                        &parent,
                        &name,
                        &trash,
                        std::ffi::OsStr::new(&host::random_id()?),
                    )?;
                    parent.sync_all().map_err(|_| Error::Storage)?;
                    trash.sync_all().map_err(|_| Error::Storage)?;
                    TaskReply::Done(())
                }
                FsQuery::Delete => {
                    let target = self.actual(path)?;
                    if self.state.starts_with(&target) || target.starts_with(&self.state) {
                        return Err(Error::Permission);
                    }
                    let (parent, name) = host::parent(&self.root, &Self::relative(path)?)?;
                    let dir = cap_std::fs::Dir::from_std_file(parent);
                    let kind = dir.symlink_metadata(&name).map_err(|_| Error::Permission)?;
                    if kind.is_dir() {
                        dir.remove_dir_all(&name).map_err(|_| Error::Storage)?;
                    } else if kind.is_file() {
                        dir.remove_file(&name).map_err(|_| Error::Storage)?;
                    } else {
                        return Err(Error::Permission);
                    }
                    dir.into_std_file().sync_all().map_err(|_| Error::Storage)?;
                    TaskReply::Done(())
                }
            })
        })();
        run.map_err(|e| format!("Remote filesystem operation: {e}"))
    }
    #[allow(clippy::too_many_arguments)] // Mirrors the shared search engine API.
    pub fn search(
        &self,
        roots: &[PathBuf],
        filter: &search::RemoteFilenameFilter,
        query: &str,
        replacement: Option<&str>,
        options: &search::Options,
        open: &std::collections::HashMap<PathBuf, String>,
        cancel: &AtomicBool,
    ) -> std::result::Result<search::Results, String> {
        let regex = options.compile(query)?;
        let mut result = search::Results::default();
        // Leave room for the TaskResult wrapper and result metadata. Size each
        // file with the actual wire codec before adding it to the response.
        let mut remaining = protocol::MAX_VALUE - 1024;
        let mut matched_text = 0;
        let (paths, walk_truncated) = self
            .walk(roots, Some(filter), cancel)
            .map_err(|e| e.to_string())?;
        result.truncated = walk_truncated;
        for path in paths {
            if cancel.load(Ordering::Relaxed) {
                return Err("Search cancelled.".into());
            }
            let relative = Self::relative(&path).map_err(|e| e.to_string())?;
            let actual = self.path.join(host::path_or_empty(&relative));
            let editor = open.get(&path);
            let loaded = match (editor, replacement) {
                (_, Some(_)) => {
                    host::read_encoded(&self.root, &relative).map(|(disk, encoding, bom, hash)| {
                        let text =
                            editor.map_or(Cow::Owned(disk), |text| Cow::Borrowed(text.as_str()));
                        (text, Some((encoding, bom, hash)))
                    })
                }
                // Recheck the scoped path before using the editor's snapshot.
                (Some(editor), None) => host::open_encoded(&self.root, &relative)
                    .map(|_| (Cow::Borrowed(editor.as_str()), None)),
                (None, None) => host::read_search_text(&self.root, &relative)
                    .map(|disk| (Cow::Owned(disk), None)),
            };
            let (text, source) = match loaded {
                Ok(loaded) => loaded,
                Err(_) => {
                    result.skipped += 1;
                    continue;
                }
            };
            let search::FileMatches {
                hits,
                lines,
                spans,
                truncated,
            } = search::file_matches(
                &actual,
                &text,
                &regex,
                (search::MATCH_LIMIT - result.hits.len()).min(2000),
                replacement.is_some(),
            );
            if truncated {
                result.truncated = true;
                break;
            }
            if hits.is_empty() {
                continue;
            }
            matched_text += text.len();
            if matched_text > search::FILE_LIMIT as usize {
                result.truncated = true;
                break;
            }
            let file = search::FileHits {
                path: actual.clone(),
                count: hits.len(),
                lines,
            };
            let plan = if let Some(replacement) = replacement {
                search::changed_replacement(
                    &text,
                    replacement,
                    options.regex.then_some(&regex),
                    &spans,
                    remaining.saturating_sub(text.len()),
                )?
                .map(|after| {
                    let (encoding, bom, hash) = source.ok_or("Missing search source")?;
                    Ok::<_, &str>(search::FilePlan {
                        path: actual,
                        open: editor.is_some(),
                        before: text.into_owned(),
                        after,
                        hash: hash.try_into().map_err(|_| "Invalid source identity")?,
                        encoding,
                        bom,
                        selected: true,
                    })
                })
                .transpose()?
            } else {
                None
            };
            let Ok(size) = protocol::encoded_size(&(&hits, &file, &plan), remaining) else {
                result.truncated = true;
                break;
            };
            remaining -= size;
            result.hits.extend(hits);
            result.files.push(file);
            result.plans.extend(plan);
        }
        Ok(result)
    }
}
