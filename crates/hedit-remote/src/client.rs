//! Explicit OpenSSH arguments and a memory-only client with an RPC deadline.
use crate::protocol::{self, Envelope, Error, Reply, Request, Response, Result, VERSION};
mod routing;
pub use routing::Routing;
use std::{
    collections::VecDeque,
    ops::Range,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, SyncSender},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SshTarget {
    pub host: String,
    pub user: Option<String>,
    /// Zero inherits Port from OpenSSH configuration (or OpenSSH's default).
    pub port: u16,
    /// Explicitly trusted local configuration, never read from a workspace.
    pub config: Option<PathBuf>,
    /// Opt in to approved routing options from the selected local SSH config.
    #[serde(default, skip_serializing_if = "Routing::is_default")]
    pub routing: Routing,
    /// Trusted executable and private state on the host.
    pub helper: String,
    pub state: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupInfo {
    pub version: String,
    pub uid: u32,
    pub home: String,
    pub root: String,
    pub helper: String,
    pub state: String,
}
// Advance when an installed helper can no longer serve this editor's wire protocol.
// Managed setup must replace cached helpers that still serve the old wire version.
pub const SETUP_VERSION: u32 = 12;
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(120);
const RPC_TIMEOUT: Duration = Duration::from_secs(15);
// At 20 Mbps the 100 ms bandwidth-delay product is about 250 kB. Six
// base64-encoded chunks keep that link busy while bounding the bytes that
// can be ahead of an edit or terminal reply.
const NOTEBOOK_DOWNLOAD_WINDOW: usize = 6;

fn quote(s: &str) -> Result<String> {
    if s.contains(['\0', '\n', '\r']) || !s.starts_with('/') {
        return Err(Error::Permission);
    }
    Ok(format!("'{}'", s.replace('\'', "'\\''")))
}

impl SshTarget {
    pub fn validate_settings(&self, managed: bool) -> Result<()> {
        self.base_command(false)?;
        if !managed {
            self.bridge_command()?;
        }
        Ok(())
    }

    pub fn command(&self) -> Result<Command> {
        self.command_with_auth(false)
    }

    pub fn command_with_auth(&self, interactive: bool) -> Result<Command> {
        self.command_for_with_auth(&self.bridge_command()?, interactive)
    }

    fn bridge_command(&self) -> Result<String> {
        Ok(format!(
            "exec {} bridge --state {}",
            quote(&self.helper)?,
            quote(&self.state)?
        ))
    }

    /// Run application-owned bootstrap code using exactly the RPC SSH policy.
    /// Callers must quote any data interpolated into the remote command.
    pub fn command_for(&self, remote_command: &str) -> Result<Command> {
        self.command_for_with_auth(remote_command, false)
    }

    /// Allow keyboard-interactive SSH only when the caller supplies a local
    /// askpass program. The remaining transport policy is identical.
    pub fn command_for_with_auth(
        &self,
        remote_command: &str,
        interactive: bool,
    ) -> Result<Command> {
        self.command_for_detailed(remote_command, interactive)
            .map_err(|_| Error::Permission)
    }

    pub fn command_for_detailed(
        &self,
        remote_command: &str,
        interactive: bool,
    ) -> std::result::Result<Command, String> {
        let plan = routing::Plan::resolve(self, interactive, false)?;
        let mut command = self.routed_command(interactive, &plan)?;
        Self::disable_control(&mut command);
        self.destination(&mut command);
        command.arg(remote_command);
        Ok(command)
    }

    fn routed_command(
        &self,
        interactive: bool,
        plan: &routing::Plan,
    ) -> std::result::Result<Command, String> {
        let mut command = self
            .base_command(interactive)
            .map_err(|error| error.to_string())?;
        self.set_proxy(&mut command, plan.proxy.as_deref());
        command.args(["-o", "ClearAllForwardings=yes", "-T"]);
        Ok(command)
    }

    fn disable_control(command: &mut Command) {
        command.args(["-o", "ControlMaster=no", "-o", "ControlPath=none"]);
    }

    fn set_proxy(&self, command: &mut Command, proxy: Option<&str>) {
        // An application-generated ssh -W command keeps the same verification
        // policy on every hop. The configured ProxyCommand is never inherited.
        command
            .arg("-o")
            .arg(format!("ProxyCommand={}", proxy.unwrap_or("none")));
        command.args(["-o", "ProxyJump=none", "-o", "ProxyUseFdpass=no"]);
    }

    fn base_command(&self, interactive: bool) -> Result<Command> {
        if self.host.is_empty()
            || self.host.starts_with('-')
            || self.host.len() > 253
            || !self
                .host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
        {
            return Err(Error::Permission);
        }
        if self.user.as_ref().is_some_and(|u| {
            u.is_empty()
                || u.starts_with('-')
                || u.len() > 128
                || !u
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }) {
            return Err(Error::Permission);
        }
        #[cfg(unix)]
        let exe = PathBuf::from("/usr/bin/ssh");
        #[cfg(windows)]
        let exe = PathBuf::from(std::env::var_os("SystemRoot").ok_or(Error::Unavailable)?)
            .join("System32/OpenSSH/ssh.exe");
        let mut command = Command::new(exe);
        #[cfg(unix)]
        command.current_dir("/");
        #[cfg(windows)]
        command.current_dir(std::env::temp_dir());
        command.arg("-o").arg(if interactive {
            "BatchMode=no"
        } else {
            "BatchMode=yes"
        });
        if interactive {
            command.arg("-o").arg("NumberOfPasswordPrompts=1");
        }
        for option in [
            "StrictHostKeyChecking=yes",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ForwardX11Trusted=no",
            "GSSAPIDelegateCredentials=no",
            "PermitLocalCommand=no",
            "ControlPersist=no",
            "ForkAfterAuthentication=no",
            "StdinNull=no",
            "RemoteCommand=none",
            "RequestTTY=no",
            "Tunnel=no",
            "EscapeChar=none",
            "ServerAliveInterval=5",
            "ServerAliveCountMax=3",
            "ConnectTimeout=10",
            "ConnectionAttempts=1",
            "UpdateHostKeys=no",
            "GatewayPorts=no",
            "LogLevel=ERROR",
        ] {
            command.arg("-o").arg(option);
        }
        if let Some(config) = &self.config {
            if !config.is_absolute() {
                return Err(Error::Permission);
            }
            command.arg("-F").arg(config);
        }
        // Do not transmit editor/tool environment secrets through inherited SendEnv.
        let allowed = [
            "HOME",
            "USER",
            "LOGNAME",
            "SSH_AUTH_SOCK",
            "SystemRoot",
            "WINDIR",
            "PATH",
        ];
        let environment: Vec<_> = allowed
            .into_iter()
            .filter_map(|key| std::env::var_os(key).map(|v| (key, v)))
            .collect();
        command.env_clear().envs(environment).env("LC_ALL", "C");
        Ok(command)
    }

    fn destination(&self, command: &mut Command) {
        if self.port != 0 {
            command.arg("-p").arg(self.port.to_string());
        }
        if let Some(user) = &self.user {
            command.arg("-l").arg(user);
        }
        command.arg("--").arg(&self.host);
    }
}

struct Job {
    first_id: u64,
    frames: Vec<Vec<u8>>,
    reply: SyncSender<Result<Response>>,
}

struct Replies {
    rx: mpsc::Receiver<Result<Response>>,
    sent_at: Instant,
}

impl Replies {
    fn recv(&self, deadline: Duration) -> Result<Result<Response>> {
        let reply = self
            .rx
            .recv_timeout(deadline.saturating_sub(self.sent_at.elapsed()))
            .map_err(|_| Error::Unavailable)?;
        match reply {
            Err(error @ (Error::Protocol | Error::Unavailable | Error::IncompatibleVersion(_))) => {
                Err(error)
            }
            reply => Ok(reply),
        }
    }
}

enum DownloadReply {
    Chunk(Replies),
    Controls(Replies, usize),
}

/// Up to two small, ordered requests can share a bulk download window.
pub trait DownloadSchedule {
    fn take_controls(&mut self) -> Vec<Request>;
    fn complete_controls(&mut self, replies: Vec<Result<Response>>);
}
pub struct Client {
    forwards: Option<routing::Forwards>,
    child: Child,
    tx: Option<SyncSender<Job>>,
    worker: Option<thread::JoinHandle<()>>,
    next: u64,
    deadline: Duration,
    failed: bool,
    notebook_projection: Option<bool>,
    diagnostics: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}
impl Client {
    pub fn connect(target: &SshTarget) -> Result<Self> {
        Self::spawn(target.command()?)
    }

    pub fn connect_detailed(target: &SshTarget) -> std::result::Result<Self, String> {
        Self::connect_with_session(target).map(|(client, _)| client)
    }

    /// Connect and return the recovery session from the validated handshake.
    pub fn connect_with_session(target: &SshTarget) -> std::result::Result<(Self, String), String> {
        Self::connect_with_session_using(target, false, |_| Ok(()))
    }

    pub fn connect_with_session_using(
        target: &SshTarget,
        interactive: bool,
        configure: impl FnOnce(&mut Command) -> std::result::Result<(), String>,
    ) -> std::result::Result<(Self, String), String> {
        let bridge = target.bridge_command().map_err(|error| error.to_string())?;
        let plan = routing::Plan::resolve(target, interactive, true)?;
        let mut command = target.routed_command(interactive, &plan)?;
        let mut forwards = plan.prepare_forwards(&mut command)?;
        if forwards.is_none() {
            SshTarget::disable_control(&mut command);
        }
        target.destination(&mut command);
        command.arg(bridge);
        configure(&mut command)?;
        let timeout = if interactive {
            AUTH_TIMEOUT
        } else {
            RPC_TIMEOUT
        };
        let (mut client, session) = Self::spawn_with_session(command, timeout)?;
        if let Some(forwards) = &mut forwards {
            forwards.activate(&target.host)?;
        }
        client.forwards = forwards;
        Ok((client, session))
    }

    /// Connect an already configured SSH process. Only authentication and
    /// Hello use the supplied deadline.
    pub fn spawn_with_session(
        command: Command,
        authentication_timeout: Duration,
    ) -> std::result::Result<(Self, String), String> {
        let mut client = Self::spawn_transport(command).map_err(|e| e.to_string())?;
        client.deadline = authentication_timeout;
        let session = client
            .handshake()
            .map_err(|e| format!("{e}: {}", client.diagnostics().trim()))?;
        client.deadline = RPC_TIMEOUT;
        Ok((client, session))
    }
    pub fn spawn(command: Command) -> Result<Self> {
        let mut client = Self::spawn_transport(command)?;
        client.handshake()?;
        Ok(client)
    }
    fn spawn_transport(mut command: Command) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| Error::Unavailable)?;
        let mut input = child.stdin.take().ok_or(Error::Unavailable)?;
        let mut output = child.stdout.take().ok_or(Error::Unavailable)?;
        // Drain stderr for the lifetime of SSH, retaining only a bounded tail.
        // A full pipe must never stall the protocol or the child shutdown path.
        let diagnostics = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let tail = diagnostics.clone();
        let mut stderr = child.stderr.take().ok_or(Error::Unavailable)?;
        thread::spawn(move || {
            use std::io::Read;
            let mut chunk = [0; 1024];
            while let Ok(n) = stderr.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let mut bytes = tail.lock().unwrap();
                bytes.extend_from_slice(&chunk[..n]);
                let remove = bytes.len().saturating_sub(8192);
                bytes.drain(..remove);
            }
        });
        let (tx, rx) = mpsc::sync_channel::<Job>(NOTEBOOK_DOWNLOAD_WINDOW + 1);
        let (read, reads) = mpsc::sync_channel(NOTEBOOK_DOWNLOAD_WINDOW + 1);
        // Register each batch's expected replies before writing. A bulk
        // reader can send the next request while earlier replies are in flight.
        thread::spawn(move || {
            for Job {
                first_id,
                frames,
                reply,
            } in rx
            {
                let ids = first_id..first_id + frames.len() as u64;
                if read.send((ids, reply)).is_err()
                    || frames
                        .iter()
                        .any(|frame| protocol::write_encoded_frame(&mut input, frame).is_err())
                {
                    break;
                }
            }
        });
        let worker = thread::spawn(move || {
            for (ids, responses) in reads {
                let result = (|| {
                    for id in ids {
                        let reply: Reply = protocol::read_frame(&mut output)
                            .map_err(|_| Error::Protocol)?
                            .ok_or(Error::Unavailable)?;
                        if reply.id != id {
                            return Err(Error::Protocol);
                        }
                        if reply.version != VERSION {
                            return Err(Error::IncompatibleVersion(reply.version));
                        }
                        if responses.send(reply.result).is_err() {
                            return Err(Error::Unavailable);
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    let _ = responses.send(Err(error));
                    break;
                }
            }
        });
        Ok(Self {
            forwards: None,
            child,
            tx: Some(tx),
            worker: Some(worker),
            next: 0,
            deadline: RPC_TIMEOUT,
            failed: false,
            notebook_projection: None,
            diagnostics,
        })
    }
    fn handshake(&mut self) -> Result<String> {
        let Response::Hello {
            session,
            version: VERSION,
            max_frame: protocol::MAX_FRAME,
            ..
        } = self.call(Request::Hello {})?
        else {
            return Err(Error::Protocol);
        };
        Ok(session)
    }

    pub fn disconnect(&mut self) {
        self.failed = true;
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.forwards.take();
    }
    pub fn is_failed(&self) -> bool {
        self.failed
    }
    pub fn forwarded_ports(&self) -> Vec<u16> {
        self.forwards
            .iter()
            .flat_map(routing::Forwards::ports)
            .collect()
    }
    /// Memory only; never write SSH diagnostics into document recovery.
    pub fn diagnostics(&self) -> String {
        String::from_utf8_lossy(&self.diagnostics.lock().unwrap())
            .chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .collect()
    }
    pub fn call(&mut self, request: Request) -> Result<Response> {
        self.call_scheduled(request, None)
    }

    pub fn supports_notebook_projection(&mut self) -> Result<bool> {
        if let Some(supported) = self.notebook_projection {
            return Ok(supported);
        }
        // Document IDs start at one. Old helpers safely report Missing for
        // the reserved zero ID without encountering an unknown request.
        let supported = match self.call(Request::Content { document: 0 }) {
            Ok(Response::Pong {}) => true,
            Err(Error::Missing) => false,
            Err(error) => return Err(error),
            Ok(_) => return Err(Error::Protocol),
        };
        self.notebook_projection = Some(supported);
        Ok(supported)
    }

    /// Share a read-only request and its download windows with small controls.
    /// Uploads retain their exclusive host slot.
    pub fn call_scheduled(
        &mut self,
        request: Request,
        mut schedule: Option<&mut dyn DownloadSchedule>,
    ) -> Result<Response> {
        let content = match &request {
            Request::Content { document } => Some(*document),
            _ => None,
        };
        let response = if let Ok(frame) = encode_request(self.next, &request) {
            let requests = Self::controls(&mut schedule);
            let controls = 1..1 + requests.len();
            self.exchange(Some(frame), requests, controls, &mut schedule)?
                .pop()
                .ok_or(Error::Protocol)??
        } else {
            let bytes =
                protocol::encode_limit(&request, protocol::MAX_VALUE).map_err(|_| Error::Limit)?;
            let Response::Upload { id } = self.frame(Request::UploadStart {
                length: bytes.len() as u64,
            })?
            else {
                return Err(Error::Protocol);
            };
            for window in bytes
                .chunks(protocol::CHUNK_BYTES)
                .collect::<Vec<_>>()
                .chunks(4)
            {
                self.frames(
                    window
                        .iter()
                        .map(|chunk| Request::UploadWrite {
                            id,
                            bytes: chunk.to_vec(),
                        })
                        .collect(),
                )?;
            }
            self.frame(Request::UploadRun { id })?
        };
        match response {
            Response::ContentTransfer { info, id } => {
                if Some(info.document) != content {
                    return Err(Error::Protocol);
                }
                let notebook =
                    info.is_notebook() && info.bytes > (4 * protocol::CHUNK_BYTES) as u64;
                let bytes = if notebook {
                    self.download_notebook(id, info.bytes, &mut schedule)?
                } else {
                    self.download(id, info.bytes, protocol::MAX_DOCUMENT, 4, &mut schedule)?
                };
                let text = String::from_utf8(bytes).map_err(|_| Error::Protocol)?;
                Ok(Response::Buffer { info, text })
            }
            Response::Transfer { id, length } => {
                let window = if schedule.is_some() { 3 } else { 4 };
                let bytes =
                    self.download(id, length, protocol::MAX_VALUE, window, &mut schedule)?;
                let result = serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?;
                if matches!(
                    result,
                    Response::Transfer { .. } | Response::ContentTransfer { .. }
                ) {
                    return Err(Error::Protocol);
                }
                Ok(result)
            }
            response => Ok(response),
        }
    }

    fn controls(schedule: &mut Option<&mut dyn DownloadSchedule>) -> Vec<Request> {
        schedule
            .as_deref_mut()
            .map_or_else(Vec::new, DownloadSchedule::take_controls)
    }

    fn download(
        &mut self,
        id: u64,
        length: u64,
        limit: usize,
        window: usize,
        schedule: &mut Option<&mut dyn DownloadSchedule>,
    ) -> Result<Vec<u8>> {
        let length = usize::try_from(length).map_err(|_| Error::Limit)?;
        if length == 0 || length > limit {
            return Err(Error::Limit);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| Error::Limit)?;
        while bytes.len() < length {
            let mut requests = Self::controls(schedule);
            let controls = requests.len();
            // Controls precede data and share the same bounded batch.
            requests.extend(
                (bytes.len()..length)
                    .step_by(protocol::CHUNK_BYTES)
                    .take(window.saturating_sub(controls))
                    .map(|offset| Request::Download {
                        id,
                        offset: offset as u64,
                    }),
            );
            for response in self.exchange(None, requests, 0..controls, schedule)? {
                append_chunk(&mut bytes, length, response?)?;
            }
        }
        Ok(bytes)
    }

    fn download_notebook(
        &mut self,
        id: u64,
        length: u64,
        schedule: &mut Option<&mut dyn DownloadSchedule>,
    ) -> Result<Vec<u8>> {
        let length = usize::try_from(length).map_err(|_| Error::Limit)?;
        if length == 0 || length > protocol::MAX_DOCUMENT {
            return Err(Error::Limit);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| Error::Limit)?;
        let mut pending = VecDeque::new();
        let mut next = 0;
        let mut chunks = 0;
        let mut controls = 0;
        let result = (|| {
            while bytes.len() < length || !pending.is_empty() {
                if controls == 0 && next < length {
                    let requests = Self::controls(schedule);
                    controls = requests.len();
                    if controls > 2 {
                        return Err(Error::Limit);
                    }
                    if controls != 0 {
                        pending.push_back(DownloadReply::Controls(
                            self.queue(None, requests)?,
                            controls,
                        ));
                    }
                }
                while chunks < NOTEBOOK_DOWNLOAD_WINDOW && next < length {
                    let replies = self.queue(
                        None,
                        vec![Request::Download {
                            id,
                            offset: next as u64,
                        }],
                    )?;
                    pending.push_back(DownloadReply::Chunk(replies));
                    next += protocol::CHUNK_BYTES;
                    chunks += 1;
                }
                match pending.pop_front().ok_or(Error::Protocol)? {
                    DownloadReply::Chunk(replies) => {
                        append_chunk(&mut bytes, length, replies.recv(self.deadline)??)?;
                        chunks -= 1;
                    }
                    DownloadReply::Controls(replies, count) => {
                        let replies = (0..count)
                            .map(|_| replies.recv(self.deadline))
                            .collect::<Result<Vec<_>>>()?;
                        schedule.as_deref_mut().unwrap().complete_controls(replies);
                        controls = 0;
                    }
                }
            }
            Ok(bytes)
        })();
        if let Err(error) = result {
            // Unread replies belong to this window. Closing the transport
            // also leaves unconfirmed edits eligible for journal replay.
            self.failed = true;
            let _ = self.child.kill();
            if controls != 0 {
                schedule
                    .as_deref_mut()
                    .unwrap()
                    .complete_controls(vec![Err(error); controls]);
            }
        }
        result
    }
    fn frame(&mut self, request: Request) -> Result<Response> {
        self.frames(vec![request])?.pop().ok_or(Error::Protocol)
    }
    fn frames(&mut self, requests: Vec<Request>) -> Result<Vec<Response>> {
        self.exchange(None, requests, 0..0, &mut None)?
            .into_iter()
            .collect()
    }

    fn queue(&mut self, first: Option<Vec<u8>>, requests: Vec<Request>) -> Result<Replies> {
        if self.failed {
            return Err(Error::Unavailable);
        }
        let count = requests.len() + usize::from(first.is_some());
        if !(1..=4).contains(&count) {
            return Err(Error::Limit);
        }
        let first_id = self.next;
        let next = first_id.checked_add(count as u64).ok_or(Error::Limit)?;
        let mut frames = Vec::with_capacity(count);
        frames.extend(first);
        let remaining_ids = first_id + frames.len() as u64..next;
        for (id, request) in remaining_ids.zip(requests) {
            frames.push(encode_request(id, &request).map_err(|_| Error::Limit)?);
        }
        self.next = next;
        let (tx, rx) = mpsc::sync_channel(count);
        self.tx
            .as_ref()
            .ok_or(Error::Unavailable)?
            .try_send(Job {
                first_id,
                frames,
                reply: tx,
            })
            .map_err(|_| Error::Busy)?;
        Ok(Replies {
            rx,
            sent_at: Instant::now(),
        })
    }

    fn exchange(
        &mut self,
        first: Option<Vec<u8>>,
        requests: Vec<Request>,
        control_range: Range<usize>,
        schedule: &mut Option<&mut dyn DownloadSchedule>,
    ) -> Result<Vec<Result<Response>>> {
        let total = requests.len() + usize::from(first.is_some());
        let mut controls = control_range.len();
        let result = (|| {
            if controls > 2 {
                return Err(Error::Limit);
            }
            let replies = self.queue(first, requests)?;
            let mut responses = Vec::new();
            let mut control_replies = Vec::new();
            for index in 0..total {
                let reply = replies.recv(self.deadline)?;
                if control_range.contains(&index) {
                    control_replies.push(reply);
                    // Report receipts before the rest of the window arrives.
                    if control_replies.len() == controls {
                        schedule
                            .as_deref_mut()
                            .unwrap()
                            .complete_controls(std::mem::take(&mut control_replies));
                        controls = 0;
                    }
                } else {
                    responses.push(reply);
                }
            }
            Ok(responses)
        })();
        if let Err(error) = result {
            if matches!(
                error,
                Error::Protocol | Error::Unavailable | Error::IncompatibleVersion(_)
            ) {
                self.failed = true;
                let _ = self.child.kill();
            }
            if controls > 0 {
                schedule
                    .as_deref_mut()
                    .unwrap()
                    .complete_controls(vec![Err(error); controls]);
            }
        }
        result
    }
}

fn encode_request(id: u64, request: &Request) -> std::io::Result<Vec<u8>> {
    protocol::encode(&Envelope {
        version: VERSION,
        id,
        request,
    })
}

fn append_chunk(bytes: &mut Vec<u8>, length: usize, reply: Response) -> Result<()> {
    let Response::Bytes { bytes: chunk, done } = reply else {
        return Err(Error::Protocol);
    };
    let remaining = length.checked_sub(bytes.len()).ok_or(Error::Protocol)?;
    if remaining == 0
        || chunk.len() != remaining.min(protocol::CHUNK_BYTES)
        || done != (chunk.len() == remaining)
    {
        return Err(Error::Protocol);
    }
    bytes.extend_from_slice(&chunk);
    Ok(())
}

impl Drop for Client {
    fn drop(&mut self) {
        self.tx.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(worker) = self.worker.take() {
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fake_command(mode: &str) -> Command {
        let program = r#"
import sys,json,struct,time
def request():
    h=sys.stdin.buffer.read(4)
    n=struct.unpack('>I',h)[0]
    return json.loads(sys.stdin.buffer.read(n))
def reply(i,body):
    b=json.dumps(dict(version=wire_version,id=i,result=dict(Ok=body))).encode()
    sys.stdout.buffer.write(struct.pack('>I',len(b))+b);sys.stdout.buffer.flush()
r=request();wire_version=r['version'];mode=sys.argv[1]
assert r['request']['op']=='hello'
if mode=='old_wire':
    wire_version -= 1
reply(r['id'],dict(kind='hello',version=wire_version,max_frame=42 if mode=='wrong_frame' else 65536,session='a'*64,worker_pid=1))
if mode=='wrong_frame':sys.exit(0)
r=request()
if mode=='hello_once':
    assert r['id']==1 and r['request']['op']=='ping'
    reply(r['id'],dict(kind='pong'))
    sys.exit(0)
if mode in ('compact_notebook', 'legacy_notebook'):
    assert r['request'] == dict(op='content',document=0)
    if mode=='compact_notebook':
        reply(r['id'],dict(kind='pong'))
    else:
        body=json.dumps(dict(version=wire_version,id=r['id'],result=dict(Err='missing'))).encode()
        sys.stdout.buffer.write(struct.pack('>I',len(body))+body);sys.stdout.buffer.flush()
    r=request()
    assert r['request'] == dict(op='ping')
    reply(r['id'],dict(kind='pong'))
    sys.exit(0)
if mode=='ordered_replies':
    from pathlib import Path
    marker = Path(sys.argv[2])
    reply(r['id'],dict(kind='process',bytes=[255]*8192,done=False,exit=None))
    deadline = time.monotonic() + 3
    while not marker.exists() and time.monotonic() < deadline:
        time.sleep(0.01)
    assert marker.exists()
    second = request()
    assert second['request']['op'] == 'process_input'
    reply(second['id'],dict(kind='pong'))
    sys.exit(0)
if mode in ('notebook_pipeline', 'truncated_notebook_reply'):
    import base64
    from pathlib import Path
    chunk,window = map(int,sys.argv[3:5])
    length = chunk*window + 7
    info = dict(document=1,revision=3,bytes=length,path=list(b'data.IPYNB'),
                saved_revision=2,encoding='UTF-8',bom=False,dirty=True)
    assert r['request'] == dict(op='content',document=1)
    reply(r['id'],dict(kind='content_transfer',info=info,id=99))

    def download(req,offset):
        assert req['request'] == dict(op='download',id=99,offset=offset)

    def send_chunk(req,offset,size,done=False):
        download(req,offset)
        bytes = base64.b64encode(bytes_for(offset,size)).decode()
        reply(req['id'],dict(kind='bytes',bytes=bytes,done=done))

    def bytes_for(offset,size):
        return bytes([65 + offset//chunk])*size

    pending = [request() for _ in range(window)]
    Path(sys.argv[2]).touch()
    send_chunk(pending[0],0,chunk)
    control=request()
    assert control['request'] == dict(op='ping')
    tail=request()
    for i, req in enumerate(pending[1:],1):
        send_chunk(req,i*chunk,chunk)
    if mode=='truncated_notebook_reply':
        # A truncated frame after an edit was queued must fail its waiter.
        sys.stdout.buffer.write(struct.pack('>I',20)+b'{')
        sys.stdout.buffer.flush()
    else:
        reply(control['id'],dict(kind='pong'))
        send_chunk(tail,window*chunk,7,done=True)
    sys.exit(0)
if mode=='wrong_id':reply(r['id']+1,dict(kind='pong'))
time.sleep(10)
"#;
        let mut command = Command::new("python3");
        command.arg("-c").arg(program).arg(mode);
        command
    }

    fn fake(mode: &str) -> Client {
        let mut client = Client::spawn(fake_command(mode)).unwrap();
        client.deadline = Duration::from_millis(100);
        client
    }

    #[test]
    fn validated_handshake_returns_the_session_without_a_second_hello() {
        let (mut client, session) =
            Client::spawn_with_session(fake_command("hello_once"), AUTH_TIMEOUT).unwrap();
        assert_eq!(session, "a".repeat(64));
        assert_eq!(client.deadline, RPC_TIMEOUT);
        assert!(matches!(
            client.call(Request::Ping {}),
            Ok(Response::Pong {})
        ));
        assert!(Client::spawn_with_session(fake_command("wrong_frame"), RPC_TIMEOUT).is_err());
    }

    #[test]
    fn older_worker_is_reported_before_opening_a_workspace() {
        assert!(matches!(
            Client::spawn(fake_command("old_wire")),
            Err(Error::IncompatibleVersion(version)) if version == VERSION - 1
        ));
    }

    #[test]
    fn compact_notebook_capability_is_cached_and_old_helpers_remain_connected() {
        for (mode, supported) in [("compact_notebook", true), ("legacy_notebook", false)] {
            let mut client = fake(mode);
            assert_eq!(client.supports_notebook_projection(), Ok(supported));
            assert_eq!(client.supports_notebook_projection(), Ok(supported));
            assert!(matches!(
                client.call(Request::Ping {}),
                Ok(Response::Pong {})
            ));
        }
    }

    #[test]
    fn silent_helper_times_out_and_failed_transport_cannot_be_reused() {
        let mut client = fake("silent");
        let start = std::time::Instant::now();
        assert!(matches!(
            client.call(Request::Ping {}),
            Err(Error::Unavailable)
        ));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(matches!(
            client.call(Request::Ping {}),
            Err(Error::Unavailable)
        ));
    }

    #[test]
    fn mismatched_reply_cannot_complete_another_request() {
        let mut client = fake("wrong_id");
        assert!(matches!(
            client.call(Request::Ping {}),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client.call(Request::Ping {}),
            Err(Error::Unavailable)
        ));
    }

    #[test]
    fn delivers_control_replies_before_the_rest_of_the_window_arrives() {
        struct Schedule(PathBuf);
        impl DownloadSchedule for Schedule {
            fn take_controls(&mut self) -> Vec<Request> {
                vec![Request::Ping {}]
            }
            fn complete_controls(&mut self, replies: Vec<Result<Response>>) {
                assert!(
                    matches!(replies.as_slice(), [Ok(Response::Process { bytes, .. })] if bytes.len() == 8192)
                );
                std::fs::write(&self.0, []).unwrap();
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let mut schedule = Schedule(directory.path().join("received"));
        let mut command = fake_command("ordered_replies");
        command.arg(&schedule.0);
        let mut client = Client::spawn(command).unwrap();
        assert!(matches!(
            client.exchange(
                None,
                vec![Request::Ping {}, Request::ProcessInput {
                    id: 1,
                    bytes: vec![255; 8192]
                }],
                0..1,
                &mut Some(&mut schedule)
            ),
            Ok(replies) if matches!(replies.as_slice(), [Ok(Response::Pong {})])
        ));
    }

    #[test]
    fn notebook_download_refills_its_window_and_fails_unconfirmed_controls() {
        struct Schedule {
            ready: PathBuf,
            sent: bool,
            replies: Vec<Result<Response>>,
        }
        impl DownloadSchedule for Schedule {
            fn take_controls(&mut self) -> Vec<Request> {
                if !self.sent && self.ready.exists() {
                    self.sent = true;
                    vec![Request::Ping {}]
                } else {
                    Vec::new()
                }
            }
            fn complete_controls(&mut self, replies: Vec<Result<Response>>) {
                self.replies.extend(replies);
            }
        }

        for mode in ["notebook_pipeline", "truncated_notebook_reply"] {
            let directory = tempfile::tempdir().unwrap();
            let mut schedule = Schedule {
                ready: directory.path().join("window-received"),
                sent: false,
                replies: vec![],
            };
            let mut command = fake_command(mode);
            command
                .arg(&schedule.ready)
                .arg(protocol::CHUNK_BYTES.to_string())
                .arg(NOTEBOOK_DOWNLOAD_WINDOW.to_string());
            let mut client = Client::spawn(command).unwrap();
            client.deadline = Duration::from_secs(3);
            let result =
                client.call_scheduled(Request::Content { document: 1 }, Some(&mut schedule));
            if mode == "truncated_notebook_reply" {
                assert!(matches!(result, Err(Error::Protocol)));
                assert!(matches!(
                    schedule.replies.as_slice(),
                    [Err(Error::Protocol)]
                ));
                assert!(client.is_failed());
                continue;
            }
            let Response::Buffer { info, text } = result.unwrap() else {
                panic!("expected notebook content");
            };
            assert_eq!(info.revision, 3);
            assert_eq!(
                text.len(),
                NOTEBOOK_DOWNLOAD_WINDOW * protocol::CHUNK_BYTES + 7
            );
            for (index, chunk) in text.as_bytes().chunks(protocol::CHUNK_BYTES).enumerate() {
                assert!(chunk.iter().all(|&byte| byte == b'A' + index as u8));
            }
            assert!(matches!(
                schedule.replies.as_slice(),
                [Ok(Response::Pong {})]
            ));
        }
    }
}
