//! Re-exec before creating GUI threads; only the child owns the session lock.
use hedit::ipc::{LAUNCH_PREFIX, STARTUP_REPORT, STDIN_LIMIT, STDIN_SPOOL, WAIT_MARKER};
use hedit_core::file_io;
use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

const CHILD_ARGUMENT: &str = "--__hedit-detached";
const LOG_NAME: &str = "hedit.log";
const REPORT_LIMIT: u64 = 64 * 1024;
// Even if every byte needs JSON escaping, the report fits in REPORT_LIMIT.
const ERROR_TEXT_LIMIT: usize = 8 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
enum Report {
    Ready,
    Failed(String),
}

#[derive(Default)]
pub struct Startup {
    status: Option<PathBuf>,
    stdin: Option<PathBuf>,
    validated: bool,
    ready: bool,
}

impl Startup {
    // Private re-exec arguments precede the original arguments, including `--`.
    // Paths stay as OsStrings throughout; no shell or UTF-8 conversion is used.
    pub fn take_from_args(args: &mut Vec<OsString>) -> io::Result<Self> {
        if args.first().is_none_or(|arg| arg != CHILD_ARGUMENT) {
            return Ok(Self::default());
        }
        if args.len() < 3 {
            return Err(io::Error::other("Incomplete internal launch arguments."));
        }
        let internal: Vec<_> = args.drain(..3).collect();
        Ok(Self {
            status: Some(internal[1].clone().into()),
            stdin: (!internal[2].is_empty()).then(|| internal[2].clone().into()),
            validated: false,
            ready: false,
        })
    }

    pub fn is_child(&self) -> bool {
        self.status.is_some()
    }

    pub fn stdin_path(&self) -> Option<&Path> {
        self.stdin.as_deref()
    }

    pub fn validate(
        &mut self,
        directory: &Path,
        wait: Option<&Path>,
    ) -> io::Result<Option<hedit::ipc::WaitHandoff>> {
        let status = self
            .status
            .as_ref()
            .ok_or_else(|| io::Error::other("Missing startup report path."))?;
        hedit::ipc::validate_launch_path(directory, status, STARTUP_REPORT)?;
        for path in [self.stdin.as_deref(), wait].into_iter().flatten() {
            if path.parent() != status.parent() {
                return Err(io::Error::other(
                    "Launch handoff paths must share their launch directory.",
                ));
            }
        }
        if let Some(stdin) = self.stdin.as_deref() {
            hedit::ipc::validate_launch_path(directory, stdin, STDIN_SPOOL)?;
        }
        let wait = wait
            .map(|path| hedit::ipc::WaitHandoff::open(directory, path))
            .transpose()?;
        self.validated = true;
        Ok(wait)
    }

    pub fn ready(&mut self) -> io::Result<()> {
        self.report(&Report::Ready)?;
        self.ready = true;
        Ok(())
    }

    pub fn failed(&self, mut error: String) {
        if !self.ready {
            if error.len() > ERROR_TEXT_LIMIT {
                error.truncate(error.floor_char_boundary(ERROR_TEXT_LIMIT));
                error.push_str(" [startup error shortened. See the session log for details.]");
            }
            let _ = self.report(&Report::Failed(error));
        }
    }

    fn report(&self, report: &Report) -> io::Result<()> {
        if let Some(path) = self.status.as_ref().filter(|_| self.validated) {
            // Publish atomically so the launcher never reads a partial report.
            let parent = path
                .parent()
                .ok_or_else(|| io::Error::other("Invalid startup report path."))?;
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut file, report)?;
            file.persist(path).map_err(|error| error.error)?;
        }
        Ok(())
    }
}

/// The child learns where to signal `hedit -w` through this variable.
pub const WAIT_VARIABLE: &str = "HEDIT_WAIT_FILE";
/// A GUI parent can ask the launcher to stop a window that is still starting.
pub const STARTUP_CANCEL_VARIABLE: &str = "HEDIT_STARTUP_CANCEL_FILE";

pub fn launch(
    args: &[OsString],
    directory: &Path,
    stdin: bool,
    wait: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    launch_executable(&hedit::windows::executable()?, args, directory, stdin, wait)
}

/// Called after run_native returns and drops the old session owner. Use the
/// executable path captured before installation: Linux's current_exe can name
/// the deleted old inode after an update. Recovery restores the open buffers;
/// replaying --new, stdin, --wait, or file arguments would change that session.
pub fn restart(executable: &Path, directory: &Path) -> Result<(), Box<dyn std::error::Error>> {
    launch_executable(
        executable,
        &["--session-dir".into(), directory.as_os_str().to_owned()],
        directory,
        false,
        false,
    )
}

fn launch_executable(
    executable: &Path,
    args: &[OsString],
    directory: &Path,
    stdin: bool,
    wait: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = &std::path::absolute(directory)?;
    let _session = hedit::session::open_private_directory(directory, true)?;
    let status_directory = hedit_core::private_io::temp_directory(directory, LAUNCH_PREFIX)?;
    let status = status_directory.path().join(STARTUP_REPORT);
    hedit::ipc::validate_launch_path(directory, &status, STARTUP_REPORT)?;
    let log = directory.join(LOG_NAME);
    // Validate the log before consuming anything from the caller's stdin.
    let diagnostics = open_session_log(&log)?;
    // Capture a pipe or interactive input before releasing the terminal. The
    // child consumes this private spool using the normal stdin recovery path.
    let spool = if stdin {
        let path = status_directory.path().join(STDIN_SPOOL);
        let mut file = tempfile::NamedTempFile::new_in(status_directory.path())?;
        copy_stdin(&mut io::stdin().lock(), &mut file, STDIN_LIMIT)?;
        file.flush()?;
        file.persist_noclobber(&path)?;
        Some(path)
    } else {
        None
    };
    let mut command = Command::new(executable);
    command
        .arg(CHILD_ARGUMENT)
        .arg(&status)
        .arg(spool.as_deref().unwrap_or_else(|| Path::new("")))
        .args(args)
        .env_remove(WAIT_VARIABLE)
        .env_remove(STARTUP_CANCEL_VARIABLE);
    let closed = status_directory.path().join(WAIT_MARKER);
    let waiter = wait
        .then(|| hedit::ipc::WaitHandoff::open(directory, &closed))
        .transpose()?;
    if wait {
        command.env(WAIT_VARIABLE, &closed);
    }
    let mut child = spawn_detached(&mut command, diagnostics)?;
    let cancel = std::env::var_os(STARTUP_CANCEL_VARIABLE).map(PathBuf::from);
    wait_for_startup(&mut child, &status, &log, cancel.as_deref())?;
    if let Some(waiter) = waiter {
        // The window creates the file when the files are closed or it exits.
        // Stop waiting too if the window goes away without doing so.
        let mut absent = 0;
        while !waiter.completed() {
            absent = if hedit::ipc::is_running(directory) {
                0
            } else {
                absent + 1
            };
            if absent > 10 {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

fn copy_stdin(input: &mut impl Read, file: &mut impl Write, limit: u64) -> io::Result<()> {
    let size = io::copy(&mut input.take(limit + 1), file)?;
    if size > limit {
        return Err(io::Error::other("Stdin exceeds the 64 MiB handoff limit."));
    }
    Ok(())
}

fn open_session_log(log: &Path) -> io::Result<fs::File> {
    file_io::open_append_regular_nofollow(log).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Cannot open the session log at {}: {error}", log.display()),
        )
    })
}

fn spawn_detached(command: &mut Command, diagnostics: fs::File) -> io::Result<Child> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(diagnostics);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe. No allocation, locks or other
        // non-signal-safe work runs between fork and exec. A separate session
        // removes the controlling terminal as well as its foreground group.
        unsafe {
            command.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn()
}

fn wait_for_startup(
    child: &mut Child,
    status: &Path,
    log: &Path,
    cancel: Option<&Path>,
) -> io::Result<()> {
    loop {
        match read_report(status) {
            Ok(Some(Report::Ready)) => return Ok(()),
            Ok(Some(Report::Failed(error))) => {
                // Wait for the failed child to release its recovery lock.
                child.wait()?;
                return Err(io::Error::other(error));
            }
            Ok(None) => (),
            Err(error) => {
                stop_starting_child(child)?;
                return Err(error);
            }
        }
        if let Some(exit) = child.try_wait()? {
            // The child may have published an error between the read and exit.
            let error = match read_report(status)? {
                Some(Report::Failed(error)) => error,
                Some(Report::Ready) if exit.success() => return Ok(()),
                _ => format!(
                    "hedit exited during startup ({exit}). See {} for details.",
                    log.display()
                ),
            };
            return Err(io::Error::other(error));
        }
        if cancel.is_some_and(Path::exists) {
            // Handle cancellation in the process that owns the detached window.
            // Return success above if the ready report was already published.
            stop_starting_child(child)?;
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "SSH window startup cancelled.",
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn stop_starting_child(child: &mut Child) -> io::Result<()> {
    if let Err(error) = child.kill() {
        if child.try_wait()?.is_none() {
            return Err(error);
        }
    }
    child.wait()?;
    Ok(())
}

fn read_report(path: &Path) -> io::Result<Option<Report>> {
    match file_io::open_regular_nofollow(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result
            .and_then(|file| file_io::read_bounded(file, REPORT_LIMIT))
            .and_then(|bytes| serde_json::from_slice(&bytes).map(Some).map_err(Into::into))
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Cannot read the startup report: {error}"),
                )
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn stdin_spooling_accepts_the_limit_and_stops_after_one_extra_byte() {
        let mut spool = Vec::new();
        copy_stdin(&mut &b"1234"[..], &mut spool, 4).unwrap();
        assert_eq!(spool, b"1234");
        spool.clear();
        assert!(copy_stdin(&mut &b"123456789"[..], &mut spool, 4).is_err());
        assert_eq!(spool, b"12345");
    }

    #[test]
    fn restart_driver_fixture() {
        let Some(executable) = std::env::var_os("HEDIT_TEST_RESTART_EXECUTABLE") else {
            return;
        };
        let session = std::env::var_os("HEDIT_TEST_RESTART_SESSION").unwrap();
        assert!(std::env::var_os(WAIT_VARIABLE).is_some());
        restart(Path::new(&executable), Path::new(&session)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn restart_runs_replacement_and_only_restores_the_saved_session() {
        use std::os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::PermissionsExt,
        };
        let directory = tempfile::Builder::new()
            .prefix("hedit restart λ ")
            .tempdir()
            .unwrap();
        let executable = directory.path().join("hedit");
        fs::write(&executable, "#!/bin/sh\nexit 91\n").unwrap();
        let old_executable = fs::File::open(&executable).unwrap();
        let replacement = directory.path().join("replacement");
        fs::write(
            &replacement,
            r##"#!/bin/sh
printf '%s\000' "$@" > "$0.args"
printf '%s' "${HEDIT_WAIT_FILE-unset}" > "$0.wait"
printf '%s' '"Ready"' > "$2.tmp"
mv "$2.tmp" "$2"
"##,
        )
        .unwrap();
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(replacement, &executable).unwrap();
        // Linux accepts non-UTF-8 filenames; macOS requires valid Unicode on
        // disk. Exercise raw bytes where the filesystem supports them.
        let name = if cfg!(target_os = "linux") {
            OsString::from_vec(b"saved session-\xff".to_vec())
        } else {
            OsString::from("saved session العربية")
        };
        let session = directory.path().join(name);
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "launcher::tests::restart_driver_fixture",
                "--nocapture",
            ])
            .env("HEDIT_TEST_RESTART_EXECUTABLE", &executable)
            .env("HEDIT_TEST_RESTART_SESSION", &session)
            .env(WAIT_VARIABLE, "stale-wait-file")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let raw = fs::read(executable.with_extension("args")).unwrap();
        let mut args: Vec<_> = raw
            .strip_suffix(&[0])
            .unwrap()
            .split(|b| *b == 0)
            .map(|b| OsString::from_vec(b.to_vec()))
            .collect();
        let startup = Startup::take_from_args(&mut args).unwrap();
        assert!(startup.is_child());
        assert!(startup.stdin_path().is_none());
        let options = hedit::cli::Options::parse(args).unwrap();
        assert_eq!(
            options.session_dir.unwrap().as_os_str().as_bytes(),
            session.as_os_str().as_bytes()
        );
        assert!(options.files.is_empty());
        assert!(!options.stdin && !options.new_buffer && !options.wait);
        assert_eq!(
            fs::read_to_string(executable.with_extension("wait")).unwrap(),
            "unset"
        );
        drop(old_executable);
    }

    #[test]
    fn missing_updated_executable_reports_restart_failure() {
        let directory = tempfile::tempdir().unwrap();
        assert!(restart(&directory.path().join("missing"), directory.path()).is_err());
    }

    #[test]
    fn internal_arguments_preserve_literal_and_non_utf8_paths() {
        let mut args = vec![
            CHILD_ARGUMENT.into(),
            "/tmp/status".into(),
            "/tmp/hedit-stdin-fixture".into(),
            "--".into(),
            "--new".into(),
            "a file:42:3".into(),
        ];
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            args.push(OsString::from_vec(b"non-utf8-\xff".to_vec()));
        }
        let original = args[3..].to_vec();
        let startup = Startup::take_from_args(&mut args).unwrap();
        assert_eq!(args, original);
        assert_eq!(
            startup.stdin_path(),
            Some(Path::new("/tmp/hedit-stdin-fixture"))
        );
        let options = hedit::cli::Options::parse(args).unwrap();
        assert!(!options.new_buffer);
        assert_eq!(options.files[0], Path::new("--new"));
    }

    // Re-exec the test harness rather than requiring a graphical display.
    #[test]
    fn detached_fixture() {
        let Some(directory) = std::env::var_os("HEDIT_TEST_LAUNCH_DIRECTORY") else {
            return;
        };
        let directory = PathBuf::from(directory);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(
                rustix::process::getsid(None).unwrap(),
                rustix::process::getpid()
            );
            assert_eq!(rustix::process::getpgrp(), rustix::process::getpid());
        }
        use std::io::IsTerminal;
        assert!(!io::stdin().is_terminal());
        assert!(!io::stdout().is_terminal());
        assert!(!io::stderr().is_terminal());
        let mut startup = Startup {
            status: Some(directory.join("status.json")),
            validated: true,
            ..Default::default()
        };
        if std::env::var_os("HEDIT_TEST_LAUNCH_FAIL").is_some() {
            startup.failed("fixture startup failed".into());
            return;
        }
        if std::env::var_os("HEDIT_TEST_LAUNCH_PAUSE").is_some() {
            thread::sleep(Duration::from_secs(8));
        }
        eprintln!("detached fixture diagnostic");
        startup.ready().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !directory.join("stop").exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn fixture(directory: &Path) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "launcher::tests::detached_fixture",
                "--nocapture",
            ])
            .env("HEDIT_TEST_LAUNCH_DIRECTORY", directory);
        command
    }

    #[test]
    fn returns_after_startup_while_child_runs_in_its_own_session() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join(LOG_NAME);
        let mut child = spawn_detached(
            &mut fixture(directory.path()),
            open_session_log(&log).unwrap(),
        )
        .unwrap();
        let start = Instant::now();
        let result = wait_for_startup(
            &mut child,
            &directory.path().join("status.json"),
            &log,
            None,
        );
        let running = child.try_wait().unwrap().is_none();
        fs::write(directory.path().join("stop"), "").unwrap();
        let exit = child.wait().unwrap();
        result.unwrap();
        assert!(running, "the launcher must return before the GUI exits");
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(exit.success());
        assert!(fs::read_to_string(log)
            .unwrap()
            .contains("detached fixture diagnostic"));
    }

    #[test]
    fn reports_startup_errors_and_waits_for_child_exit() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join(LOG_NAME);
        let mut command = fixture(directory.path());
        command.env("HEDIT_TEST_LAUNCH_FAIL", "1");
        let mut child = spawn_detached(&mut command, open_session_log(&log).unwrap()).unwrap();
        let error = wait_for_startup(
            &mut child,
            &directory.path().join("status.json"),
            &log,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("fixture startup failed"));
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn cancels_and_reaps_the_detached_window_before_it_is_ready() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join(LOG_NAME);
        let status = directory.path().join("status.json");
        let cancel = directory.path().join("cancel");
        let mut command = fixture(directory.path());
        command.env("HEDIT_TEST_LAUNCH_PAUSE", "1");
        let mut child = spawn_detached(&mut command, open_session_log(&log).unwrap()).unwrap();
        fs::write(&cancel, "").unwrap();
        let error = wait_for_startup(&mut child, &status, &log, Some(&cancel)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(child
            .try_wait()
            .unwrap()
            .is_some_and(|exit| !exit.success()));
        assert!(!status.exists());
    }

    #[test]
    fn oversized_startup_report_stops_and_reaps_the_child() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join(LOG_NAME);
        let status = directory.path().join("status.json");
        let mut command = fixture(directory.path());
        command.env("HEDIT_TEST_LAUNCH_PAUSE", "1");
        let mut child = spawn_detached(&mut command, open_session_log(&log).unwrap()).unwrap();
        fs::write(&status, vec![b' '; REPORT_LIMIT as usize + 1]).unwrap();
        let error = wait_for_startup(&mut child, &status, &log, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("Cannot read the startup report"));
        assert!(error.to_string().contains("byte limit"));
        assert!(child
            .try_wait()
            .unwrap()
            .is_some_and(|exit| !exit.success()));
    }

    #[test]
    fn a_long_startup_error_is_shortened_to_a_valid_report() {
        let directory = tempfile::tempdir().unwrap();
        let launch =
            hedit_core::private_io::temp_directory(directory.path(), LAUNCH_PREFIX).unwrap();
        let status = launch.path().join(STARTUP_REPORT);
        let mut startup = Startup {
            status: Some(status.clone()),
            ..Default::default()
        };
        assert!(startup.validate(directory.path(), None).unwrap().is_none());
        let prefix = "\0".repeat(ERROR_TEXT_LIMIT - 1);
        startup.failed(format!("{prefix}\u{2603}"));
        assert!(fs::metadata(&status).unwrap().len() <= REPORT_LIMIT);
        let Some(Report::Failed(message)) = read_report(&status).unwrap() else {
            panic!("expected a startup failure report");
        };
        assert_eq!(
            message.strip_prefix(&prefix),
            Some(" [startup error shortened. See the session log for details.]")
        );
    }

    #[cfg(unix)]
    #[test]
    fn session_log_symlinks_are_rejected_without_writing_the_target() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join(LOG_NAME);
        let other = directory.path().join("other.txt");
        fs::write(&other, "unchanged").unwrap();
        std::os::unix::fs::symlink(&other, &log).unwrap();
        let error = launch_executable(
            &std::env::current_exe().unwrap(),
            &[],
            directory.path(),
            false,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("Cannot open the session log"));
        assert_eq!(fs::read_to_string(other).unwrap(), "unchanged");
    }
}
