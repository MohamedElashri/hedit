//! Per-session file mailbox. The recovery lock remains the authority for liveness.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[derive(Serialize, Deserialize)]
pub struct WirePath(Vec<u8>);
impl WirePath {
    pub fn new(path: &Path) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Self(path.as_os_str().as_bytes().to_vec())
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Self(
                path.as_os_str()
                    .encode_wide()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            )
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self(path.to_string_lossy().as_bytes().to_vec())
        }
    }
    pub fn path(&self) -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(self.0.clone()).into()
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(
                &self
                    .0
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect::<Vec<_>>(),
            )
            .into()
        }
        #[cfg(not(any(unix, windows)))]
        {
            String::from_utf8_lossy(&self.0).to_string().into()
        }
    }
}
#[derive(Serialize, Deserialize)]
pub struct Request {
    pub files: Vec<WirePath>,
    pub stdin: Option<WirePath>,
    pub new_buffer: bool,
    /// For `hedit -w`: create this file once the files are closed.
    #[serde(default)]
    pub wait: Option<WirePath>,
    #[serde(default)]
    pub activation: crate::activation::Launch,
}
pub struct Incoming {
    pub request: Request,
    reply: PathBuf,
}
impl Incoming {
    pub fn finish(self, result: Result<(), String>) -> Result<(), String> {
        crate::projects::atomic_json(&self.reply, &result)
    }
}
/// Whether an editor window owns this session.
pub fn is_running(directory: &Path) -> bool {
    running(directory).unwrap_or(false)
}
fn running(directory: &Path) -> Result<bool, String> {
    let lock = match File::options()
        .read(true)
        .write(true)
        .open(directory.join("session.lock"))
    {
        Ok(lock) => lock,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    match lock.try_lock() {
        Ok(()) => {
            let _ = lock.unlock();
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(e) => Err(e.to_string()),
    }
}
pub fn forward(
    directory: &Path,
    options: &crate::cli::Options,
    stdin: Option<&Path>,
    wait: Option<&Path>,
    activation: &crate::activation::Launch,
) -> Result<bool, String> {
    if !running(directory)? {
        return Ok(false);
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let request = Request {
        files: options
            .files
            .iter()
            .map(|p| {
                WirePath::new(&if p.is_absolute() || hedit_core::backend::is_remote(p) {
                    p.clone()
                } else {
                    cwd.join(p)
                })
            })
            .collect(),
        stdin: stdin.map(WirePath::new),
        new_buffer: options.new_buffer,
        wait: wait.map(WirePath::new),
        activation: activation.clone(),
    };
    let mailbox = directory.join("requests");
    fs::create_dir_all(&mailbox).map_err(|e| e.to_string())?;
    let mut stage = tempfile::Builder::new()
        .prefix("hedit-")
        .suffix(".tmp")
        .tempfile_in(&mailbox)
        .map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut stage, &request).map_err(|e| e.to_string())?;
    stage.flush().map_err(|e| e.to_string())?;
    let path = stage.path().with_extension("request");
    let reply = path.with_extension("reply");
    stage.persist_noclobber(&path).map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        if reply.exists() {
            let result = crate::projects::read_json::<Result<(), String>>(&reply, 1024 * 1024);
            let _ = fs::remove_file(&reply);
            let _ = fs::remove_file(&path);
            result??;
            return Ok(true);
        }
        if !running(directory)? {
            let _ = fs::remove_file(&path);
            return Ok(false);
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = fs::remove_file(&path);
            return Err("The running editor has not acknowledged this request yet; check its window before retrying.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
pub fn receive(directory: &Path) -> Option<Result<Incoming, String>> {
    receive_path(&next_request_path(directory)?)
}

/// Take a request located by the background mailbox watcher.
pub fn receive_path(path: &Path) -> Option<Result<Incoming, String>> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    let reply = path.with_extension("reply");
    let request = crate::projects::read_json(path, 1024 * 1024);
    fs::remove_file(path).ok()?;
    Some(match request {
        Ok(request) => Ok(Incoming { request, reply }),
        Err(error) => {
            let _ = crate::projects::atomic_json(&reply, &Err::<(), _>(&error));
            Err(error)
        }
    })
}

/// Whether a request is waiting, without taking it. Cheap enough to poll from
/// a background thread so an idle window needs no redraw timer.
pub fn pending(directory: &Path) -> bool {
    next_request_path(directory).is_some()
}

/// Locate the next request without taking it.
pub fn next_request_path(directory: &Path) -> Option<PathBuf> {
    fs::read_dir(directory.join("requests"))
        .ok()?
        .flatten()
        .find_map(|entry| {
            let path = entry.path();
            (path.extension().is_some_and(|ext| ext == "request")
                && entry.file_type().is_ok_and(|kind| kind.is_file()))
            .then_some(path)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            files: vec![],
            stdin: None,
            new_buffer: true,
            wait: None,
            activation: Default::default(),
        }
    }

    #[test]
    fn forwarding_preserves_a_virtual_ssh_path() {
        let directory = tempfile::tempdir().unwrap();
        let lock = File::create(directory.path().join("session.lock")).unwrap();
        lock.lock().unwrap();
        let path = PathBuf::from("hedit-ssh:project/src/name%3Avalue.rs:19:2");
        let options = crate::cli::Options {
            files: vec![path.clone()],
            ..Default::default()
        };
        std::thread::scope(|scope| {
            let receiver = scope.spawn(|| {
                let start = Instant::now();
                loop {
                    if let Some(incoming) = receive(directory.path()) {
                        let incoming = incoming.unwrap();
                        let received = incoming.request.files[0].path();
                        incoming.finish(Ok(())).unwrap();
                        return received;
                    }
                    assert!(start.elapsed() < Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            assert!(forward(
                directory.path(),
                &options,
                None,
                None,
                &crate::activation::Launch::default()
            )
            .unwrap());
            assert_eq!(receiver.join().unwrap(), path);
        });
    }

    #[test]
    fn an_unreadable_request_writes_a_failure_reply() {
        let directory = tempfile::tempdir().unwrap();
        let mailbox = directory.path().join("requests");
        fs::create_dir(&mailbox).unwrap();
        fs::write(mailbox.join("truncated.request"), "{").unwrap();

        assert!(receive(directory.path()).unwrap().is_err());
        let reply: Result<(), String> =
            crate::projects::read_json(&mailbox.join("truncated.reply"), 1024 * 1024).unwrap();
        assert!(reply.is_err());
    }

    #[test]
    fn the_request_watcher_ignores_directories_with_request_names() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory.path().join("requests/ignored.request")).unwrap();

        assert!(receive(directory.path()).is_none());
        assert!(!pending(directory.path()));
    }

    #[test]
    fn old_replies_do_not_hide_requests_later_in_the_mailbox() {
        let directory = tempfile::tempdir().unwrap();
        let mailbox = directory.path().join("requests");
        fs::create_dir(&mailbox).unwrap();
        for i in 0..256 {
            fs::write(mailbox.join(format!("{i}.reply")), b"").unwrap();
        }
        let mut queued = None;
        // Directory iteration order varies by filesystem. Choose a request
        // whose observed position is beyond the old mailbox scan limit.
        for i in 0..256 {
            let path = mailbox.join(format!("{i}.request"));
            crate::projects::atomic_json(&path, &request()).unwrap();
            if fs::read_dir(&mailbox)
                .unwrap()
                .flatten()
                .position(|entry| entry.path() == path)
                .unwrap()
                >= 128
            {
                queued = Some(path);
                break;
            }
            fs::remove_file(path).unwrap();
        }
        let path = queued.expect("could not place a request after the first 128 entries");
        assert!(pending(directory.path()));
        assert!(
            receive(directory.path())
                .unwrap()
                .unwrap()
                .request
                .new_buffer
        );
        assert!(!path.exists());
    }
}
