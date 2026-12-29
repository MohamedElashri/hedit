//! Session-scoped jobs and streams. Tool work never blocks edit commits.
use crate::{
    files::Files,
    host,
    journal::{DraftReader, Journal},
    protocol::{self, Error, Request, Response, Result},
};
use hedit_core::backend::{Call, FsQuery, GitQuery, TaskReply};
use hedit_core::language_server::{
    Document as LanguageDocument, Operation as LanguageOperation, Service as LanguageService,
    SyncDocument,
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use std::{
    collections::{hash_map::Entry, HashMap},
    io::{Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
};

struct Job {
    connection: u64,
    epoch: u64,
    cancel: Arc<AtomicBool>,
    result: Arc<Mutex<Option<std::result::Result<TaskReply, String>>>>,
    retarget: Option<String>,
    published: bool,
    abandoned: bool,
}
enum Kind {
    Build(hedit_core::build::Running),
    Pty {
        master: Box<dyn MasterPty + Send>,
        child: Option<Box<dyn Child + Send + Sync>>,
        input: mpsc::SyncSender<Vec<u8>>,
        output: mpsc::Receiver<Vec<u8>>,
    },
}
struct Process {
    connection: u64,
    epoch: u64,
    kind: Kind,
    pending: std::collections::VecDeque<u8>,
    done: bool,
    exit: Option<i32>,
}
impl Process {
    fn stop(&mut self) {
        match &mut self.kind {
            Kind::Build(build) => build.cancel(),
            Kind::Pty { master, child, .. } => {
                if let Some(group) = master
                    .process_group_leader()
                    .filter(|g| *g > 1)
                    .and_then(rustix::process::Pid::from_raw)
                {
                    let _ =
                        rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                }
                if let Some(mut child) = child.take() {
                    let _ = child.kill();
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
            }
        }
        self.done = true;
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if !self.done {
            self.stop()
        }
    }
}
struct LanguageStream {
    service: LanguageService,
    baseline: Option<(u64, Vec<LanguageDocument>)>,
}

fn expand_language_sync(
    previous: &[LanguageDocument],
    documents: &[SyncDocument],
) -> Result<Vec<LanguageDocument>> {
    if documents.len() > 32 {
        return Err(Error::Limit);
    }
    documents
        .iter()
        .map(|document| match document {
            SyncDocument::Reuse(index) => previous
                .get(usize::from(*index))
                .cloned()
                .ok_or(Error::Conflict),
            SyncDocument::Changed(document) => Ok(document.clone()),
        })
        .collect()
}

pub struct Runtime {
    pub token: String,
    epoch: u64,
    primary: u64,
    bound: HashMap<u64, u64>,
    trusted: bool,
    next: u64,
    jobs: HashMap<u64, Job>,
    processes: HashMap<u64, Process>,
    languages: HashMap<(u64, u64), LanguageStream>,
    uploads: HashMap<(u64, u64), (usize, Vec<u8>)>,
    downloads: HashMap<(u64, u64), Vec<u8>>,
    git_lock: Arc<Mutex<()>>,
    watch: Option<crate::watch::Watch>,
}
impl Default for Runtime {
    fn default() -> Self {
        Self {
            token: String::new(),
            epoch: 0,
            primary: 0,
            bound: HashMap::new(),
            trusted: false,
            next: 1,
            jobs: HashMap::new(),
            processes: HashMap::new(),
            languages: HashMap::new(),
            uploads: HashMap::new(),
            downloads: HashMap::new(),
            git_lock: Arc::new(Mutex::new(())),
            watch: None,
        }
    }
}
impl Runtime {
    fn id(&mut self) -> u64 {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        id
    }
    pub fn ready_for_owner(&self) -> bool {
        self.jobs
            .values()
            .all(|job| job.result.lock().is_ok_and(|value| value.is_some()))
    }
    pub fn owner(&mut self, connection: u64, epoch: u64) -> Result<()> {
        self.detach();
        self.jobs.clear();
        self.epoch = epoch;
        self.primary = connection;
        self.token = host::random_id()?;
        Ok(())
    }
    pub fn disconnected(&mut self, connection: u64) {
        self.languages.retain(|(owner, _), _| *owner != connection);
        self.processes
            .retain(|_, process| process.connection != connection);
        for job in self
            .jobs
            .values()
            .filter(|job| job.connection == connection)
        {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.uploads.retain(|(c, _), _| *c != connection);
        self.downloads.retain(|(c, _), _| *c != connection);
        self.bound.remove(&connection);
        if self.primary == connection {
            self.detach();
        }
    }
    fn detach(&mut self) {
        self.watch = None;
        self.languages.clear();
        for job in self.jobs.values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.processes.clear();
        self.bound.clear();
        self.trusted = false;
        self.primary = 0;
    }
    fn authorized(&self, connection: u64, epoch: u64) -> Result<()> {
        if epoch != self.epoch
            || self.primary == 0
            || (self.primary != connection && self.bound.get(&connection) != Some(&epoch))
        {
            return Err(Error::Fenced);
        }
        Ok(())
    }
    fn check_session(&self, journal: &Journal, session: &str) -> Result<()> {
        if journal.session() != session {
            Err(Error::Conflict)
        } else {
            Ok(())
        }
    }

    fn process_workspace(
        &self,
        journal: &Journal,
        connection: u64,
        epoch: u64,
        session: &str,
    ) -> Result<Files> {
        self.authorized(connection, epoch)?;
        self.check_session(journal, session)?;
        if !self.trusted {
            return Err(Error::Permission);
        }
        if self.processes.len() >= 8 {
            return Err(Error::Limit);
        }
        Ok(Files {
            root: journal.root_file()?,
            path: journal.root_path()?,
            state: journal.state_path().to_owned(),
        })
    }

    fn register_process(&mut self, connection: u64, epoch: u64, kind: Kind) -> Response {
        let id = self.id();
        self.processes.insert(
            id,
            Process {
                connection,
                epoch,
                kind,
                pending: Default::default(),
                done: false,
                exit: None,
            },
        );
        Response::Started { id }
    }
    pub fn completed(&mut self, journal: &mut Journal) {
        for job in self.jobs.values_mut() {
            if job.published {
                continue;
            }
            if let Ok(mut result) = job.result.lock() {
                if result.is_some() {
                    if let Some(id) = &job.retarget {
                        if let Err(error) = journal.finish_move(id) {
                            *result = Some(Err(format!(
                                "The move completed but recovery paths need attention: {error}"
                            )));
                        }
                    }
                    job.published = true;
                }
            }
        }
        let primary = self.primary;
        let bound = &self.bound;
        self.jobs.retain(|_, job| {
            !(job.abandoned && job.published)
                && (job.connection == primary
                    || bound.contains_key(&job.connection)
                    || job.result.lock().is_ok_and(|result| result.is_none()))
        });
    }
    pub fn reply(
        &mut self,
        connection: u64,
        id: u64,
        result: Result<Response>,
    ) -> std::io::Result<Vec<u8>> {
        let result = match result {
            // Download slices already fit a reply even after base64 encoding.
            Ok(response) if !matches!(&response, Response::Bytes { bytes, .. } if bytes.len() <= protocol::CHUNK_BYTES) =>
            {
                if !matches!(&response, Response::Buffer { text, .. } if text.len() > protocol::INLINE_REPLY_BYTES)
                {
                    if let Ok(bytes) = protocol::encode_inline_reply(id, &response) {
                        return Ok(bytes);
                    }
                }
                self.transfer(connection, response)
            }
            result => result,
        };
        protocol::encode(&protocol::Reply {
            version: protocol::VERSION,
            id,
            result,
        })
    }

    fn transfer(&mut self, connection: u64, response: Response) -> Result<Response> {
        if let Response::Buffer { info, text } = response {
            if text.len() > protocol::MAX_DOCUMENT || text.len() as u64 != info.bytes {
                return Err(Error::Limit);
            }
            let id = self.download(connection, text.into_bytes())?;
            return Ok(Response::ContentTransfer { info, id });
        }
        let bytes =
            protocol::encode_limit(&response, protocol::MAX_VALUE).map_err(|_| Error::Limit)?;
        let length = bytes.len() as u64;
        let id = self.download(connection, bytes)?;
        Ok(Response::Transfer { id, length })
    }

    fn download(&mut self, connection: u64, bytes: Vec<u8>) -> Result<u64> {
        if self.downloads.values().map(Vec::len).sum::<usize>() + bytes.len()
            > protocol::MAX_VALUE * 2
        {
            return Err(Error::Limit);
        }
        let id = self.id();
        self.downloads.insert((connection, id), bytes);
        Ok(id)
    }
    pub fn uploaded(&mut self, connection: u64, id: u64) -> Result<Request> {
        let (length, bytes) = self
            .uploads
            .remove(&(connection, id))
            .ok_or(Error::Missing)?;
        if bytes.len() != length {
            return Err(Error::Protocol);
        }
        let request: Request = serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?;
        if !matches!(
            request,
            Request::Apply { .. }
                | Request::TaskStart { .. }
                | Request::Save { .. }
                | Request::Metadata { .. }
                | Request::Reload { .. }
                | Request::Language { .. }
        ) {
            return Err(Error::Permission);
        }
        Ok(request)
    }
    pub fn start_task(
        &mut self,
        journal: &mut Journal,
        connection: u64,
        session: &str,
        epoch: u64,
        call: Call,
    ) -> Result<Response> {
        self.authorized(connection, epoch)?;
        self.check_session(journal, session)?;
        if call.needs_execution() && !self.trusted {
            return Err(Error::Permission);
        }
        if matches!(
            &call,
            Call::Git {
                query: GitQuery::Execute(
                    hedit_core::git::Operation::Repository(
                        hedit_core::git::RepositoryOperation::AddWorktree { .. }
                            | hedit_core::git::RepositoryOperation::RemoveWorktree(_),
                    ) | hedit_core::git::Operation::StageResolved { .. }
                ),
                ..
            }
        ) {
            return Err(Error::Permission);
        }
        if self.jobs.len() >= 8 {
            return Err(Error::Busy);
        }
        let files = Files {
            root: journal.root_file()?,
            path: journal.root_path()?,
            state: journal.state_path().to_owned(),
        };
        let blocked = match &call {
            Call::Git {
                query: GitQuery::Execute(operation),
                ..
            } if operation.changes_worktree()
                || matches!(
                    operation,
                    hedit_core::git::Operation::Stage(_)
                        | hedit_core::git::Operation::StageCommit { .. }
                        | hedit_core::git::Operation::Hunk { .. }
                        | hedit_core::git::Operation::Lines { .. }
                ) =>
            {
                !journal.dirty_paths()?.is_empty()
            }
            Call::Replace(plan) => journal
                .dirty_paths()?
                .contains(&Files::relative(&plan.path)?),
            Call::VerifyRestore { path, .. } => {
                journal.dirty_paths()?.contains(&Files::relative(path)?)
            }
            Call::Restore(record) => journal
                .dirty_paths()?
                .contains(&Files::relative(&record.path)?),
            _ => false,
        };
        if blocked {
            return Err(Error::Conflict);
        }
        let retarget = match &call {
            Call::File {
                path,
                query: FsQuery::Rename(name),
            } => Some((
                Files::relative(path)?,
                Files::relative(&path.parent().unwrap_or(Path::new("")).join(name))?,
            )),
            Call::File {
                path,
                query: FsQuery::Move(target),
            } => Some((Files::relative(path)?, Files::relative(target)?)),
            _ => None,
        };
        let retarget = retarget
            .map(|(from, to)| journal.prepare_move(&from, &to))
            .transpose()?;
        let id = self.id();
        let cancel = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let output = result.clone();
        let stop = cancel.clone();
        let drafts = matches!(
            call,
            Call::Search { .. }
                | Call::File {
                    query: FsQuery::NotebookOutline { .. }
                        | FsQuery::NotebookProjection { .. }
                        | FsQuery::NotebookRange { .. },
                    ..
                }
        )
        .then(|| journal.draft_reader(epoch))
        .transpose()?;
        let git_lock = self.git_lock.clone();
        std::thread::spawn(move || {
            let reply = execute(files, call, drafts, stop, git_lock);
            if let Ok(mut slot) = output.lock() {
                *slot = Some(reply);
            }
        });
        self.jobs.insert(
            id,
            Job {
                connection,
                epoch,
                cancel,
                result,
                retarget,
                published: false,
                abandoned: false,
            },
        );
        Ok(Response::Started { id })
    }

    pub fn handle(
        &mut self,
        journal: &mut Journal,
        connection: u64,
        request: &Request,
    ) -> Option<Result<Response>> {
        match request {
            Request::Changes {
                epoch,
                documents,
                watch,
            } => Some((|| {
                self.authorized(connection, *epoch)?;
                if self.primary != connection {
                    return Err(Error::Fenced);
                }
                if documents.len() > 8 {
                    return Err(Error::Limit);
                }
                if *watch && self.watch.is_none() {
                    self.watch = Some(crate::watch::Watch::start(Files {
                        root: journal.root_file()?,
                        path: journal.root_path()?,
                        state: journal.state_path().to_owned(),
                    }));
                } else if !watch {
                    self.watch = None;
                }
                let documents = documents
                    .iter()
                    .map(|id| journal.changed(*id).map(|changed| (*id, changed)))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Response::Changes {
                    documents,
                    watch: self.watch.as_ref().map(crate::watch::Watch::status),
                })
            })()),
            Request::Content { document: 0 } => Some(Ok(Response::Pong {})),
            Request::Content { document } => Some((|| {
                Ok(Response::Buffer {
                    info: journal.info(*document)?,
                    text: journal.text(*document)?,
                })
            })()),
            Request::Bind {
                session,
                epoch,
                token,
            } => Some((|| {
                self.check_session(journal, session)?;
                if *epoch != self.epoch || token != &self.token || self.primary == 0 {
                    return Err(Error::Fenced);
                }
                self.bound.insert(connection, *epoch);
                Ok(Response::Pong {})
            })()),
            Request::Trust { epoch, allow } => Some((|| {
                self.authorized(connection, *epoch)?;
                if self.primary != connection {
                    return Err(Error::Fenced);
                }
                if !allow {
                    self.languages.clear();
                    for job in self.jobs.values() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                    self.processes.clear();
                }
                self.trusted = *allow;
                Ok(Response::Pong {})
            })()),
            Request::UploadStart { length } => Some((|| {
                if *length == 0
                    || *length > protocol::MAX_VALUE as u64
                    || self.uploads.keys().any(|(c, _)| *c == connection)
                {
                    return Err(Error::Limit);
                }
                let id = self.id();
                self.uploads
                    .insert((connection, id), (*length as usize, Vec::new()));
                Ok(Response::Upload { id })
            })()),
            Request::UploadWrite { id, bytes } => Some((|| {
                if bytes.len() > protocol::CHUNK_BYTES
                    || self.uploads.values().map(|(_, b)| b.len()).sum::<usize>() + bytes.len()
                        > protocol::MAX_VALUE * 2
                {
                    return Err(Error::Limit);
                }
                let (length, data) = self
                    .uploads
                    .get_mut(&(connection, *id))
                    .ok_or(Error::Missing)?;
                if data.len() + bytes.len() > *length {
                    return Err(Error::Limit);
                }
                data.extend_from_slice(bytes);
                Ok(Response::Pong {})
            })()),
            Request::Download { id, offset } => Some((|| {
                let data = self
                    .downloads
                    .get(&(connection, *id))
                    .ok_or(Error::Missing)?;
                let at = usize::try_from(*offset).map_err(|_| Error::Limit)?;
                if at > data.len() {
                    return Err(Error::Protocol);
                }
                let end = (at + protocol::CHUNK_BYTES).min(data.len());
                let bytes = data[at..end].to_vec();
                let done = end == data.len();
                if done {
                    self.downloads.remove(&(connection, *id));
                }
                Ok(Response::Bytes { bytes, done })
            })()),
            Request::Save {
                session,
                epoch,
                document,
                sequence,
                operation,
                target,
                expected_source,
            } => Some((|| {
                self.authorized(connection, *epoch)?;
                self.check_session(journal, session)?;
                Ok(Response::Document {
                    info: journal.save_document(
                        *document,
                        *sequence,
                        operation,
                        target.as_deref(),
                        expected_source.as_ref(),
                    )?,
                })
            })()),
            Request::Reload {
                session,
                epoch,
                document,
                discard,
                expected_revision,
                expected,
                expected_source,
            } => Some((|| {
                self.authorized(connection, *epoch)?;
                self.check_session(journal, session)?;
                if journal.info(*document)?.revision != *expected_revision {
                    return Err(Error::Conflict);
                }
                Ok(Response::Document {
                    info: journal.reload_document(
                        *document,
                        *discard,
                        expected.as_deref(),
                        expected_source.as_ref(),
                    )?,
                })
            })()),
            Request::Scratch { epoch } => Some((|| {
                self.authorized(connection, *epoch)?;
                Ok(Response::Document {
                    info: journal.scratch()?,
                })
            })()),
            Request::Metadata { epoch, value } => Some((|| {
                self.authorized(connection, *epoch)?;
                Ok(Response::Value {
                    value: journal.metadata(value.as_ref())?,
                })
            })()),
            Request::Manifest { epoch } => Some((|| {
                self.authorized(connection, *epoch)?;
                Ok(Response::Manifest {
                    items: journal.list()?,
                    view: journal.metadata(None)?,
                })
            })()),
            Request::SaveStatus {
                session,
                epoch,
                document,
                sequence,
                operation,
                path,
            } => Some((|| {
                self.authorized(connection, *epoch)?;
                self.check_session(journal, session)?;
                Ok(Response::SaveStatus {
                    outcome: journal.save_status(*document, *sequence, operation, path)?,
                })
            })()),
            Request::New { epoch, path } => Some((|| {
                self.authorized(connection, *epoch)?;
                Ok(Response::Document {
                    info: journal.new_document(path)?,
                })
            })()),
            Request::TaskPoll { id } => Some((|| {
                self.authorized(connection, self.epoch)?;
                self.completed(journal);
                let job = self.jobs.get(id).ok_or(Error::Missing)?;
                if job.epoch != self.epoch {
                    return Err(Error::Fenced);
                }
                let result = job.result.lock().map_err(|_| Error::Unavailable)?.take();
                if let Some(result) = result {
                    self.jobs.remove(id);
                    Ok(Response::TaskResult { result })
                } else {
                    Ok(Response::Pending {})
                }
            })()),
            Request::TaskCancel { id } => Some((|| {
                self.authorized(connection, self.epoch)?;
                let job = self.jobs.get_mut(id).ok_or(Error::Missing)?;
                job.cancel.store(true, Ordering::Relaxed);
                job.abandoned = true;
                Ok(Response::Pong {})
            })()),
            Request::Language {
                session,
                epoch,
                stream,
                ticket,
                operation,
            } => Some((|| {
                self.authorized(connection, *epoch)?;
                self.check_session(journal, session)?;
                if !self.trusted {
                    return Err(Error::Permission);
                }
                let files = Files {
                    root: journal.root_file()?,
                    path: journal.root_path()?,
                    state: journal.state_path().to_owned(),
                };
                let key = (connection, *stream);
                let mut operation = match operation {
                    LanguageOperation::SyncDelta { base, documents } => {
                        let Some((_, previous)) = self
                            .languages
                            .get(&key)
                            .and_then(|stream| stream.baseline.as_ref())
                            .filter(|(ticket, _)| ticket == base)
                        else {
                            return Ok(Response::Value {
                                value: serde_json::json!({"languageSyncFull":true}),
                            });
                        };
                        LanguageOperation::Sync {
                            documents: expand_language_sync(previous, documents)?,
                        }
                    }
                    operation => operation.clone(),
                };
                let baseline = match &operation {
                    LanguageOperation::Sync { documents } => Some((*ticket, documents.clone())),
                    _ => None,
                };
                match &operation {
                    hedit_core::language_server::Operation::Sync { documents } => {
                        for document in documents {
                            files.directory(&document.root)?;
                            host::open_source(&files.root, &Files::relative(&document.path)?)?;
                        }
                    }
                    hedit_core::language_server::Operation::Request { path, .. }
                    | hedit_core::language_server::Operation::Rename { path, .. } => {
                        host::open_source(&files.root, &Files::relative(path)?)?;
                    }
                    _ => (),
                }
                operation
                    .map_paths(|path| {
                        let relative = Files::relative(path).map_err(|e| e.to_string())?;
                        let relative = host::path_or_empty(&relative);
                        let parent = relative.parent().unwrap_or(Path::new(""));
                        // The actual path remains inside the pinned workspace.
                        files.directory(parent).map_err(|e| e.to_string())?;
                        files.actual(&relative).map_err(|e| e.to_string())
                    })
                    .map_err(|_| Error::Permission)?;
                operation.validate().map_err(|_| Error::Limit)?;
                if !self.languages.contains_key(&key) {
                    if self.languages.len() >= 4 {
                        return Err(Error::Limit);
                    }
                    self.languages.insert(
                        key,
                        LanguageStream {
                            service: LanguageService::start(
                                journal.state_path().join("language-servers"),
                                Arc::new(|| {}),
                            ),
                            baseline: None,
                        },
                    );
                }
                let stream = self.languages.get_mut(&key).unwrap();
                stream
                    .service
                    .submit(*ticket, operation)
                    .map_err(|_| Error::Busy)?;
                if baseline.is_some() {
                    stream.baseline = baseline;
                }
                Ok(Response::Pong {})
            })()),
            Request::LanguagePoll { epoch, stream } => Some((|| {
                self.authorized(connection, *epoch)?;
                if !self.trusted {
                    return Err(Error::Permission);
                }
                let events = self
                    .languages
                    .get(&(connection, *stream))
                    .map(|s| s.service.poll())
                    .unwrap_or_default();
                Ok(Response::Value {
                    value: serde_json::to_value(events).map_err(|_| Error::Protocol)?,
                })
            })()),
            Request::LanguageClose { epoch, stream } => Some((|| {
                self.authorized(connection, *epoch)?;
                self.languages.remove(&(connection, *stream));
                Ok(Response::Pong {})
            })()),
            Request::ProcessStart {
                session,
                epoch,
                directory,
                command,
                file,
                cols,
                rows,
            } => Some((|| {
                let files = self.process_workspace(journal, connection, *epoch, session)?;
                let relative = host::path_or_empty(directory);
                let _ = files.directory(&relative)?;
                let actual = files.actual(&relative)?;
                let kind = if let Some(command) = command {
                    if command.len() > 32768 {
                        return Err(Error::Limit);
                    }
                    let variables = file.as_ref().map(|p| hedit_core::build::Variables {
                        file: files.path.join(host::path_or_empty(p)),
                        folder: files.path.clone(),
                    });
                    Kind::Build(
                        if let Some(v) = variables {
                            hedit_core::build::Running::start_with_variables(
                                command,
                                &actual,
                                &v,
                                || {},
                            )
                        } else {
                            hedit_core::build::Running::start(command, &actual, || {})
                        }
                        .map_err(|_| Error::Unavailable)?,
                    )
                } else {
                    let pair = portable_pty::native_pty_system()
                        .openpty(PtySize {
                            cols: (*cols).clamp(1, 512),
                            rows: (*rows).clamp(1, 256),
                            pixel_width: 0,
                            pixel_height: 0,
                        })
                        .map_err(|_| Error::Unavailable)?;
                    let mut builder = CommandBuilder::new_default_prog();
                    builder.cwd(actual);
                    builder.env("TERM", "xterm-256color");
                    builder.env("COLORTERM", "truecolor");
                    let child = pair
                        .slave
                        .spawn_command(builder)
                        .map_err(|_| Error::Unavailable)?;
                    drop(pair.slave);
                    let mut reader = pair
                        .master
                        .try_clone_reader()
                        .map_err(|_| Error::Unavailable)?;
                    let mut writer = pair.master.take_writer().map_err(|_| Error::Unavailable)?;
                    let (out_tx, output) = mpsc::sync_channel(32);
                    let (input, in_rx) = mpsc::sync_channel::<Vec<u8>>(32);
                    std::thread::spawn(move || {
                        let mut buffer = [0; 8192];
                        while let Ok(n) = reader.read(&mut buffer) {
                            if n == 0 || out_tx.send(buffer[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    });
                    std::thread::spawn(move || {
                        for bytes in in_rx {
                            if writer
                                .write_all(&bytes)
                                .and_then(|_| writer.flush())
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                    Kind::Pty {
                        master: pair.master,
                        child: Some(child),
                        input,
                        output,
                    }
                };
                Ok(self.register_process(connection, *epoch, kind))
            })()),
            Request::BuiltinBuildStart {
                session,
                epoch,
                directory,
                build,
                file,
            } => Some((|| {
                let files = self.process_workspace(journal, connection, *epoch, session)?;
                let relative = host::path_or_empty(directory);
                let _working_directory = files.directory(&relative)?;
                let actual = files.actual(&relative)?;
                let _source = host::open_source(&files.root, file)?;
                let variables = hedit_core::build::Variables {
                    file: files.actual(&host::path(file)?)?,
                    folder: files.path,
                };
                let running =
                    hedit_core::build::Running::start_builtin(*build, &actual, &variables, || {})
                        .map_err(|_| Error::Unavailable)?;
                Ok(self.register_process(connection, *epoch, Kind::Build(running)))
            })()),
            Request::ProjectTaskStart {
                session,
                epoch,
                project,
                name,
                digest,
                file,
            } => Some((|| {
                let files = self.process_workspace(journal, connection, *epoch, session)?;
                let project = host::path(project)?;
                let catalog = files.task_catalog(&project)?;
                if &catalog.digest != digest {
                    return Err(Error::Conflict);
                }
                let task = catalog
                    .tasks
                    .into_iter()
                    .find(|task| task.name == *name)
                    .ok_or(Error::Conflict)?;
                let root = project.parent().ok_or(Error::Permission)?;
                let directory = root.join(task.working_dir);
                let _ = files.directory(&directory)?;
                let variables = hedit_core::build::Variables {
                    file: file
                        .as_ref()
                        .map(|path| files.actual(&host::path_or_empty(path)))
                        .transpose()?
                        .unwrap_or_default(),
                    folder: files.actual(root)?,
                };
                let running = hedit_core::build::Running::start_with_variables(
                    &task.shell_cmd,
                    &files.actual(&directory)?,
                    &variables,
                    || {},
                )
                .map_err(|_| Error::Unavailable)?;
                Ok(self.register_process(connection, *epoch, Kind::Build(running)))
            })()),
            Request::ProcessPoll { id } => Some((|| {
                self.authorized(connection, self.epoch)?;
                let p = self.processes.get_mut(id).ok_or(Error::Missing)?;
                if p.epoch != self.epoch {
                    return Err(Error::Fenced);
                }
                if p.pending.len() < 8192 {
                    match &mut p.kind {
                        Kind::Build(build) => {
                            while p.pending.len() < 8192 {
                                match build.events.try_recv() {
                                    Ok(hedit_core::build::Event::Output(text)) => {
                                        p.pending.extend(text.as_bytes())
                                    }
                                    Ok(hedit_core::build::Event::Finished(code, _)) => {
                                        p.done = true;
                                        p.exit = code;
                                        break;
                                    }
                                    Err(_) => break,
                                }
                            }
                        }
                        Kind::Pty { child, output, .. } => {
                            let drained = match output.try_recv() {
                                Ok(bytes) => {
                                    p.pending.extend(bytes);
                                    false
                                }
                                Err(mpsc::TryRecvError::Disconnected) => true,
                                Err(_) => false,
                            };
                            if let Some(child) = child {
                                if let Ok(Some(status)) = child.try_wait() {
                                    p.exit = Some(status.exit_code() as i32);
                                }
                            }
                            p.done = drained && p.exit.is_some();
                        }
                    }
                }
                let bytes = p.pending.drain(..p.pending.len().min(8192)).collect();
                let done = p.done && p.pending.is_empty();
                let exit = p.exit;
                if done {
                    self.processes.remove(id);
                }
                Ok(Response::Process { bytes, done, exit })
            })()),
            Request::ProcessInput { id, bytes } => Some((|| {
                self.authorized(connection, self.epoch)?;
                if bytes.len() > 8192 {
                    return Err(Error::Limit);
                }
                let p = self.processes.get(id).ok_or(Error::Missing)?;
                if let Kind::Pty { input, .. } = &p.kind {
                    input.try_send(bytes.clone()).map_err(|_| Error::Busy)?;
                    Ok(Response::Pong {})
                } else {
                    Err(Error::Unsupported)
                }
            })()),
            Request::ProcessResize { id, cols, rows } => Some((|| {
                self.authorized(connection, self.epoch)?;
                if *cols == 0 || *rows == 0 || *cols > 512 || *rows > 256 {
                    return Err(Error::Limit);
                }
                let p = self.processes.get(id).ok_or(Error::Missing)?;
                if let Kind::Pty { master, .. } = &p.kind {
                    master
                        .resize(PtySize {
                            cols: *cols,
                            rows: *rows,
                            pixel_width: 0,
                            pixel_height: 0,
                        })
                        .map_err(|_| Error::Unavailable)?;
                    Ok(Response::Pong {})
                } else {
                    Err(Error::Unsupported)
                }
            })()),
            Request::ProcessStop { id } => Some((|| {
                self.authorized(connection, self.epoch)?;
                if let Some(mut process) = self.processes.remove(id) {
                    process.stop();
                }
                Ok(Response::Pong {})
            })()),
            _ => None,
        }
    }
}
fn restore_format(
    files: &Files,
    path: &[u8],
    written: &[u8; 32],
) -> std::result::Result<(String, bool), String> {
    let (_, encoding, bom, hash) =
        host::read_encoded(&files.root, path).map_err(|e| e.to_string())?;
    if hash.as_slice() != written {
        return Err("The file changed after replacement.".into());
    }
    Ok((encoding, bom))
}

fn search_overlay(
    filter: &hedit_core::search::RemoteFilenameFilter,
    client_open: HashMap<PathBuf, String>,
    reader: DraftReader,
    cancel: &AtomicBool,
) -> std::result::Result<HashMap<PathBuf, String>, String> {
    let mut budget = hedit_core::search::RemoteOverlayBudget::default();
    let mut open = HashMap::new();
    for (path, text) in client_open {
        if path.as_os_str().as_bytes().starts_with(&[0]) {
            continue;
        }
        let bytes = Files::relative(&path).map_err(|error| error.to_string())?;
        if filter.matches(&bytes) {
            let path = host::path_or_empty(&bytes);
            budget.reserve(&path, text.len())?;
            if open.insert(path, text).is_some() {
                return Err("Duplicate SSH search snapshot path.".into());
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Search cancelled.".into());
    }
    // The durable drafts share a WAL snapshot. Reconstruct only documents
    // missing from the filtered live editor overlay.
    let drafts = reader.snapshot().map_err(|error| error.to_string())?;
    for info in drafts.documents().map_err(|error| error.to_string())? {
        if cancel.load(Ordering::Relaxed) {
            return Err("Search cancelled.".into());
        }
        if !info.dirty || !filter.matches(&info.path) {
            continue;
        }
        let path = host::path_or_empty(&info.path);
        let bytes = Files::relative(&path).map_err(|error| error.to_string())?;
        let path = host::path_or_empty(&bytes);
        if let Entry::Vacant(entry) = open.entry(path) {
            let bytes = usize::try_from(info.bytes).map_err(|_| Error::Limit.to_string())?;
            budget.reserve(entry.key(), bytes)?;
            let text = drafts.text(info).map_err(|error| error.to_string())?;
            entry.insert(text);
        }
    }
    Ok(open)
}

fn execute(
    files: Files,
    call: Call,
    drafts: Option<DraftReader>,
    cancel: Arc<AtomicBool>,
    git_lock: Arc<Mutex<()>>,
) -> std::result::Result<TaskReply, String> {
    match call {
        Call::File {
            path,
            query:
                query @ (FsQuery::NotebookProjection { document, revision }
                | FsQuery::NotebookRange {
                    document, revision, ..
                }),
        } => {
            if !hedit_core::notebook::is_notebook(&path) {
                return Err(Error::Unsupported.to_string());
            }
            let path = Files::relative(&path).map_err(|error| error.to_string())?;
            let text = drafts
                .ok_or_else(|| Error::Unavailable.to_string())?
                .snapshot()
                .and_then(|snapshot| snapshot.text_at(document, &path, revision))
                .map_err(|error| error.to_string())?;
            match query {
                FsQuery::NotebookProjection { .. } => Ok(TaskReply::NotebookProjection(Box::new(
                    hedit_core::notebook::Notebook::project(&text, &cancel)?,
                ))),
                FsQuery::NotebookRange { start, end, .. } => {
                    let start = usize::try_from(start).map_err(|_| Error::Limit.to_string())?;
                    let end = usize::try_from(end).map_err(|_| Error::Limit.to_string())?;
                    Ok(TaskReply::Text(
                        text.get(start..end)
                            .ok_or_else(|| Error::Conflict.to_string())?
                            .to_owned(),
                    ))
                }
                _ => unreachable!(),
            }
        }
        Call::File {
            path,
            query: FsQuery::NotebookOutline { revision },
        } => {
            if !hedit_core::notebook::is_notebook(&path) {
                return Err(Error::Unsupported.to_string());
            }
            let path = Files::relative(&path).map_err(|error| error.to_string())?;
            let snapshot = drafts
                .ok_or_else(|| Error::Unavailable.to_string())?
                .snapshot()
                .map_err(|error| error.to_string())?;
            let info = snapshot
                .documents()
                .map_err(|error| error.to_string())?
                .into_iter()
                .find(|info| info.path == path && info.revision == revision)
                .ok_or_else(|| Error::Conflict.to_string())?;
            let text = snapshot.text(info).map_err(|error| error.to_string())?;
            Ok(TaskReply::NotebookOutline(hedit_core::notebook::outline(
                &text,
            )?))
        }
        Call::File { path, query } => files.call(&path, query),
        Call::Search {
            roots,
            filter,
            query,
            replacement,
            options,
            open,
        } => {
            if roots.len() > 128 {
                return Err(
                    "The SSH search includes more than 128 folders. Narrow the search and retry."
                        .into(),
                );
            }
            let root_bytes = roots
                .iter()
                .map(|root| Files::relative(root))
                .collect::<Result<Vec<_>>>()
                .map_err(|error| error.to_string())?;
            let roots = root_bytes
                .iter()
                .map(|root| host::path_or_empty(root))
                .collect::<Vec<_>>();
            let filter = hedit_core::search::RemoteFilenameFilter::compile(root_bytes, &filter)?;
            let drafts = drafts.ok_or_else(|| Error::Unavailable.to_string())?;
            let open = search_overlay(&filter, open, drafts, &cancel)?;
            Ok(TaskReply::Search(files.search(
                &roots,
                &filter,
                &query,
                replacement.as_deref(),
                &options,
                &open,
                &cancel,
            )?))
        }
        Call::Replace(plan) => {
            let path = Files::relative(&plan.path).map_err(|e| e.to_string())?;
            let (before, encoding, bom, hash) =
                host::read_encoded(&files.root, &path).map_err(|e| e.to_string())?;
            if hash != plan.hash
                || before != plan.before
                || encoding != plan.encoding
                || bom != plan.bom
            {
                return Err("The file changed after preview; edits were preserved.".into());
            }
            let written =
                host::publish_replacement(&files.root, &path, &plan.after, &encoding, bom, &hash)?;
            Ok(TaskReply::Restored(hedit_core::search::Restore {
                path: files.actual(&plan.path).map_err(|e| e.to_string())?,
                before,
                written,
            }))
        }
        Call::VerifyRestore { path, written } => {
            let path = Files::relative(&path).map_err(|e| e.to_string())?;
            restore_format(&files, &path, &written)?;
            Ok(TaskReply::Done(()))
        }
        Call::Restore(record) => {
            let path = Files::relative(&record.path).map_err(|e| e.to_string())?;
            let (encoding, bom) = restore_format(&files, &path, &record.written)?;
            host::publish_replacement(
                &files.root,
                &path,
                &record.before,
                &encoding,
                bom,
                &record.written,
            )?;
            Ok(TaskReply::Done(()))
        }
        Call::Git {
            path,
            query: GitQuery::NotebookReview(request),
        } => {
            let inputs = {
                let _guard = git_lock
                    .lock()
                    .map_err(|_| "Repository worker unavailable.")?;
                let directory = files.directory(&path).map_err(|error| error.to_string())?;
                let root = files.actual(&path).map_err(|error| error.to_string())?;
                hedit_core::git::Git::new(cancel.clone()).notebook_inputs(
                    &root,
                    &request.selection,
                    |path| {
                        let name = Files::relative(path).map_err(|error| error.to_string())?;
                        host::open_optional_source(&directory, &name)
                            .map_err(|error| error.to_string())?
                            .map(hedit_core::git::read_worktree_notebook)
                            .transpose()
                    },
                )?
            };
            Ok(TaskReply::GitNotebookReview(
                inputs.review(&request, &cancel)?,
            ))
        }
        Call::Git { path, mut query } => {
            let _guard = git_lock
                .lock()
                .map_err(|_| "Repository worker unavailable.")?;
            if !matches!(query, GitQuery::Clone(_)) {
                let _ = files.directory(&path).map_err(|e| e.to_string())?;
            }
            if let GitQuery::Execute(operation) = &mut query {
                use hedit_core::git::Operation;
                let backup = match operation {
                    Operation::Discard { backup, .. }
                    | Operation::DiscardLines { backup, .. }
                    | Operation::Resolve { backup, .. } => Some(backup),
                    Operation::DiscardUntracked {
                        backup,
                        prefer_trash,
                        ..
                    } => {
                        *prefer_trash = false;
                        Some(backup)
                    }
                    _ => None,
                };
                if let Some(backup) = backup {
                    *backup = files.state.join("git-backups");
                }
            }
            query.run(&files.actual(&path).map_err(|e| e.to_string())?, cancel)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[test]
    fn inline_reply_matches_the_wire_envelope_at_the_payload_limit() {
        let escaped = "\n\0\"\u{00e9}";
        let value = |text| Response::Value {
            value: serde_json::Value::String(text),
        };
        let overhead = protocol::encode(&value(escaped.into())).unwrap().len();
        let text = format!(
            "{escaped}{}",
            "x".repeat(protocol::INLINE_REPLY_BYTES - overhead)
        );
        let response = value(text.clone());
        assert_eq!(
            protocol::encode(&response).unwrap().len(),
            protocol::INLINE_REPLY_BYTES
        );
        let expected = protocol::encode(&protocol::Reply {
            version: protocol::VERSION,
            id: u64::MAX,
            result: Ok(response.clone()),
        })
        .unwrap();
        let mut runtime = Runtime::default();
        let bytes = runtime.reply(1, u64::MAX, Ok(response)).unwrap();
        assert!(
            bytes == expected,
            "inline reply must match the existing encoder"
        );
        let mut frame = Vec::new();
        protocol::write_encoded_frame(&mut frame, &bytes).unwrap();
        let reply: protocol::Reply = protocol::read_frame(&mut frame.as_slice())
            .unwrap()
            .unwrap();
        assert_eq!(reply.id, u64::MAX);
        assert!(matches!(reply.result, Ok(Response::Value { value }) if value == text));

        let bytes = runtime.reply(1, u64::MAX, Ok(value(text + "x"))).unwrap();
        let reply: protocol::Reply = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(reply.result, Ok(Response::Transfer { .. })));
    }

    #[test]
    fn near_limit_response_reserves_space_for_its_reply_envelope() {
        let mut runtime = Runtime::default();
        let response = Response::Value {
            value: serde_json::json!("x".repeat(protocol::MAX_FRAME - 128)),
        };
        assert!(protocol::encode(&response).is_ok());
        let reply = runtime.reply(1, u64::MAX, Ok(response)).unwrap();
        let reply: protocol::Reply = serde_json::from_slice(&reply).unwrap();
        assert_eq!(reply.id, u64::MAX);
        assert_eq!(reply.version, protocol::VERSION);
        assert!(matches!(reply.result, Ok(Response::Transfer { .. })));
    }
    fn language_fixture() -> (tempfile::TempDir, Journal, Runtime, u64) {
        use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
        let temp = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("main.rs"), "fo").unwrap();
        let mut journal =
            Journal::open(&temp.path().canonicalize().unwrap().join("state")).unwrap();
        journal.workspace(root.as_os_str().as_bytes()).unwrap();
        let epoch = journal.acquire().unwrap();
        let mut runtime = Runtime::default();
        runtime.owner(1, epoch).unwrap();
        (temp, journal, runtime, epoch)
    }

    #[test]
    fn search_snapshot_uses_only_scoped_documents_and_prefers_the_editor() {
        let (_temp, mut journal, _, epoch) = language_fixture();
        let root = journal.root_path().unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        for path in ["main.rs", "src/live.rs", "src/draft.rs", "src/other.txt"] {
            std::fs::write(root.join(path), "disk").unwrap();
            let id = journal.open_document(path.as_bytes()).unwrap().document;
            journal
                .apply(
                    id,
                    1,
                    0,
                    &protocol::Action::Edit {
                        start: 0,
                        end: 4,
                        text: format!("journal {path}"),
                    },
                )
                .unwrap();
        }
        let filter =
            hedit_core::search::RemoteFilenameFilter::compile(vec![b"src".to_vec()], "*.rs")
                .unwrap();
        let open = search_overlay(
            &filter,
            [(PathBuf::from("src/live.rs"), "editor draft".into())].into(),
            journal.draft_reader(epoch).unwrap(),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[Path::new("src/live.rs")], "editor draft");
        assert_eq!(open[Path::new("src/draft.rs")], "journal src/draft.rs");
    }

    #[test]
    fn ssh_search_filters_candidates_in_a_wide_directory() {
        let (_temp, journal, _, epoch) = language_fixture();
        let root = journal.root_path().unwrap();
        for number in 0..2002 {
            std::fs::write(root.join(format!("other-{number}.txt")), "hello").unwrap();
        }
        let reply = execute(
            Files {
                root: journal.root_file().unwrap(),
                path: root.clone(),
                state: journal.state_path().to_owned(),
            },
            Call::Search {
                roots: vec![PathBuf::new()],
                filter: "*.rs".into(),
                query: "fo".into(),
                replacement: None,
                options: Default::default(),
                open: HashMap::new(),
            },
            Some(journal.draft_reader(epoch).unwrap()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(())),
        )
        .unwrap();
        let TaskReply::Search(reply) = reply else {
            panic!("expected a search result");
        };
        assert!(!reply.truncated);
        assert_eq!(reply.hits.len(), 1);
        assert_eq!(reply.hits[0].path, root.join("main.rs"));
    }

    #[test]
    fn ssh_search_prefers_text_overlays_and_omits_unchanged_replacements() {
        let (_temp, journal, _, _) = language_fixture();
        let root = journal.root_path().unwrap();
        std::fs::write(root.join("live.rs"), b"disk\0binary").unwrap();
        std::os::unix::fs::symlink("live.rs", root.join("link.rs")).unwrap();
        std::fs::File::create(root.join("oversize.rs"))
            .unwrap()
            .set_len(host::ENCODED_DOCUMENT_LIMIT + 1)
            .unwrap();
        let open = [
            (PathBuf::from("live.rs"), "fo".into()),
            (PathBuf::from("link.rs"), "fo".into()),
            (PathBuf::from("oversize.rs"), "fo".into()),
        ]
        .into();
        let files = Files {
            root: journal.root_file().unwrap(),
            path: root.clone(),
            state: journal.state_path().to_owned(),
        };
        assert!(matches!(
            host::open_encoded(&files.root, b"link.rs"),
            Err(Error::Permission)
        ));
        assert!(matches!(
            host::open_encoded(&files.root, b"../live.rs"),
            Err(Error::Permission)
        ));
        assert!(matches!(
            host::open_encoded(&files.root, b"oversize.rs"),
            Err(Error::Limit)
        ));
        let roots = [PathBuf::new()];
        let filter =
            hedit_core::search::RemoteFilenameFilter::compile(vec![vec![]], "*.rs").unwrap();
        let cancel = AtomicBool::new(false);
        let results = files
            .search(
                &roots,
                &filter,
                "fo",
                None,
                &Default::default(),
                &open,
                &cancel,
            )
            .unwrap();
        assert_eq!(results.hits.len(), 2);
        assert!(results
            .hits
            .iter()
            .any(|hit| hit.path == root.join("live.rs")));
        assert_eq!(results.skipped, 1);
        assert!(!results.truncated);

        let results = files
            .search(
                &roots,
                &filter,
                "fo",
                Some("fo"),
                &Default::default(),
                &open,
                &cancel,
            )
            .unwrap();
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].path, root.join("main.rs"));
        assert_eq!(results.skipped, 2);
        assert!(results.plans.is_empty());
        assert!(!results.truncated);
    }

    #[test]
    fn ssh_search_retains_unchanged_hits_under_a_tight_preview_budget() {
        use hedit_core::search::{Options, RemoteFilenameFilter};
        let (_temp, journal, _, _) = language_fixture();
        let root = journal.root_path().unwrap();
        let changed_path = root.join("budget-a.rs");
        let unchanged_path = root.join("budget-b.rs");
        let mut changed = b"FO".to_vec();
        changed.resize(5 * 1024 * 1024 / 2, b'\x01');
        let mut unchanged = b"fo".to_vec();
        unchanged.resize(2 * 1024 * 1024, b'x');
        std::fs::write(&changed_path, changed).unwrap();
        std::fs::write(&unchanged_path, &unchanged).unwrap();

        let files = Files {
            root: journal.root_file().unwrap(),
            path: root,
            state: journal.state_path().to_owned(),
        };
        let filter = RemoteFilenameFilter::compile(vec![vec![]], "budget-*.rs").unwrap();
        let results = files
            .search(
                &[PathBuf::new()],
                &filter,
                "fo",
                Some("fo"),
                &Options {
                    case_sensitive: false,
                    ..Default::default()
                },
                &HashMap::new(),
                &AtomicBool::new(false),
            )
            .unwrap();
        assert!(!results.truncated);
        assert_eq!(results.skipped, 0);
        assert_eq!(results.hits.len(), 2);
        assert_eq!(results.hits[1].path, unchanged_path);
        assert_eq!(results.plans.len(), 1);
        assert_eq!(results.plans[0].path, changed_path);
        assert!(results.plans[0].after.starts_with("fo"));

        let first = (&results.hits[..1], &results.files[0], results.plans.first());
        let used = protocol::encoded_size(&first, protocol::MAX_VALUE).unwrap();
        assert!(protocol::MAX_VALUE - 1024 - used < 2 * unchanged.len());
        let response = Response::TaskResult {
            result: Ok(TaskReply::Search(results)),
        };
        assert!(protocol::encoded_size(&response, protocol::MAX_VALUE).is_ok());
    }

    #[test]
    fn search_reply_budget_counts_typed_paths_and_escaped_text() {
        use hedit_core::{search, wire_path};
        let path = wire_path::from_bytes(b"file-\xff".to_vec());
        let mut results = search::Results::default();
        results.hits.push(search::Hit {
            path: path.clone(),
            line: 1,
            column: 1,
            text: "\n\t\r\"".into(),
        });
        results.files.push(search::FileHits {
            path,
            count: 1,
            lines: vec![],
        });
        let file = (&results.hits, &results.files[0], results.plans.first());
        let size = protocol::encode(&file).unwrap().len();
        assert_eq!(protocol::encoded_size(&file, size).unwrap(), size);
        assert!(protocol::encoded_size(&file, size - 1).is_err());
        let response = Response::TaskResult {
            result: Ok(TaskReply::Search(results)),
        };
        assert!(protocol::encode_limit(&response, size + 1024).is_ok());
    }

    #[test]
    fn restore_review_checks_the_current_host_file_and_apply_checks_it_again() {
        use sha2::{Digest, Sha256};
        let (_temp, journal, runtime, _) = language_fixture();
        let files = || Files {
            root: journal.root_file().unwrap(),
            path: journal.root_path().unwrap(),
            state: journal.state_path().to_owned(),
        };
        let path = PathBuf::from("main.rs");
        let written = Sha256::digest(b"fo").into();
        let verify = || {
            execute(
                files(),
                Call::VerifyRestore {
                    path: path.clone(),
                    written,
                },
                None,
                Arc::new(AtomicBool::new(false)),
                runtime.git_lock.clone(),
            )
        };
        assert!(verify().is_ok());

        let source = journal.root_path().unwrap().join(&path);
        std::fs::write(&source, "external").unwrap();
        let record = hedit_core::search::Restore {
            path: path.clone(),
            written,
            before: "original".into(),
        };
        assert_eq!(verify().unwrap_err(), "The file changed after replacement.");
        assert!(execute(
            files(),
            Call::Restore(record.clone()),
            None,
            Arc::new(AtomicBool::new(false)),
            runtime.git_lock.clone()
        )
        .is_err());
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "external");

        std::fs::write(&source, "fo").unwrap();
        assert!(execute(
            files(),
            Call::Restore(record),
            None,
            Arc::new(AtomicBool::new(false)),
            runtime.git_lock.clone()
        )
        .is_ok());
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "original");
    }

    #[test]
    fn workspace_replace_keeps_output_within_the_host_undo_limit() {
        use sha2::{Digest, Sha256};

        let (_temp, journal, _, _) = language_fixture();
        let root = journal.root_file().unwrap();
        let source = journal.root_path().unwrap().join("main.rs");
        let publish = |text: &str, expected: &[u8]| {
            host::publish_replacement(&root, b"main.rs", text, "UTF-8", false, expected)
        };
        let original = Sha256::digest(b"fo");
        let mut replacement = "a".repeat(protocol::MAX_DOCUMENT + 1);
        assert!(publish(&replacement, original.as_slice())
            .unwrap_err()
            .contains("undo limit"));
        assert_eq!(std::fs::read(&source).unwrap(), b"fo");

        replacement.pop();
        let written = publish(&replacement, original.as_slice()).unwrap();
        assert_eq!(
            std::fs::metadata(&source).unwrap().len(),
            protocol::MAX_DOCUMENT as u64
        );
        publish("fo", &written).unwrap();
        assert_eq!(std::fs::read(source).unwrap(), b"fo");
    }

    #[test]
    fn language_workers_require_trust_session_and_epoch_and_are_revoked_on_disconnect() {
        use hedit_core::language_server::Operation;
        let (_temp, mut journal, mut runtime, epoch) = language_fixture();
        let request = |epoch, session: String| Request::Language {
            epoch,
            session,
            stream: 1,
            ticket: 1,
            operation: Operation::List,
        };
        let session = journal.session().to_owned();
        assert!(matches!(
            runtime
                .handle(&mut journal, 1, &request(epoch, session.clone()))
                .unwrap(),
            Err(Error::Permission)
        ));
        runtime
            .handle(&mut journal, 1, &Request::Trust { epoch, allow: true })
            .unwrap()
            .unwrap();
        assert!(matches!(
            runtime
                .handle(&mut journal, 1, &request(epoch + 1, session.clone()))
                .unwrap(),
            Err(Error::Fenced)
        ));
        assert!(matches!(
            runtime
                .handle(&mut journal, 1, &request(epoch, "wrong-session".into()))
                .unwrap(),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            runtime
                .handle(&mut journal, 2, &request(epoch, session.clone()))
                .unwrap(),
            Err(Error::Fenced)
        ));
        runtime
            .handle(&mut journal, 1, &request(epoch, session.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(runtime.languages.len(), 1);
        runtime
            .handle(
                &mut journal,
                1,
                &Request::Trust {
                    epoch,
                    allow: false,
                },
            )
            .unwrap()
            .unwrap();
        assert!(runtime.languages.is_empty());
        runtime
            .handle(&mut journal, 1, &Request::Trust { epoch, allow: true })
            .unwrap()
            .unwrap();
        runtime
            .handle(&mut journal, 1, &request(epoch, session))
            .unwrap()
            .unwrap();
        runtime.disconnected(1);
        assert!(runtime.languages.is_empty());
    }

    #[test]
    fn closing_a_language_stream_leaves_its_replacement_running() {
        use hedit_core::language_server::Operation;
        let (_temp, mut journal, mut runtime, epoch) = language_fixture();
        runtime
            .handle(&mut journal, 1, &Request::Trust { epoch, allow: true })
            .unwrap()
            .unwrap();
        for stream in [1, 2] {
            let request = Request::Language {
                session: journal.session().into(),
                epoch,
                stream,
                ticket: 1,
                operation: Operation::List,
            };
            runtime.handle(&mut journal, 1, &request).unwrap().unwrap();
        }
        let stale_close = Request::LanguageClose {
            epoch: epoch + 1,
            stream: 2,
        };
        assert!(matches!(
            runtime.handle(&mut journal, 1, &stale_close),
            Some(Err(Error::Fenced))
        ));
        let close = Request::LanguageClose { epoch, stream: 1 };
        runtime.handle(&mut journal, 1, &close).unwrap().unwrap();
        assert!(!runtime.languages.contains_key(&(1, 1)));
        assert!(runtime.languages.contains_key(&(1, 2)));
    }
    #[test]
    fn language_document_paths_reject_absolute_parent_and_symlink_escapes() {
        use hedit_core::language_server::{Document, Operation};
        let (temp, mut journal, mut runtime, epoch) = language_fixture();
        runtime
            .handle(&mut journal, 1, &Request::Trust { epoch, allow: true })
            .unwrap()
            .unwrap();
        let outside = temp.path().canonicalize().unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("escaped.rs"), "private").unwrap();
        std::os::unix::fs::symlink(&outside, journal.root_path().unwrap().join("link")).unwrap();
        for (path, root) in [
            ("../outside/escaped.rs", ""),
            ("/etc/passwd", ""),
            ("link/escaped.rs", "link"),
        ] {
            let request = Request::Language {
                session: journal.session().into(),
                epoch,
                stream: 1,
                ticket: 1,
                operation: Operation::Sync {
                    documents: vec![Document {
                        path: path.into(),
                        root: root.into(),
                        language: "rust".into(),
                        revision: 1,
                        text: "fo".into(),
                        dirty: true,
                    }],
                },
            };
            assert!(
                matches!(
                    runtime.handle(&mut journal, 1, &request).unwrap(),
                    Err(Error::Permission)
                ),
                "{path}"
            );
            let rename = Request::Language {
                session: journal.session().into(),
                epoch,
                stream: 1,
                ticket: 2,
                operation: Operation::Rename {
                    path: path.into(),
                    revision: 1,
                    scalar: 0,
                    name: "renamed".into(),
                },
            };
            assert!(
                matches!(
                    runtime.handle(&mut journal, 1, &rename).unwrap(),
                    Err(Error::Permission)
                ),
                "rename {path}"
            );
        }
        assert!(runtime.languages.is_empty());
    }
    #[test]
    fn language_delta_reuses_only_the_named_baseline_and_rechecks_workspace_paths() {
        let (_temp, mut journal, mut runtime, epoch) = language_fixture();
        runtime
            .handle(&mut journal, 1, &Request::Trust { epoch, allow: true })
            .unwrap()
            .unwrap();
        let session = journal.session().to_owned();
        let submit = |journal: &mut Journal, runtime: &mut Runtime, stream, ticket, operation| {
            runtime
                .handle(
                    journal,
                    1,
                    &Request::Language {
                        session: session.clone(),
                        epoch,
                        stream,
                        ticket,
                        operation,
                    },
                )
                .unwrap()
        };
        let first = LanguageDocument {
            path: "main.rs".into(),
            root: "".into(),
            language: "rust".into(),
            revision: 1,
            text: "x".repeat(100_000).into(),
            dirty: true,
        };
        let second = LanguageDocument {
            path: "two.rs".into(),
            text: "old".into(),
            ..first.clone()
        };
        std::fs::write(journal.root_path().unwrap().join(&second.path), "old").unwrap();
        assert!(matches!(
            submit(
                &mut journal,
                &mut runtime,
                1,
                1,
                LanguageOperation::Sync {
                    documents: vec![first.clone(), second.clone()],
                }
            ),
            Ok(Response::Pong {})
        ));

        let edited = LanguageDocument {
            revision: 2,
            text: "new".into(),
            ..second
        };
        let delta = LanguageOperation::SyncDelta {
            base: 1,
            documents: vec![
                SyncDocument::Changed(edited.clone()),
                SyncDocument::Reuse(0),
            ],
        };
        let encoded = protocol::encode(&delta).unwrap();
        assert!(encoded.len() < 1024);
        let delta: LanguageOperation = serde_json::from_slice(&encoded).unwrap();
        assert!(matches!(
            submit(&mut journal, &mut runtime, 2, 2, delta.clone()),
            Ok(Response::Value { value }) if value["languageSyncFull"] == true
        ));
        assert!(matches!(
            submit(&mut journal, &mut runtime, 1, 2, delta.clone()),
            Ok(Response::Pong {})
        ));
        assert_eq!(
            runtime.languages[&(1, 1)].baseline,
            Some((2, vec![edited.clone(), first.clone()]))
        );
        assert!(matches!(
            submit(&mut journal, &mut runtime, 1, 3, delta),
            Ok(Response::Value { value }) if value["languageSyncFull"] == true
        ));
        assert!(matches!(
            submit(
                &mut journal,
                &mut runtime,
                1,
                3,
                LanguageOperation::SyncDelta {
                    base: 2,
                    documents: vec![SyncDocument::Reuse(2)],
                }
            ),
            Err(Error::Conflict)
        ));
        std::fs::remove_file(journal.root_path().unwrap().join(&first.path)).unwrap();
        assert!(submit(
            &mut journal,
            &mut runtime,
            1,
            3,
            LanguageOperation::SyncDelta {
                base: 2,
                documents: vec![SyncDocument::Reuse(1)],
            }
        )
        .is_err());

        // Omitted paths close, and a full retry is accepted on a fresh stream.
        assert!(matches!(
            submit(
                &mut journal,
                &mut runtime,
                1,
                4,
                LanguageOperation::SyncDelta {
                    base: 2,
                    documents: vec![SyncDocument::Reuse(0)],
                }
            ),
            Ok(Response::Pong {})
        ));
        assert_eq!(
            runtime.languages[&(1, 1)].baseline,
            Some((4, vec![edited.clone()]))
        );
        assert!(matches!(
            submit(
                &mut journal,
                &mut runtime,
                2,
                2,
                LanguageOperation::Sync {
                    documents: vec![edited],
                }
            ),
            Ok(Response::Pong {})
        ));
    }

    #[test]
    fn language_operations_and_large_snapshots_use_the_bounded_transfer_protocol() {
        use hedit_core::language_server::{Document, Operation};
        let (_temp, mut journal, mut runtime, epoch) = language_fixture();
        runtime
            .handle(&mut journal, 1, &Request::Trust { epoch, allow: true })
            .unwrap()
            .unwrap();
        let request = Request::Language {
            session: journal.session().into(),
            epoch,
            stream: 1,
            ticket: 42,
            operation: Operation::Sync {
                documents: vec![Document {
                    path: "main.rs".into(),
                    root: "".into(),
                    language: "rust".into(),
                    revision: 1,
                    text: "x".repeat(100_000).into(),
                    dirty: true,
                }],
            },
        };
        assert!(protocol::encode(&request).is_err());
        let data = protocol::encode_limit(&request, protocol::MAX_VALUE).unwrap();
        let id = runtime.id();
        runtime.uploads.insert((1, id), (data.len(), data));
        let request = runtime.uploaded(1, id).unwrap();
        runtime.handle(&mut journal, 1, &request).unwrap().unwrap();
        let started = std::time::Instant::now();
        loop {
            let response = runtime
                .handle(&mut journal, 1, &Request::LanguagePoll { epoch, stream: 1 })
                .unwrap()
                .unwrap();
            if let Response::Value { value } = response {
                if value.as_array().is_some_and(|a| !a.is_empty()) {
                    assert!(value.to_string().contains("42"));
                    break;
                }
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
