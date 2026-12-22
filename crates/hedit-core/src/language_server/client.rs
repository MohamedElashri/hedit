//! One stdio JSON-RPC session. All waits happen on a workspace worker.
use super::{
    error,
    manager::{check_cancel, Launch, ManagedImage},
    text::{self, Encoding},
    wire::{self, Limits},
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{atomic::AtomicBool, mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const DIAGNOSTIC_BYTES: usize = 256 * 1024;
const NOTIFICATION_BYTES: usize = 2 * 1024 * 1024;

pub(crate) struct DiagnosticNotification {
    pub uri: String,
    pub version: Option<u64>,
    pub items: Vec<(Value, usize)>,
    bytes: usize,
}

impl DiagnosticNotification {
    fn parse(value: Value) -> Option<Self> {
        let Value::Object(mut envelope) = value else {
            return None;
        };
        let Value::Object(mut params) = envelope.remove("params")? else {
            return None;
        };
        let Value::String(uri) = params.remove("uri")? else {
            return None;
        };
        if uri.len() > 8192 {
            return None;
        }
        let version = match params.remove("version") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64()?),
        };
        let Value::Array(values) = params.remove("diagnostics")? else {
            return None;
        };
        drop(params);
        let mut remaining = DIAGNOSTIC_BYTES;
        let items = values
            .into_iter()
            .take(1000)
            .filter_map(|item| {
                let bytes = serde_json::to_vec(&item).ok()?.len();
                if bytes > 8192 || bytes > remaining {
                    return None;
                }
                remaining -= bytes;
                Some((item, bytes))
            })
            .collect();
        let bytes = uri.len() + DIAGNOSTIC_BYTES - remaining;
        Some(Self {
            uri,
            version,
            items,
            bytes,
        })
    }

    fn enqueue(self, queue: &mut VecDeque<Self>) {
        queue.retain(|old| old.uri != self.uri);
        let mut bytes = queue.iter().map(|old| old.bytes).sum::<usize>() + self.bytes;
        while bytes > NOTIFICATION_BYTES || queue.len() >= 32 {
            bytes -= queue.pop_front().unwrap().bytes;
        }
        queue.push_back(self);
    }
}

fn configuration_items<'a>(
    params: &Value,
    configuration: &'a Value,
    section_name: &str,
) -> Result<Vec<&'a Value>, String> {
    let mut budget = Limits::BUILTIN.message_bytes() - 32 * 1024;
    let Some(items) = params["items"].as_array() else {
        return Ok(Vec::new());
    };
    let values = items
        .iter()
        .take(128)
        .map(|item| {
            let section = item["section"].as_str().unwrap_or("");
            let value = if section.is_empty() {
                configuration
            } else {
                let value = section.split('.').fold(configuration, |value, key| {
                    value.get(key).unwrap_or(&Value::Null)
                });
                if value.is_null() && section == section_name {
                    configuration
                } else {
                    value
                }
            };
            budget = budget
                .checked_sub(serde_json::to_vec(value).map_err(error)?.len() + 1)
                .ok_or("Language-server configuration reply exceeds its size limit.")?;
            Ok(value)
        })
        .collect::<Result<Vec<_>, String>>()?;
    wire::check_result_array(&values, Limits::BUILTIN).map_err(error)?;
    Ok(values)
}

/// The workspace owner can terminate children immediately when dropped, even
/// if its worker is waiting for a response. Reaping stays on the worker.
#[derive(Default)]
pub(crate) struct Processes {
    state: Mutex<ProcessState>,
}
#[derive(Default)]
struct ProcessState {
    groups: HashMap<u32, ProcessGroup>,
    closed: bool,
}

#[cfg(windows)]
use crate::windows_process::Job as ProcessGroup;

#[cfg(not(windows))]
struct ProcessGroup(u32);

#[cfg(not(windows))]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = rustix::process::Pid::from_raw(self.0 as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

impl Processes {
    fn add(&self, pid: u32, group: ProcessGroup) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err("Language-server service has stopped.".into());
        }
        state.groups.insert(pid, group);
        Ok(())
    }

    fn kill(&self, pid: u32) {
        let group = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .groups
            .remove(&pid);
        drop(group);
    }

    pub fn kill_all(&self) {
        let groups = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            std::mem::take(&mut state.groups)
        };
        drop(groups);
    }

    fn spawn(
        &self,
        mut command: Command,
        check_start: impl Fn() -> Result<(), String>,
        executable: &Path,
    ) -> Result<Child, String> {
        let launch_error = |e| format!("Cannot start {}: {e}", executable.display());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        let group = {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            ProcessGroup::kill_on_close().map_err(launch_error)?
        };
        check_start()?;
        let mut child = command.spawn().map_err(launch_error)?;
        let pid = child.id();
        #[cfg(not(windows))]
        let group = ProcessGroup(pid);
        let registered = (|| {
            #[cfg(windows)]
            let thread = {
                group.assign(&child).map_err(launch_error)?;
                let thread =
                    crate::windows_process::InitialThread::open(&child).map_err(launch_error)?;
                check_start()?;
                thread
            };
            self.add(pid, group)?;
            // The child can run only after the registry owns its job. A close
            // that races with launch drops the job and terminates the child.
            #[cfg(windows)]
            thread.resume().map_err(launch_error)?;
            Ok(())
        })();
        if let Err(e) = registered {
            self.kill(pid);
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(child)
    }
}
pub(crate) struct Client {
    child: Child,
    input: Option<mpsc::SyncSender<Vec<u8>>>,
    output: mpsc::Receiver<Result<Value, String>>,
    pub encoding: Encoding,
    pub capabilities: Value,
    pub notifications: VecDeque<DiagnosticNotification>,
    pub logs: Arc<std::sync::Mutex<VecDeque<String>>>,
    next: u64,
    configuration: Value,
    configuration_section: String,
    root: String,
    _lease: File,
    stopped: bool,
    processes: Arc<Processes>,
    workspace: Option<super::ExecutionLease>,
}
pub(crate) struct ClientSettings {
    pub configuration: Value,
    pub initialization_options: Value,
    pub environment: std::collections::BTreeMap<String, String>,
    pub section: String,
    pub workspace: Option<super::ExecutionLease>,
}
impl Client {
    #[cfg(test)]
    pub fn start(
        launch: Launch,
        lease: File,
        root: &Path,
        configuration: Value,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::start_owned(
            launch,
            lease,
            None,
            root,
            ClientSettings {
                initialization_options: configuration.clone(),
                configuration,
                environment: Default::default(),
                section: String::new(),
                workspace: None,
            },
            cancel,
            Arc::new(Processes::default()),
        )
    }
    pub fn start_owned(
        launch: Launch,
        lease: File,
        image: Option<ManagedImage>,
        root: &Path,
        settings: ClientSettings,
        cancel: &AtomicBool,
        processes: Arc<Processes>,
    ) -> Result<Self, String> {
        let root_uri = text::uri(root)?;
        let mut command = match image.as_ref() {
            Some(image) => image.command()?,
            None => Command::new(&launch.executable),
        };
        command
            .args(&launch.arguments)
            .envs(&settings.environment)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let check_start = || {
            check_cancel(cancel)?;
            if settings.workspace.as_ref().is_some_and(|check| !check()) {
                return Err(super::service::WORKSPACE_TRUST_ENDED.into());
            }
            Ok(())
        };
        let mut child = processes.spawn(command, check_start, &launch.executable)?;
        drop(image);
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let (input, rx) = mpsc::sync_channel::<Vec<u8>>(8);
        let (tx, output) = mpsc::sync_channel(8);
        let failures = tx.clone();
        std::thread::spawn(move || {
            let mut out = stdin;
            while let Ok(message) = rx.recv() {
                if let Err(e) = write_frame(&mut out, &message) {
                    let _ = failures.send(Err(e));
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_message(&mut reader) {
                    Ok(Some(value)) => {
                        if tx.send(Ok(value)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.send(Err("Language server closed its output.".into()));
                        break;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        let logs = Arc::new(std::sync::Mutex::new(VecDeque::new()));
        let log = logs.clone();
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            loop {
                match stderr.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let line = String::from_utf8_lossy(&buffer[..n]).into_owned();
                        if let Ok(mut logs) = log.lock() {
                            logs.push_back(line);
                            while logs.len() > 32 {
                                logs.pop_front();
                            }
                        }
                    }
                }
            }
        });
        let mut client = Self {
            child,
            input: Some(input),
            output,
            encoding: Encoding::Utf16,
            capabilities: Value::Null,
            notifications: VecDeque::new(),
            logs,
            next: 1,
            configuration: settings.configuration,
            configuration_section: settings.section,
            root: root_uri,
            _lease: lease,
            stopped: false,
            processes,
            workspace: settings.workspace,
        };
        let response=client.request("initialize",json!({"processId":std::process::id(),"clientInfo":{"name":"hedit","version":env!("CARGO_PKG_VERSION")},"rootUri":client.root,"workspaceFolders":[{"uri":client.root,"name":root.file_name().unwrap_or_default().to_string_lossy()}],"capabilities":{"general":{"positionEncodings":["utf-8","utf-16","utf-32"]},"workspace":{"configuration":true,"workspaceFolders":true,"applyEdit":false,"workspaceEdit":{"documentChanges":true,"resourceOperations":[]}}, "textDocument":{"inlayHint":{"dynamicRegistration":false},"semanticTokens":{
            "requests":{"full":true},
            "tokenTypes":super::text::SEMANTIC_TYPES,
            "tokenModifiers":["declaration","definition","readonly","static","deprecated","abstract","async","modification","documentation","defaultLibrary"],
            "formats":["relative"],
            "overlappingTokenSupport":false,
            "multilineTokenSupport":false
        },"synchronization":{"didSave":true},"publishDiagnostics":{"versionSupport":true},"completion":{"completionItem":{"snippetSupport":true,"insertReplaceSupport":false}},"signatureHelp":{"signatureInformation":{"documentationFormat":["plaintext"],"parameterInformation":{"labelOffsetSupport":true},"activeParameterSupport":true}},"hover":{"contentFormat":["plaintext"]},"definition":{"linkSupport":true},"rename":{"prepareSupport":false},"codeAction":{"codeActionLiteralSupport":{"codeActionKind":{"valueSet":["quickfix"]}},"isPreferredSupport":true,"disabledSupport":true}}},"initializationOptions":settings.initialization_options}),cancel,Duration::from_secs(30))?;
        client.encoding = Encoding::parse(response["capabilities"]["positionEncoding"].as_str())?;
        client.capabilities = response["capabilities"].clone();
        client.notify("initialized", json!({}))?;
        client.notify(
            "workspace/didChangeConfiguration",
            json!({"settings":client.configuration}),
        )?;
        Ok(client)
    }
    pub fn supported(&self, capability: &str) -> bool {
        self.capabilities
            .get(capability)
            .is_some_and(|v| !v.is_null() && v != false)
    }
    pub fn workspace_authorized(&self) -> bool {
        self.workspace.as_ref().is_none_or(|check| check())
    }

    pub fn update_workspace_authority(&mut self, workspace: Option<super::ExecutionLease>) {
        self.workspace = workspace;
    }

    fn check_workspace(&self) -> Result<(), String> {
        if self.workspace_authorized() {
            Ok(())
        } else {
            Err(super::service::WORKSPACE_TRUST_ENDED.into())
        }
    }

    fn send(&self, value: Value) -> Result<(), String> {
        let sender = self.input.as_ref().ok_or("Language server has stopped.")?;
        let mut message = wire::encode(&value, Limits::BUILTIN).map_err(error)?;
        drop(value);
        let started = Instant::now();
        loop {
            self.check_workspace()?;
            match sender.try_send(message) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err("Language-server input disconnected.".into())
                }
                Err(mpsc::TrySendError::Full(value)) => {
                    if started.elapsed() > Duration::from_secs(2) {
                        return Err("Language-server input remained blocked.".into());
                    }
                    message = value;
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
    pub fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
    }
    pub fn request(
        &mut self,
        method: &str,
        params: Value,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let start = Instant::now();
        loop {
            self.check_workspace()?;
            if let Err(e) = check_cancel(cancel) {
                let _ = self.notify("$/cancelRequest", json!({"id":id}));
                return Err(e);
            }
            if start.elapsed() >= timeout {
                let _ = self.notify("$/cancelRequest", json!({"id":id}));
                return Err(format!("Language server timed out answering {method}."));
            }
            match self.output.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(value)) => {
                    self.check_workspace()?;
                    if value["id"] == id && value.get("method").is_none() {
                        if let Some(e) = value.get("error") {
                            return Err(format!(
                                "Language server: {}",
                                e["message"]
                                    .as_str()
                                    .unwrap_or("request failed")
                                    .chars()
                                    .take(4096)
                                    .collect::<String>()
                            ));
                        }
                        return value
                            .get("result")
                            .cloned()
                            .ok_or("Invalid JSON-RPC response.".into());
                    }
                    self.incoming(value)?;
                }
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Language server disconnected.".into())
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.child.try_wait().map_err(error)?.is_some() {
                        return Err("Language server exited.".into());
                    }
                }
            }
        }
    }
    fn incoming(&mut self, value: Value) -> Result<(), String> {
        if let Some(method) = value["method"].as_str() {
            if let Some(id) = value.get("id") {
                let response = match method {
                    "workspace/configuration" => {
                        match configuration_items(
                            &value["params"],
                            &self.configuration,
                            &self.configuration_section,
                        ) {
                            Ok(items) => json!({"jsonrpc":"2.0","id":id,"result":items}),
                            Err(message) => {
                                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":message}})
                            }
                        }
                    }
                    "workspace/workspaceFolders" => {
                        json!({"jsonrpc":"2.0","id":id,"result":[{"uri":self.root,"name":"workspace"}]})
                    }
                    "workspace/applyEdit" => {
                        json!({"jsonrpc":"2.0","id":id,"result":{"applied":false,"failureReason":"Unsolicited workspace edits are not supported."}})
                    }
                    "window/workDoneProgress/create" => {
                        json!({"jsonrpc":"2.0","id":id,"result":null})
                    }
                    _ => {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Client method is not supported"}})
                    }
                };
                self.send(response)?;
            } else if method == "textDocument/publishDiagnostics" {
                if let Some(notification) = DiagnosticNotification::parse(value) {
                    notification.enqueue(&mut self.notifications);
                }
            } else if matches!(method, "window/logMessage" | "window/showMessage") {
                if let Some(message) = value["params"]["message"].as_str() {
                    if let Ok(mut logs) = self.logs.lock() {
                        logs.push_back(message.chars().take(2048).collect());
                        while logs.len() > 32 {
                            logs.pop_front();
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<(), String> {
        for _ in 0..32 {
            match self.output.try_recv() {
                Ok(Ok(value)) => self.incoming(value)?,
                Ok(Err(e)) => return Err(e),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("Language server disconnected.".into())
                }
            }
        }
        if self.child.try_wait().map_err(error)?.is_some() {
            return Err("Language server exited.".into());
        }
        Ok(())
    }
    pub fn stop(&mut self) {
        // The worker attempts graceful shutdown, then always reaps the child.
        let cancel = AtomicBool::new(false);
        let _ = self.request("shutdown", Value::Null, &cancel, Duration::from_millis(300));
        let _ = self.notify("exit", Value::Null);
        self.kill();
    }
    fn kill(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.input.take();
        self.processes.kill(self.child.id());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.kill();
    }
}

pub(crate) fn read_message(reader: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut header = Vec::new();
    loop {
        let before = header.len();
        let n = reader
            .take(8193 - before as u64)
            .read_until(b'\n', &mut header)
            .map_err(error)?;
        if n == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err("Truncated LSP header.".into())
            };
        }
        if header.len() > 8192 || !header[before..].ends_with(b"\r\n") {
            return Err("Invalid or oversized LSP header.".into());
        }
        if &header[before..] == b"\r\n" {
            break;
        }
    }
    let length = wire::content_length(&header, Limits::BUILTIN).map_err(error)?;
    let mut data = vec![0; length];
    reader.read_exact(&mut data).map_err(error)?;
    wire::parse_json(&data, Limits::BUILTIN)
        .map(Some)
        .map_err(error)
}
fn write_frame(out: &mut impl Write, frame: &[u8]) -> Result<(), String> {
    out.write_all(frame).map_err(error)?;
    out.flush().map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_retain_the_latest_uri_under_the_aggregate_limit() {
        let diagnostic = json!({"message": "a".repeat(4096)});
        let envelope = |index| {
            json!({"params":{
                "uri":format!("file:///workspace/{index}"),
                "version":index,
                "diagnostics":vec![diagnostic.clone(); 64],
            }})
        };
        let mut queue = VecDeque::new();
        for index in 0..10 {
            DiagnosticNotification::parse(envelope(index))
                .unwrap()
                .enqueue(&mut queue);
        }
        assert!(queue.iter().map(|item| item.bytes).sum::<usize>() <= NOTIFICATION_BYTES);
        assert!(queue.len() < 10);
        DiagnosticNotification::parse(json!({"params":{
            "uri":"file:///workspace/9",
            "version":10,
            "diagnostics":[],
        }}))
        .unwrap()
        .enqueue(&mut queue);
        assert_eq!(
            queue
                .iter()
                .filter(|item| item.uri == "file:///workspace/9")
                .count(),
            1
        );
        let last = queue.back().unwrap();
        assert_eq!(last.version, Some(10));
        assert!(last.items.is_empty());
    }

    #[test]
    fn configuration_reply_checks_repeated_values_before_building_the_envelope() {
        let configuration = json!({"language":{"value":"x".repeat(200 * 1024)}});
        let its_section = json!({"items":[{"section":"language"}]});
        assert_eq!(
            configuration_items(&its_section, &configuration, "").unwrap(),
            vec![&configuration["language"]]
        );
        let many = json!({"items":vec![json!({}); 128]});
        assert!(configuration_items(&many, &configuration, "")
            .unwrap_err()
            .contains("size limit"));

        let many_nodes = json!({"values":vec![Value::Null; 4096]});
        assert!(configuration_items(&many, &many_nodes, "").is_err());
    }
}
