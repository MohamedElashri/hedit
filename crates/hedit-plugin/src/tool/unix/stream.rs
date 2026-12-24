use super::{nonblocking, Process};
use crate::tool::{
    stream::{check, Progress, Rate, CHUNK},
    Launch, Role, HEADER_BYTES, READY, STDERR_BYTES,
};
use std::{
    io::{self, Read, Write},
    os::fd::AsRawFd,
    process::{ChildStderr, ChildStdin, ChildStdout},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

pub(in crate::tool) struct Stream {
    child: Process,
    role: Role,
    output_eof: bool,
    input: ChildStdin,
    output: ChildStdout,
    stderr: ChildStderr,
    errors: Rate,
    cpu: Duration,
    error_eof: bool,
    accounting: Instant,
}
fn write(pipe: &mut impl Write, bytes: &[u8]) -> io::Result<usize> {
    if bytes.is_empty() {
        return Ok(0);
    }
    match pipe.write(bytes) {
        Ok(0) => Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "Native service input closed.",
        )),
        Ok(count) => Ok(count),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(0)
        }
        Err(error) => Err(error),
    }
}
fn read(pipe: &mut impl Read, bytes: &mut [u8]) -> io::Result<usize> {
    match pipe.read(bytes) {
        Ok(0) => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Native service output closed.",
        )),
        Ok(count) => Ok(count),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(0)
        }
        Err(error) => Err(error),
    }
}
impl Stream {
    pub(in crate::tool) fn open(
        launch: &Launch,
        role: Role,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> io::Result<Self> {
        let header = serde_json::to_vec(launch).map_err(|_| crate::tool::invalid())?;
        if header.len() > HEADER_BYTES {
            return Err(crate::tool::invalid());
        }
        let mut bytes = (header.len() as u32).to_le_bytes().to_vec();
        bytes.extend(header);
        let mut child = Process::spawn(&crate::tool::launcher()?, cancel, deadline, role)?;
        let input = child.child.stdin.take().ok_or_else(crate::tool::invalid)?;
        let output = child.child.stdout.take().ok_or_else(crate::tool::invalid)?;
        let stderr = child.child.stderr.take().ok_or_else(crate::tool::invalid)?;
        nonblocking(&input)?;
        nonblocking(&output)?;
        nonblocking(&stderr)?;
        let mut stream = Self {
            child,
            role,
            output_eof: false,
            input,
            output,
            stderr,
            errors: Rate::new(Instant::now(), STDERR_BYTES as u64),
            cpu: Duration::ZERO,
            error_eof: false,
            accounting: Instant::now(),
        };
        let mut sent = 0;
        let mut received = 0;
        let mut ready = [0; READY.len()];
        while received < ready.len() {
            check(cancel, deadline)?;
            if stream.resources()?.is_some() {
                return Err(io::Error::other("Native worker exited during bootstrap."));
            }
            sent += write(&mut stream.input, &bytes[sent..])?;
            received += read(&mut stream.output, &mut ready[received..])?;
            stream.drain_errors()?;
            if received < ready.len() {
                stream.wait(sent < bytes.len())?;
            }
        }
        if ready != *READY || sent != bytes.len() {
            return Err(io::Error::other(
                "Native service confinement acknowledgement failed.",
            ));
        }
        Ok(stream)
    }
    fn resources(&mut self) -> io::Result<Option<bool>> {
        if let Some(status) = self.child.status()? {
            return if self.role == Role::Viewer {
                Ok(Some(status.success()))
            } else {
                Err(io::Error::other("Native service exited."))
            };
        }
        if self.accounting.elapsed() >= Duration::from_millis(50) {
            match crate::tool::native::check_resources(self.child.pid, self.role) {
                Ok(cpu) => self.cpu = cpu,
                Err(error) => {
                    // The worker can exit between the status and accounting samples.
                    if self.role == Role::Viewer
                        && (!cfg!(target_os = "macos") || error.raw_os_error() == Some(libc::ESRCH))
                    {
                        let mut status = self.child.status()?;
                        if cfg!(target_os = "macos") {
                            // Darwin can stop exposing a dying task's accounting
                            // before waitid reports its exit. Wait briefly for a
                            // status before deciding whether to drain the pipe.
                            let until = Instant::now() + Duration::from_millis(25);
                            while status.is_none() && Instant::now() < until {
                                std::thread::sleep(Duration::from_millis(1));
                                status = self.child.status()?;
                            }
                        }
                        if let Some(status) = status {
                            return Ok(Some(status.success()));
                        }
                    }
                    return Err(error);
                }
            }
            self.accounting = Instant::now();
        }
        Ok(None)
    }
    fn drain_errors(&mut self) -> io::Result<()> {
        if self.error_eof {
            return Ok(());
        }
        let mut bytes = [0; CHUNK];
        match self.stderr.read(&mut bytes) {
            Ok(count) => {
                self.error_eof = count == 0;
                self.errors.charge(Instant::now(), count as u64)?;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
    pub(in crate::tool) fn cpu_time(&self) -> Duration {
        self.cpu
    }
    pub(in crate::tool) fn poll(
        &mut self,
        input: &[u8],
        output: &mut [u8; CHUNK],
    ) -> io::Result<Progress> {
        let exited = self.resources()?;
        self.drain_errors()?;
        let read = if self.output_eof {
            0
        } else {
            match read(&mut self.output, output) {
                Err(error)
                    if self.role == Role::Viewer
                        && error.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    self.output_eof = true;
                    0
                }
                result => result?,
            }
        };
        if self.output_eof && exited == Some(false) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Native viewer exited unsuccessfully.",
            ));
        }
        let written = if exited.is_none() && !self.output_eof {
            write(&mut self.input, input)?
        } else {
            0
        };
        Ok(Progress {
            written,
            read,
            eof: self.output_eof && exited == Some(true),
        })
    }
    pub(in crate::tool) fn wait(&self, input_pending: bool) -> io::Result<()> {
        if self.output_eof {
            // stdout closed before process exit. Avoid spinning on pipe HUP.
            std::thread::sleep(Duration::from_millis(5));
            return Ok(());
        }
        let mut descriptors = [
            libc::pollfd {
                fd: self.output.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if self.error_eof {
                    -1
                } else {
                    self.stderr.as_raw_fd()
                },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if input_pending {
                    self.input.as_raw_fd()
                } else {
                    -1
                },
                events: libc::POLLOUT,
                revents: 0,
            },
        ];
        let result = unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, 50) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }
}
