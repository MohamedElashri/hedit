use super::*;
use rustix::{
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    process::{kill_process_group, waitid, Pid, Signal, WaitId, WaitIdOptions},
};
use std::{
    io::{self, Read, Write},
    os::{fd::AsFd, unix::process::CommandExt},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio},
    sync::mpsc,
    thread,
    time::Instant,
};

const RECORD_LIMIT: usize = 64 * 1024;
const WORKER_INTERVAL: Duration = Duration::from_millis(10);

pub(super) fn spawn(mut command: Command, mi: bool) -> Result<DebugSession, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!("Could not start {name}: {error}. Install the NVIDIA tool and add it to PATH.")
        })?;
    let worker =
        Worker::new(child).map_err(|error| format!("Cannot open {name} pipes: {error}"))?;
    let (input, commands) = mpsc::sync_channel(32);
    let (records, output) = mpsc::sync_channel(32);
    let (completion, completed) = mpsc::sync_channel(1);
    let state = if mi { State::Ready } else { State::Running };
    let control = Arc::new(AtomicU8::new(RUN));
    let latest_state = Arc::new(AtomicU8::new(state as u8));
    let dropped = Arc::new(AtomicUsize::new(0));
    let events = Output {
        records,
        latest_state: latest_state.clone(),
        dropped: dropped.clone(),
    };
    let worker_control = control.clone();
    thread::Builder::new()
        .name("hedit-cuda-tool".into())
        .spawn(move || {
            let result = worker.run(commands, &events, &worker_control, mi);
            drop(events);
            let _ = completion.send(result.map_err(|error| format!("CUDA tool failed: {error}")));
        })
        .map_err(|error| format!("Cannot start {name} worker: {error}"))?;
    Ok(DebugSession {
        input,
        output,
        completed,
        control,
        latest_state,
        dropped,
        transcript: String::new(),
        state,
        mi,
        exit_code: None,
        token: 0,
        error: None,
    })
}

struct Process(Option<Child>);

impl Process {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("worker owns a child until cleanup")
    }

    fn exited(&mut self) -> io::Result<bool> {
        // Keep the leader PID reserved until the group has been signaled.
        let pid = Pid::from_child(self.child());
        match waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        ) {
            Ok(status) => Ok(status.is_some()),
            Err(error) if error == rustix::io::Errno::INTR => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn finish(&mut self) -> io::Result<ExitStatus> {
        let mut child = self.0.take().expect("worker owns a child until cleanup");
        let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        let _ = child.kill();
        child.wait()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.is_some() {
            let _ = self.finish();
        }
    }
}

struct Worker {
    child: Process,
    stdin: ChildStdin,
    stdout: Records<ChildStdout>,
    stderr: Records<ChildStderr>,
}

impl Worker {
    fn new(child: Child) -> io::Result<Self> {
        let mut child = Process(Some(child));
        let stdin = child.child().stdin.take().expect("stdin is piped");
        let stdout = child.child().stdout.take().expect("stdout is piped");
        let stderr = child.child().stderr.take().expect("stderr is piped");
        for pipe in [stdin.as_fd(), stdout.as_fd(), stderr.as_fd()] {
            fcntl_setfl(pipe, fcntl_getfl(pipe)? | OFlags::NONBLOCK)?;
        }
        Ok(Self {
            child,
            stdin,
            stdout: Records::new(stdout),
            stderr: Records::new(stderr),
        })
    }

    fn run(
        mut self,
        commands: Receiver<String>,
        output: &Output,
        control: &AtomicU8,
        mi: bool,
    ) -> io::Result<ExitStatus> {
        let result = self.drive(commands, output, control, mi);
        let status = self.child.finish();
        // Drain the kernel pipe buffers after the last group member has been signaled.
        self.stdout.finish(output, mi);
        self.stderr.finish(output, false);
        result.and(status)
    }

    fn drive(
        &mut self,
        commands: Receiver<String>,
        output: &Output,
        control: &AtomicU8,
        mi: bool,
    ) -> io::Result<()> {
        let mut pending = None::<(String, usize)>;
        let mut stop_deadline = None::<Instant>;
        while !self.child.exited()? {
            let instruction = control.load(Ordering::Acquire);
            if instruction != RUN {
                if !mi {
                    break;
                }
                let now = Instant::now();
                let grace = if instruction == CANCEL {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(1)
                };
                let deadline = now + grace;
                if let Some(prior) = stop_deadline {
                    stop_deadline = Some(prior.min(deadline));
                    if now >= prior {
                        break;
                    }
                } else {
                    stop_deadline = Some(deadline);
                    // Finish any partially written frame before the exit command.
                    if let Some((command, written)) = &mut pending {
                        if *written == 0 {
                            command.clear();
                        }
                        command.push_str("-gdb-exit\n");
                    } else {
                        pending = Some(("-gdb-exit\n".into(), 0));
                    }
                }
            } else if pending.is_none() {
                pending = commands.try_recv().ok().map(|command| (command, 0));
            }
            if let Some((command, written)) = &mut pending {
                match self.stdin.write(&command.as_bytes()[*written..]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(count) => *written += count,
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) if instruction == RUN => return Err(error),
                    Err(_) => break,
                }
                if *written == command.len() {
                    pending = None;
                }
            }
            self.stdout.read(output, mi)?;
            self.stderr.read(output, false)?;
            thread::sleep(WORKER_INTERVAL);
        }
        Ok(())
    }
}

struct Records<R> {
    pipe: R,
    record: Vec<u8>,
}

impl<R: Read> Records<R> {
    fn new(pipe: R) -> Self {
        Self {
            pipe,
            record: Vec::new(),
        }
    }

    fn read(&mut self, output: &Output, mi: bool) -> io::Result<()> {
        let mut chunk = [0; 4096];
        for _ in 0..16 {
            let count = match self.pipe.read(&mut chunk) {
                Ok(0) => {
                    self.flush(output, mi);
                    break;
                }
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            for byte in &chunk[..count] {
                self.record.push(*byte);
                if *byte == b'\n' || self.record.len() == RECORD_LIMIT {
                    self.flush(output, mi);
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self, output: &Output, mi: bool) {
        let _ = self.read(output, mi);
        self.flush(output, mi);
    }

    fn flush(&mut self, output: &Output, mi: bool) {
        if !self.record.is_empty() {
            output.record(std::mem::take(&mut self.record), mi);
        }
    }
}

struct Output {
    records: SyncSender<Vec<u8>>,
    latest_state: Arc<AtomicU8>,
    dropped: Arc<AtomicUsize>,
}

impl Output {
    fn record(&self, record: Vec<u8>, mi: bool) {
        if mi {
            let state = if record.starts_with(b"*running") {
                Some(State::Running)
            } else if record.starts_with(b"*stopped") {
                Some(State::Stopped)
            } else {
                None
            };
            if let Some(state) = state {
                self.latest_state.store(state as u8, Ordering::Release);
            }
        }
        if let Err(TrySendError::Full(_)) = self.records.try_send(record) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
