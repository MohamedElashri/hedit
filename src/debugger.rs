//! Native CUDA-GDB/MI transport and bounded tool output. Commands never use a shell.
use std::{
    path::Path,
    process::{Command, ExitStatus},
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError},
        Arc,
    },
    time::Duration,
};

#[cfg(target_os = "linux")]
mod worker;

pub const OUTPUT_LIMIT: usize = 512 * 1024;
/// CUDA source editing is independent of local NVIDIA tool availability.
pub const LOCAL_TOOLS_SUPPORTED: bool = cfg!(target_os = "linux");
const COMMAND_LIMIT: usize = 8192;
const FRAME_OUTPUT_LIMIT: usize = 128 * 1024;
const RUN: u8 = 0;
const STOP: u8 = 1;
const CANCEL: u8 = 2;

fn require_local_tools() -> Result<(), String> {
    if LOCAL_TOOLS_SUPPORTED {
        Ok(())
    } else {
        Err("Local CUDA debugging and NVIDIA tools are supported on Linux only; disabled on macOS and Windows. CUDA source editing is available.".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Ready,
    Running,
    Stopped,
    Exited,
}

pub struct DebugSession {
    input: SyncSender<String>,
    output: Receiver<Vec<u8>>,
    completed: Receiver<Result<ExitStatus, String>>,
    control: Arc<AtomicU8>,
    latest_state: Arc<AtomicU8>,
    dropped: Arc<AtomicUsize>,
    pub transcript: String,
    pub state: State,
    pub mi: bool,
    pub exit_code: Option<i32>,
    token: u64,
    error: Option<String>,
}

pub fn quote(value: &str) -> String {
    use std::fmt::Write as _;
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            ch if ch.is_ascii_control() => {
                write!(quoted, "\\{:03o}", ch as u32).unwrap();
            }
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

impl DebugSession {
    pub fn launch(
        debugger: &str,
        executable: &Path,
        args: &[String],
        cwd: Option<&Path>,
    ) -> Result<Self, String> {
        require_local_tools()?;
        if !executable.is_file() {
            return Err("Choose an existing CUDA executable (compile with nvcc -g -G).".into());
        }
        let mut command = Command::new(debugger);
        command
            .args(["--nx", "--quiet", "--interpreter=mi2", "--args"])
            .arg(executable)
            .args(args);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        let mut session = Self::spawn(command, true)?;
        session.send("-gdb-set mi-async on")?;
        session.send("-gdb-set pagination off")?;
        session.send("-break-insert -f main")?;
        Ok(session)
    }
    pub fn sanitizer(executable: &Path, args: &[String], tool: &str) -> Result<Self, String> {
        require_local_tools()?;
        if !matches!(tool, "memcheck" | "racecheck" | "initcheck" | "synccheck") {
            return Err("Unknown Compute Sanitizer tool.".into());
        }
        if !executable.is_file() {
            return Err("Choose an existing executable.".into());
        }
        let mut command = Command::new("compute-sanitizer");
        command
            .args(["--tool", tool, "--error-exitcode", "1"])
            .arg(executable)
            .args(args);
        Self::spawn(command, false)
    }
    pub fn gpu_info() -> Result<Self, String> {
        require_local_tools()?;
        let mut command = Command::new("nvidia-smi");
        command.args([
            "--query-gpu=name,driver_version,memory.used,memory.total,temperature.gpu",
            "--format=csv",
        ]);
        Self::spawn(command, false)
    }
    fn spawn(command: Command, mi: bool) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            worker::spawn(command, mi)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (command, mi);
            Err(require_local_tools().unwrap_err())
        }
    }
    pub fn send(&mut self, command: &str) -> Result<(), String> {
        if !self.mi {
            return Err("This tool has no debugger command input.".into());
        }
        if self.state == State::Exited {
            return Err("Debugger has exited.".into());
        }
        if self.control.load(Ordering::Acquire) != RUN {
            return Err("Debugger is stopping.".into());
        }
        if command.len() > COMMAND_LIMIT || command.contains(['\n', '\r', '\0']) {
            return Err("Enter a single debugger command of at most 8192 bytes.".into());
        }
        let token = self.token.wrapping_add(1);
        self.input
            .try_send(format!("{token}{command}\n"))
            .map_err(|error| match error {
                TrySendError::Full(_) => "Debugger command queue is full. Try again shortly.",
                TrySendError::Disconnected(_) => "Debugger input is closed.",
            })?;
        self.token = token;
        Ok(())
    }
    pub fn console(&mut self, command: &str) -> Result<(), String> {
        if command.len() > COMMAND_LIMIT || command.contains(['\n', '\r', '\0']) {
            return Err("Enter a single console command of at most 8192 bytes.".into());
        }
        self.send(&format!("-interpreter-exec console {}", quote(command)))
    }
    pub fn breakpoint(&mut self, location: &str) -> Result<(), String> {
        if location.len() > COMMAND_LIMIT || location.trim().is_empty() {
            return Err("Enter a function or file:line breakpoint of at most 8192 bytes.".into());
        }
        self.send(&format!("-break-insert -f {}", quote(location)))
    }
    pub fn stop(&mut self) {
        if self.state != State::Exited {
            self.control.store(STOP, Ordering::Release);
        }
    }
    pub fn accepts_commands(&self) -> bool {
        self.mi && self.state != State::Exited && self.control.load(Ordering::Acquire) == RUN
    }
    pub fn poll(&mut self) {
        if self.state == State::Exited {
            return;
        }
        self.state = match self.latest_state.load(Ordering::Acquire) {
            value if value == State::Running as u8 => State::Running,
            value if value == State::Stopped as u8 => State::Stopped,
            _ => State::Ready,
        };
        let mut remaining = FRAME_OUTPUT_LIMIT;
        let mut disconnected = false;
        for _ in 0..64 {
            match self.output.try_recv() {
                Ok(record) => {
                    remaining = remaining.saturating_sub(record.len());
                    let record = String::from_utf8_lossy(&record);
                    let decoded = if self.mi && record.starts_with(['~', '@', '&']) {
                        decode_stream(record[1..].trim_end())
                    } else {
                        None
                    };
                    self.append(decoded.as_deref().unwrap_or(&record));
                    if remaining == 0 {
                        break;
                    }
                }
                Err(error) => {
                    disconnected = error == TryRecvError::Disconnected;
                    break;
                }
            }
        }
        let dropped = self.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            self.append(&format!(
                "\n[Output truncated: {dropped} records dropped]\n"
            ));
        }
        if disconnected {
            let completion = match self.completed.try_recv() {
                Ok(completion) => completion,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    Err("Debugger worker stopped unexpectedly.".into())
                }
            };
            self.state = State::Exited;
            match completion {
                Ok(status) => {
                    self.exit_code = status.code();
                    self.append(&format!("\n[Process exited: {status}]\n"));
                }
                Err(error) => {
                    self.append(&format!("\n[{error}]\n"));
                    self.error = Some(error);
                }
            }
        }
    }
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }
    /// Cancel and give the worker time to clean up after the window stops rendering.
    pub fn shutdown(self) {
        if self.state != State::Exited {
            self.control.store(CANCEL, Ordering::Release);
            let _ = self.completed.recv_timeout(Duration::from_millis(250));
        }
    }
    fn append(&mut self, text: &str) {
        self.transcript.push_str(text);
        if self.transcript.len() > OUTPUT_LIMIT {
            let mut start = self.transcript.len() - OUTPUT_LIMIT;
            while !self.transcript.is_char_boundary(start) {
                start += 1;
            }
            self.transcript.drain(..start);
        }
    }
}
impl Drop for DebugSession {
    fn drop(&mut self) {
        self.control.store(CANCEL, Ordering::Release);
    }
}

/// Decode MI's C escapes, including octal bytes used for UTF-8 console text.
pub fn decode_stream(value: &str) -> Option<String> {
    let value = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut result = Vec::new();
    let mut bytes = value.bytes().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            result.push(byte);
            continue;
        }
        let escaped = bytes.next()?;
        match escaped {
            b'a' => result.push(0x07),
            b'b' => result.push(0x08),
            b'f' => result.push(0x0c),
            b'v' => result.push(0x0b),
            b'n' => result.push(b'\n'),
            b'r' => result.push(b'\r'),
            b't' => result.push(b'\t'),
            b'"' | b'\\' => result.push(escaped),
            b'0'..=b'7' => {
                let mut number = (escaped - b'0') as u16;
                for _ in 0..2 {
                    if let Some(next @ b'0'..=b'7') = bytes.peek().copied() {
                        bytes.next();
                        number = number * 8 + (next - b'0') as u16;
                    } else {
                        break;
                    }
                }
                result.push(u8::try_from(number).ok()?);
            }
            other => {
                result.push(b'\\');
                result.push(other);
            }
        }
    }
    Some(String::from_utf8_lossy(&result).into_owned())
}
