//! Memory-only SSH workspace client. Only the host stores document recovery.
use hedit_core::{
    backend::{
        self, Backend, Call, DiskCheck, DocumentChange, PtyEvent, RemoteBuffer, RemoteBuild,
        RemotePty, TaskReply,
    },
    wire_path,
};
use hedit_remote::{
    client::{Client, SshTarget},
    protocol::{Action, DocumentInfo, Request, Response, SourceIdentity, WatchStatus},
};
use serde_json::Value;
pub mod askpass;
pub mod bootstrap;
pub mod diagnostics;
pub mod explorer;
mod session;
use diagnostics::{Event as Diagnostic, Failure as DiagnosticFailure};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
const URI_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

fn escape_remote_path(path: &[u8]) -> String {
    path.split(|&byte| byte == b'/')
        .map(|part| {
            if part == b"~scratch" {
                // Reserve the literal component for host scratchpad identities.
                "%7Escratch".into()
            } else {
                percent_encoding::percent_encode(part, URI_SET).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}
fn remote_uri(prefix: &str, relative: &[u8]) -> PathBuf {
    if relative.first() == Some(&0) {
        return PathBuf::from(format!(
            "{prefix}~scratch/{}",
            String::from_utf8_lossy(&relative[1..])
        ));
    }
    PathBuf::from(format!("{prefix}{}", escape_remote_path(relative)))
}

const CHANGE_POLL_INTERVAL: Duration = Duration::from_millis(750);
const EDIT_AGE_LIMIT: Duration = Duration::from_secs(2);
const MAX_PENDING_EDITS: usize = 64;
const MAX_PENDING_BYTES: usize = 1024 * 1024;
const TASK_CANCELLED_BEFORE_DISPATCH: &str = "Remote operation cancelled before it was sent.";
type Reply = mpsc::SyncSender<Result<Response, String>>;
enum Work {
    Call {
        request: Request,
        epoch: u64,
        execution: Option<ExecutionAuthority>,
        deadline: Instant,
        reply: Reply,
    },
    Task(session::TaskRequest),
    Release {
        epoch: u64,
        request: Request,
    },
    Save(SaveAttempt, mpsc::SyncSender<Result<PathBuf, SaveFailure>>),
    Edit(Request, String),
    Barrier(Vec<(u64, u64)>, mpsc::SyncSender<Result<(), String>>),
    Reconnect(Reply),
    Disconnect(Reply),
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    pub target: SshTarget,
    pub root: String,
    /// Resolve account paths and install the matching user-local helper.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed: bool,
    /// Let OpenSSH request credentials using a local masked prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive_auth: bool,
    #[serde(skip)]
    pub takeover: bool,
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        self.target
            .validate_settings(self.managed)
            .map_err(|e| format!("Invalid SSH settings: {e}"))?;
        if !(self.root.starts_with('/') || self.managed && self.root.is_empty())
            || self.root.contains(['\0', '\r', '\n'])
        {
            return Err("Use an absolute SSH workspace path.".into());
        }
        if self.managed {
            for path in [&self.root, &self.target.state] {
                if !path.is_empty() {
                    bootstrap::absolute(path)?;
                }
            }
        }
        Ok(())
    }

    /// Configure an application-owned SSH command for this connection profile.
    /// The caller is responsible for quoting arguments in the remote command.
    pub fn setup_command(&self, remote_command: &str) -> Result<std::process::Command, String> {
        let mut command = self
            .target
            .command_for_detailed(remote_command, self.interactive_auth)?;
        if self.interactive_auth {
            askpass::configure(&mut command, &self.target.host)?;
        }
        Ok(command)
    }
}
struct State {
    epoch: u64,
    hello_at: Instant,
    session: String,
    connected: bool,
    forwarded_ports: Vec<u16>,
    reconnecting: bool,
    retry: Retry,
    error: Option<String>,
    diagnostics: diagnostics::Log,
    pending: VecDeque<PendingEdit>,
    pending_bytes: usize,
    save_pending: bool,
    recovered_save: Option<RecoveredSave>,
    save_notice: Option<(SaveId, String)>,
    infos: HashMap<String, DocumentInfo>,
    changed: HashMap<u64, bool>,
    source_change_generation: u64,
    watch_enabled: bool,
    watch: Option<WatchStatus>,
    trusted: bool,
    trust_generation: u64,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ExecutionAuthority {
    epoch: u64,
    generation: u64,
}
#[derive(Clone)]
struct PendingEdit {
    request: Request,
    path: String,
    queued_at: Instant,
}
struct SaveAttempt {
    epoch: u64,
    session: String,
    document: u64,
    sequence: u64,
    operation: SaveId,
    from: PathBuf,
    path: Vec<u8>,
    target: Option<Vec<u8>>,
    expected_source: Option<SourceIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveId(String);

impl SaveId {
    pub fn new() -> Result<Self, String> {
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| "Cannot generate save identity.")?;
        Ok(Self(
            nonce.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }
}

#[derive(Debug)]
pub enum SaveFailure {
    Definitive(String),
    Unconfirmed,
}

impl From<String> for SaveFailure {
    fn from(error: String) -> Self {
        Self::Definitive(error)
    }
}

impl std::fmt::Display for SaveFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Definitive(error) => formatter.write_str(error),
            Self::Unconfirmed => {
                formatter.write_str("Save remains unconfirmed. Reconnect to check its outcome.")
            }
        }
    }
}

#[derive(Clone)]
pub struct RecoveredSave {
    pub operation: SaveId,
    pub sequence: u64,
    pub from: PathBuf,
    pub target: PathBuf,
}
impl State {
    fn execution_authority(&self) -> Option<ExecutionAuthority> {
        (self.connected && self.trusted).then_some(ExecutionAuthority {
            epoch: self.epoch,
            generation: self.trust_generation,
        })
    }

    fn set_execution_trust(&mut self, trusted: bool) {
        if self.trusted != trusted {
            self.trust_generation = self.trust_generation.wrapping_add(1);
            self.trusted = trusted;
        }
    }

    fn record_connection_loss(&mut self, error: Option<String>) {
        if self.connected {
            self.diagnostics.record(Diagnostic::TransportLost(
                error
                    .as_deref()
                    .map(DiagnosticFailure::classify)
                    .unwrap_or(DiagnosticFailure::Unknown),
            ));
        }
        self.connected = false;
        self.set_execution_trust(false);
        self.watch = None;
        self.error = error;
    }

    fn oldest_edit_deadline(&self) -> Option<Instant> {
        self.pending
            .front()
            .map(|edit| edit.queued_at + EDIT_AGE_LIMIT)
    }
    fn can_edit_until_deadline(&self) -> bool {
        self.connected
            && self.error.is_none()
            && !self.save_pending
            && self.recovered_save.is_none()
            && self.pending.len() < MAX_PENDING_EDITS
            && self.pending_bytes < MAX_PENDING_BYTES
    }
    fn acknowledge_edit(&mut self, path: &str, info: DocumentInfo) {
        if let Some(edit) = self.pending.pop_front() {
            self.pending_bytes -= edit_cost(&edit.request);
        }
        if let Some(current) = self.infos.get_mut(path) {
            if info.revision >= current.revision {
                *current = info;
            }
        }
    }
}
fn notify(state: &Mutex<State>) {
    // Never invoke a UI callback while holding the transport's state lock.
    let wake = state.lock().unwrap().wake.clone();
    if let Some(wake) = wake {
        wake();
    }
}
#[derive(Clone)]
pub struct Connection {
    pub config: Config,
    prefix: String,
    state: Arc<Mutex<State>>,
    tx: mpsc::SyncSender<Work>,
}
struct SessionProcess {
    connection: Connection,
    epoch: u64,
    id: u64,
    done: bool,
}

impl SessionProcess {
    fn call(&self, request: Request) -> Result<Response, String> {
        self.connection.call_in_epoch(self.epoch, request)
    }

    fn poll(&mut self) -> Result<Response, String> {
        let response = self.call(Request::ProcessPoll { id: self.id })?;
        self.done = matches!(response, Response::Process { done: true, .. });
        Ok(response)
    }
}

impl Drop for SessionProcess {
    fn drop(&mut self) {
        if !self.done {
            // The background stream owns the handle. A full normal-request
            // queue must not discard its stop request.
            let _ = self.connection.tx.send(Work::Release {
                epoch: self.epoch,
                request: Request::ProcessStop { id: self.id },
            });
        }
    }
}
fn edit_identity(request: &Request) -> Option<(u64, u64)> {
    match request {
        Request::Apply {
            document, sequence, ..
        } => Some((*document, *sequence)),
        _ => None,
    }
}
fn durable_info(request: &Request, response: Response) -> Result<DocumentInfo, String> {
    let Request::Apply {
        document,
        sequence,
        base_revision,
        ..
    } = request
    else {
        return Err("Invalid edit request.".into());
    };
    match response {
        Response::Durable {
            info,
            sequence: acknowledged,
        } if info.document == *document
            && acknowledged == *sequence
            && base_revision.checked_add(1) == Some(info.revision) =>
        {
            Ok(info)
        }
        _ => Err("Invalid durability receipt. Pending edits remain in memory.".into()),
    }
}
fn queued_edit_pending(state: &State, request: &Request) -> bool {
    edit_identity(request).is_some_and(|id| {
        state
            .pending
            .iter()
            .any(|pending| edit_identity(&pending.request) == Some(id))
    })
}
fn barrier_result(state: &State, through: &[(u64, u64)]) -> Result<(), String> {
    if state.connected
        && !state
            .pending
            .iter()
            .any(|edit| edit_identity(&edit.request).is_some_and(|id| through.contains(&id)))
    {
        Ok(())
    } else {
        Err(state
            .error
            .clone()
            .unwrap_or_else(|| "Remote edits are awaiting a durable host receipt.".into()))
    }
}
fn rpc(client: &mut Client, request: Request) -> Result<Response, String> {
    rpc_scheduled(client, request, None)
}

fn rpc_scheduled(
    client: &mut Client,
    request: Request,
    schedule: Option<&mut dyn hedit_remote::client::DownloadSchedule>,
) -> Result<Response, String> {
    let task = matches!(&request, Request::ProjectTaskStart { .. });
    client.call_scheduled(request, schedule).map_err(|e| {
        if task && e == hedit_remote::protocol::Error::Conflict {
            return "The SSH project definition changed. Review the current task before running it.".into();
        }
        format!(
            "SSH workspace: {e}. {} Remote recovery remains on the host.",
            client.diagnostics().trim()
        )
    })
}
fn establish(
    config: &Config,
    expected: Option<&str>,
    interactive: bool,
) -> Result<(Client, String, u64, Instant), String> {
    let connection = Client::connect_with_session_using(&config.target, interactive, |command| {
        if interactive {
            askpass::configure(command, &config.target.host)?;
        }
        Ok(())
    });
    let (mut client, session) = connection.map_err(|e| {
        format!("Cannot connect securely: {e}. Check the pinned host key, SSH key, and installed helper.")
    })?;
    let hello_at = Instant::now();
    if expected.is_some_and(|s| s != session) {
        return Err("The host recovery session changed. Pending edits remain in memory; reconnect to the original state directory.".into());
    }
    rpc(
        &mut client,
        Request::Workspace {
            path: config.root.as_bytes().to_vec(),
        },
    )?;
    let start = Instant::now();
    let owner = loop {
        match client.call(Request::Acquire {
            takeover: config.takeover && expected.is_none(),
        }) {
            Ok(value) => break value,
            Err(hedit_remote::protocol::Error::Busy)
                if start.elapsed() < Duration::from_secs(2) =>
            {
                std::thread::sleep(Duration::from_millis(30))
            }
            Err(e) => return Err(format!("Cannot acquire SSH workspace writer: {e}")),
        }
    };
    let Response::Owner { epoch, .. } = owner else {
        return Err("Cannot acquire workspace writer.".into());
    };
    Ok((client, session, epoch, hello_at))
}
/// Only transport failures are retried. Mutations are never blindly reissued.
struct Retry {
    enabled: bool,
    attempts: u8,
    next: Option<Instant>,
}
impl Default for Retry {
    fn default() -> Self {
        Self {
            enabled: true,
            attempts: 0,
            next: None,
        }
    }
}
impl Retry {
    fn schedule(&mut self, now: Instant) -> Option<Instant> {
        if self.enabled && self.attempts < 5 {
            let delay = Duration::from_secs(1 << self.attempts);
            Some(*self.next.get_or_insert(now + delay))
        } else {
            None
        }
    }
    fn due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|next| now >= next) {
            self.next = None;
            self.attempts += 1;
            true
        } else {
            false
        }
    }
}
fn replay_pending(
    shared: &Mutex<State>,
    epoch: u64,
    mut send: impl FnMut(Request) -> Result<Response, String>,
) -> Result<(), String> {
    let pending = shared.lock().unwrap().pending.clone();
    for PendingEdit {
        mut request, path, ..
    } in pending
    {
        if let Request::Apply { epoch: e, .. } = &mut request {
            *e = epoch;
        }
        let response = send(request.clone())?;
        let info = durable_info(&request, response)?;
        shared.lock().unwrap().acknowledge_edit(&path, info);
    }
    Ok(())
}
fn reconnect(
    config: &Config,
    client: &mut Client,
    shared: &Mutex<State>,
    automatic: bool,
    before_ready: impl FnOnce(&mut Client, u64) -> Result<(), String>,
) -> Result<Response, String> {
    let expected = {
        let mut state = shared.lock().unwrap();
        state.connected = false;
        state.reconnecting = true;
        state.set_execution_trust(false);
        let attempt = automatic.then_some(state.retry.attempts);
        state.diagnostics.record(Diagnostic::Reconnecting(attempt));
        state.session.clone()
    };
    notify(shared);
    client.disconnect();
    let result: Result<Response, String> = (|| {
        let (new, _, epoch, hello_at) = establish(
            config,
            Some(&expected),
            !automatic && config.interactive_auth,
        )?;
        *client = new;
        {
            let mut state = shared.lock().unwrap();
            state.epoch = epoch;
            state.hello_at = hello_at;
            state.watch = None;
        }
        replay_pending(shared, epoch, |request| rpc(client, request))?;
        before_ready(client, epoch)?;
        Ok(Response::Pong {})
    })();
    {
        let mut state = shared.lock().unwrap();
        state.reconnecting = false;
        match &result {
            Ok(_) => {
                state.connected = true;
                state.forwarded_ports = client.forwarded_ports();
                state.error = None;
                state.retry = Retry::default();
                state.diagnostics.record(Diagnostic::Reconnected);
            }
            Err(error) => {
                state.error = Some(error.clone());
                state
                    .diagnostics
                    .record(Diagnostic::ReconnectFailed(DiagnosticFailure::classify(
                        error,
                    )));
                // Session mismatch, fencing and reconciliation conflicts need a
                // human decision; only an unusable transport permits retries.
                if !client.is_failed() || error.contains("recovery session changed") {
                    state.retry.enabled = false;
                    state.retry.next = None;
                }
            }
        }
    }
    if result.is_err() {
        client.disconnect();
    }
    notify(shared);
    result
}
fn poll_changes(
    client: &mut Client,
    shared: &Mutex<State>,
    cursor: &mut usize,
    schedule: &mut dyn hedit_remote::client::DownloadSchedule,
) {
    let (epoch, documents, watch) = {
        let state = shared.lock().unwrap();
        let mut ids = state.infos.values().map(|i| i.document).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        let total = ids.len();
        let selected = ids
            .into_iter()
            .cycle()
            .skip(if total == 0 { 0 } else { *cursor % total })
            .take(total.min(8))
            .collect();
        *cursor = cursor.wrapping_add(8);
        (state.epoch, selected, state.watch_enabled)
    };
    let mut changed_state = false;
    match rpc_scheduled(
        client,
        Request::Changes {
            epoch,
            documents,
            watch,
        },
        Some(schedule),
    ) {
        Ok(Response::Changes { documents, watch }) => {
            let mut state = shared.lock().unwrap();
            if !state.connected {
                return;
            }
            for (id, changed) in documents {
                changed_state |= state.changed.insert(id, changed).unwrap_or(false) != changed;
            }
            if changed_state {
                state.source_change_generation = state.source_change_generation.wrapping_add(1);
            }
            let watch = watch.filter(|_| state.watch_enabled);
            changed_state |= state.watch != watch;
            state.watch = watch;
        }
        other => {
            let mut state = shared.lock().unwrap();
            changed_state = true;
            state.record_connection_loss(Some(
                other
                    .err()
                    .unwrap_or_else(|| "Invalid host change response.".into()),
            ));
        }
    }
    if changed_state {
        notify(shared);
    }
}
impl Connection {
    pub fn connect(config: Config) -> Result<Arc<Self>, String> {
        config.validate()?;
        let config = if config.managed {
            bootstrap::prepare(config, &AtomicBool::new(false), |_| {})?
        } else {
            config
        };
        let (client, session, epoch, hello_at) = establish(&config, None, config.interactive_auth)?;
        let mut diagnostics = diagnostics::Log::default();
        diagnostics.record(Diagnostic::Connected);
        let state = Arc::new(Mutex::new(State {
            epoch,
            hello_at,
            session: session.clone(),
            connected: true,
            forwarded_ports: client.forwarded_ports(),
            reconnecting: false,
            retry: Retry::default(),
            error: None,
            diagnostics,
            pending: VecDeque::new(),
            pending_bytes: 0,
            save_pending: false,
            recovered_save: None,
            save_notice: None,
            infos: HashMap::new(),
            changed: HashMap::new(),
            source_change_generation: 0,
            watch_enabled: false,
            watch: None,
            trusted: false,
            trust_generation: 0,
            wake: None,
        }));
        let (tx, rx) = mpsc::sync_channel(128);
        let prefix = format!("hedit-ssh://{session}/");
        let settings = config.clone();
        let shared = state.clone();
        let session_prefix = prefix.clone();
        std::thread::Builder::new()
            .name("hedit-ssh-session".into())
            .spawn(move || session::run(settings, client, shared, session_prefix, rx))
            .map_err(|error| format!("Cannot start the SSH session supervisor: {error}"))?;
        let connection = Arc::new(Self {
            config,
            prefix,
            state,
            tx,
        });
        backend::register(connection.prefix.clone(), connection.clone());
        Ok(connection)
    }
    /// Receipts and connection changes wake the UI; idle change polls do not.
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.state.lock().unwrap().wake = Some(wake);
    }
    pub fn root(&self) -> PathBuf {
        PathBuf::from(&self.prefix)
    }
    pub fn uri(&self, relative: &[u8]) -> PathBuf {
        remote_uri(&self.prefix, relative)
    }
    pub fn relative(&self, path: &Path) -> Result<Vec<u8>, String> {
        backend::remote_relative_bytes(&self.prefix, path)
    }
    pub fn host_path_bytes(&self, path: &Path) -> Result<Vec<u8>, String> {
        let relative = self.relative(path)?;
        if relative.contains(&0) {
            return Err("Save the SSH buffer before using its host path.".into());
        }
        let root = self.config.root.trim_end_matches('/').as_bytes();
        if relative.is_empty() && !root.is_empty() {
            return Ok(root.to_vec());
        }
        Ok([root, b"/", relative.as_slice()].concat())
    }

    pub fn path(&self, text: &str) -> Result<PathBuf, String> {
        if text.starts_with("hedit-ssh:") {
            let path = PathBuf::from(text);
            self.relative(&path)?;
            return Ok(path);
        }
        if text.starts_with('/') {
            self.file_uri(&self.host_relative(text.as_bytes())?)
        } else {
            self.file_uri(text.as_bytes())
        }
    }
    fn host_relative(&self, absolute: &[u8]) -> Result<Vec<u8>, String> {
        fn parts(path: &[u8]) -> impl Iterator<Item = &[u8]> {
            path.split(|&byte| byte == b'/')
                .filter(|part| !part.is_empty() && *part != b".")
        }
        // The helper uses Unix paths even when the editor runs on Windows.
        let mut names = parts(absolute);
        if !absolute.starts_with(b"/")
            || !parts(self.config.root.as_bytes()).all(|part| names.next() == Some(part))
        {
            return Err("The path is outside this SSH workspace.".into());
        }
        Ok(names.collect::<Vec<_>>().join(&b'/'))
    }
    fn file_uri(&self, relative: &[u8]) -> Result<PathBuf, String> {
        if relative.contains(&0) {
            return Err("Invalid remote file path.".into());
        }
        let path = self.uri(relative);
        self.relative(&path)?;
        Ok(path)
    }
    fn call(&self, request: Request) -> Result<Response, String> {
        let epoch = self.state.lock().unwrap().epoch;
        self.call_in_epoch(epoch, request)
    }

    fn call_in_epoch(&self, epoch: u64, request: Request) -> Result<Response, String> {
        self.call_with_authority(epoch, request, None)
    }

    fn call_with_authority(
        &self,
        epoch: u64,
        request: Request,
        execution: Option<ExecutionAuthority>,
    ) -> Result<Response, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + Duration::from_secs(30);
        let starts_process = request.starts_process();
        self.tx
            .try_send(Work::Call {
                request,
                epoch,
                execution,
                deadline,
                reply: tx,
            })
            .map_err(|_| "Remote request queue is full.")?;
        // A background process starter must receive either its process ID
        // or the supervisor's rejection before it can give up ownership.
        if starts_process {
            return rx
                .recv()
                .map_err(|_| "The SSH session ended before starting the process.")?;
        }
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| "Remote request timed out; its outcome may be uncertain.")?
    }

    fn workspace_task(&self, call: Call, cancel: &AtomicBool) -> Result<TaskReply, String> {
        self.wait_for_flush(Some(cancel))?;
        if cancel.load(Ordering::Acquire) {
            return Err(TASK_CANCELLED_BEFORE_DISPATCH.into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (reply, result) = mpsc::sync_channel(1);
        let state = self.state.lock().unwrap();
        let task = session::TaskRequest {
            session: state.session.clone(),
            epoch: state.epoch,
            call,
            stop: stop.clone(),
            reply,
        };
        drop(state);
        self.tx
            .try_send(Work::Task(task))
            .map_err(|_| "Remote request queue is full.")?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                stop.store(true, Ordering::Release);
                return Err("Remote operation cancelled; refresh to inspect its outcome.".into());
            }
            match result.recv_timeout(Duration::from_millis(20)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("The SSH session ended before the operation returned.".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    }
    /// Confirm edits submitted before this call. New edits can remain queued
    /// behind the barrier without turning a successful earlier flush into an error.
    pub fn flush(&self) -> Result<(), String> {
        self.wait_for_flush(None)
    }

    fn wait_for_flush(&self, cancel: Option<&AtomicBool>) -> Result<(), String> {
        let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Acquire));
        if cancelled() {
            return Err(TASK_CANCELLED_BEFORE_DISPATCH.into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        {
            // action() queues its work while holding this same lock, making
            // the captured frontier and the barrier's queue position atomic.
            let state = self.state.lock().unwrap();
            let through = state
                .pending
                .iter()
                .filter_map(|edit| edit_identity(&edit.request))
                .collect();
            self.tx
                .try_send(Work::Barrier(through, tx))
                .map_err(|_| "Remote request queue is full.")?;
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if cancelled() {
                return Err(TASK_CANCELLED_BEFORE_DISPATCH.into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = if cancel.is_some() {
                remaining.min(Duration::from_millis(20))
            } else {
                remaining
            };
            match rx.recv_timeout(wait) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
                Err(_) => return Err("Host durability confirmation timed out.".into()),
            }
        }
    }
    /// Stop the transport without discarding documents or pending receipts.
    pub fn disconnect(&self) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Work::Disconnect(tx))
            .map_err(|_| "Remote request queue is full.")?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Disconnect timed out.")??;
        Ok(())
    }
    pub fn reconnect(&self) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Work::Reconnect(tx))
            .map_err(|_| "Remote request queue is full.")?;
        let timeout = Duration::from_secs(60)
            + if self.config.interactive_auth {
                askpass::AUTH_TIMEOUT
            } else {
                Duration::ZERO
            };
        rx.recv_timeout(timeout)
            .map_err(|_| "Reconnect timed out.")??;
        Ok(())
    }
    pub fn trust(&self, allow: bool) -> Result<(), String> {
        self.flush()?;
        let epoch = self.state.lock().unwrap().epoch;
        if !matches!(
            self.call(Request::Trust { epoch, allow })?,
            Response::Pong {}
        ) {
            return Err("Invalid SSH execution trust reply.".into());
        }
        Ok(())
    }
    pub fn writable(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.can_edit_until_deadline()
            && s.oldest_edit_deadline()
                .is_none_or(|deadline| deadline > Instant::now())
    }
    /// Repaint once when a still-editable workspace would pause for durability.
    /// Acknowledgements and connection transitions wake the UI independently.
    pub fn backpressure_repaint_after(&self) -> Option<Duration> {
        let s = self.state.lock().unwrap();
        if !s.can_edit_until_deadline() {
            return None;
        }
        let delay = s
            .oldest_edit_deadline()?
            .checked_duration_since(Instant::now())?;
        (!delay.is_zero()).then_some(delay)
    }
    pub fn forwarded_ports(&self) -> Vec<u16> {
        let state = self.state.lock().unwrap();
        if state.connected {
            state.forwarded_ports.clone()
        } else {
            Vec::new()
        }
    }

    pub fn status(&self) -> (bool, bool, usize, String) {
        let s = self.state.lock().unwrap();
        (
            s.connected,
            s.trusted,
            s.pending.len(),
            if s.reconnecting {
                "Reconnecting to SSH host; reconciling pending edits…".into()
            } else if !s.connected && s.retry.next.is_some() {
                format!(
                    "Connection lost. Reconnecting (attempt {} of 5). {}",
                    s.retry.attempts + 1,
                    s.error.as_deref().unwrap_or("")
                )
            } else if !s.connected && s.retry.attempts >= 5 {
                format!(
                    "Automatic reconnect stopped after five attempts. Reconnect to retry. {}",
                    s.error.as_deref().unwrap_or("")
                )
            } else {
                s.error.clone().unwrap_or_else(|| {
                    if s.save_pending {
                        "Waiting for SSH Save confirmation".into()
                    } else if s.pending.is_empty() {
                        "Durable on SSH host".into()
                    } else {
                        "Waiting for host durability".into()
                    }
                })
            },
        )
    }
    pub fn take_diagnostics(&self) -> Vec<Diagnostic> {
        self.state.lock().unwrap().diagnostics.drain()
    }

    pub fn watch_workspace(&self, enabled: bool) -> Option<(u64, WatchStatus)> {
        let mut state = self.state.lock().unwrap();
        state.watch_enabled = enabled;
        if !enabled {
            state.watch = None;
        }
        state.watch.map(|watch| (state.epoch, watch))
    }

    pub fn source_change_generation(&self) -> u64 {
        self.state.lock().unwrap().source_change_generation
    }

    /// Monotonic time at which the authenticated helper's Hello completed.
    pub fn hello_at(&self) -> Instant {
        self.state.lock().unwrap().hello_at
    }
    pub fn recovered_save(&self) -> Option<RecoveredSave> {
        self.state.lock().unwrap().recovered_save.clone()
    }

    pub fn acknowledge_recovered_save(&self) {
        self.state.lock().unwrap().recovered_save = None;
    }
    pub fn take_save_notice(&self) -> Option<(SaveId, String)> {
        self.state.lock().unwrap().save_notice.take()
    }
    pub fn save_with_id(
        &self,
        path: &Path,
        target: Option<&Path>,
        expected_revision: u64,
        expected_digest: Option<[u8; 32]>,
        operation: SaveId,
    ) -> Result<PathBuf, SaveFailure> {
        self.flush()?;
        let target = target.map(|p| self.relative(p)).transpose()?;
        let (reply, result) = mpsc::sync_channel(1);
        {
            let mut s = self.state.lock().unwrap();
            if !s.connected || s.save_pending || s.recovered_save.is_some() {
                return Err(
                    "The SSH session has an unresolved operation. Reconnect before saving."
                        .to_owned()
                        .into(),
                );
            }
            let info = s
                .infos
                .get(path.to_string_lossy().as_ref())
                .filter(|info| info.revision == expected_revision)
                .ok_or_else(|| "This remote view is stale. Reopen it before saving.".to_owned())?;
            let attempt = SaveAttempt {
                session: s.session.clone(),
                epoch: s.epoch,
                document: info.document,
                sequence: info.revision,
                operation,
                from: path.to_owned(),
                path: target.clone().unwrap_or_else(|| info.path.clone()),
                target,
                expected_source: expected_digest.map(|digest| SourceIdentity {
                    path: info.path.clone(),
                    digest,
                }),
            };
            self.tx
                .try_send(Work::Save(attempt, reply))
                .map_err(|_| "Remote request queue is full.".to_owned())?;
            s.save_pending = true;
        }
        result
            .recv()
            .map_err(|_| "The SSH session ended before confirming Save.".to_owned())?
    }
    pub fn metadata(&self, value: Option<Value>) -> Result<Value, String> {
        self.flush()?;
        let epoch = self.state.lock().unwrap().epoch;
        let Response::Value { value } = self.call(Request::Metadata { epoch, value })? else {
            return Err("Invalid host view metadata.".into());
        };
        Ok(value)
    }
    pub fn list(&self) -> Result<Vec<DocumentInfo>, String> {
        self.flush()?;
        let Response::Documents { items } = self.call(Request::List {})? else {
            return Err("Invalid recovery list.".into());
        };
        Ok(items)
    }
    pub fn manifest(&self) -> Result<(Vec<DocumentInfo>, Value), String> {
        self.flush()?;
        let epoch = self.state.lock().unwrap().epoch;
        let Response::Manifest { items, view } = self.call(Request::Manifest { epoch })? else {
            return Err("Invalid SSH workspace manifest.".into());
        };
        Ok((items, view))
    }
    fn read(&self, info: DocumentInfo) -> Result<RemoteBuffer, String> {
        let Response::Buffer {
            info: current,
            text,
        } = self.call(Request::Content {
            document: info.document,
        })?
        else {
            return Err("Invalid remote document content.".into());
        };
        if current.document != info.document
            || current.path != info.path
            || current.revision != info.revision
            || current.encoding != info.encoding
            || current.bom != info.bom
            || current.dirty != info.dirty
            || current.saved_revision != info.saved_revision
            || current.bytes != info.bytes
            || text.len() as u64 != info.bytes
            || text.len() > hedit_remote::protocol::MAX_DOCUMENT
        {
            return Err("Remote document changed during read.".into());
        }
        Ok(RemoteBuffer {
            revision: info.revision,
            text,
            dirty: info.dirty,
            encoding: info.encoding,
            bom: info.bom,
        })
    }
    fn history_info(
        &self,
        path: &Path,
        redo: bool,
        expected_revision: u64,
    ) -> Result<DocumentInfo, String> {
        self.flush()?;
        let info = self.info(path)?;
        if info.revision != expected_revision {
            return Err("This remote view is stale. Its text is preserved; reopen it before changing host state.".into());
        }
        let s = self.state.lock().unwrap();
        let request = Request::Apply {
            session: s.session.clone(),
            epoch: s.epoch,
            document: info.document,
            sequence: info.revision + 1,
            base_revision: info.revision,
            action: if redo {
                Action::Redo {}
            } else {
                Action::Undo {}
            },
        };
        drop(s);
        let Response::Durable { info, .. } = self.call(request)? else {
            return Err("Invalid history receipt.".into());
        };
        self.state
            .lock()
            .unwrap()
            .infos
            .insert(path.to_string_lossy().into_owned(), info.clone());
        Ok(info)
    }

    fn reload_info(
        &self,
        path: &Path,
        discard: bool,
        expected: Option<DiskCheck<'_>>,
        expected_revision: u64,
    ) -> Result<DocumentInfo, String> {
        self.flush()?;
        let info = self.info(path)?;
        if info.revision != expected_revision {
            return Err("This remote view is stale. Its text is preserved; reopen it before changing host state.".into());
        }
        let s = self.state.lock().unwrap();
        let (expected, expected_source) = match expected {
            Some(DiskCheck::Text(text)) => (Some(text.to_owned()), None),
            Some(DiskCheck::Digest(digest)) => (
                None,
                Some(SourceIdentity {
                    path: info.path,
                    digest,
                }),
            ),
            None => (None, None),
        };
        let request = Request::Reload {
            session: s.session.clone(),
            epoch: s.epoch,
            document: info.document,
            discard,
            expected_revision,
            expected,
            expected_source,
        };
        drop(s);
        let Response::Document { info } = self.call(request)? else {
            return Err("Invalid reload reply.".into());
        };
        self.state
            .lock()
            .unwrap()
            .infos
            .insert(path.to_string_lossy().into_owned(), info.clone());
        Ok(info)
    }

    fn buffer_manifest(info: DocumentInfo) -> backend::RemoteManifest {
        backend::RemoteManifest {
            bytes: info.bytes,
            revision: info.revision,
            dirty: info.dirty,
            encoding: info.encoding,
            bom: info.bom,
        }
    }

    fn register_info(&self, info: &DocumentInfo) -> PathBuf {
        let path = self.uri(&info.path);
        let mut state = self.state.lock().unwrap();
        let entry = state
            .infos
            .entry(path.to_string_lossy().into_owned())
            .or_insert_with(|| info.clone());
        // Host document IDs are never reused within a recovery session. A path
        // reused after a move must prefer the new identity, even at revision 0.
        // Equal revisions keep metadata already refreshed by a concurrent save.
        if (info.document, info.revision) > (entry.document, entry.revision) {
            *entry = info.clone();
        }
        path
    }

    pub fn shelved(
        &self,
        id: u64,
        info: DocumentInfo,
    ) -> Result<crate::document::Document, String> {
        let path = self.register_info(&info);
        crate::document::Document::remote_manifest(
            id,
            path,
            info.bytes,
            info.revision,
            info.dirty,
            info.encoding,
            info.bom,
        )
    }

    fn hydrate(&self, id: u64, info: DocumentInfo) -> Result<crate::document::Document, String> {
        let buffer = self.read(info.clone())?;
        let path = self.register_info(&info);
        crate::document::Document::remote_memory(
            id,
            path,
            buffer.text,
            info.revision,
            buffer.dirty,
            buffer.encoding,
            buffer.bom,
        )
    }
    pub fn recover(
        &self,
        id: u64,
        info: DocumentInfo,
    ) -> Result<crate::document::Document, String> {
        if info.bytes > 1024 * 1024 && info.is_notebook() {
            self.shelved(id, info)
        } else {
            self.hydrate(id, info)
        }
    }
    pub fn open(&self, id: u64, path: &Path) -> Result<crate::document::Document, String> {
        self.hydrate(id, self.open_info(path)?)
    }
    pub fn open_notebook(&self, id: u64, path: &Path) -> Result<crate::document::Document, String> {
        self.recover(id, self.open_info(path)?)
    }
    fn open_info(&self, path: &Path) -> Result<DocumentInfo, String> {
        self.flush()?;
        let epoch = self.state.lock().unwrap().epoch;
        let Response::Document { info } = self.call(Request::Open {
            epoch,
            path: self.relative(path)?,
        })?
        else {
            return Err("Invalid opened document.".into());
        };
        Ok(info)
    }
    pub fn scratch(&self, id: u64) -> Result<crate::document::Document, String> {
        self.flush()?;
        let epoch = self.state.lock().unwrap().epoch;
        let Response::Document { info } = self.call(Request::Scratch { epoch })? else {
            return Err("Cannot create host scratchpad.".into());
        };
        self.hydrate(id, info)
    }
    pub fn identity(&self, path: &Path) -> Result<u64, String> {
        Ok(self.info(path)?.document)
    }
    fn info(&self, path: &Path) -> Result<DocumentInfo, String> {
        self.state
            .lock()
            .unwrap()
            .infos
            .get(&path.to_string_lossy().into_owned())
            .cloned()
            .ok_or_else(|| "Remote buffer is no longer registered.".into())
    }
    fn action(&self, path: &Path, action: Action, expected_revision: u64) -> Result<(), String> {
        let key = path.to_string_lossy().into_owned();
        let mut s = self.state.lock().unwrap();
        if !s.connected || s.error.is_some() || s.save_pending || s.recovered_save.is_some() {
            return Err("Remote connection paused. Reconnect to keep editing; pending text remains in memory.".into());
        }
        let cost = match &action {
            Action::Edit { text, .. } | Action::EditBytes { text, .. } => text.len() + 128,
            _ => 128,
        };
        if s.pending.len() >= MAX_PENDING_EDITS
            || s.pending_bytes + cost > MAX_PENDING_BYTES
            || s.oldest_edit_deadline()
                .is_some_and(|deadline| deadline <= Instant::now())
        {
            return Err(
                "Host durability is behind. Wait for receipts before editing further.".into(),
            );
        }
        let info = s.infos.get(&key).ok_or("Missing remote buffer.")?;
        if info.revision != expected_revision {
            return Err("This remote buffer is stale. Reopen it before editing; its text has been preserved.".into());
        }
        let sequence = info.revision + 1;
        let request = Request::Apply {
            session: s.session.clone(),
            epoch: s.epoch,
            document: info.document,
            sequence,
            base_revision: info.revision,
            action,
        };
        self.tx
            .try_send(Work::Edit(request.clone(), key.clone()))
            .map_err(|_| "Remote edit queue is full.")?;
        s.pending.push_back(PendingEdit {
            request,
            path: key.clone(),
            queued_at: Instant::now(),
        });
        s.pending_bytes += cost;
        s.infos.get_mut(&key).unwrap().revision = sequence;
        drop(s);
        Ok(())
    }
    fn map_host_path(&self, path: &Path) -> Result<PathBuf, String> {
        self.file_uri(&self.host_relative(&wire_path::bytes(path))?)
    }
    pub fn execution_authority(&self) -> Result<ExecutionAuthority, String> {
        self.state
            .lock()
            .unwrap()
            .execution_authority()
            .ok_or_else(|| {
                "Trust the connected SSH workspace before running Git, builds, or a shell.".into()
            })
    }

    fn process_request(
        &self,
        authority: ExecutionAuthority,
        dir: &Path,
        start: impl FnOnce(String, u64, Vec<u8>) -> Request,
    ) -> Result<Request, String> {
        let directory = self.relative(dir)?;
        let state = self.state.lock().unwrap();
        if state.execution_authority() != Some(authority) {
            return Err("SSH execution trust changed. Start the command again.".into());
        }
        Ok(start(state.session.clone(), state.epoch, directory))
    }

    fn shell_process_request(
        &self,
        authority: ExecutionAuthority,
        dir: &Path,
        command: Option<String>,
        file: Option<Vec<u8>>,
    ) -> Result<Request, String> {
        self.process_request(authority, dir, |session, epoch, directory| {
            Request::ProcessStart {
                session,
                epoch,
                directory,
                command,
                file,
                cols: 80,
                rows: 24,
            }
        })
    }

    fn open_session_process(
        &self,
        authority: ExecutionAuthority,
        request: Request,
    ) -> Result<SessionProcess, String> {
        self.flush()?;
        if self.execution_authority().ok() != Some(authority) {
            return Err("SSH execution trust changed. Start the command again.".into());
        }
        let epoch = authority.epoch;
        let Response::Started { id } = self.call_with_authority(epoch, request, Some(authority))?
        else {
            return Err("Cannot start remote process.".into());
        };
        Ok(SessionProcess {
            connection: self.clone(),
            epoch,
            id,
            done: false,
        })
    }

    pub fn run_project_task(
        &self,
        project: &Path,
        name: String,
        digest: [u8; 32],
        active_file: Option<&Path>,
        wake: Box<dyn Fn() + Send>,
    ) -> Result<RemoteBuild, String> {
        let project = self.relative(project)?;
        let file = active_file
            .map(|file| self.relative(file))
            .transpose()?
            .filter(|file| file.first() != Some(&0));
        let state = self.state.lock().unwrap();
        let authority = state
            .execution_authority()
            .ok_or("Trust the connected SSH workspace before running a project task.")?;
        let request = Request::ProjectTaskStart {
            session: state.session.clone(),
            epoch: authority.epoch,
            project,
            name,
            digest,
            file,
        };
        drop(state);
        Ok(self.start_build_stream(authority, request, wake))
    }

    pub fn run_build(
        &self,
        authority: ExecutionAuthority,
        dir: &Path,
        command: &str,
        variables: Option<&hedit_core::build::Variables>,
        wake: Box<dyn Fn() + Send>,
    ) -> Result<RemoteBuild, String> {
        let file = variables.map(|v| self.relative(&v.file)).transpose()?;
        let request = self.shell_process_request(authority, dir, Some(command.to_owned()), file)?;
        Ok(self.start_build_stream(authority, request, wake))
    }

    pub fn run_builtin_build(
        &self,
        authority: ExecutionAuthority,
        dir: &Path,
        build: hedit_core::build::BuiltinBuild,
        file: &Path,
        wake: Box<dyn Fn() + Send>,
    ) -> Result<RemoteBuild, String> {
        let file = self.relative(file)?;
        if file.is_empty() || file.contains(&0) {
            return Err("Save the SSH file before building it.".into());
        }
        let request = self.process_request(authority, dir, |session, epoch, directory| {
            Request::BuiltinBuildStart {
                session,
                epoch,
                directory,
                build,
                file,
            }
        })?;
        Ok(self.start_build_stream(authority, request, wake))
    }

    fn start_build_stream(
        &self,
        authority: ExecutionAuthority,
        request: Request,
        wake: Box<dyn Fn() + Send>,
    ) -> RemoteBuild {
        let connection = self.clone();
        stream_build(
            move || connection.open_session_process(authority, request),
            wake,
        )
    }
}
fn edit_cost(request: &Request) -> usize {
    match request {
        Request::Apply {
            action: Action::Edit { text, .. } | Action::EditBytes { text, .. },
            ..
        } => text.len() + 128,
        _ => 128,
    }
}
fn stream_build(
    start_process: impl FnOnce() -> Result<SessionProcess, String> + Send + 'static,
    wake: Box<dyn Fn() + Send>,
) -> RemoteBuild {
    use hedit_core::build::{Event, OutputDecoder};

    let (tx, events) = mpsc::sync_channel(32);
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    std::thread::spawn(move || {
        if stop.load(Ordering::Relaxed) {
            let _ = tx.send(Event::Finished(None, Duration::ZERO));
            wake();
            return;
        }
        let start = Instant::now();
        let mut process = match start_process() {
            Ok(value) => value,
            Err(e) => {
                let _ = tx.send(Event::Output(e));
                let _ = tx.send(Event::Finished(None, start.elapsed()));
                wake();
                return;
            }
        };
        let mut decoder = OutputDecoder::default();
        let (exit, interruption) = loop {
            if stop.load(Ordering::Relaxed) {
                break (None, None);
            }
            match process.poll() {
                Ok(Response::Process { bytes, done, exit }) => {
                    let text = decoder.push(&bytes);
                    if !text.is_empty() {
                        if tx.send(Event::Output(text)).is_err() {
                            return;
                        }
                        wake();
                    }
                    if done {
                        break (exit, None);
                    }
                }
                other => {
                    break (
                        None,
                        Some(format!("Remote stream interrupted: {:?}", other.err())),
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        drop(process);
        let tail = decoder.finish();
        for text in [Some(tail), interruption]
            .into_iter()
            .flatten()
            .filter(|text| !text.is_empty())
        {
            if tx.send(Event::Output(text)).is_err() {
                return;
            }
            wake();
        }
        let _ = tx.send(Event::Finished(exit, start.elapsed()));
        wake();
    });
    RemoteBuild {
        events,
        cancel: Arc::new(move || cancelled.store(true, Ordering::Relaxed)),
    }
}

impl Backend for Connection {
    fn request(&self, mut call: Call, cancel: &AtomicBool) -> Result<TaskReply, String> {
        if call.needs_execution() && !self.state.lock().unwrap().trusted {
            return Err("Trust this SSH workspace before running Git, builds, or a shell.".into());
        }
        if let Call::File {
            path,
            query:
                backend::FsQuery::NotebookProjection { document, revision }
                | backend::FsQuery::NotebookRange {
                    document, revision, ..
                },
        } = &mut call
        {
            let info = self.info(path)?;
            if info.revision != *revision {
                return Err("The SSH notebook changed before reading its cells.".into());
            }
            *document = info.document;
        }
        call.map_paths(|path| self.relative(path).map(wire_path::from_bytes))?;
        let mut reply = self.workspace_task(call, cancel)?;
        reply.map_workspace_paths(|path| self.map_host_path(path))?;
        Ok(reply)
    }

    fn document(&self, path: &Path, change: DocumentChange) -> Result<(), String> {
        let (action, expected) = match change {
            DocumentChange::Edit {
                expected_revision,
                start,
                end,
                text,
            } => (Action::EditBytes { start, end, text }, expected_revision),
            DocumentChange::Format {
                expected_revision,
                encoding,
                bom,
            } => (Action::Format { encoding, bom }, expected_revision),
        };
        self.action(path, action, expected)
    }
    fn load(&self, path: &Path, expected_revision: u64) -> Result<RemoteBuffer, String> {
        self.flush()?;
        let info = self.info(path)?;
        if info.revision != expected_revision {
            return Err("The SSH document changed before its contents were loaded.".into());
        }
        self.read(info)
    }
    fn save(
        &self,
        path: &Path,
        target: Option<&Path>,
        expected_revision: u64,
        expected_digest: Option<[u8; 32]>,
    ) -> Result<PathBuf, String> {
        self.save_with_id(
            path,
            target,
            expected_revision,
            expected_digest,
            SaveId::new()?,
        )
        .map_err(|error| error.to_string())
    }
    fn history(
        &self,
        path: &Path,
        redo: bool,
        expected_revision: u64,
    ) -> Result<RemoteBuffer, String> {
        self.read(self.history_info(path, redo, expected_revision)?)
    }
    fn history_manifest(
        &self,
        path: &Path,
        redo: bool,
        expected_revision: u64,
    ) -> Result<backend::RemoteManifest, String> {
        self.history_info(path, redo, expected_revision)
            .map(Self::buffer_manifest)
    }

    fn reload(
        &self,
        path: &Path,
        discard: bool,
        expected: Option<DiskCheck<'_>>,
        expected_revision: u64,
    ) -> Result<RemoteBuffer, String> {
        self.read(self.reload_info(path, discard, expected, expected_revision)?)
    }
    fn reload_manifest(
        &self,
        path: &Path,
        discard: bool,
        expected: Option<DiskCheck<'_>>,
        expected_revision: u64,
    ) -> Result<backend::RemoteManifest, String> {
        self.reload_info(path, discard, expected, expected_revision)
            .map(Self::buffer_manifest)
    }
    fn retarget(&self, from: &Path, to: &Path) -> Result<(), String> {
        self.relative(to)?;
        let mut s = self.state.lock().unwrap();
        let mut info = s
            .infos
            .remove(&from.to_string_lossy().into_owned())
            .ok_or("Remote buffer missing.")?;
        info.path = self.relative(to)?;
        s.infos.insert(to.to_string_lossy().into_owned(), info);
        Ok(())
    }
    fn changed(&self, path: &Path) -> (bool, String) {
        let s = self.state.lock().unwrap();
        let changed = s
            .infos
            .get(&path.to_string_lossy().into_owned())
            .and_then(|info| s.changed.get(&info.document))
            .copied()
            .unwrap_or(false);
        (
            changed,
            if changed {
                "The file changed on the SSH host. Saving will preserve unseen external changes."
                    .into()
            } else {
                String::new()
            },
        )
    }
    fn build(
        &self,
        dir: &Path,
        command: &str,
        variables: Option<&hedit_core::build::Variables>,
        wake: Box<dyn Fn() + Send>,
    ) -> Result<RemoteBuild, String> {
        self.run_build(self.execution_authority()?, dir, command, variables, wake)
    }
    fn terminal(&self, dir: &Path) -> Result<RemotePty, String> {
        let authority = self.execution_authority()?;
        let request = self.shell_process_request(authority, dir, None, None)?;
        let connection = self.clone();
        let (input, rx) = mpsc::sync_channel::<Vec<u8>>(32);
        let (tx, output) = mpsc::sync_channel(32);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let dimensions = Arc::new(Mutex::new(None));
        let sizes = dimensions.clone();
        std::thread::spawn(move || {
            let mut process = match connection.open_session_process(authority, request) {
                Ok(value) => value,
                Err(e) => {
                    let _ = tx.send(PtyEvent::Error(e));
                    return;
                }
            };
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let result = (|| {
                    let resize = sizes.lock().unwrap().take();
                    if let Some((cols, rows)) = resize {
                        process.call(Request::ProcessResize {
                            id: process.id,
                            cols,
                            rows,
                        })?;
                    }
                    for _ in 0..8 {
                        match rx.try_recv() {
                            Ok(bytes) => {
                                for chunk in bytes.chunks(8192) {
                                    process.call(Request::ProcessInput {
                                        id: process.id,
                                        bytes: chunk.to_vec(),
                                    })?;
                                }
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {
                                return Ok(true);
                            }
                            Err(_) => break,
                        }
                    }
                    let Response::Process { bytes, done, .. } = process.poll()? else {
                        return Err("Invalid terminal stream.".into());
                    };
                    if !bytes.is_empty() {
                        tx.send(PtyEvent::Bytes(bytes))
                            .map_err(|_| "Terminal closed.")?;
                    }
                    if done {
                        let _ = tx.send(PtyEvent::Exit);
                    }
                    Ok(done)
                })();
                match result {
                    Ok(true) => break,
                    Ok(false) => (),
                    Err(e) => {
                        let _ = tx.send(PtyEvent::Error(e));
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        });
        Ok(RemotePty {
            input,
            output,
            resize: Arc::new(move |cols, rows, _, _| {
                *dimensions.lock().unwrap() = Some((cols.clamp(1, 512), rows.clamp(1, 256)));
                Ok(())
            }),
            stop: Arc::new(move || cancelled.store(true, Ordering::Relaxed)),
        })
    }
}

pub fn join(root: &Path, path: &Path) -> PathBuf {
    if !backend::is_remote(root) {
        return root.join(path);
    }
    root.join(escape_remote_path(&wire_path::bytes(path)))
}

/// Resolve a repository-relative path using the same codec as SSH file opening.
pub fn relative_path(root: &Path, path: &Path) -> Option<PathBuf> {
    if !backend::is_remote(root) {
        return path.strip_prefix(root).ok().map(Path::to_path_buf);
    }
    let root = root.to_str()?.replace('\\', "/");
    let bytes = backend::remote_relative_bytes(&root, path).ok()?;
    if bytes.starts_with(&[0]) {
        // Scratchpads have no path in a Git repository.
        return None;
    }
    Some(wire_path::from_bytes(bytes))
}

struct LanguageStream {
    connection: Arc<Connection>,
    epoch: u64,
    id: u64,
}

impl LanguageStream {
    fn call(&self, request: Request) -> Result<Response, String> {
        self.connection.call_in_epoch(self.epoch, request)
    }
}

impl Drop for LanguageStream {
    fn drop(&mut self) {
        let _ = self.connection.tx.send(Work::Release {
            epoch: self.epoch,
            request: Request::LanguageClose {
                epoch: self.epoch,
                stream: self.id,
            },
        });
    }
}

impl Connection {
    pub fn language_servers(
        self: &Arc<Self>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> hedit_core::language_server::Service {
        use hedit_core::language_server::{Document, Event, Operation, SyncDocument};
        static NEXT_STREAM: AtomicU64 = AtomicU64::new(1);
        let (epoch, session) = {
            let state = self.state.lock().unwrap();
            (state.epoch, state.session.clone())
        };
        let id = NEXT_STREAM.fetch_add(1, Ordering::Relaxed);
        let stream = LanguageStream {
            connection: self.clone(),
            epoch,
            id,
        };
        let mut started = false;
        let mut reuse = false;
        let mut baseline: Option<(u64, Vec<Document>)> = None;
        hedit_core::language_server::Service::bridge(
            move |operation: Option<(u64, Operation)>| {
                let connection = &stream.connection;
                if !connection.state.lock().unwrap().trusted {
                    return Err(
                        "Trust this SSH workspace before managing or running language servers."
                            .into(),
                    );
                }
                if !started {
                    connection.flush()?;
                    started = true;
                }
                if let Some((ticket, mut operation)) = operation {
                    operation
                        .map_paths(|path| connection.relative(path).map(wire_path::from_bytes))?;
                    let submit = |operation| {
                        stream.call(Request::Language {
                            session: session.clone(),
                            epoch,
                            stream: id,
                            ticket,
                            operation,
                        })
                    };
                    if let Operation::Sync { documents } = &operation {
                        let delta = baseline.as_ref().and_then(|(base, previous)| {
                            let mut reused = false;
                            let documents = documents
                                .iter()
                                .map(|document| {
                                    if let Some(index) =
                                        previous.iter().position(|old| old == document)
                                    {
                                        reused = true;
                                        SyncDocument::Reuse(index as u8)
                                    } else {
                                        SyncDocument::Changed(document.clone())
                                    }
                                })
                                .collect();
                            reused.then_some(Operation::SyncDelta {
                                base: *base,
                                documents,
                            })
                        });
                        let reply = if let Some(delta) = delta {
                            match submit(delta)? {
                                Response::Value { value } if value["languageSyncFull"] == true => {
                                    submit(operation.clone())?
                                }
                                reply => reply,
                            }
                        } else {
                            submit(operation.clone())?
                        };
                        if !matches!(reply, Response::Pong {}) {
                            return Err(
                                "Invalid remote language-server synchronization reply.".into()
                            );
                        }
                        baseline = reuse.then(|| (ticket, documents.clone()));
                    } else {
                        submit(operation)?;
                    }
                }
                let Response::Value { value } =
                    stream.call(Request::LanguagePoll { epoch, stream: id })?
                else {
                    return Err("Invalid remote language-server reply.".into());
                };
                let mut events: Vec<Event> =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                for event in &events {
                    if let Event::Result { result, .. } = event {
                        match result {
                            Ok(value) if value["languageSyncReuse"] == true => reuse = true,
                            Err(_) => baseline = None,
                            _ => (),
                        }
                    }
                }
                for event in &mut events {
                    let map = |path: &mut PathBuf| -> Result<(), String> {
                        let relative = path
                            .strip_prefix(&connection.config.root)
                            .map_err(|_| "Language-server result is outside the SSH workspace.")?;
                        let uri = connection.uri(&wire_path::bytes(relative));
                        connection.relative(&uri)?;
                        *path = uri;
                        Ok(())
                    };
                    match event {
                        Event::Result {
                            result: Ok(value), ..
                        } => {
                            if let Some(installed) =
                                value.get_mut("installed").and_then(Value::as_array_mut)
                            {
                                for entry in installed {
                                    if let Some(workspaces) = entry["registration"]
                                        .get_mut("workspaces")
                                        .and_then(Value::as_object_mut)
                                    {
                                        let old = std::mem::take(workspaces);
                                        for (key, enabled) in old {
                                            let mut path = PathBuf::from(key);
                                            if map(&mut path).is_ok() {
                                                workspaces.insert(
                                                    path.to_string_lossy().into_owned(),
                                                    enabled,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Event::Diagnostics { path, root, .. } => {
                            map(path)?;
                            map(root)?;
                        }
                        Event::Status(status) => map(&mut status.root)?,
                        Event::Response {
                            result: Ok(reply), ..
                        } => {
                            map(&mut reply.path)?;
                            if reply.feature == hedit_core::language_server::Feature::Rename {
                                let mut preview:hedit_core::language_server::workspace_edit::Preview=serde_json::from_value(reply.value.take()).map_err(|e|e.to_string())?;
                                for file in &mut preview.files {
                                    map(&mut file.path)?;
                                }
                                reply.value =
                                    serde_json::to_value(preview).map_err(|e| e.to_string())?;
                            } else if reply.feature
                                == hedit_core::language_server::Feature::QuickFixes
                            {
                                let mut fixes: Vec<
                                    hedit_core::language_server::workspace_edit::QuickFix,
                                > = serde_json::from_value(reply.value.take())
                                    .map_err(|e| e.to_string())?;
                                for fix in &mut fixes {
                                    if let Some(preview) = &mut fix.preview {
                                        for file in &mut preview.files {
                                            map(&mut file.path)?;
                                        }
                                    }
                                }
                                reply.value =
                                    serde_json::to_value(fixes).map_err(|e| e.to_string())?;
                            }
                            if matches!(
                                reply.feature,
                                hedit_core::language_server::Feature::Definition
                                    | hedit_core::language_server::Feature::References
                            ) {
                                let convert = |location: &mut Value| -> bool {
                                    for field in ["uri", "targetUri"] {
                                        if let Some(value) = location.get_mut(field) {
                                            let Some(uri) = value.as_str() else {
                                                return false;
                                            };
                                            let Ok(mut path) =
                                                hedit_core::language_server::text::path(uri)
                                            else {
                                                return false;
                                            };
                                            if map(&mut path).is_err() {
                                                return false;
                                            }
                                            *value =
                                                Value::String(path.to_string_lossy().into_owned());
                                        }
                                    }
                                    true
                                };
                                if reply.value.is_object() {
                                    if !convert(&mut reply.value) {
                                        reply.value = Value::Null;
                                    }
                                } else if let Value::Array(items) = &mut reply.value {
                                    items.retain_mut(convert);
                                }
                            }
                        }
                        _ => (),
                    }
                }
                Ok(events)
            },
            wake,
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn push_edit(state: &mut State, request: Request, queued_at: Instant) {
        state.pending_bytes += edit_cost(&request);
        state.pending.push_back(PendingEdit {
            request,
            path: "file".into(),
            queued_at,
        });
    }
    #[test]
    fn reconnect_replays_in_order_and_retains_the_unacknowledged_tail() {
        let remote = disconnected();
        let request = |sequence| Request::Apply {
            session: "test".into(),
            epoch: 1,
            document: 4,
            sequence,
            base_revision: sequence - 1,
            action: Action::Undo {},
        };
        {
            let mut state = remote.state.lock().unwrap();
            push_edit(&mut state, request(1), Instant::now());
            push_edit(&mut state, request(2), Instant::now());
        }
        let mut received = vec![];
        let result = replay_pending(&remote.state, 7, |request| {
            let Request::Apply {
                epoch, sequence, ..
            } = request
            else {
                panic!()
            };
            assert_eq!(epoch, 7);
            received.push(sequence);
            if sequence == 2 {
                return Err("transport lost".into());
            }
            Ok(Response::Durable {
                sequence,
                info: DocumentInfo {
                    document: 4,
                    revision: 1,
                    bytes: 0,
                    path: b"file".to_vec(),
                    saved_revision: 0,
                    encoding: "UTF-8".into(),
                    bom: false,
                    dirty: true,
                },
            })
        });
        assert!(result.is_err());
        assert_eq!(received, [1, 2]);
        let state = remote.state.lock().unwrap();
        assert_eq!(state.pending.len(), 1);
        assert_eq!(edit_identity(&state.pending[0].request), Some((4, 2)));
        assert_eq!(state.pending_bytes, edit_cost(&state.pending[0].request));
    }
    #[test]
    fn receipt_for_another_sequence_cannot_discard_a_pending_edit() {
        let remote = disconnected();
        push_edit(
            &mut remote.state.lock().unwrap(),
            Request::Apply {
                session: "test".into(),
                epoch: 1,
                document: 4,
                sequence: 1,
                base_revision: 0,
                action: Action::Undo {},
            },
            Instant::now(),
        );
        let result = replay_pending(&remote.state, 2, |_| {
            Ok(Response::Durable {
                sequence: 2,
                info: DocumentInfo {
                    document: 4,
                    revision: 1,
                    bytes: 0,
                    path: b"file".to_vec(),
                    saved_revision: 0,
                    encoding: "UTF-8".into(),
                    bom: false,
                    dirty: true,
                },
            })
        });
        assert!(result.is_err());
        assert_eq!(remote.state.lock().unwrap().pending.len(), 1);
    }
    #[test]
    fn automatic_retries_are_bounded_and_intentional_disconnect_stops_them() {
        let mut retry = Retry::default();
        let mut now = Instant::now();
        for attempt in 0..5 {
            let deadline = now + Duration::from_secs(1 << attempt);
            assert_eq!(retry.schedule(now), Some(deadline));
            let before = deadline - Duration::from_millis(1);
            assert_eq!(retry.schedule(before), Some(deadline));
            assert!(!retry.due(before));
            assert!(retry.due(deadline));
            now = deadline;
        }
        assert_eq!(retry.schedule(now), None);
        let mut stopped = Retry {
            enabled: false,
            ..Retry::default()
        };
        assert_eq!(stopped.schedule(now), None);
    }
    #[test]
    fn edits_already_replayed_during_reconnect_are_not_sent_from_the_queue_again() {
        let remote = disconnected();
        let request = Request::Apply {
            session: "test".into(),
            epoch: 1,
            document: 4,
            sequence: 2,
            base_revision: 1,
            action: Action::Undo {},
        };
        let mut state = remote.state.lock().unwrap();
        push_edit(&mut state, request.clone(), Instant::now());
        assert!(queued_edit_pending(&state, &request));
        state.pending.clear();
        assert!(!queued_edit_pending(&state, &request));
    }
    pub(crate) fn disconnected() -> Connection {
        let (tx, _) = mpsc::sync_channel(1);
        Connection {
            config: Config {
                target: SshTarget {
                    routing: Default::default(),
                    host: "test".into(),
                    user: None,
                    port: 22,
                    config: None,
                    helper: "/helper".into(),
                    state: "/state".into(),
                },
                root: "/srv/work".into(),
                managed: false,
                interactive_auth: false,
                takeover: false,
            },
            prefix: "hedit-ssh://test/".into(),
            tx,
            state: Arc::new(Mutex::new(State {
                epoch: 0,
                hello_at: Instant::now(),
                session: String::new(),
                connected: false,
                forwarded_ports: Vec::new(),
                reconnecting: false,
                retry: Retry::default(),
                error: None,
                diagnostics: diagnostics::Log::default(),
                pending: VecDeque::new(),
                pending_bytes: 0,
                save_pending: false,
                recovered_save: None,
                save_notice: None,
                infos: HashMap::new(),
                changed: HashMap::new(),
                source_change_generation: 0,
                watch_enabled: false,
                watch: None,
                trusted: false,
                trust_generation: 0,
                wake: None,
            })),
        }
    }
    #[test]
    fn transport_diagnostics_report_only_one_loss_per_connection() {
        let connection = disconnected();
        {
            let mut state = connection.state.lock().unwrap();
            state.connected = true;
            state.trusted = true;
            state.record_connection_loss(Some("private.example: Connection reset".into()));
            state.record_connection_loss(Some("private.example: failure".into()));
            assert!(!state.connected);
            assert!(!state.trusted);
        }
        assert_eq!(
            connection.take_diagnostics(),
            [Diagnostic::TransportLost(DiagnosticFailure::Network)]
        );
        assert!(connection.take_diagnostics().is_empty());
    }

    #[test]
    fn a_read_rejects_a_moved_document_even_when_its_revision_did_not_change() {
        let mut remote = disconnected();
        let (tx, rx) = mpsc::sync_channel(128);
        remote.tx = tx;
        let info = DocumentInfo {
            document: 1,
            revision: 1,
            bytes: 1,
            path: b"file".to_vec(),
            saved_revision: 1,
            encoding: "UTF-8".into(),
            bom: false,
            dirty: false,
        };
        let mut moved = info.clone();
        moved.path = b"moved".to_vec();
        let read = std::thread::spawn(move || remote.read(info));
        let Work::Call {
            request: Request::Content { document: 1 },
            reply,
            ..
        } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected content read")
        };
        reply
            .send(Ok(Response::Buffer {
                info: moved,
                text: "x".into(),
            }))
            .unwrap();
        assert!(read.join().unwrap().is_err());
    }

    #[test]
    fn ssh_build_decodes_utf8_across_process_responses() {
        use hedit_core::build::Event;

        let mut connection = disconnected();
        let (tx, rx) = mpsc::sync_channel(4);
        connection.tx = tx;
        let build = stream_build(
            move || {
                Ok(SessionProcess {
                    connection,
                    epoch: 1,
                    id: 1,
                    done: false,
                })
            },
            Box::new(|| {}),
        );
        for (bytes, done) in [(b"problem \xc3".as_slice(), false), (b"\xa9", true)] {
            let Work::Call {
                request: Request::ProcessPoll { id: 1 },
                reply,
                ..
            } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
            else {
                panic!("expected build output poll");
            };
            reply
                .send(Ok(Response::Process {
                    bytes: bytes.to_vec(),
                    done,
                    exit: done.then_some(0),
                }))
                .unwrap();
        }
        let mut text = String::new();
        loop {
            match build.events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Output(chunk) => text.push_str(&chunk),
                Event::Finished(exit, _) => {
                    assert_eq!(exit, Some(0));
                    break;
                }
            }
        }
        assert_eq!(text, "problem é");
    }

    #[test]
    fn ssh_builtin_build_sends_the_selected_tool_and_keeps_raw_path_bytes() {
        use hedit_core::build::{BuiltinBuild, Event};

        let mut connection = disconnected();
        {
            let mut state = connection.state.lock().unwrap();
            state.connected = true;
            state.session = "workspace".into();
            state.epoch = 7;
            state.set_execution_trust(true);
        }
        let (tx, rx) = mpsc::sync_channel(4);
        connection.tx = tx;
        let receive = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let authority = connection.execution_authority().unwrap();
        let directory = connection.uri(b"src");
        let file = connection.uri(b"src/quarter \\report\xff.py");
        assert_eq!(
            connection.host_path_bytes(&file).unwrap(),
            b"/srv/work/src/quarter \\report\xff.py"
        );
        let build = connection
            .run_builtin_build(
                authority,
                &directory,
                BuiltinBuild::Python,
                &file,
                Box::new(|| {}),
            )
            .unwrap();
        let Work::Barrier(_, flushed) = receive() else {
            panic!("expected build start barrier")
        };
        flushed.send(Ok(())).unwrap();
        let Work::Call {
            request:
                Request::BuiltinBuildStart {
                    session,
                    epoch,
                    directory,
                    build: BuiltinBuild::Python,
                    file,
                },
            execution,
            reply,
            ..
        } = receive()
        else {
            panic!("expected a typed Python process start")
        };
        assert!(execution == Some(authority));
        assert_eq!(session, "workspace");
        assert_eq!(epoch, 7);
        assert_eq!(directory, b"src");
        assert_eq!(file, b"src/quarter \\report\xff.py");
        reply.send(Ok(Response::Started { id: 1 })).unwrap();
        let Work::Call {
            request: Request::ProcessPoll { id: 1 },
            reply,
            ..
        } = receive()
        else {
            panic!("expected the typed build's output poll")
        };
        reply
            .send(Ok(Response::Process {
                bytes: b"completed\n".to_vec(),
                done: true,
                exit: Some(0),
            }))
            .unwrap();
        assert!(matches!(
            build.events.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::Output(output) if output == "completed\n"
        ));
        assert!(matches!(
            build.events.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::Finished(Some(0), _)
        ));
    }

    #[test]
    fn a_terminal_waiting_for_flush_cannot_inherit_a_new_trust_grant() {
        let mut connection = disconnected();
        {
            let mut state = connection.state.lock().unwrap();
            state.connected = true;
            state.set_execution_trust(true);
        }
        let (tx, rx) = mpsc::sync_channel(4);
        connection.tx = tx;
        let terminal = connection.terminal(&connection.root()).unwrap();
        let Work::Barrier(_, flushed) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("expected terminal start barrier");
        };
        {
            let mut state = connection.state.lock().unwrap();
            state.set_execution_trust(false);
            state.set_execution_trust(true);
        }
        flushed.send(Ok(())).unwrap();
        let PtyEvent::Error(error) = terminal
            .output
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        else {
            panic!("a stale terminal start should be rejected");
        };
        assert!(error.contains("trust changed"));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn terminal_resize_can_queue_while_the_host_is_acknowledging_a_resize() {
        let mut connection = disconnected();
        {
            let mut state = connection.state.lock().unwrap();
            state.connected = true;
            state.trusted = true;
        }
        let (tx, rx) = mpsc::sync_channel(4);
        connection.tx = tx;
        let terminal = connection.terminal(&connection.root()).unwrap();
        let receive = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let Work::Barrier(_, flushed) = receive() else {
            panic!("expected terminal start barrier");
        };
        flushed.send(Ok(())).unwrap();
        let Work::Call {
            request: Request::ProcessStart { .. },
            reply,
            ..
        } = receive()
        else {
            panic!("expected terminal start");
        };
        (terminal.resize)(100, 40, 0, 0).unwrap();
        reply.send(Ok(Response::Started { id: 1 })).unwrap();
        let Work::Call {
            request:
                Request::ProcessResize {
                    cols: 100,
                    rows: 40,
                    ..
                },
            reply,
            ..
        } = receive()
        else {
            panic!("expected first resize");
        };

        let resize = terminal.resize.clone();
        let (sent, received) = mpsc::sync_channel(1);
        let next = std::thread::spawn(move || {
            sent.send(resize(120, 45, 0, 0)).unwrap();
        });
        let second_queued = received.recv_timeout(Duration::from_secs(1));
        reply.send(Ok(Response::Pong {})).unwrap();
        next.join().unwrap();
        let Work::Call {
            request: Request::ProcessPoll { .. },
            reply,
            ..
        } = receive()
        else {
            panic!("expected terminal poll");
        };
        reply
            .send(Ok(Response::Process {
                bytes: Vec::new(),
                done: false,
                exit: None,
            }))
            .unwrap();
        let Work::Call {
            request:
                Request::ProcessResize {
                    cols: 120,
                    rows: 45,
                    ..
                },
            reply,
            ..
        } = receive()
        else {
            panic!("expected the queued resize");
        };
        reply.send(Ok(Response::Pong {})).unwrap();
        let Work::Call {
            request: Request::ProcessPoll { .. },
            reply,
            ..
        } = receive()
        else {
            panic!("expected terminal exit poll");
        };
        reply
            .send(Ok(Response::Process {
                bytes: Vec::new(),
                done: true,
                exit: Some(0),
            }))
            .unwrap();
        assert!(matches!(
            terminal.output.recv_timeout(Duration::from_secs(5)),
            Ok(PtyEvent::Exit)
        ));
        assert_eq!(second_queued.unwrap(), Ok(()));
    }

    #[test]
    fn a_cancelled_workspace_task_never_leaves_the_durability_barrier() {
        let mut connection = disconnected();
        connection.state.lock().unwrap().connected = true;
        let (tx, rx) = mpsc::sync_channel(4);
        connection.tx = tx;
        let cancellation = AtomicBool::new(true);
        let call = || Call::File {
            path: connection.root(),
            query: hedit_core::backend::FsQuery::List,
        };
        assert_eq!(
            connection
                .workspace_task(call(), &cancellation)
                .unwrap_err(),
            TASK_CANCELLED_BEFORE_DISPATCH
        );
        assert!(rx.try_recv().is_err());

        cancellation.store(false, Ordering::Release);
        std::thread::scope(|scope| {
            let (done, result) = mpsc::channel();
            let cancel = &cancellation;
            let connection = &connection;
            scope.spawn(move || {
                let _ = done.send(connection.workspace_task(call(), cancel));
            });
            let Work::Barrier(_, receipt) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
                panic!("expected a durability barrier before dispatch");
            };
            cancellation.store(true, Ordering::Release);
            let result = result.recv_timeout(Duration::from_secs(2));
            drop(receipt);
            assert_eq!(result.unwrap().unwrap_err(), TASK_CANCELLED_BEFORE_DISPATCH);
            assert!(rx.try_recv().is_err());
        });
    }

    #[test]
    fn a_flush_confirms_its_frontier_without_requiring_newer_edits_to_be_durable() {
        let mut remote = disconnected();
        remote.state.lock().unwrap().connected = true;
        let (tx, rx) = mpsc::sync_channel(128);
        remote.tx = tx;
        let state = remote.state.clone();
        let flush = std::thread::spawn(move || remote.flush());
        let Work::Barrier(through, reply) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("expected barrier")
        };
        assert!(through.is_empty());
        let edit = Request::Apply {
            session: "test".into(),
            epoch: 0,
            document: 1,
            sequence: 1,
            base_revision: 0,
            action: Action::Edit {
                start: 0,
                end: 0,
                text: "newer".into(),
            },
        };
        let mut state = state.lock().unwrap();
        push_edit(&mut state, edit, Instant::now());
        assert!(
            barrier_result(&state, &[(1, 1)]).is_err(),
            "an earlier unacknowledged edit cannot pass"
        );
        assert!(
            barrier_result(&state, &[(2, 1)]).is_ok(),
            "frontiers distinguish documents"
        );
        reply.send(barrier_result(&state, &through)).unwrap();
        drop(state);
        flush.join().unwrap().unwrap();
    }

    #[test]
    fn ui_notifications_run_outside_the_transport_state_lock() {
        let remote = disconnected();
        let state = remote.state.clone();
        let called = Arc::new(AtomicBool::new(false));
        let flag = called.clone();
        remote.set_wake(Arc::new(move || {
            assert!(state.try_lock().is_ok());
            flag.store(true, Ordering::Relaxed);
        }));
        notify(&remote.state);
        assert!(called.load(Ordering::Relaxed));
        remote.state.lock().unwrap().wake = None;
    }
    #[test]
    fn durability_deadline_follows_the_oldest_unacknowledged_edit() {
        let remote = disconnected();
        let edit = |sequence| Request::Apply {
            session: "test".into(),
            epoch: 1,
            document: 4,
            sequence,
            base_revision: sequence - 1,
            action: Action::Undo {},
        };
        let right_now = Instant::now();
        {
            let mut state = remote.state.lock().unwrap();
            state.connected = true;
            push_edit(&mut state, edit(1), right_now - EDIT_AGE_LIMIT);
            push_edit(&mut state, edit(2), right_now);
        }
        assert!(!remote.writable());
        assert!(remote.backpressure_repaint_after().is_none());
        {
            let mut state = remote.state.lock().unwrap();
            state.acknowledge_edit(
                "file",
                DocumentInfo {
                    document: 4,
                    revision: 1,
                    bytes: 0,
                    path: b"file".to_vec(),
                    saved_revision: 0,
                    encoding: "UTF-8".into(),
                    bom: false,
                    dirty: true,
                },
            );
            assert_eq!(
                state.oldest_edit_deadline(),
                Some(right_now + EDIT_AGE_LIMIT)
            );
            assert_eq!(state.pending_bytes, edit_cost(&edit(2)));
        }
        assert!(remote.writable());
        assert!(remote.backpressure_repaint_after().is_some());
        let mut state = remote.state.lock().unwrap();
        state.connected = false;
        assert_eq!(state.pending.len(), 1);
        drop(state);
        assert!(!remote.writable());
        assert!(remote.backpressure_repaint_after().is_none());
    }

    #[test]
    fn a_trust_reply_cannot_restore_trust_after_disconnect() {
        let mut remote = disconnected();
        let (tx, rx) = mpsc::sync_channel(1);
        remote.tx = tx;
        let state = remote.state.clone();
        state.lock().unwrap().connected = true;
        let caller = std::thread::spawn(move || remote.trust(true));
        let Work::Barrier(_, reply) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("expected durability check before trust");
        };
        reply.send(Ok(())).unwrap();
        let Work::Call {
            request: Request::Trust { allow: true, .. },
            reply,
            ..
        } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected trust request");
        };
        // The transport can process a disconnect after sending the trust
        // acknowledgement, before the trust caller regains the state lock.
        state.lock().unwrap().connected = false;
        reply.send(Ok(Response::Pong {})).unwrap();
        caller.join().unwrap().unwrap();
        assert!(!state.lock().unwrap().trusted);
    }
    #[test]
    fn host_paths_cannot_become_local_filesystem_capabilities() {
        use hedit_core::{backend::TaskOutput, folder, wire_path::WirePath};

        let remote = disconnected();
        for path in [
            "/Users/client/private",
            "/srv/work-other/file",
            "../../private",
            "/srv/work/../private",
            "/srv/work/\0scratch",
            "hedit-ssh://other/file",
        ] {
            let mut reply = TaskReply::Path(PathBuf::from(path));
            assert!(
                reply
                    .map_workspace_paths(|path| remote.map_host_path(path))
                    .is_err(),
                "{path}"
            );
        }
        let mut reply = TaskReply::FolderListing(folder::FolderListing {
            name: "work".into(),
            path: WirePath("/srv/work".into()),
            entries: vec![folder::FolderEntry {
                path: WirePath(wire_path::from_bytes(b"/srv/work/a %41\xff.rs".to_vec())),
                name: "a %41�.rs".into(),
                is_directory: false,
                is_symlink: false,
            }],
            truncated: false,
            unsupported_names: false,
        });
        reply
            .map_workspace_paths(|path| remote.map_host_path(path))
            .unwrap();
        let listing = folder::FolderListing::from_reply(reply).unwrap();
        assert_eq!(listing.entries[0].path, "hedit-ssh://test/a%20%2541%FF.rs");
        let mut message = TaskReply::Text("/srv/work is text in a Git commit message".into());
        message
            .map_workspace_paths(|path| remote.map_host_path(path))
            .unwrap();
        assert_eq!(
            String::from_reply(message).unwrap(),
            "/srv/work is text in a Git commit message"
        );
    }

    #[test]
    fn absolute_ssh_root_and_relative_paths_resolve_to_the_same_workspace() {
        let mut remote = disconnected();
        for root in ["/srv/work", "/srv/work/", "/srv//work/./", "/"] {
            remote.config.root = root.into();
            let absolute = format!("{}/src/main.rs", root.trim_end_matches('/'));
            assert_eq!(remote.path(root).unwrap(), remote.root());
            assert_eq!(
                remote.path(&absolute).unwrap(),
                remote.path("src/main.rs").unwrap()
            );
        }
        remote.config.root = "/srv/work".into();
        assert!(remote.path("/srv/work-other/file").is_err());
        assert!(remote.path("/srv/work/../file").is_err());
        assert!(remote.path("hedit-ssh://other/src/main.rs").is_err());
    }

    #[test]
    fn ssh_file_paths_round_trip_without_aliasing_scratchpads() {
        let remote = disconnected();
        let id = "a".repeat(64);
        let scratch = format!("\0{id}");
        let saved = format!("~scratch/{id}");
        let scratch_uri = remote.uri(scratch.as_bytes());
        let saved_uri = remote.path(&saved).unwrap();
        assert_ne!(saved_uri, scratch_uri);
        assert_eq!(remote.relative(&scratch_uri).unwrap(), scratch.as_bytes());
        assert_eq!(remote.relative(&saved_uri).unwrap(), saved.as_bytes());
        assert_eq!(join(&remote.root(), Path::new(&saved)), saved_uri);
        assert_eq!(
            join(&remote.path("src").unwrap(), Path::new("~scratch/main.rs")),
            remote.path("src/~scratch/main.rs").unwrap()
        );
        let repository = remote.path("src/repository").unwrap();
        for file in ["🦀/a %41\\.rs".as_bytes(), b"src/file-\xff.txt"] {
            assert_eq!(remote.relative(&remote.uri(file)).unwrap(), file);
            let relative = wire_path::from_bytes(file.to_vec());
            let uri = join(&repository, &relative);
            assert_eq!(relative_path(&repository, &uri), Some(relative));
        }
        assert!(relative_path(&remote.root(), &scratch_uri).is_none());
        assert_eq!(
            relative_path(&remote.root(), &saved_uri),
            Some(PathBuf::from(saved))
        );
        let sibling = remote.path("src/repository-other/file").unwrap();
        assert!(relative_path(&repository, &sibling).is_none());
    }
}
