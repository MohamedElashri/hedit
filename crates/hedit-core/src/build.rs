//! Build systems in the style of Sublime Text: a shell command per syntax, its
//! output streamed into a panel, and errors found with a `file_regex`.
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

// At most about 256 KiB of ordinary UTF-8 output can wait for the UI. A fast
// compiler then waits on its pipe instead of filling an unbounded event queue.
const OUTPUT_QUEUE_SIZE: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildSystem {
    pub name: String,
    /// Run through the shell, with variables such as `$file` expanded.
    pub shell_cmd: String,
    /// Where to run; defaults to the file's folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub working_dir: String,
    /// Captures file, line, and optionally column and message.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file_regex: String,
    /// Syntax IDs this system builds automatically, such as `"cuda"`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selector: Vec<String>,
}

const GCC_ERRORS: &str = r"^(.+?):(\d+)(?::(\d+))?: (.*)$";

/// The built-in build systems; settings can add more or replace these by name.
pub fn defaults() -> Vec<BuildSystem> {
    let system = |name: &str, cmd: &str, dir: &str, regex: &str, selector: &[&str]| BuildSystem {
        name: name.into(),
        shell_cmd: cmd.into(),
        working_dir: dir.into(),
        file_regex: regex.into(),
        selector: selector.iter().map(|s| s.to_string()).collect(),
    };
    vec![
        system(
            "CUDA (nvcc)",
            r#"nvcc -g -G "$file" -o "$file_base_name""#,
            "",
            r"^(.+?)\((\d+)\): (.*)$",
            &["cuda"],
        ),
        system(
            "C++ (g++)",
            r#"g++ -g -Wall "$file" -o "$file_base_name""#,
            "",
            GCC_ERRORS,
            &["cpp"],
        ),
        system(
            "C (gcc)",
            r#"gcc -g -Wall "$file" -o "$file_base_name""#,
            "",
            GCC_ERRORS,
            &["c"],
        ),
        system(
            "Rust (cargo build)",
            "cargo build",
            "$folder",
            r"^\s*--> (.+?):(\d+):(\d+)$",
            &["rust", "toml"],
        ),
        system(
            "Python",
            if cfg!(windows) {
                r#"python -u "$file""#
            } else {
                r#"python3 -u "$file""#
            },
            "",
            r#"^\s*File "(.+)", line (\d+)"#,
            &["python"],
        ),
        system("Make", "make", "$folder", GCC_ERRORS, &["makefile"]),
    ]
}

/// User systems, then the built-in ones they do not replace by name. User
/// systems come first, so they win automatic selection.
pub fn all(user: &[BuildSystem]) -> Vec<BuildSystem> {
    let mut systems = user.to_vec();
    systems.extend(
        defaults()
            .into_iter()
            .filter(|d| !user.iter().any(|u| u.name == d.name)),
    );
    systems
}

/// The system to use: the chosen one by name, or the first whose selector
/// includes the syntax when `chosen` is "automatic".
pub fn choose<'a>(
    systems: &'a [BuildSystem],
    chosen: &str,
    syntax: &str,
) -> Option<&'a BuildSystem> {
    if chosen.eq_ignore_ascii_case("automatic") || chosen.is_empty() {
        systems
            .iter()
            .find(|s| s.selector.iter().any(|x| x == syntax))
    } else {
        systems.iter().find(|s| s.name == chosen)
    }
}

impl BuildSystem {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.shell_cmd.trim().is_empty() {
            return Err("Build systems need a name and a shell_cmd.".into());
        }
        if !self.file_regex.is_empty() {
            regex::Regex::new(&self.file_regex)
                .map_err(|e| format!("Build system “{}”: invalid file_regex: {e}", self.name))?;
        }
        Ok(())
    }
}

/// Variables for a build of `file` inside the workspace `folder`.
pub struct Variables {
    pub file: PathBuf,
    pub folder: PathBuf,
}

impl Variables {
    fn values(&self) -> [(&'static str, String); 6] {
        let name = |p: &Path| p.to_string_lossy().into_owned();
        let file = &self.file;
        [
            (
                "file_base_name",
                name(Path::new(file.file_stem().unwrap_or_default())),
            ),
            (
                "file_extension",
                name(Path::new(file.extension().unwrap_or_default())),
            ),
            (
                "file_name",
                name(Path::new(file.file_name().unwrap_or_default())),
            ),
            ("file_path", name(file.parent().unwrap_or(Path::new(".")))),
            ("folder", name(&self.folder)),
            ("file", name(file)),
        ]
    }
    fn substitute(&self, text: &str, value: impl Fn(&str, &str) -> String) -> String {
        let values = self.values();
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            if let Some((key, replacement)) = values.iter().find(|(key, _)| {
                rest.strip_prefix(key).is_some_and(|tail| {
                    !tail.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
            }) {
                out.push_str(&value(key, replacement));
                rest = &rest[key.len()..];
            } else {
                out.push('$');
            }
        }
        out.push_str(rest);
        out
    }
    /// Replace `$file`, `$file_path`, `$file_name`, `$file_base_name`,
    /// `$file_extension`, and `$folder`, without expanding replacement values again.
    pub fn expand(&self, text: &str) -> String {
        // Replacement values are literal paths, never another template.
        self.substitute(text, |_, value| value.to_owned())
    }
}

/// One error or warning location found in the output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The output line it came from, counting from 0.
    pub output_line: usize,
    pub file: PathBuf,
    pub line: usize,
    pub column: Option<usize>,
    pub message: String,
}

/// Find locations in output lines with `file_regex`, resolving relative paths
/// against the build's working folder.
pub fn locations(output: &str, file_regex: &str, dir: &Path, first_line: usize) -> Vec<Location> {
    let Ok(regex) = regex::Regex::new(file_regex) else {
        return vec![];
    };
    locations_with_regex(output, &regex, dir, first_line)
}

pub fn locations_with_regex(
    output: &str,
    regex: &regex::Regex,
    dir: &Path,
    first_line: usize,
) -> Vec<Location> {
    if regex.captures_len() < 3 {
        return vec![];
    }
    static COLOR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\x1b\[[0-9;:]*m").expect("ANSI color sequence")
    });
    output
        .lines()
        .enumerate()
        .filter_map(|(n, text)| {
            let plain = if text.contains('\x1b') {
                COLOR.replace_all(text, "")
            } else {
                std::borrow::Cow::Borrowed(text)
            };
            let c = regex.captures(&plain)?;
            let file = PathBuf::from(c.get(1)?.as_str());
            let line = c.get(2)?.as_str().parse().ok()?;
            // A third numeric capture is the column; otherwise it is the message.
            let third = c.get(3).map(|m| m.as_str());
            let column = third.and_then(|value| value.parse::<usize>().ok());
            let message = third
                .filter(|_| column.is_none())
                .or_else(|| c.get(4).map(|m| m.as_str()));
            Some(Location {
                output_line: first_line + n,
                file: if file.is_absolute() {
                    file
                } else {
                    dir.join(file)
                },
                line,
                column,
                message: message.unwrap_or("").trim().to_owned(),
            })
        })
        .collect()
}

pub enum Event {
    Output(String),
    /// The exit code (`None` when killed) and how long the build took.
    Finished(Option<i32>, Duration),
}

/// Decode process output as UTF-8, carrying incomplete characters across reads.
#[derive(Default)]
pub struct OutputDecoder {
    pending: Vec<u8>,
}

impl OutputDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        if self.pending.is_empty() {
            if let Ok(text) = std::str::from_utf8(bytes) {
                return text.to_owned();
            }
        }
        self.pending.extend_from_slice(bytes);
        let mut offset = 0;
        let end = loop {
            match std::str::from_utf8(&self.pending[offset..]) {
                Ok(_) => break self.pending.len(),
                Err(error) => {
                    offset += error.valid_up_to();
                    match error.error_len() {
                        Some(len) => offset += len,
                        None => break offset,
                    }
                }
            }
        };
        let text = String::from_utf8_lossy(&self.pending[..end]).into_owned();
        self.pending.drain(..end);
        text
    }

    pub fn finish(self) -> String {
        String::from_utf8_lossy(&self.pending).into_owned()
    }
}

/// A running build. Dropping it does not stop the process; call [`Self::cancel`].
pub struct Running {
    #[cfg(not(windows))]
    child: Arc<Mutex<Option<Child>>>,
    /// The build's process group, shared by everything the shell starts.
    #[cfg(not(windows))]
    group: u32,
    /// Set once both the output has ended and the process has exited.
    #[cfg(not(windows))]
    done: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    job: Option<crate::windows_process::Job>,
    pub events: mpsc::Receiver<Event>,
    remote_cancel: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Running {
    pub fn from_remote(remote: crate::backend::RemoteBuild) -> Self {
        Self {
            #[cfg(not(windows))]
            child: Arc::new(Mutex::new(None)),
            #[cfg(not(windows))]
            group: 0,
            #[cfg(not(windows))]
            done: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(windows)]
            job: None,
            events: remote.events,
            remote_cancel: Some(remote.cancel),
        }
    }

    /// Start `command` through the shell in `dir`, merging stdout and stderr.
    pub fn start(
        command: &str,
        dir: &Path,
        wake: impl Fn() + Send + Clone + 'static,
    ) -> Result<Self, String> {
        Self::launch(command, dir, None, wake)
    }
    /// Pass build paths through the shell environment. Expanding a variable
    /// inside quotes does not interpret quotes, dollars or backticks in its value.
    pub fn start_with_variables(
        command: &str,
        dir: &Path,
        variables: &Variables,
        wake: impl Fn() + Send + Clone + 'static,
    ) -> Result<Self, String> {
        Self::launch(command, dir, Some(variables), wake)
    }
    fn launch(
        command: &str,
        dir: &Path,
        variables: Option<&Variables>,
        wake: impl Fn() + Send + Clone + 'static,
    ) -> Result<Self, String> {
        if let Some(backend) = crate::backend::lookup(dir)? {
            let remote = backend.build(dir, command, variables, Box::new(wake))?;
            return Ok(Self::from_remote(remote));
        }
        // cmd.exe uses %name% rather than $name for environment variables.
        #[cfg(windows)]
        let command = variables
            .map(|vars| vars.substitute(command, |key, _| format!("%{key}%")))
            .unwrap_or_else(|| command.to_owned());
        #[cfg(not(windows))]
        let mut shell = {
            let mut shell = Command::new("sh");
            shell.arg("-c").arg(format!("exec 2>&1; {command}"));
            shell
        };
        #[cfg(windows)]
        let mut shell = {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            let mut shell = Command::new("cmd.exe");
            // /D disables AutoRun; /S removes the outer quotes. Pass the
            // user's shell command verbatim, including quotes and operators.
            shell
                .args(["/D", "/S", "/C"])
                // The first read gates user commands until the shell is in the job.
                .raw_arg(format!(
                    "\"set /p _HEDIT_BUILD_START=&& set _HEDIT_BUILD_START=&& ({command}) 2>&1\""
                ))
                .creation_flags(CREATE_NO_WINDOW);
            shell
        };
        if let Some(variables) = variables {
            shell.envs(variables.values());
        }
        shell.current_dir(dir).stdout(Stdio::piped());
        // A group of its own lets Cancel stop the compilers the shell starts.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut shell, 0);
        #[cfg(windows)]
        let (mut child, job) =
            spawn_in_build_job(shell).map_err(|e| format!("Could not start the build: {e}"))?;
        #[cfg(not(windows))]
        let mut child = shell
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start the build: {e}"))?;
        let mut stdout = child.stdout.take().expect("stdout is piped");
        #[cfg(not(windows))]
        let group = child.id();
        #[cfg(not(windows))]
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(not(windows))]
        let finished = Arc::clone(&done);
        let waiter = Arc::new(Mutex::new(Some(child)));
        #[cfg(not(windows))]
        let child = Arc::clone(&waiter);
        let (tx, rx) = mpsc::sync_channel(OUTPUT_QUEUE_SIZE);
        let started = Instant::now();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            let mut decoder = OutputDecoder::default();
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let text = decoder.push(&buffer[..n]);
                        if !text.is_empty() && tx.send(Event::Output(text)).is_ok() {
                            wake();
                        }
                    }
                }
            }
            let tail = decoder.finish();
            if !tail.is_empty() && tx.send(Event::Output(tail)).is_ok() {
                wake();
            }
            // Keep the child available to Cancel after stdout closes. Taking
            // it out of the mutex and blocking in wait() makes it unreachable.
            let status = wait_for_exit(&waiter);
            #[cfg(not(windows))]
            finished.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = tx.send(Event::Finished(
                status.and_then(|s| s.code()),
                started.elapsed(),
            ));
            wake();
        });
        Ok(Self {
            #[cfg(not(windows))]
            child,
            #[cfg(not(windows))]
            group,
            #[cfg(not(windows))]
            done,
            #[cfg(windows)]
            job: Some(job),
            events: rx,
            remote_cancel: None,
        })
    }
    /// Stop the build's shell. Its output thread then reports it finished.
    pub fn cancel(&self) {
        if let Some(cancel) = &self.remote_cancel {
            cancel();
            return;
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate();
        }
        #[cfg(not(windows))]
        self.cancel_process_group();
    }

    #[cfg(not(windows))]
    fn cancel_process_group(&self) {
        if let Ok(mut child) = self.child.lock() {
            if let Some(child) = child.as_mut() {
                kill_group(self.group);
                let _ = child.kill();
            }
        }
        // A command the shell was starting as the signal arrived can miss it
        // and keep the output open; repeat until the build and output end.
        let (group, done) = (self.group, Arc::clone(&self.done));
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                if done.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                kill_group(group);
            }
        });
    }
}

fn wait_for_exit(child: &Mutex<Option<Child>>) -> Option<ExitStatus> {
    loop {
        let mut guard = child.lock().ok()?;
        match guard.as_mut()?.try_wait() {
            Ok(Some(status)) => {
                guard.take();
                return Some(status);
            }
            Ok(None) => (),
            Err(_) => {
                let mut child = guard.take()?;
                let _ = child.kill();
                return child.wait().ok();
            }
        }
        drop(guard);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(windows)]
fn spawn_in_build_job(mut shell: Command) -> std::io::Result<(Child, crate::windows_process::Job)> {
    use std::io::Write;

    // Keep the default job limits so closing the handle does not cancel a build.
    let job = crate::windows_process::Job::new()?;
    let mut child = shell.stdin(Stdio::piped()).spawn()?;
    let result = job.assign(&child).and_then(|()| {
        // Taking and dropping the pipe also gives the user command EOF on stdin.
        child
            .stdin
            .take()
            .expect("stdin is piped")
            .write_all(b"1\r\n")
    });
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, job))
}

/// Stop the build and its child processes.
#[cfg(not(windows))]
fn kill_group(group: u32) {
    #[cfg(unix)]
    if let Some(group) = rustix::process::Pid::from_raw(group as i32) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    #[cfg(not(unix))]
    let _ = group;
}
