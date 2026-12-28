use super::{
    client::{Client, ClientSettings},
    manager::{self, Manager, Registration},
    text::{self, Encoding, Position},
    MAX_DOCUMENT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

/// Rechecks the original local workspace grant throughout a server session.
pub type ExecutionLease = Arc<dyn Fn() -> bool + Send + Sync>;
/// A captured grant can resolve a server project on the service worker.
pub type WorkspaceLease = Arc<dyn Fn(&Path) -> Option<ExecutionLease> + Send + Sync>;
type WorkspaceAuthority = dyn Fn(&Path) -> Option<WorkspaceLease> + Send + Sync;
pub(super) const WORKSPACE_TRUST_ENDED: &str = "Language server workspace trust ended.";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub path: PathBuf,
    pub root: PathBuf,
    pub language: String,
    pub revision: u64,
    pub text: Arc<str>,
    pub dirty: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Feature {
    Completion,
    SignatureHelp,
    Hover,
    Definition,
    References,
    Formatting,
    Rename,
    QuickFixes,
    SemanticTokens,
    InlayHints,
}
impl Feature {
    fn method(self) -> &'static str {
        match self {
            Self::Completion => "textDocument/completion",
            Self::SignatureHelp => "textDocument/signatureHelp",
            Self::Hover => "textDocument/hover",
            Self::Definition => "textDocument/definition",
            Self::References => "textDocument/references",
            Self::Formatting => "textDocument/formatting",
            Self::Rename => "textDocument/rename",
            Self::QuickFixes => "textDocument/codeAction",
            Self::SemanticTokens => "textDocument/semanticTokens/full",
            Self::InlayHints => "textDocument/inlayHint",
        }
    }
    fn capability(self) -> &'static str {
        match self {
            Self::Completion => "completionProvider",
            Self::SignatureHelp => "signatureHelpProvider",
            Self::Hover => "hoverProvider",
            Self::Definition => "definitionProvider",
            Self::References => "referencesProvider",
            Self::Formatting => "documentFormattingProvider",
            Self::Rename => "renameProvider",
            Self::QuickFixes => "codeActionProvider",
            Self::SemanticTokens => "semanticTokensProvider",
            Self::InlayHints => "inlayHintProvider",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Operation {
    List,
    Install {
        id: String,
    },
    Verify {
        id: String,
    },
    Detect {
        id: String,
    },
    Remove {
        id: String,
    },
    Configure {
        id: String,
        registration: Box<Registration>,
    },
    Sync {
        documents: Vec<Document>,
    },
    Request {
        path: PathBuf,
        revision: u64,
        scalar: usize,
        feature: Feature,
        tab_size: u8,
        spaces: bool,
    },
    Rename {
        path: PathBuf,
        revision: u64,
        scalar: usize,
        name: String,
    },
    Restart {
        id: String,
    },
    Stop {
        id: String,
    },
}
impl Operation {
    pub fn configuration_target(&self) -> Option<&str> {
        match self {
            Self::Install { id }
            | Self::Verify { id }
            | Self::Remove { id }
            | Self::Configure { id, .. }
            | Self::Restart { id }
            | Self::Stop { id } => Some(id),
            _ => None,
        }
    }

    pub fn map_paths(
        &mut self,
        mut map: impl FnMut(&Path) -> Result<PathBuf, String>,
    ) -> Result<(), String> {
        match self {
            Self::Sync { documents } => {
                for d in documents {
                    d.path = map(&d.path)?;
                    d.root = map(&d.root)?;
                }
            }
            Self::Request { path, .. } | Self::Rename { path, .. } => *path = map(path)?,
            Self::Configure { registration, .. } => {
                registration.workspaces = std::mem::take(&mut registration.workspaces)
                    .into_iter()
                    .map(|(p, enabled)| {
                        Ok((map(Path::new(&p))?.to_string_lossy().into_owned(), enabled))
                    })
                    .collect::<Result<_, String>>()?;
            }
            // External launch paths are host paths entered explicitly by the
            // user. They must never be translated to client filesystem paths.
            _ => (),
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Sync { documents } => {
                if documents.len() > 32
                    || documents.iter().map(|d| d.text.len()).sum::<usize>() > 32 * 1024 * 1024
                {
                    return Err("Too many LSP document snapshots.".into());
                }
                let mut paths = HashSet::new();
                for d in documents {
                    if d.text.len() > MAX_DOCUMENT
                        || (!d.path.is_absolute()
                            && !d.path.to_string_lossy().starts_with("hedit-ssh:"))
                        || (!d.root.is_absolute()
                            && !d.root.to_string_lossy().starts_with("hedit-ssh:"))
                        || !d.path.starts_with(&d.root)
                        || d.revision > i64::MAX as u64
                        || d.language.len() > 80
                        || !paths.insert(&d.path)
                    {
                        return Err("Invalid LSP document snapshot.".into());
                    }
                }
            }
            Self::Configure { id, registration } => {
                Manager::validate_id(id)?;
                manager::validate(registration)?;
            }
            Self::Detect { id }
            | Self::Install { id }
            | Self::Verify { id }
            | Self::Remove { id }
            | Self::Stop { id }
            | Self::Restart { id } => Manager::validate_id(id)?,
            Self::Rename { name, .. }
                if name.trim().is_empty()
                    || name.len() > 1024
                    || name.chars().any(char::is_control) =>
            {
                return Err("Invalid symbol name.".into());
            }
            Self::Request { path, scalar, .. } | Self::Rename { path, scalar, .. } => {
                if (!path.is_absolute() && !path.to_string_lossy().starts_with("hedit-ssh:"))
                    || *scalar > MAX_DOCUMENT
                {
                    return Err("Invalid LSP request location.".into());
                }
            }
            Self::List => (),
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub path: PathBuf,
    pub revision: u64,
    pub encoding: Encoding,
    pub feature: Feature,
    pub value: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub id: String,
    pub root: PathBuf,
    pub state: String,
    pub detail: String,
    pub logs: Vec<String>,
    /// Ticket of the latest configuration change processed by this worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Event {
    Disconnected(String),
    Result {
        ticket: u64,
        result: Result<Value, String>,
    },
    Response {
        ticket: u64,
        result: Result<Reply, String>,
    },
    Progress {
        id: String,
        message: String,
    },
    Status(Status),
    Diagnostics {
        server: String,
        root: PathBuf,
        path: PathBuf,
        revision: u64,
        encoding: Encoding,
        items: Vec<Value>,
    },
}
struct Envelope {
    ticket: u64,
    operation: Operation,
    grants: Option<BTreeMap<PathBuf, WorkspaceLease>>,
    create_only: bool,
}
/// Dropping a service cancels downloads/requests and tears down all owned
/// children on its worker. No joins or filesystem operations run on the UI.
pub struct Service {
    input: mpsc::SyncSender<Envelope>,
    output: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    processes: Arc<super::client::Processes>,
    authority: Option<Arc<WorkspaceAuthority>>,
}
impl Service {
    pub fn start(root: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::start_inner(root, wake, None)
    }

    /// Local editors supply a memory-only grant lookup for each submitted
    /// attachment. The resulting lease resolves the project on the service
    /// worker. SSH hosts enforce their connection's trust separately.
    pub fn start_guarded(
        root: PathBuf,
        wake: Arc<dyn Fn() + Send + Sync>,
        authorize: impl Fn(&Path) -> Option<WorkspaceLease> + Send + Sync + 'static,
    ) -> Self {
        Self::start_inner(root, wake, Some(Arc::new(authorize)))
    }

    fn start_inner(
        root: PathBuf,
        wake: Arc<dyn Fn() + Send + Sync>,
        authority: Option<Arc<WorkspaceAuthority>>,
    ) -> Self {
        let (input, rx) = mpsc::sync_channel::<Envelope>(8);
        let (tx, output) = mpsc::sync_channel::<Event>(32);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let processes = Arc::new(super::client::Processes::default());
        let worker_processes = processes.clone();
        let guarded = authority.is_some();
        std::thread::spawn(move || {
            let emit = |mut event: Event, configuration: u64| {
                if let Event::Status(status) = &mut event {
                    status.configuration = Some(configuration);
                }
                let sent = tx.send(event).is_ok();
                wake();
                sent
            };
            let mut worker = Worker {
                manager: Manager::new(root),
                sessions: HashMap::new(),
                documents: vec![],
                failed: HashSet::new(),
                stopped: HashSet::new(),
                processes: worker_processes,
                grants: guarded.then(BTreeMap::new),
                authority_at: Instant::now(),
            };
            let mut configuration = 0;
            while !stop.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(envelope) => {
                        let ticket = envelope.ticket;
                        if let Some(grants) = envelope.grants {
                            worker.grants = Some(grants);
                        }
                        let request = matches!(
                            &envelope.operation,
                            Operation::Request { .. } | Operation::Rename { .. }
                        );
                        if !envelope.create_only
                            && envelope.operation.configuration_target().is_some()
                        {
                            configuration = ticket;
                        }
                        let result =
                            worker.run(envelope.operation, envelope.create_only, &stop, &|event| {
                                emit(event, configuration)
                            });
                        let event = if request {
                            Event::Response {
                                ticket,
                                result: result
                                    .and_then(|v| serde_json::from_value(v).map_err(super::error)),
                            }
                        } else {
                            Event::Result { ticket, result }
                        };
                        if !emit(event, configuration) {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                }
                worker.poll(&|event| emit(event, configuration));
            }
            for (_, mut session) in worker.sessions.drain() {
                session.client.stop();
            }
        });
        Self {
            input,
            output,
            cancel,
            processes,
            authority,
        }
    }
    /// Adapt the same bounded mailbox to an SSH service. The callback owns
    /// its authenticated connection and is dropped when this bridge ends.
    pub fn bridge(
        mut transport: impl FnMut(Option<(u64, Operation)>) -> Result<Vec<Event>, String>
            + Send
            + 'static,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (input, rx) = mpsc::sync_channel::<Envelope>(8);
        let (tx, output) = mpsc::sync_channel(32);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let operation = match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(e) if e.create_only => {
                        if tx.send(Event::Result {
                            ticket: e.ticket,
                            result: Err("Atomic language-server registration is available only locally.".into()),
                        }).is_err() {
                            break;
                        }
                        wake();
                        continue;
                    }
                    Ok(e) => Some((e.ticket, e.operation)),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                match transport(operation) {
                    Ok(events) => {
                        for event in events {
                            if tx.send(event).is_err() {
                                return;
                            }
                            wake();
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Event::Disconnected(e));
                        wake();
                        break;
                    }
                }
            }
        });
        Self {
            input,
            output,
            cancel,
            processes: Arc::new(super::client::Processes::default()),
            authority: None,
        }
    }
    pub fn submit(&self, ticket: u64, operation: Operation) -> Result<(), String> {
        self.submit_inner(ticket, operation, false)
    }
    pub fn submit_local_registration(
        &self,
        ticket: u64,
        id: String,
        registration: Box<Registration>,
    ) -> Result<(), String> {
        self.submit_inner(ticket, Operation::Configure { id, registration }, true)
    }
    fn submit_inner(
        &self,
        ticket: u64,
        operation: Operation,
        create_only: bool,
    ) -> Result<(), String> {
        operation.validate()?;
        // Capture the active grant with the snapshot. A queued document cannot
        // inherit a new grant if its folder is revoked and then trusted again.
        let grants = match (&self.authority, &operation) {
            (Some(authorize), Operation::Sync { documents }) => Some(
                documents
                    .iter()
                    .filter_map(|document| {
                        authorize(&document.root).map(|grant| (document.root.clone(), grant))
                    })
                    .collect(),
            ),
            _ => None,
        };
        self.input
            .try_send(Envelope {
                ticket,
                operation,
                grants,
                create_only,
            })
            .map_err(|_| "Language-server worker is busy or disconnected.".into())
    }
    pub fn poll(&self) -> Vec<Event> {
        let mut events = vec![];
        for _ in 0..32 {
            match self.output.try_recv() {
                Ok(event) => events.push(event),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !events.iter().any(|e| matches!(e, Event::Disconnected(_)))
                        && !self.cancel.load(Ordering::Relaxed)
                    {
                        events.push(Event::Disconnected("Language-server worker disconnected. Refresh the manager to reconnect.".into()));
                    }
                    break;
                }
            }
        }
        events
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.processes.kill_all();
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.cancel();
    }
}
struct FeatureRequest {
    path: PathBuf,
    revision: u64,
    scalar: usize,
    feature: Feature,
    tab_size: u8,
    spaces: bool,
    name: Option<String>,
}

struct Session {
    client: Client,
    protocol_language_id: Option<String>,
    features: manager::Features,
    priority: i16,
    documents: BTreeMap<PathBuf, Document>,
    diagnostics: BTreeMap<PathBuf, (u64, Vec<Value>)>,
}
struct Worker {
    manager: Manager,
    sessions: HashMap<(String, PathBuf), Session>,
    documents: Vec<Document>,
    failed: HashSet<(String, PathBuf)>,
    stopped: HashSet<String>,
    processes: Arc<super::client::Processes>,
    grants: Option<BTreeMap<PathBuf, WorkspaceLease>>,
    authority_at: Instant,
}

#[derive(Default)]
struct Wanted {
    documents: Vec<usize>,
    leases: BTreeMap<PathBuf, ExecutionLease>,
}

impl Wanted {
    fn authority(self) -> (Vec<usize>, Option<ExecutionLease>) {
        let lease = (!self.leases.is_empty())
            .then(|| Arc::new(move || self.leases.values().all(|lease| lease())) as ExecutionLease);
        (self.documents, lease)
    }
}
impl Worker {
    fn status(key: &(String, PathBuf), state: &str, detail: &str) -> Event {
        Event::Status(Status {
            id: key.0.clone(),
            root: key.1.clone(),
            state: state.into(),
            detail: detail.chars().take(4096).collect(),
            logs: vec![],
            configuration: None,
        })
    }
    fn stop(&mut self, id: &str, emit: &impl Fn(Event) -> bool) {
        let keys: Vec<_> = self
            .sessions
            .keys()
            .filter(|(server, _)| server == id)
            .cloned()
            .collect();
        for key in keys {
            if let Some(mut session) = self.sessions.remove(&key) {
                session.client.stop();
                emit(Self::status(&key, "Stopped", ""));
            }
        }
        self.failed.retain(|(server, _)| server != id);
    }
    fn request(&mut self, request: FeatureRequest, cancel: &AtomicBool) -> Result<Value, String> {
        let FeatureRequest {
            path,
            revision,
            scalar,
            feature,
            tab_size,
            spaces,
            name,
        } = request;
        let selected = self
            .sessions
            .iter()
            .filter(|(_, s)| {
                s.documents.contains_key(&path)
                    && s.features.enabled(feature)
                    && s.client.supported(feature.capability())
                    && (feature != Feature::SemanticTokens || {
                        let full = &s.client.capabilities["semanticTokensProvider"]["full"];
                        full == true || full.is_object()
                    })
            })
            .min_by(|(ka, a), (kb, b)| b.priority.cmp(&a.priority).then_with(|| ka.cmp(kb)))
            .map(|(key, _)| key.clone());
        let Some(session) = selected.and_then(|key| self.sessions.get_mut(&key)) else {
            return Err("No running language server supports this action.".into());
        };
        let document = &session.documents[&path];
        if document.revision != revision {
            return Err("The document changed before the LSP request.".into());
        }
        let position = session.client.encoding.position(&document.text, scalar)?;
        let mut params = json!({"textDocument":{"uri":text::uri(&path)?},"position":position});
        if feature == Feature::SemanticTokens {
            params = json!({"textDocument":{"uri":text::uri(&path)?}});
        }
        if feature == Feature::References {
            params["context"] = json!({"includeDeclaration":true});
        }
        if feature == Feature::Completion {
            params["context"] = json!({"triggerKind":1});
        }
        if feature == Feature::Formatting {
            params = json!({"textDocument":{"uri":text::uri(&path)?},"options":{"tabSize":tab_size.clamp(1,8),"insertSpaces":spaces}});
        }
        if feature == Feature::Rename {
            params["newName"] = json!(name.ok_or("Missing symbol name.")?);
        }
        if feature == Feature::QuickFixes {
            params = json!({"textDocument":{"uri":text::uri(&path)?},"range":{"start":position,"end":position},"context":{"diagnostics":session.diagnostics.get(&path).filter(|(r,_)|*r==revision).map(|(_,v)|v.iter().filter(|d|serde_json::from_value::<text::Range>(d["range"].clone()).is_ok_and(|r|(r.start.line,r.start.character)<=(position.line,position.character)&&(position.line,position.character)<=(r.end.line,r.end.character))).cloned().collect::<Vec<_>>()).unwrap_or_default(),"only":["quickfix"],"triggerKind":1}});
        }
        let passive = feature == Feature::InlayHints;
        let timeout = if passive {
            if document.text.len() > text::INLAY_DOCUMENT_LIMIT {
                return Err("Inlay hints are unavailable for this large document.".into());
            }
            let end = session
                .client
                .encoding
                .position(&document.text, document.text.chars().count())?;
            params = json!({"textDocument":{"uri":text::uri(&path)?},"range":{"start":position,"end":end}});
            Duration::from_millis(750)
        } else if matches!(feature, Feature::SemanticTokens | Feature::SignatureHelp) {
            Duration::from_millis(800)
        } else {
            Duration::from_secs(15)
        };
        let root = document.root.clone();
        let mut value = session
            .client
            .request(feature.method(), params, cancel, timeout)?;
        if feature == Feature::SemanticTokens {
            value = serde_json::to_value(text::semantic_tokens(
                &document.text,
                session.client.encoding,
                &session.client.capabilities["semanticTokensProvider"],
                &value,
            )?)
            .map_err(super::error)?;
        }
        if passive {
            value = serde_json::to_value(text::inlay_hints(
                &document.text,
                session.client.encoding,
                &value,
            ))
            .map_err(super::error)?;
        }
        if matches!(feature, Feature::Definition | Feature::References) {
            normalize_locations(&mut value, session.client.encoding, &session.documents)?;
        }
        if feature == Feature::Rename {
            value = serde_json::to_value(super::workspace_edit::prepare(
                value,
                session.client.encoding,
                &root,
                &self.documents,
            )?)
            .map_err(super::error)?;
        } else if feature == Feature::QuickFixes {
            value = serde_json::to_value(super::workspace_edit::quick_fixes(
                value,
                session.client.encoding,
                &root,
                &self.documents,
            )?)
            .map_err(super::error)?;
        }
        serde_json::to_value(Reply {
            path,
            revision,
            encoding: session.client.encoding,
            feature,
            value,
        })
        .map_err(super::error)
    }

    fn run(
        &mut self,
        op: Operation,
        create_only: bool,
        cancel: &AtomicBool,
        emit: &impl Fn(Event) -> bool,
    ) -> Result<Value, String> {
        op.validate()?;
        match op {
            Operation::List => {
                for (key, session) in &self.sessions {
                    let logs = session
                        .client
                        .logs
                        .lock()
                        .map(|logs| logs.iter().cloned().collect())
                        .unwrap_or_default();
                    emit(Event::Status(Status {
                        id: key.0.clone(),
                        root: key.1.clone(),
                        state: "Running".into(),
                        detail: String::new(),
                        logs,
                        configuration: None,
                    }));
                }
                Ok(
                    json!({"catalog":manager::catalog(),"installed":self.manager.list()?,"directory":self.manager.root()}),
                )
            }
            Operation::Detect { id } => {
                serde_json::to_value(manager::detect(&id)?).map_err(super::error)
            }
            Operation::Install { id } => {
                self.stop(&id, emit);
                self.manager.install(&id, cancel, |message| {
                    emit(Event::Progress {
                        id: id.clone(),
                        message: message.into(),
                    });
                })?;
                self.stopped.remove(&id);
                self.sync(self.documents.clone(), cancel, emit)?;
                Ok(json!(true))
            }
            Operation::Verify { id } => {
                self.manager.verify(&id, cancel, |message| {
                    emit(Event::Progress {
                        id: id.clone(),
                        message: message.into(),
                    });
                })?;
                self.failed.retain(|(server, _)| server != &id);
                self.sync(self.documents.clone(), cancel, emit)?;
                Ok(json!(true))
            }
            Operation::Remove { id } => {
                self.stop(&id, emit);
                self.stopped.insert(id.clone());
                self.manager.remove(&id)?;
                Ok(json!(true))
            }
            Operation::Configure { id, registration } => {
                if create_only {
                    self.manager.register(&id, *registration)?;
                } else {
                    self.stop(&id, emit);
                    self.manager.configure(&id, *registration)?;
                }
                self.stopped.remove(&id);
                self.sync(self.documents.clone(), cancel, emit)?;
                Ok(json!(true))
            }
            Operation::Sync { documents } => {
                self.sync(documents, cancel, emit)?;
                Ok(json!(true))
            }
            Operation::Stop { id } => {
                self.stop(&id, emit);
                self.stopped.insert(id);
                Ok(json!(true))
            }
            Operation::Restart { id } => {
                self.stop(&id, emit);
                self.stopped.remove(&id);
                self.sync(self.documents.clone(), cancel, emit)?;
                Ok(json!(true))
            }
            Operation::Request {
                path,
                revision,
                scalar,
                feature,
                tab_size,
                spaces,
            } => self.request(
                FeatureRequest {
                    path,
                    revision,
                    scalar,
                    feature,
                    tab_size,
                    spaces,
                    name: None,
                },
                cancel,
            ),
            Operation::Rename {
                path,
                revision,
                scalar,
                name,
            } => self.request(
                FeatureRequest {
                    path,
                    revision,
                    scalar,
                    feature: Feature::Rename,
                    tab_size: 4,
                    spaces: true,
                    name: Some(name),
                },
                cancel,
            ),
        }
    }
    fn sync(
        &mut self,
        documents: Vec<Document>,
        cancel: &AtomicBool,
        emit: &impl Fn(Event) -> bool,
    ) -> Result<(), String> {
        let registered = self.manager.list()?;
        let mut wanted: HashMap<(String, PathBuf), Wanted> = HashMap::new();
        for (index, document) in documents.iter().enumerate() {
            for entry in &registered {
                if self.stopped.contains(&entry.id)
                    || !entry.registration.features.any_enabled()
                    || !entry.registration.enabled_at(&document.root)
                    || !entry
                        .registration
                        .languages
                        .iter()
                        .any(|l| l == &document.language)
                    || (entry.registration.external.is_none()
                        && entry.registration.managed.is_none())
                {
                    continue;
                }
                let root = project_root(document, &entry.registration.root_markers);
                let key = (entry.id.clone(), root);
                let existing_lease = wanted
                    .get(&key)
                    .is_some_and(|session| session.leases.contains_key(&document.root));
                let lease = match &self.grants {
                    Some(grants) if !existing_lease => {
                        let Some(lease) =
                            grants.get(&document.root).and_then(|grant| grant(&key.1))
                        else {
                            continue;
                        };
                        Some(lease)
                    }
                    _ => None,
                };
                let session = wanted.entry(key).or_default();
                if let Some(lease) = lease {
                    session.leases.insert(document.root.clone(), lease);
                }
                session.documents.push(index);
            }
        }
        // Retain crash suppression for all still-open projects, including ones
        // temporarily excluded by the session cap. A cap change is not a restart.
        self.failed.retain(|key| wanted.contains_key(key));
        let mut keys: Vec<_> = wanted
            .keys()
            .filter(|key| !self.failed.contains(*key))
            .cloned()
            .collect();
        let priority = |id: &str| {
            registered
                .iter()
                .find(|r| r.id == id)
                .map_or(0, |r| r.registration.priority)
        };
        keys.sort_by(|a, b| {
            wanted[a].documents[0]
                .cmp(&wanted[b].documents[0])
                .then_with(|| priority(&b.0).cmp(&priority(&a.0)))
                .then_with(|| a.cmp(b))
        });
        let selected_keys: Vec<_> = keys.iter().take(8).cloned().collect();
        let selected: HashSet<_> = selected_keys.iter().cloned().collect();
        for key in keys.into_iter().skip(8) {
            emit(Self::status(
                &key,
                "Limited",
                "At most eight language-server sessions can run per workspace.",
            ));
        }
        wanted.retain(|key, _| selected.contains(key));
        self.documents = documents;
        let obsolete: Vec<_> = self
            .sessions
            .iter()
            .filter(|(key, session)| {
                !wanted.contains_key(*key) || !session.client.workspace_authorized()
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in obsolete {
            if let Some(mut s) = self.sessions.remove(&key) {
                s.client.stop();
                emit(Self::status(&key, "Stopped", ""));
            }
        }
        for key in selected_keys {
            let (docs, workspace) = wanted.remove(&key).unwrap().authority();
            manager::check_cancel(cancel)?;
            if !self.sessions.contains_key(&key) && !self.failed.contains(&key) {
                if self.sessions.len() >= 8 {
                    emit(Self::status(
                        &key,
                        "Limited",
                        "At most eight language-server sessions can run per workspace.",
                    ));
                    continue;
                }
                emit(Self::status(&key, "Starting", ""));
                let registration = &registered
                    .iter()
                    .find(|r| r.id == key.0)
                    .unwrap()
                    .registration;
                let settings = ClientSettings {
                    configuration: registration.configuration.clone(),
                    initialization_options: registration
                        .initialization_options
                        .clone()
                        .unwrap_or_else(|| registration.configuration.clone()),
                    environment: registration.environment.clone(),
                    section: key.0.clone(),
                    workspace: workspace.clone(),
                };
                let started =
                    self.manager
                        .launch_checked(&key.0)
                        .and_then(|(launch, lease, image)| {
                            Client::start_owned(
                                launch,
                                lease,
                                image,
                                &key.1,
                                settings,
                                cancel,
                                self.processes.clone(),
                            )
                        });
                match started {
                    Ok(client) => {
                        self.sessions.insert(
                            key.clone(),
                            Session {
                                client,
                                protocol_language_id: registration.protocol_language_id.clone(),
                                features: registration.features.clone(),
                                priority: registration.priority,
                                documents: BTreeMap::new(),
                                diagnostics: BTreeMap::new(),
                            },
                        );
                        emit(Self::status(&key, "Running", ""));
                    }
                    Err(e) => {
                        if workspace.as_ref().is_some_and(|check| !check()) {
                            emit(Self::status(&key, "Stopped", &e));
                        } else {
                            self.failed.insert(key.clone());
                            emit(Self::status(&key, "Failed", &e));
                        }
                        continue;
                    }
                }
            }
            let Some(session) = self.sessions.get_mut(&key) else {
                continue;
            };
            if !session.client.workspace_authorized() {
                self.sessions.remove(&key);
                emit(Self::status(&key, "Stopped", WORKSPACE_TRUST_ENDED));
                continue;
            }
            session.client.update_workspace_authority(workspace);
            // Session and workspace snapshots share their immutable text.
            let docs = docs
                .into_iter()
                .map(|index| self.documents[index].clone())
                .collect();
            let encoding = session.client.encoding;
            let result = sync_session(session, docs, |document| {
                emit(Event::Diagnostics {
                    server: key.0.clone(),
                    root: key.1.clone(),
                    path: document.path.clone(),
                    revision: document.revision,
                    encoding,
                    items: vec![],
                });
            });
            session.diagnostics.retain(|path, (revision, _)| {
                session
                    .documents
                    .get(path)
                    .is_some_and(|d| d.revision == *revision)
            });
            if let Err(e) = result {
                let revoked = !session.client.workspace_authorized();
                self.sessions.remove(&key);
                if revoked {
                    emit(Self::status(&key, "Stopped", &e));
                } else {
                    self.failed.insert(key.clone());
                    emit(Self::status(&key, "Failed", &e));
                }
            }
        }
        Ok(())
    }
    fn poll(&mut self, emit: &impl Fn(Event) -> bool) {
        if self.grants.is_some() && self.authority_at.elapsed() >= Duration::from_millis(250) {
            self.authority_at = Instant::now();
            self.sessions.retain(|key, session| {
                if session.client.workspace_authorized() {
                    true
                } else {
                    emit(Self::status(key, "Stopped", WORKSPACE_TRUST_ENDED));
                    false
                }
            });
        }
        let mut failed = vec![];
        for (key, session) in &mut self.sessions {
            if let Err(e) = session.client.poll() {
                let logs = session
                    .client
                    .logs
                    .lock()
                    .map(|l| l.iter().cloned().collect())
                    .unwrap_or_default();
                emit(Event::Status(Status {
                    id: key.0.clone(),
                    root: key.1.clone(),
                    state: "Failed".into(),
                    detail: e,
                    logs,
                    configuration: None,
                }));
                failed.push(key.clone());
                continue;
            }
            while let Some(notification) = session.client.notifications.pop_front() {
                if !session.features.diagnostics && !session.features.quick_fixes {
                    continue;
                }
                let Ok(path) = text::path(&notification.uri) else {
                    continue;
                };
                let Some(document) = session.documents.get(&path).or_else(|| {
                    session
                        .documents
                        .values()
                        .find(|d| text::same_path(&d.path, &path))
                }) else {
                    continue;
                };
                if notification
                    .version
                    .is_some_and(|version| version != document.revision)
                {
                    continue;
                }
                let mut budget = 128 * 1024usize;
                let context = notification
                    .items
                    .iter()
                    .take(100)
                    .take_while(|(_, size)| {
                        if *size > budget {
                            return false;
                        }
                        budget -= *size;
                        true
                    })
                    .map(|(item, _)| item.clone())
                    .collect();
                session
                    .diagnostics
                    .insert(document.path.clone(), (document.revision, context));
                if session.features.diagnostics {
                    emit(Event::Diagnostics {
                        server: key.0.clone(),
                        root: key.1.clone(),
                        path: document.path.clone(),
                        revision: document.revision,
                        encoding: session.client.encoding,
                        items: notification
                            .items
                            .into_iter()
                            .map(|(item, _)| item)
                            .collect(),
                    });
                }
            }
        }
        for key in failed {
            self.sessions.remove(&key);
            self.failed.insert(key);
        }
    }
}
fn project_root(document: &Document, custom: &[String]) -> PathBuf {
    let markers: &[&str] = match document.language.as_str() {
        "rust" => &["Cargo.toml", "rust-project.json"],
        "c" | "cpp" | "cuda" => &["compile_commands.json", "compile_flags.txt", ".clangd"],
        "python" => &["pyproject.toml", "setup.py", "ruff.toml", ".ruff.toml"],
        "go" => &["go.work", "go.mod"],
        "lua" => &[".luarc.json", ".luarc.jsonc"],
        "toml" => &["tombi.toml", "taplo.toml", ".taplo.toml", "Cargo.toml"],
        "javascript" | "typescript" | "jsx" | "tsx" => {
            &["tsconfig.json", "jsconfig.json", "package.json"]
        }
        _ => &[],
    };
    let mut at = document.path.parent();
    while let Some(path) = at {
        if !path.starts_with(&document.root) {
            break;
        }
        let found = if custom.is_empty() {
            markers.iter().any(|marker| path.join(marker).exists())
        } else {
            custom.iter().any(|marker| path.join(marker).exists())
        };
        if found {
            return path.to_owned();
        }
        if path == document.root {
            break;
        }
        at = path.parent();
    }
    document.root.clone()
}
fn language_id(document: &Document) -> &str {
    let extension = document
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    match document.language.as_str() {
        "javascript" if extension.eq_ignore_ascii_case("jsx") => "javascriptreact",
        "typescript" if extension.eq_ignore_ascii_case("tsx") => "typescriptreact",
        "shell" => "shellscript",
        language => language,
    }
}
fn sync_session(
    session: &mut Session,
    documents: Vec<Document>,
    clear_diagnostics: impl Fn(&Document),
) -> Result<(), String> {
    let wanted: HashSet<_> = documents.iter().map(|d| d.path.clone()).collect();
    let closed: Vec<_> = session
        .documents
        .keys()
        .filter(|p| !wanted.contains(*p))
        .cloned()
        .collect();
    for path in closed {
        session.client.notify(
            "textDocument/didClose",
            json!({"textDocument":{"uri":text::uri(&path)?}}),
        )?;
        if let Some(document) = session.documents.remove(&path) {
            clear_diagnostics(&document);
        }
    }
    for document in documents {
        let uri = text::uri(&document.path)?;
        if session.documents.get(&document.path).is_some_and(|old| {
            old.language != document.language
                || document.revision < old.revision
                || (document.revision == old.revision
                    && !Arc::ptr_eq(&document.text, &old.text)
                    && document.text != old.text)
        }) {
            // A close/reopen can be coalesced into one workspace snapshot.
            // Start a new LSP lifecycle before an editor revision is reused;
            // didChange versions must increase within an open document.
            session
                .client
                .notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}))?;
            if let Some(previous) = session.documents.remove(&document.path) {
                clear_diagnostics(&previous);
            }
        }
        match session.documents.get(&document.path) {
            None => session.client.notify(
                "textDocument/didOpen",
                json!({"textDocument": {
                    "uri": uri,
                    "languageId": session.protocol_language_id.as_deref()
                        .unwrap_or_else(|| language_id(&document)),
                    "version": document.revision,
                    "text": &*document.text,
                }}),
            )?,
            Some(old) => {
                let sync = &session.client.capabilities["textDocumentSync"];
                if old.revision != document.revision {
                    let kind = sync
                        .as_u64()
                        .or_else(|| sync["change"].as_u64())
                        .unwrap_or(0);
                    if kind != 0 {
                        let change = if kind == 2 {
                            incremental_change(session.client.encoding, &old.text, &document.text)
                        } else {
                            json!({"text": &*document.text})
                        };
                        session.client.notify(
                            "textDocument/didChange",
                            json!({
                                "textDocument": {"uri": uri, "version": document.revision},
                                "contentChanges": [change],
                            }),
                        )?;
                    }
                }
                let save = &sync["save"];
                if !document.dirty
                    && (old.dirty || old.revision != document.revision)
                    && !save.is_null()
                    && save != false
                {
                    let mut params = json!({"textDocument": {"uri": uri}});
                    if save["includeText"] == true {
                        params["text"] = json!(&*document.text);
                    }
                    session.client.notify("textDocument/didSave", params)?;
                }
            }
        }
        session.documents.insert(document.path.clone(), document);
    }
    Ok(())
}

fn incremental_change(encoding: Encoding, before: &str, after: &str) -> Value {
    let (mut start, mut end, replacement) = crate::document::splice(before, after);
    let mut new_end = start + replacement.len();
    let boundary = hedit_protocol::text::boundary;
    // LSP coordinates cannot address the interior of CRLF. Include the
    // adjacent unchanged byte if the minimal splice splits either line ending.
    if !boundary(before, start) || !boundary(after, start) {
        start -= 1;
    }
    if !boundary(before, end) || !boundary(after, new_end) {
        end += 1;
        new_end += 1;
    }

    let start_position = advance_position(encoding, Position::default(), &before[..start]);
    let end_position = advance_position(encoding, start_position, &before[start..end]);
    json!({
        "range": {"start": start_position, "end": end_position},
        "text": &after[start..new_end],
    })
}

fn advance_position(encoding: Encoding, mut position: Position, text: &str) -> Position {
    let mut start = 0;
    for newline in memchr::memchr_iter(b'\n', text.as_bytes()) {
        start = newline + 1;
        position.line += 1;
    }
    if start != 0 {
        position.character = 0;
    }
    let tail = &text[start..];
    position.character += match encoding {
        Encoding::Utf8 => tail.len(),
        Encoding::Utf16 => tail.encode_utf16().count(),
        Encoding::Utf32 => tail.chars().count(),
    } as u32;
    position
}

/// Resolve encoded columns away from the UI before navigating to unopened files.
fn normalize_locations(
    value: &mut Value,
    encoding: Encoding,
    documents: &BTreeMap<PathBuf, Document>,
) -> Result<(), String> {
    let locations = match value {
        Value::Array(items) => items.as_mut_slice(),
        Value::Object(_) => std::slice::from_mut(value),
        _ => return Ok(()),
    };
    for location in locations.iter_mut().take(2000) {
        let uri = location["uri"]
            .as_str()
            .or_else(|| location["targetUri"].as_str());
        let Some(uri) = uri else { continue };
        let Ok(path) = text::path(uri) else { continue };
        let range = location
            .get("targetSelectionRange")
            .or_else(|| location.get("range"));
        let Some(range) = range else { continue };
        let Ok(range) = serde_json::from_value::<text::Range>(range.clone()) else {
            continue;
        };
        if encoding == Encoding::Utf16 {
            location["heditColumn16"] = json!(range.start.character as u64 + 1);
            continue;
        }
        let document = documents
            .get(&path)
            .or_else(|| documents.values().find(|d| text::same_path(&d.path, &path)));
        let loaded = if document.is_some() {
            None
        } else {
            crate::file_io::open_regular(&path)
                .and_then(|f| crate::file_io::read_bounded(f, MAX_DOCUMENT as u64))
                .ok()
                .and_then(|b| {
                    crate::text_encoding::decode(&b, crate::text_encoding::detect(&b))
                        .ok()
                        .map(|(text, _)| text)
                })
        };
        let source = document.map(|d| d.text.as_ref()).or(loaded.as_deref());
        let Some(source) = source else {
            location["heditInvalidPosition"] = json!(true);
            continue;
        };
        match encoding.byte(source, range.start) {
            Ok(byte) => {
                let start = source[..byte].rfind('\n').map_or(0, |n| n + 1);
                location["heditColumn16"] = json!(source[start..byte].encode_utf16().count() + 1);
            }
            Err(_) => location["heditInvalidPosition"] = json!(true),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn incremental_changes_encode_columns_and_keep_crlf_boundaries() {
        for (encoding, column) in [
            (Encoding::Utf8, 6),
            (Encoding::Utf16, 3),
            (Encoding::Utf32, 2),
        ] {
            let before = "head\r\n\u{e9}\u{1f600}old\r\n";
            let after = "head\r\n\u{e9}\u{1f600}new\r\n";
            let change = incremental_change(encoding, before, after);
            assert_eq!(
                change,
                json!({
                    "range": {
                        "start": {"line": 1, "character": column},
                        "end": {"line": 1, "character": column + 3},
                    },
                    "text": "new",
                })
            );

            for (before, after) in [
                ("left\r\nright", "left\r!\nright"),
                ("left\r!\nright", "left\r\nright"),
                ("left\r\nright", "left\nright"),
                ("left\r\nright", "left\r\nright"),
            ] {
                let change = incremental_change(encoding, before, after);
                let edit = text::TextEdit {
                    range: serde_json::from_value(change["range"].clone()).unwrap(),
                    new_text: change["text"].as_str().unwrap().to_owned(),
                };
                assert_eq!(text::apply(before, &[edit], encoding).unwrap(), after);
            }
        }
    }

    #[test]
    fn diagnostics_reject_negative_and_mismatched_versions_but_accept_unversioned_results() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        manager
            .configure(
                "fixture",
                Registration {
                    languages: vec!["rust".into()],
                    external: Some(super::super::tests::launch(&[])),
                    ..Registration::default()
                },
            )
            .unwrap();
        let mut worker = Worker {
            manager,
            sessions: HashMap::new(),
            documents: vec![],
            failed: HashSet::new(),
            stopped: HashSet::new(),
            processes: Arc::new(super::super::client::Processes::default()),
            grants: None,
            authority_at: Instant::now(),
        };
        let document = Document {
            path: dir.path().join("main.rs"),
            root: dir.path().into(),
            language: "rust".into(),
            revision: 0,
            text: "fo".into(),
            dirty: false,
        };
        let cancel = AtomicBool::new(false);
        worker
            .sync(vec![document.clone()], &cancel, &|_| true)
            .unwrap();
        for (version, accepted) in [
            (Some(json!(-1)), false),
            (Some(json!(1)), false),
            (Some(json!(0)), true),
            (Some(Value::Null), true),
            (None, true),
        ] {
            let mut params = json!({"uri":text::uri(&document.path).unwrap(),"diagnostics":[{"message":"version check"}]});
            if let Some(version) = &version {
                params["version"] = version.clone();
            }
            worker
                .sessions
                .values_mut()
                .next()
                .unwrap()
                .client
                .request("test/diagnostics", params, &cancel, Duration::from_secs(2))
                .unwrap();
            let events = RefCell::new(vec![]);
            worker.poll(&|e| {
                events.borrow_mut().push(e);
                true
            });
            let found = events.borrow().iter().any(|event| matches!(event, Event::Diagnostics{items,..} if items.iter().any(|d|d["message"]=="version check")));
            assert_eq!(found, accepted, "diagnostic version {version:?}");
        }
    }
    #[test]
    fn project_markers_respect_workspace_boundaries_and_protocol_language_ids() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir_all(root.join("nested/src")).unwrap();
        std::fs::create_dir(root.join("nested/.project")).unwrap();
        std::fs::write(directory.path().join("outside.marker"), "").unwrap();
        let mut document = Document {
            path: root.join("nested/src/component.JSX"),
            root: root.clone(),
            language: "javascript".into(),
            revision: 0,
            text: "".into(),
            dirty: false,
        };
        assert_eq!(
            project_root(&document, &[".project".into()]),
            root.join("nested")
        );
        assert_eq!(project_root(&document, &["outside.marker".into()]), root);
        assert_eq!(language_id(&document), "javascriptreact");
        document.path.set_extension("TSX");
        document.language = "typescript".into();
        assert_eq!(language_id(&document), "typescriptreact");
        document.language = "shell".into();
        assert_eq!(language_id(&document), "shellscript");
    }
}
