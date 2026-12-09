//! Explicit routing for remote locations. Missing providers fail closed.
use crate::{build, folder, git, project_tasks, search, wire_path::WirePath};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, mpsc, Arc, OnceLock, RwLock, Weak},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum GitQuery {
    Command(Vec<String>),
    Discover,
    Snapshot(usize),
    StatusFiles,
    History(usize),
    Diff(git::Selection),
    CommitFiles(String),
    StageReview(#[serde(with = "crate::wire_path::vec")] Vec<PathBuf>),
    CommitMessage(String),
    Execute(git::Operation),
    Clone(String),
    Resolve(String),
    ScopedHistory {
        limit: usize,
        scope: git::HistoryScope,
    },
    Compare {
        base: String,
        head: String,
        merge_base: bool,
    },
    Reconcile {
        upstream: String,
        limit: usize,
    },
    StashPreview(String),
    Tags,
    Reflog(usize),
    Blame {
        reference: String,
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FsQuery {
    List,
    QuickOpen {
        #[serde(with = "crate::wire_path::vec")]
        roots: Vec<PathBuf>,
        query: String,
    },
    Entry,
    Create {
        name: String,
        directory: bool,
    },
    Rename(String),
    Move(#[serde(with = "crate::wire_path")] PathBuf),
    Duplicate(#[serde(with = "crate::wire_path")] PathBuf),
    DuplicateSibling(String),
    Trash,
    Delete,
    Read {
        limit: u64,
    },
    SourceSnapshot,
    ProjectTasks,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceSnapshot {
    pub text: String,
    pub digest: [u8; 32],
}

pub enum DiskCheck<'a> {
    Text(&'a str),
    Digest([u8; 32]),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Call {
    File {
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        query: FsQuery,
    },
    Git {
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        query: GitQuery,
    },
    Search {
        #[serde(with = "crate::wire_path::vec")]
        roots: Vec<PathBuf>,
        filter: String,
        query: String,
        replacement: Option<String>,
        options: search::Options,
        #[serde(with = "crate::wire_path::map")]
        open: HashMap<PathBuf, String>,
    },
    Replace(search::FilePlan),
    VerifyRestore {
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        written: [u8; 32],
    },
    Restore(search::Restore),
}
impl Call {
    pub fn map_paths(
        &mut self,
        mut map: impl FnMut(&Path) -> Result<PathBuf, String>,
    ) -> Result<(), String> {
        match self {
            Self::File { path, query } => {
                *path = map(path)?;
                match query {
                    FsQuery::Move(target) | FsQuery::Duplicate(target) => *target = map(target)?,
                    FsQuery::QuickOpen { roots, .. } => {
                        for p in roots {
                            *p = map(p)?
                        }
                    }
                    _ => (),
                }
            }
            Self::Git { path, .. } => *path = map(path)?,
            Self::Search { roots, open, .. } => {
                for p in roots {
                    *p = map(p)?
                }
                for (path, text) in std::mem::take(open) {
                    if open.insert(map(&path)?, text).is_some() {
                        return Err("Duplicate workspace path.".into());
                    }
                }
            }
            Self::Replace(plan) => plan.path = map(&plan.path)?,
            Self::VerifyRestore { path, .. } => *path = map(path)?,
            Self::Restore(record) => record.path = map(&record.path)?,
        }
        Ok(())
    }
    pub fn needs_execution(&self) -> bool {
        matches!(self, Self::Git { .. })
    }
}
/// Converts a task reply to the type returned by the corresponding local operation.
pub trait TaskOutput: Sized {
    fn from_reply(reply: TaskReply) -> Result<Self, String>;
}

macro_rules! task_replies {
    ($( $variant:ident($(#[$attr:meta])* $ty:ty) ),+ $(,)?) => {
        #[derive(Clone, Debug, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum TaskReply {
            FolderListing(folder::FolderListing<WirePath>),
            QuickOpen(folder::QuickOpen<WirePath>),
            $( $variant($(#[$attr])* $ty), )+
        }

        $(impl TaskOutput for $ty {
            fn from_reply(reply: TaskReply) -> Result<Self, String> {
                match reply {
                    TaskReply::$variant(value) => Ok(value),
                    _ => Err("Unexpected SSH workspace reply.".into()),
                }
            }
        })+
    };
}

task_replies!(
    Path(
        #[serde(with = "crate::wire_path")]
        PathBuf
    ),
    Bytes(Vec<u8>),
    Text(String),
    Done(()),
    SourceSnapshot(SourceSnapshot),
    ProjectTasks(project_tasks::Catalog),
    Search(search::Results),
    Restored(search::Restore),
    GitSnapshot(Box<git::Snapshot>),
    GitFiles(Vec<git::FileStatus>),
    GitCommits(Vec<git::Commit>),
    GitDiff(git::Diff),
    GitStageReview(git::StageReview),
    GitComparison(git::Comparison),
    GitReconciliation(git::Reconciliation),
    GitStashPreview(git::StashPreview),
    GitTags(Vec<git::Tag>),
    GitReflog(Vec<git::ReflogEntry>),
    GitBlame(Vec<git::BlameLine>),
);

impl TaskReply {
    /// Convert absolute host paths without reinterpreting Git's repo-relative entries.
    pub fn map_workspace_paths(
        &mut self,
        mut map: impl FnMut(&Path) -> Result<PathBuf, String>,
    ) -> Result<(), String> {
        fn map_entries(
            entries: &mut [folder::FolderEntry<WirePath>],
            map: &mut impl FnMut(&Path) -> Result<PathBuf, String>,
        ) -> Result<(), String> {
            for entry in entries {
                entry.path.0 = map(&entry.path.0)?;
            }
            Ok(())
        }

        match self {
            Self::FolderListing(listing) => {
                listing.path.0 = map(&listing.path.0)?;
                map_entries(&mut listing.entries, &mut map)?;
            }
            Self::QuickOpen(results) => map_entries(&mut results.entries, &mut map)?,
            Self::Path(path) => *path = map(path)?,
            Self::Restored(record) => record.path = map(&record.path)?,
            Self::GitSnapshot(snapshot) => snapshot.root = map(&snapshot.root)?,
            Self::Search(results) => {
                for path in results
                    .hits
                    .iter_mut()
                    .map(|hit| &mut hit.path)
                    .chain(results.files.iter_mut().map(|file| &mut file.path))
                    .chain(results.plans.iter_mut().map(|plan| &mut plan.path))
                {
                    *path = map(path)?;
                }
            }
            Self::Bytes(_)
            | Self::Text(_)
            | Self::Done(_)
            | Self::SourceSnapshot(_)
            | Self::ProjectTasks(_)
            | Self::GitFiles(_)
            | Self::GitCommits(_)
            | Self::GitDiff(_)
            | Self::GitStageReview(_)
            | Self::GitComparison(_)
            | Self::GitReconciliation(_)
            | Self::GitStashPreview(_)
            | Self::GitTags(_)
            | Self::GitReflog(_)
            | Self::GitBlame(_) => {}
        }
        Ok(())
    }
}

impl TaskOutput for git::Snapshot {
    fn from_reply(reply: TaskReply) -> Result<Self, String> {
        Box::<Self>::from_reply(reply).map(|snapshot| *snapshot)
    }
}

fn display_entries(
    entries: Vec<folder::FolderEntry<WirePath>>,
) -> Result<Vec<folder::FolderEntry>, String> {
    entries
        .into_iter()
        .map(|entry| {
            Ok(folder::FolderEntry {
                name: entry.name,
                path: folder::path_string(&entry.path.0)?,
                is_directory: entry.is_directory,
                is_symlink: entry.is_symlink,
            })
        })
        .collect()
}

impl TaskOutput for folder::FolderListing {
    fn from_reply(reply: TaskReply) -> Result<Self, String> {
        let TaskReply::FolderListing(listing) = reply else {
            return Err("Unexpected SSH workspace reply.".into());
        };
        Ok(Self {
            name: listing.name,
            path: folder::path_string(&listing.path.0)?,
            entries: display_entries(listing.entries)?,
            truncated: listing.truncated,
            unsupported_names: listing.unsupported_names,
        })
    }
}

impl TaskOutput for folder::QuickOpen {
    fn from_reply(reply: TaskReply) -> Result<Self, String> {
        let TaskReply::QuickOpen(results) = reply else {
            return Err("Unexpected SSH workspace reply.".into());
        };
        Ok(Self {
            entries: display_entries(results.entries)?,
            truncated: results.truncated,
            skipped_directories: results.skipped_directories,
        })
    }
}

impl GitQuery {
    pub fn run(self, path: &Path, cancel: Arc<AtomicBool>) -> Result<TaskReply, String> {
        let git = git::Git { cancel };
        Ok(match self {
            Self::Command(args) => TaskReply::Text(
                git.command(path, &args.iter().map(String::as_str).collect::<Vec<_>>())?,
            ),
            Self::Discover => TaskReply::Path(git.discover(path)?),
            Self::Snapshot(n) => TaskReply::GitSnapshot(Box::new(git.snapshot(path, n)?)),
            Self::StatusFiles => TaskReply::GitFiles(git.status_files(path)?),
            Self::History(n) => TaskReply::GitCommits(git.history(path, n)?),
            Self::Diff(selection) => TaskReply::GitDiff(git.diff(path, &selection)?),
            Self::CommitFiles(oid) => TaskReply::GitFiles(git.commit_files(path, &oid)?),
            Self::StageReview(paths) => TaskReply::GitStageReview(git.stage_review(path, &paths)?),
            Self::CommitMessage(oid) => TaskReply::Text(git.commit_message(path, &oid)?),
            Self::Execute(operation) => TaskReply::Text(git.execute(path, &operation)?),
            Self::Clone(url) => TaskReply::Path(git.clone_repository(&url, path)?),
            Self::Resolve(reference) => TaskReply::Text(git.resolve_commit(path, &reference)?),
            Self::ScopedHistory { limit, scope } => {
                TaskReply::GitCommits(git.scoped_history(path, limit, &scope)?)
            }
            Self::Compare {
                base,
                head,
                merge_base,
            } => TaskReply::GitComparison(git.compare(path, &base, &head, merge_base)?),
            Self::Reconcile { upstream, limit } => {
                TaskReply::GitReconciliation(git.reconcile(path, &upstream, limit)?)
            }
            Self::StashPreview(oid) => TaskReply::GitStashPreview(git.stash_preview(path, &oid)?),
            Self::Tags => TaskReply::GitTags(git.tags(path)?),
            Self::Reflog(n) => TaskReply::GitReflog(git.reflog(path, n)?),
            Self::Blame {
                reference,
                path: entry,
            } => TaskReply::GitBlame(git.blame(path, &reference, &entry)?),
        })
    }
}

pub struct RemoteBuild {
    pub events: mpsc::Receiver<build::Event>,
    pub cancel: Arc<dyn Fn() + Send + Sync>,
}
pub enum PtyEvent {
    Bytes(Vec<u8>),
    Exit,
    Error(String),
}
pub type ResizeCallback = Arc<dyn Fn(u16, u16, u32, u32) -> Result<(), String> + Send + Sync>;
pub struct RemotePty {
    pub input: mpsc::SyncSender<Vec<u8>>,
    pub output: mpsc::Receiver<PtyEvent>,
    pub resize: ResizeCallback,
    pub stop: Arc<dyn Fn() + Send + Sync>,
}
pub enum DocumentChange {
    Edit {
        expected_revision: u64,
        start: u64,
        end: u64,
        text: String,
    },
    Format {
        expected_revision: u64,
        encoding: String,
        bom: bool,
    },
}
pub struct RemoteBuffer {
    pub revision: u64,
    pub text: String,
    pub dirty: bool,
    pub encoding: String,
    pub bom: bool,
}
pub trait Backend: Send + Sync {
    fn request(&self, call: Call, cancel: &AtomicBool) -> Result<TaskReply, String>;
    fn build(
        &self,
        dir: &Path,
        command: &str,
        variables: Option<&build::Variables>,
        wake: Box<dyn Fn() + Send>,
    ) -> Result<RemoteBuild, String>;
    fn terminal(&self, dir: &Path) -> Result<RemotePty, String>;
    fn document(&self, path: &Path, change: DocumentChange) -> Result<(), String>;
    fn load(&self, path: &Path, expected_revision: u64) -> Result<RemoteBuffer, String>;
    fn save(
        &self,
        path: &Path,
        target: Option<&Path>,
        expected_revision: u64,
        expected_digest: Option<[u8; 32]>,
    ) -> Result<PathBuf, String>;
    fn retarget(&self, from: &Path, to: &Path) -> Result<(), String>;
    fn history(
        &self,
        path: &Path,
        redo: bool,
        expected_revision: u64,
    ) -> Result<RemoteBuffer, String>;
    fn reload(
        &self,
        path: &Path,
        discard: bool,
        expected: Option<DiskCheck<'_>>,
        expected_revision: u64,
    ) -> Result<RemoteBuffer, String>;
    fn changed(&self, path: &Path) -> (bool, String);
}
type Registry = RwLock<HashMap<String, Weak<dyn Backend>>>;
fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}
pub fn register(prefix: String, provider: Arc<dyn Backend>) {
    registry()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(prefix, Arc::downgrade(&provider));
}
pub fn is_remote(path: &Path) -> bool {
    path.to_string_lossy().starts_with("hedit-ssh:")
}
pub fn lookup(path: &Path) -> Result<Option<Arc<dyn Backend>>, String> {
    if !is_remote(path) {
        return Ok(None);
    }
    let path = path.to_string_lossy().replace('\\', "/");
    registry()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find_map(|(prefix, weak)| {
            (path == prefix.trim_end_matches('/') || path.starts_with(prefix))
                .then(|| weak.upgrade())
                .flatten()
        })
        .map(Some)
        .ok_or_else(|| "The remote workspace is disconnected.".into())
}
pub fn route<T: TaskOutput>(
    path: &Path,
    call: Call,
    cancel: &AtomicBool,
) -> Option<Result<T, String>> {
    match lookup(path) {
        Ok(None) => None,
        Err(error) => Some(Err(error)),
        Ok(Some(provider)) => Some(provider.request(call, cancel).and_then(T::from_reply)),
    }
}
pub fn file<T: TaskOutput>(path: &Path, query: FsQuery) -> Option<Result<T, String>> {
    route(
        path,
        Call::File {
            path: path.to_owned(),
            query,
        },
        &AtomicBool::new(false),
    )
}
