//! Per-session file mailbox. The recovery lock remains the authority for liveness.
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
use cap_std::fs::{Dir, OpenOptions};
use hedit_core::file_io::read_bounded;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MESSAGE_LIMIT: u64 = 1024 * 1024;
pub use hedit_core::document::STDIN_LIMIT;
pub const LAUNCH_PREFIX: &str = "hedit-launch-";
pub const STARTUP_REPORT: &str = "status.json";
pub const STDIN_SPOOL: &str = "stdin";
pub const WAIT_MARKER: &str = "closed";
const WAIT_CONTENTS: &[u8] = b"closed";
const MAILBOX: &str = "requests";

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Invalid editor launch handoff path.",
    )
}

fn checked_child(directory: &Dir, name: &std::ffi::OsStr) -> io::Result<Dir> {
    let child = directory.open_dir_nofollow(name)?;
    hedit_core::private_io::verify_state_directory(&child.try_clone()?.into_std_file())?;
    Ok(child)
}

fn mailbox(directory: &Path, create: bool) -> io::Result<Dir> {
    let session = crate::session::open_private_directory(directory, false)?;
    let name = std::ffi::OsStr::new(MAILBOX);
    match checked_child(&session, name) {
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            let builder = cap_std::fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use cap_std::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match session.create_dir_with(name, &builder) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
            checked_child(&session, name)
        }
        result => result,
    }
}

pub fn validate_launch_path(directory: &Path, path: &Path, filename: &str) -> io::Result<Dir> {
    let path = std::path::absolute(path)?;
    let parent = path.parent().ok_or_else(denied)?;
    let session = std::path::absolute(directory)?;
    let launch = parent.strip_prefix(&session).map_err(|_| denied())?;
    if path.file_name() != Some(std::ffi::OsStr::new(filename))
        || launch.components().count() != 1
        || !launch.to_str().is_some_and(|name| {
            name.strip_prefix(LAUNCH_PREFIX)
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric()))
        })
    {
        return Err(denied());
    }
    checked_child(
        &crate::session::open_private_directory(&session, false)?,
        launch.as_os_str(),
    )
}

fn open_state_file(
    directory: &Dir,
    name: &Path,
    options: &mut OpenOptions,
) -> io::Result<fs::File> {
    options.follow(FollowSymlinks::No).nonblock(true);
    let file = directory.open_with(name, options)?.into_std();
    hedit_broker::workspace::local_file_identity(&file)?;
    hedit_core::private_io::verify_state_file(&file)?;
    Ok(file)
}

fn read_regular(directory: &Dir, name: &Path) -> io::Result<fs::File> {
    open_state_file(directory, name, OpenOptions::new().read(true))
}

pub(crate) fn open_session_lock(directory: &Dir, create: bool) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(create);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    open_state_file(directory, Path::new("session.lock"), &mut options)
}

/// Keep startup reports bound to the launch directory checked by each process.
pub struct StartupReport(Dir);

impl StartupReport {
    pub fn open(directory: &Path, path: &Path) -> io::Result<Self> {
        validate_launch_path(directory, path, STARTUP_REPORT).map(Self)
    }

    pub fn publish(&self, bytes: &[u8]) -> io::Result<()> {
        publish(&self.0, Path::new(STARTUP_REPORT), bytes)
    }

    pub fn read(&self, limit: u64) -> io::Result<Option<Vec<u8>>> {
        match read_regular(&self.0, Path::new(STARTUP_REPORT)) {
            Ok(file) => read_bounded(file, limit).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub fn consume_stdin(
    directory: &Path,
    path: &Path,
    id: u64,
) -> Result<hedit_core::document::Document, String> {
    let consume = || {
        let launch = validate_launch_path(directory, path, STDIN_SPOOL)?;
        let file = read_regular(&launch, Path::new(STDIN_SPOOL))?;
        if file.metadata()?.len() > STDIN_LIMIT {
            return Err(io::Error::other("Stdin exceeds the 64 MiB handoff limit."));
        }
        launch.remove_file(STDIN_SPOOL)?;
        Ok(file)
    };
    hedit_core::document::Document::from_stdin_file(
        id,
        consume().map_err(|error| error.to_string())?,
    )
}

/// The launch directory remains the authority even if its pathname changes
/// while a buffer or window is open.
pub struct WaitHandoff(Dir);

impl WaitHandoff {
    pub fn open(directory: &Path, path: &Path) -> io::Result<Self> {
        validate_launch_path(directory, path, WAIT_MARKER).map(Self)
    }

    pub fn complete(&self) -> bool {
        match publish(&self.0, Path::new(WAIT_MARKER), WAIT_CONTENTS) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => self.completed(),
            Err(_) => false,
        }
    }

    pub fn completed(&self) -> bool {
        read_regular(&self.0, Path::new(WAIT_MARKER))
            .and_then(|file| read_bounded(file, WAIT_CONTENTS.len() as u64))
            .is_ok_and(|bytes| bytes == WAIT_CONTENTS)
    }
}

fn validate_request(directory: &Path, request: &Request) -> io::Result<Option<WaitHandoff>> {
    let stdin = request.stdin.as_ref().map(WirePath::path);
    let wait = request.wait.as_ref().map(WirePath::path);
    if let Some(stdin) = stdin.as_deref() {
        validate_launch_path(directory, stdin, STDIN_SPOOL)?;
    }
    if let (Some(stdin), Some(wait)) = (stdin.as_deref(), wait.as_deref()) {
        if stdin.parent() != wait.parent() {
            return Err(denied());
        }
    }
    wait.as_deref()
        .map(|path| WaitHandoff::open(directory, path))
        .transpose()
}

#[cfg(test)]
fn read_message<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    decode_message(hedit_core::file_io::open_regular_nofollow(path)?)
}

fn decode_message<T: DeserializeOwned>(file: fs::File) -> io::Result<T> {
    let bytes = read_bounded(file, MESSAGE_LIMIT)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write_reply(directory: &Dir, name: &Path, result: &Result<(), String>) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(result).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MESSAGE_LIMIT {
        bytes = serde_json::to_vec(&Err::<(), _>(
            "The editor's error message exceeded the handoff limit. Check its window for details.",
        ))
        .map_err(|e| e.to_string())?;
    }
    publish(directory, name, &bytes).map_err(|error| error.to_string())
}

fn random_name(extension: &str) -> io::Result<PathBuf> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(PathBuf::from(format!(
        "hedit-{}.{extension}",
        hex::encode(bytes)
    )))
}

fn publish(directory: &Dir, name: &Path, bytes: &[u8]) -> io::Result<()> {
    let stage = random_name("tmp")?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = directory.open_with(&stage, &options)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| {
        match directory.symlink_metadata(name) {
            Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        directory.rename(&stage, directory, name)
    });
    if result.is_err() {
        let _ = directory.remove_file(&stage);
    }
    result
}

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
    pub wait: Option<WaitHandoff>,
    mailbox: Dir,
    reply: PathBuf,
}
impl Incoming {
    pub fn finish(self, result: Result<(), String>) -> Result<(), String> {
        write_reply(&self.mailbox, &self.reply, &result)
    }
}
/// Whether an editor window owns this session.
pub fn is_running(directory: &Path) -> bool {
    running(directory).unwrap_or(false)
}
fn running(directory: &Path) -> Result<bool, String> {
    let session = match crate::session::open_private_directory(directory, false) {
        Ok(session) => session,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
    };
    let lock = match open_session_lock(&session, false) {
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
    let bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MESSAGE_LIMIT {
        return Err(
            "The request exceeds the editor handoff limit. Open fewer files at a time.".into(),
        );
    }
    let _wait = validate_request(directory, &request).map_err(|e| e.to_string())?;
    let mailbox = mailbox(directory, true).map_err(|e| e.to_string())?;
    let request_name = random_name("request").map_err(|error| error.to_string())?;
    let reply_name = request_name.with_extension("reply");
    publish(&mailbox, &request_name, &bytes).map_err(|error| error.to_string())?;
    let start = Instant::now();
    let result = loop {
        match read_regular(&mailbox, &reply_name).and_then(decode_message::<Result<(), String>>) {
            Ok(result) => break result.map(|()| true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => break Err(error.to_string()),
        }
        match running(directory) {
            Ok(true) => {}
            result => break result,
        }
        if start.elapsed() > Duration::from_secs(60) {
            break Err("The running editor has not acknowledged this request yet. Check its window before retrying.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = mailbox.remove_file(request_name);
    let _ = mailbox.remove_file(reply_name);
    result
}
pub fn receive(directory: &Path) -> Option<Result<Incoming, String>> {
    receive_path(&next_request_path(directory)?)
}

/// Take a request located by the background mailbox watcher.
pub fn receive_path(path: &Path) -> Option<Result<Incoming, String>> {
    let parent = path.parent()?;
    if parent.file_name()? != MAILBOX || path.extension()? != "request" {
        return None;
    }
    let directory = parent.parent()?;
    let mailbox = mailbox(directory, false).ok()?;
    let name = Path::new(path.file_name()?);
    let reply = name.with_extension("reply");
    let request = read_regular(&mailbox, name)
        .and_then(decode_message::<Request>)
        .and_then(|request| {
            let wait = validate_request(directory, &request)?;
            Ok((request, wait))
        });
    mailbox.remove_file(name).ok()?;
    Some(match request {
        Ok((request, wait)) => Ok(Incoming {
            request,
            wait,
            mailbox,
            reply,
        }),
        Err(error) => {
            let error = error.to_string();
            let _ = write_reply(&mailbox, &reply, &Err(error.clone()));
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
    mailbox(directory, false)
        .ok()?
        .entries()
        .ok()?
        .flatten()
        .find_map(|entry| {
            let path = PathBuf::from(entry.file_name());
            (path.extension().is_some_and(|ext| ext == "request")
                && entry.file_type().is_ok_and(|kind| kind.is_file()))
            .then(|| directory.join(MAILBOX).join(path))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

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
        let reply: Result<(), String> = read_message(&mailbox.join("truncated.reply")).unwrap();
        assert!(reply.is_err());
    }

    #[test]
    fn oversized_error_details_leave_a_readable_failure_reply() {
        let directory = tempfile::tempdir().unwrap();
        let reply = directory.path().join("failure.reply");
        let incoming = Incoming {
            request: request(),
            wait: None,
            mailbox: crate::session::open_private_directory(directory.path(), false).unwrap(),
            reply: PathBuf::from("failure.reply"),
        };
        incoming
            .finish(Err("\n".repeat(MESSAGE_LIMIT as usize)))
            .unwrap();

        let result: Result<(), String> = read_message(&reply).unwrap();
        assert!(result.unwrap_err().contains("handoff limit"));
    }

    #[test]
    fn a_request_over_the_wire_limit_leaves_no_mailbox_entry() {
        let directory = tempfile::tempdir().unwrap();
        let lock = File::create(directory.path().join("session.lock")).unwrap();
        lock.lock().unwrap();
        let options = crate::cli::Options {
            files: vec![PathBuf::from("a".repeat(MESSAGE_LIMIT as usize / 2))],
            ..Default::default()
        };
        let error =
            forward(directory.path(), &options, None, None, &Default::default()).unwrap_err();

        assert!(error.contains("handoff limit"));
        assert!(!directory.path().join("requests").exists());
    }

    #[test]
    fn the_request_watcher_ignores_directories_with_request_names() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory.path().join("requests/ignored.request")).unwrap();

        assert!(receive(directory.path()).is_none());
        assert!(!pending(directory.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_reply_stays_with_the_mailbox_that_delivered_the_request() {
        let session = tempfile::tempdir().unwrap();
        let mailbox = mailbox(session.path(), true).unwrap();
        publish(
            &mailbox,
            Path::new("edit.request"),
            &serde_json::to_vec(&request()).unwrap(),
        )
        .unwrap();
        let incoming = receive(session.path()).unwrap().unwrap();
        let original = session.path().join("original");
        fs::rename(session.path().join(MAILBOX), &original).unwrap();
        fs::create_dir(session.path().join(MAILBOX)).unwrap();

        incoming.finish(Ok(())).unwrap();

        let reply: Result<(), String> = read_message(&original.join("edit.reply")).unwrap();
        assert!(reply.is_ok());
        assert!(!session.path().join(MAILBOX).join("edit.reply").exists());
    }

    #[cfg(unix)]
    #[test]
    fn startup_and_wait_stay_with_the_original_launch_directory() {
        let session = tempfile::tempdir().unwrap();
        let launch = hedit_core::private_io::temp_directory(session.path(), LAUNCH_PREFIX).unwrap();
        let marker = launch.path().join(WAIT_MARKER);
        let waiter = WaitHandoff::open(session.path(), &marker).unwrap();
        let receiver = WaitHandoff::open(session.path(), &marker).unwrap();
        let report_path = launch.path().join(STARTUP_REPORT);
        let report_writer = StartupReport::open(session.path(), &report_path).unwrap();
        let report_reader = StartupReport::open(session.path(), &report_path).unwrap();

        assert!(!waiter.completed());
        let original = session.path().join("original-launch");
        fs::rename(launch.path(), &original).unwrap();
        fs::create_dir(launch.path()).unwrap();

        assert!(receiver.complete());
        assert!(waiter.completed());
        assert!(receiver.complete());
        report_writer.publish(b"ready").unwrap();
        assert_eq!(
            report_reader.read(16).unwrap().as_deref(),
            Some(&b"ready"[..])
        );
        assert_eq!(fs::read(original.join(WAIT_MARKER)).unwrap(), WAIT_CONTENTS);
        assert!(!marker.exists());
        assert!(!report_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_writable_session_or_redirected_mailbox_cannot_deliver_requests() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let session = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let request_path = outside.path().join("edit.request");
        crate::projects::atomic_json(&request_path, &request()).unwrap();
        symlink(outside.path(), session.path().join(MAILBOX)).unwrap();
        assert!(receive(session.path()).is_none());
        assert!(request_path.exists());

        fs::set_permissions(session.path(), fs::Permissions::from_mode(0o777)).unwrap();
        let options = crate::cli::Options::default();
        assert!(
            forward(session.path(), &options, None, None, &Default::default())
                .unwrap_err()
                .contains("writable only by you")
        );
    }

    #[test]
    fn forwarded_stdin_and_wait_must_share_a_session_launch_directory() {
        let session = tempfile::tempdir().unwrap();
        let first = tempfile::Builder::new()
            .prefix(LAUNCH_PREFIX)
            .tempdir_in(session.path())
            .unwrap();
        let second = tempfile::Builder::new()
            .prefix(LAUNCH_PREFIX)
            .tempdir_in(session.path())
            .unwrap();
        let mut request = request();
        request.stdin = Some(WirePath::new(&first.path().join(STDIN_SPOOL)));
        request.wait = Some(WirePath::new(&second.path().join(WAIT_MARKER)));
        assert!(validate_request(session.path(), &request).is_err());
        request.wait = Some(WirePath::new(&first.path().join(WAIT_MARKER)));
        assert!(validate_request(session.path(), &request).is_ok());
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
