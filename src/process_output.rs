use std::{
    fs::File,
    io::{self, Seek},
    process::{Child, ExitStatus},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) enum WaitError {
    Cancelled,
    TooLarge,
    TimedOut,
    Io(io::Error),
}

/// Monitor a child with file-backed output and reap it on every error path.
pub(crate) fn wait(
    mut child: Child,
    stdout: (&File, u64),
    stderr: (&File, u64),
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<ExitStatus, WaitError> {
    let check_sizes = || {
        for (file, limit) in [stdout, stderr] {
            if file.metadata().map_err(WaitError::Io)?.len() > limit {
                return Err(WaitError::TooLarge);
            }
        }
        Ok(())
    };
    let start = Instant::now();
    let result = (|| loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(WaitError::Cancelled);
        }
        check_sizes()?;
        if start.elapsed() >= timeout {
            return Err(WaitError::TimedOut);
        }
        if let Some(status) = child.try_wait().map_err(WaitError::Io)? {
            check_sizes()?;
            return Ok(status);
        }
        thread::sleep(Duration::from_millis(20));
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

pub(crate) fn read_text(file: &File, limit: u64) -> io::Result<String> {
    let mut file = file.try_clone()?;
    file.rewind()?;
    String::from_utf8(hedit_core::file_io::read_bounded(file, limit)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
