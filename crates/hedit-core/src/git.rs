//! Native source control, using the user's Git executable and configuration.
//! Commands have bounded output and deadlines. Hedit invokes Git directly, and
//! repository configuration can cause Git to run other programs. The UI calls
//! this module on background workers.
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    io::{self, Read, Seek, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: usize = 24 * 1024 * 1024;
const PREVIEW_LIMIT: u64 = 2 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, String>;
mod inspect;
mod notebooks;
mod repository;
mod resolve;
pub use inspect::{
    BlameLine, Comparison, HistoryScope, Reconciliation, ReflogEntry, StashPreview, Tag,
};
pub use notebooks::{
    read_worktree_notebook, NotebookInputs, NotebookReview, NotebookSelection, WorktreeNotebook,
};
pub use repository::{RemoteBranch, RepositoryOperation, StashMode, Worktree};

type Authority = dyn Fn(&Path) -> Result<()> + Send + Sync;

#[derive(Clone, Default)]
pub struct Git {
    pub cancel: Arc<AtomicBool>,
    authorize: Option<Arc<Authority>>,
}
enum Invocation<'a> {
    Passive,
    Repository { index: Option<&'a Path> },
}
struct Output {
    success: bool,
    stdout: Vec<u8>,
    stderr: String,
}
impl Output {
    fn checked(self) -> Result<Vec<u8>> {
        if self.success {
            Ok(self.stdout)
        } else {
            Err(self.error())
        }
    }

    fn error(self) -> String {
        let message = format!(
            "{}\n{}",
            String::from_utf8_lossy(&self.stdout).trim(),
            self.stderr
        )
        .trim()
        .to_owned();
        if message.is_empty() {
            "Git could not complete the operation.".into()
        } else {
            message
        }
    }
}

fn read_bounded(mut stream: impl Read) -> std::io::Result<Vec<u8>> {
    let mut result = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let keep = n.min((OUTPUT_LIMIT + 1).saturating_sub(result.len()));
        result.extend_from_slice(&chunk[..keep]);
    }
    Ok(result)
}

impl Git {
    pub fn new(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel,
            authorize: None,
        }
    }

    /// Validate local repository authority immediately before launching each
    /// command that can consume repository-controlled execution settings.
    pub fn with_authority(
        mut self,
        authorize: impl Fn(&Path) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.authorize = Some(Arc::new(authorize));
        self
    }

    fn remote<T: crate::backend::TaskOutput>(
        &self,
        task: crate::backend::Task<T>,
    ) -> Option<Result<T>> {
        crate::backend::route(task, &self.cancel)
    }
    fn run(
        &self,
        root: &Path,
        args: &[OsString],
        input: Option<&[u8]>,
        remote: bool,
    ) -> Result<Output> {
        self.run_git(
            root,
            args,
            input,
            remote,
            Invocation::Repository { index: None },
        )
    }
    fn run_git(
        &self,
        root: &Path,
        args: &[OsString],
        input: Option<&[u8]>,
        remote: bool,
        invocation: Invocation<'_>,
    ) -> Result<Output> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("Git operation cancelled.".into());
        }
        let stdin = if let Some(input) = input {
            // A file avoids pipe deadlocks with hooks/filters that write before reading stdin.
            let mut file = tempfile::tempfile().map_err(|e| e.to_string())?;
            file.write_all(input).map_err(|e| e.to_string())?;
            file.rewind().map_err(|e| e.to_string())?;
            Stdio::from(file)
        } else {
            Stdio::null()
        };
        let mut command = Command::new("git");
        command.args(["--no-pager", "-c", "color.ui=false"]);
        if matches!(invocation, Invocation::Passive) && args == ["rev-parse", "--show-toplevel"] {
            // Discovery recognizes Git's ordinary no-repository diagnostic.
            command.env("LC_ALL", "C");
        }
        // --literal-pathspecs is inherited by Git's own subprocesses. Applying
        // it to `stash` prevents Git 2.43 from cleaning saved untracked files.
        // Only path-taking commands need it; ref/remote commands have no paths.
        if args.first().is_some_and(|a| {
            [
                "add",
                "reset",
                "rm",
                "diff",
                "show",
                "restore",
                "diff-tree",
                "ls-tree",
                "ls-files",
                "checkout",
                "log",
                "blame",
            ]
            .iter()
            .any(|name| a == name)
        }) {
            command.arg("--literal-pathspecs");
        }
        command
            .args(args)
            .current_dir(root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_QUARANTINE_PATH")
            .env_remove("GIT_SHALLOW_FILE")
            .env_remove("GIT_GRAFT_FILE")
            .env_remove("GIT_NAMESPACE")
            .env_remove("GIT_PREFIX")
            .env_remove("GIT_INTERNAL_SUPER_PREFIX")
            .env_remove("GIT_LITERAL_PATHSPECS")
            .env_remove("GIT_GLOB_PATHSPECS")
            .env_remove("GIT_NOGLOB_PATHSPECS")
            .env_remove("GIT_ICASE_PATHSPECS")
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match invocation {
            Invocation::Passive => {
                // Looking up a missing object must not start a promisor fetch.
                // The protocol allowlist also covers Git versions that do not
                // understand GIT_NO_LAZY_FETCH.
                command
                    .env("GIT_NO_LAZY_FETCH", "1")
                    .env("GIT_ALLOW_PROTOCOL", "");
            }
            Invocation::Repository { index: Some(index) } => {
                command.env("GIT_INDEX_FILE", git_existing_path(index)?);
            }
            Invocation::Repository { index: None } => {}
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        if let Some(authorize) = self
            .authorize
            .as_ref()
            .filter(|_| matches!(invocation, Invocation::Repository { .. }))
        {
            authorize(root)?;
        }
        let mut child = command.spawn().map_err(|e| {
            format!("Cannot start Git: {e}. Install Git and make sure it is on PATH.")
        })?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || read_bounded(stdout));
        let err = std::thread::spawn(move || read_bounded(stderr));
        let start = Instant::now();
        let timeout = Duration::from_secs(if matches!(invocation, Invocation::Passive) {
            5
        } else if remote {
            120
        } else {
            30
        });
        let mut stopped = None;
        let status = loop {
            if self.cancel.load(Ordering::Relaxed) || start.elapsed() > timeout {
                stopped = Some(if self.cancel.load(Ordering::Relaxed) {
                    "Git operation cancelled. Refresh to check its outcome."
                } else {
                    "Git operation timed out. Refresh to check its outcome."
                });
                #[cfg(unix)]
                if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
                    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = Command::new("taskkill.exe")
                        .args(["/PID", &child.id().to_string(), "/T", "/F"])
                        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                let _ = child.kill();
                break child.wait().map_err(|e| e.to_string())?;
            }
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(status) if out.is_finished() && err.is_finished() => break status,
                _ => std::thread::sleep(Duration::from_millis(
                    if start.elapsed() < Duration::from_millis(10) {
                        1
                    } else {
                        10
                    },
                )),
            }
        };
        if let Some(reason) = stopped {
            return Err(reason.into());
        }
        let stdout = out
            .join()
            .map_err(|_| "Git output worker failed.")?
            .map_err(|e| e.to_string())?;
        let stderr = err
            .join()
            .map_err(|_| "Git error worker failed.")?
            .map_err(|e| e.to_string())?;
        if stdout.len() > OUTPUT_LIMIT || stderr.len() > OUTPUT_LIMIT {
            return Err(
                "Git output exceeds 24 MiB; narrow the selection or use the command line.".into(),
            );
        }
        Ok(Output {
            success: status.success(),
            stdout,
            stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
        })
    }
    pub fn command(&self, root: &Path, args: &[&str]) -> Result<String> {
        if let Some(result) = self.remote(crate::backend::task::git::command(
            root,
            args.iter().map(|a| a.to_string()).collect(),
        )) {
            return result;
        }

        self.checked(
            root,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            None,
            false,
        )
        .map(|v| String::from_utf8_lossy(&v).into_owned())
    }
    fn checked(
        &self,
        root: &Path,
        args: &[OsString],
        input: Option<&[u8]>,
        remote: bool,
    ) -> Result<Vec<u8>> {
        self.run(root, args, input, remote)?.checked()
    }

    fn passive_read(&self, root: &Path, arguments: &[&str]) -> Result<Vec<u8>> {
        self.run_git(root, &args(arguments), None, false, Invocation::Passive)?
            .checked()
    }

    pub fn discover(&self, directory: &Path) -> Result<PathBuf> {
        if let Some(result) = self.remote(crate::backend::task::git::discover(directory)) {
            return result;
        }

        self.passive_path(directory, "--show-toplevel")
    }

    fn passive_path(&self, directory: &Path, flag: &str) -> Result<PathBuf> {
        let out = self.passive_read(directory, &["rev-parse", flag])?;
        let bytes = out.strip_suffix(b"\n").unwrap_or(&out);
        #[cfg(windows)]
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        directory
            .join(os_path(bytes)?)
            .canonicalize()
            .map_err(|e| e.to_string())
    }

    pub fn metadata_directories(&self, root: &Path) -> Result<[PathBuf; 2]> {
        Ok([
            self.passive_path(root, "--absolute-git-dir")?,
            self.passive_path(root, "--git-common-dir")?,
        ])
    }
    /// Read a stored HEAD blob without attributes, text conversion, or fetching.
    pub fn head_blob(&self, root: &Path, relative: &str) -> Result<String> {
        let object = format!("HEAD:{relative}");
        let bytes = self.passive_read(root, &["cat-file", "blob", &object])?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err("Git output exceeds 16 MiB.".into());
        }
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }
    /// Read only working-tree status; no history, branches, remotes or diffs.
    pub fn status_files(&self, root: &Path) -> Result<Vec<FileStatus>> {
        if let Some(result) = self.remote(crate::backend::task::git::status_files(root)) {
            return result;
        }
        self.require_root(root)?;
        Ok(self.read_status(root, &[])?.files)
    }

    fn read_status(&self, root: &Path, flags: &[&str]) -> Result<Snapshot> {
        let mut arguments = args(&["status", "--porcelain=v2", "-z", "--untracked-files=all"]);
        arguments.extend(flags.iter().map(OsString::from));
        parse_status(&self.checked(root, &arguments, None, false)?)
    }

    pub fn snapshot(&self, root: &Path, limit: usize) -> Result<Snapshot> {
        if let Some(result) = self.remote(crate::backend::task::git::snapshot(root, limit)) {
            return result;
        }
        self.repository_snapshot(root, Some(limit))
    }

    /// Read local working-tree and branch information without loading review data.
    pub fn local_status_snapshot(&self, root: &Path) -> Result<Snapshot> {
        if crate::backend::is_remote(root) {
            return Err("A local Git repository is required.".into());
        }
        self.repository_snapshot(root, None)
    }

    fn repository_snapshot(&self, root: &Path, review_limit: Option<usize>) -> Result<Snapshot> {
        self.require_root(root)?;
        let mut snapshot = self.read_status(root, &["--branch", "--ahead-behind"])?;
        snapshot.root = root.to_owned();
        // Include occupancy in the same ref query used by the status bar.
        // Emitting a marker keeps worktree paths containing newlines out of this format.
        // Include push metadata only for HEAD to keep large ref listings bounded.
        let refs = self.command(
            root,
            &[
                "for-each-ref",
                "--sort=refname",
                concat!(
                    "--format=%(refname:short)%00%(refname)%00%(objectname)%00",
                    "%(upstream)%00%(HEAD)%00%(symref)%00%(if)%(worktreepath)%(then)occupied%(end)",
                    "%(if:equals=*)%(HEAD)%(then)%00%(push:remotename)%00%(push:remoteref)%00",
                    "%(push)%00%(upstream:remotename)%(end)",
                ),
                "refs/heads",
                "refs/remotes",
            ],
        )?;
        let mut current_push = None;
        snapshot.branches = refs
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\0');
                let (short, reference, oid) = (fields.next()?, fields.next()?, fields.next()?);
                let (upstream, head, symbolic) = (fields.next()?, fields.next()?, fields.next()?);
                let worktree = fields.next()?;
                if !symbolic.is_empty() {
                    return None;
                }
                let current = head == "*";
                if current {
                    current_push = Some(PushRef {
                        branch: reference,
                        upstream,
                        remote: fields.next()?,
                        remote_ref: fields.next()?,
                        tracking: fields.next()?,
                        upstream_remote: fields.next()?,
                    });
                }
                Some(Branch {
                    name: reference
                        .strip_prefix("refs/heads/")
                        .or_else(|| reference.strip_prefix("refs/remotes/"))
                        .unwrap_or(short)
                        .into(),
                    reference: reference.into(),
                    oid: oid.into(),
                    upstream: upstream.into(),
                    current,
                    remote: reference.starts_with("refs/remotes/"),
                    checked_out_elsewhere: !current && worktree == "occupied",
                })
            })
            .collect();
        if let Some(current) = current_push {
            let (remote, reference, tracking) = self.push_target(root, current)?;
            snapshot.push_remote = remote;
            snapshot.push_ref = reference;
            if let Some(tracking) = tracking {
                if tracking == current.upstream && !snapshot.upstream_missing {
                    snapshot.push_behind = Some(snapshot.behind);
                } else {
                    let output = self.run(
                        root,
                        &args(&[
                            "rev-list",
                            "--count",
                            &format!("{}..{tracking}", snapshot.oid),
                        ]),
                        None,
                        false,
                    )?;
                    if output.success {
                        snapshot.push_behind =
                            String::from_utf8_lossy(&output.stdout).trim().parse().ok();
                    }
                }
            }
        }
        snapshot.remotes = self
            .command(root, &["remote"])?
            .lines()
            .map(str::to_owned)
            .collect();
        snapshot.remote_branches = self.remote_branches(root, &snapshot)?;
        snapshot.operation = self.operation_in_progress(root)?.map(str::to_owned);
        let Some(limit) = review_limit else {
            return Ok(snapshot);
        };
        snapshot.stashes = self.stashes(root)?;
        snapshot.worktrees = self.worktrees(root)?;
        if !snapshot.unborn {
            snapshot.commits = self.history(root, limit)?;
            snapshot.can_undo = snapshot.branch != "(detached)"
                || match snapshot
                    .commits
                    .iter()
                    .find(|commit| commit.oid == snapshot.oid)
                {
                    Some(commit) => !commit.parents.is_empty(),
                    None => self.first_parent(root, &snapshot.oid)?.is_some(),
                };
            snapshot.graph = history_graph(&snapshot.commits);
        }
        Ok(snapshot)
    }
    fn stashes(&self, root: &Path) -> Result<Vec<Stash>> {
        Ok(self
            .command(root, &["stash", "list", "--format=%H%x00%gd%x00%gs"])?
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, '\0');
                Some(Stash {
                    oid: fields.next()?.into(),
                    name: fields.next()?.into(),
                    subject: fields.next()?.into(),
                })
            })
            .collect())
    }

    fn push_target(
        &self,
        root: &Path,
        push: PushRef<'_>,
    ) -> Result<(String, String, Option<String>)> {
        let PushRef {
            branch,
            remote,
            remote_ref,
            tracking,
            upstream_remote,
            ..
        } = push;
        if !tracking.is_empty() {
            return Ok((remote.into(), tracking.into(), Some(tracking.into())));
        }
        if remote.is_empty() || remote == "." {
            return Ok((remote.into(), remote_ref.into(), None));
        }

        // Some Git versions cannot expand @{push} for a triangular workflow
        // using push.default=simple. Use the same-name target Git pushes there.
        let config = |flag: &str, key: &str| {
            self.run(root, &args(&["config", flag, key]), None, false)
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        };
        let target = if !remote_ref.is_empty() {
            remote_ref.to_owned()
        } else {
            let policy = config("--get", "push.default")?;
            let configured = config("--get-all", &format!("remote.{remote}.push"))?;
            if !configured.is_empty()
                || !(policy == "current"
                    || (matches!(policy.as_str(), "" | "simple") && remote != upstream_remote))
            {
                return Ok((remote.into(), String::new(), None));
            }
            branch.to_owned()
        };
        let fetch = config("--get-all", &format!("remote.{remote}.fetch"))?;
        let tracking = configured_tracking_ref(&fetch, &target);
        let label = format!(
            "{remote}/{}",
            target.strip_prefix("refs/heads/").unwrap_or(&target)
        );
        Ok((remote.into(), label, tracking))
    }

    fn operation_in_progress(&self, root: &Path) -> Result<Option<&'static str>> {
        // These operation markers are private to the current worktree,
        // including when its .git file points at a linked worktree directory.
        let out = self.checked(
            root,
            &args(&["rev-parse", "--absolute-git-dir"]),
            None,
            false,
        )?;
        let bytes = out.strip_suffix(b"\n").unwrap_or(&out);
        #[cfg(windows)]
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        let directory = PathBuf::from(os_path(bytes)?);
        Ok([
            ("rebase-apply/applying", "Apply patch in progress"),
            ("rebase-merge", "Rebase in progress"),
            ("rebase-apply", "Rebase in progress"),
            ("MERGE_HEAD", "Merge in progress"),
            ("CHERRY_PICK_HEAD", "Cherry-pick in progress"),
            ("REVERT_HEAD", "Revert in progress"),
        ]
        .into_iter()
        .find_map(|(file, label)| directory.join(file).exists().then_some(label)))
    }
    pub fn history(&self, root: &Path, limit: usize) -> Result<Vec<Commit>> {
        if let Some(result) = self.remote(crate::backend::task::git::history(root, limit)) {
            return result;
        }

        self.scoped_history(root, limit, &HistoryScope::default())
    }
    fn parse_history(out: &str) -> Vec<Commit> {
        let mut fields = out.split('\0');
        let mut commits = Vec::new();
        while let Some(oid) = fields.next() {
            let oid = oid.trim_start_matches('\n');
            if oid.is_empty() {
                break;
            }
            let Some(parents) = fields.next() else {
                break;
            };
            let Some(author) = fields.next() else {
                break;
            };
            let Some(date) = fields.next() else {
                break;
            };
            let Some(refs) = fields.next() else {
                break;
            };
            let Some(subject) = fields.next() else {
                break;
            };
            commits.push(Commit {
                oid: oid.into(),
                parents: parents.split_whitespace().map(str::to_owned).collect(),
                author: author.into(),
                date: date.into(),
                refs: refs.into(),
                subject: subject.into(),
            });
        }
        commits
    }
    pub fn diff(&self, root: &Path, selection: &Selection) -> Result<Diff> {
        if let Some(result) = self.remote(crate::backend::task::git::diff(root, selection.clone()))
        {
            return result;
        }

        if selection.kind == DiffKind::Conflict {
            let path = safe_path(root, &selection.path)?;
            let working = match read_worktree_preview(&path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
                Err(e) if unavailable_preview(&e) => {
                    return Err("Resolve this link, submodule, or large conflict in the editor or a terminal.".into());
                }
                Err(e) => return Err(e.to_string()),
            };
            let mut sides = Vec::new();
            for stage in [1, 2, 3] {
                let mut object = OsString::from(format!(":{stage}:"));
                object.push(selection.path.as_os_str());
                let output = self.run(root, &["show".into(), object], None, false)?;
                sides.push(if output.success {
                    if output.stdout.len() as u64 > PREVIEW_LIMIT || output.stdout.contains(&0) { return Err("Binary or large conflict. Resolve it in the editor or a terminal, then stage the file.".into()); }
                    Some(String::from_utf8(output.stdout).map_err(|_| "This conflict is not UTF-8 text. Resolve it in the editor or a terminal.")?)
                } else { None });
            }
            let mut fingerprint = Sha256::new();
            fingerprint.update((working.len() as u64).to_le_bytes());
            fingerprint.update(&working);
            for side in &sides {
                if let Some(text) = side {
                    fingerprint.update([1]);
                    fingerprint.update((text.len() as u64).to_le_bytes());
                    fingerprint.update(text.as_bytes());
                } else {
                    fingerprint.update([0]);
                }
            }
            let result = Diff {
                conflict: Some(Conflict {
                    marker_width: self.conflict_marker_width(root, &selection.path)?,
                    base: sides.remove(0),
                    ours: sides.remove(0),
                    theirs: sides.remove(0),
                    expected: fingerprint
                        .finalize()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect(),
                }),
                ..Default::default()
            };
            return Ok(result);
        }
        let mut arguments = args(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            if selection.original.is_some() {
                "--find-renames"
            } else {
                "--no-renames"
            },
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--unified=3",
        ]);
        match &selection.kind {
            DiffKind::Staged => arguments.push("--cached".into()),
            DiffKind::Compare { base, head } => {
                check_oid(base)?;
                check_oid(head)?;
                arguments.extend(args(&[base, head]));
            }
            DiffKind::Commit(oid) => {
                check_oid(oid)?;
                if let Some(parent) = self.first_parent(root, oid)? {
                    arguments.extend(args(&[&parent, oid]));
                } else {
                    arguments = args(&[
                        "show",
                        "--format=",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--no-color",
                        "--no-renames",
                        "--unified=3",
                        oid,
                    ]);
                }
            }
            DiffKind::Untracked => {
                let path = safe_path(root, &selection.path)?;
                let (bytes, token) = untracked_file(&path)?;
                let mut diff = untracked_diff(bytes.as_deref());
                diff.discard_token = token;
                return Ok(diff);
            }
            DiffKind::Working => (),
            DiffKind::Conflict => unreachable!(),
        }
        validate_relative(&selection.path)?;
        arguments.push("--".into());
        arguments.push(selection.path.as_os_str().into());
        if let Some(original) = &selection.original {
            validate_relative(original)?;
            arguments.push(original.as_os_str().into());
        }
        let bytes = self.checked(root, &arguments, None, false)?;
        let patch = String::from_utf8_lossy(&bytes).into_owned();
        let applicable = !selection.kind.read_only() && std::str::from_utf8(&bytes).is_ok();
        Ok(Diff::parse(patch, applicable))
    }
    fn conflict_marker_width(&self, root: &Path, path: &Path) -> Result<usize> {
        let arguments = path_args(
            &["check-attr", "-z", "conflict-marker-size"],
            &[path.to_owned()],
        )?;
        let output = self.checked(root, &arguments, None, false)?;
        Ok(output
            .split(|byte| *byte == 0)
            .nth(2)
            .and_then(|value| std::str::from_utf8(value).ok())
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|width| *width > 0)
            .unwrap_or_else(default_marker_width))
    }
    pub fn commit_files(&self, root: &Path, oid: &str) -> Result<Vec<FileStatus>> {
        if let Some(result) = self.remote(crate::backend::task::git::commit_files(root, oid.into()))
        {
            return result;
        }

        check_oid(oid)?;
        if let Some(parent) = self.first_parent(root, oid)? {
            return self.changed_files(root, &parent, oid);
        }
        let arguments = args(&[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-status",
            "-r",
            "-z",
            oid,
            "--",
        ]);
        parse_changed_files(&self.checked(root, &arguments, None, false)?)
    }
    fn changed_files(&self, root: &Path, base: &str, head: &str) -> Result<Vec<FileStatus>> {
        let arguments = args(&[
            "diff",
            "--name-status",
            "--find-renames",
            "-z",
            base,
            head,
            "--",
        ]);
        parse_changed_files(&self.checked(root, &arguments, None, false)?)
    }
    fn first_parent(&self, root: &Path, oid: &str) -> Result<Option<String>> {
        let parents = self.command(root, &["rev-list", "--parents", "-n", "1", oid])?;
        Ok(parents.split_whitespace().nth(1).map(str::to_owned))
    }
    pub fn commit_message(&self, root: &Path, oid: &str) -> Result<String> {
        if let Some(result) =
            self.remote(crate::backend::task::git::commit_message(root, oid.into()))
        {
            return result;
        }

        check_oid(oid)?;
        self.command(root, &["show", "-s", "--format=%B", oid])
    }
    fn head_oid(&self, root: &Path) -> Result<Option<String>> {
        let head = self.run(root, &args(&["rev-parse", "--verify", "HEAD"]), None, false)?;
        Ok(head
            .success
            .then(|| String::from_utf8_lossy(&head.stdout).trim().to_owned()))
    }

    fn symbolic_head(&self, root: &Path) -> Result<Option<String>> {
        let output = self.run(
            root,
            &args(&["symbolic-ref", "--quiet", "HEAD"]),
            None,
            false,
        )?;
        Ok(output
            .success
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    pub fn stage_review(&self, root: &Path, paths: &[PathBuf]) -> Result<StageReview> {
        if let Some(result) = self.remote(crate::backend::task::git::stage_review(
            root,
            paths.to_vec(),
        )) {
            return result;
        }
        self.require_root(root)?;
        if self.operation_in_progress(root)?.is_some()
            || self
                .read_status(root, &[])?
                .files
                .iter()
                .any(|file| file.conflict || file.staged())
        {
            return Err("The index changed. Review the staged changes before committing.".into());
        }
        let branch = self.symbolic_head(root)?;
        let head = self.head_oid(root)?;
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let index = directory.path().join("index");
        let run = |arguments: &[OsString]| {
            let output = self.run_git(
                root,
                arguments,
                None,
                false,
                Invocation::Repository {
                    index: Some(&index),
                },
            )?;
            if output.success {
                Ok(output.stdout)
            } else {
                Err(output.error())
            }
        };
        run(&args(&["read-tree", head.as_deref().unwrap_or("--empty")]))?;
        let base = run(&args(&["write-tree"]))?;
        run(&path_args(&["add", "--all"], paths)?)?;
        let tree = run(&args(&["write-tree"]))?;
        Ok(StageReview {
            branch,
            head,
            base: String::from_utf8_lossy(&base).trim().to_owned(),
            tree: String::from_utf8_lossy(&tree).trim().to_owned(),
        })
    }

    pub fn execute(&self, root: &Path, operation: &Operation) -> Result<String> {
        if let Some(result) =
            self.remote(crate::backend::task::git::execute(root, operation.clone()))
        {
            return result;
        }

        if matches!(operation, Operation::Init) {
            if self.discover(root).is_ok() {
                return Err("This folder already belongs to a Git repository. Refresh or open another folder.".into());
            }
        } else {
            self.require_root(root)?;
        }
        let mut input = None;
        let mut remote = false;
        let arguments = match operation {
            Operation::Stage(paths) => return self.path_operation(root, &["add", "--all"], paths),
            Operation::StageResolved {
                selection,
                expected_index,
                bytes,
            } => return self.stage_resolved(root, selection, expected_index, bytes),
            Operation::Unstage(paths) => {
                let has_head = self
                    .run(root, &args(&["rev-parse", "--verify", "HEAD"]), None, false)?
                    .success;
                return self.path_operation(
                    root,
                    if has_head {
                        &["reset", "-q", "HEAD"]
                    } else {
                        &["rm", "--cached", "-r", "--force", "--ignore-unmatch"]
                    },
                    paths,
                );
            }
            Operation::Hunk {
                selection,
                expected,
                hunk,
            } => {
                let current = self.diff(root, selection)?;
                if current.patch != *expected {
                    return Err(
                        "The file changed since this diff was opened. Refresh and review it again."
                            .into(),
                    );
                }
                let patch = current
                    .hunk_patch(*hunk)
                    .ok_or("This change cannot be staged separately; use the file action.")?;
                input = Some(patch.into_bytes());
                let mut a = args(&["apply", "--cached", "--whitespace=nowarn"]);
                if selection.kind == DiffKind::Staged {
                    a.push("--reverse".into());
                }
                a
            }
            Operation::Lines {
                selection,
                expected,
                lines,
            } => {
                if !matches!(selection.kind, DiffKind::Working | DiffKind::Staged) {
                    return Err("Select lines in a working or staged text diff.".into());
                }
                let current = self.diff(root, selection)?;
                if current.patch != *expected {
                    return Err(
                        "The file changed since this diff was opened. Refresh and review it again."
                            .into(),
                    );
                }
                input = Some(
                    current
                        .lines_patch(lines, selection.kind == DiffKind::Staged)
                        .ok_or("These lines cannot be staged separately; use the file action.")?
                        .into_bytes(),
                );
                args(&["apply", "--cached", "--whitespace=nowarn"])
            }
            Operation::Commit { message, .. } | Operation::CommitMerge { message, .. } => {
                if message.trim().is_empty() {
                    return Err("Enter a commit message first.".into());
                }
                if let Operation::CommitMerge { expected_head, .. } = operation {
                    check_oid(expected_head)?;
                    if self.resolve_commit(root, "HEAD")? != *expected_head
                        || self.operation_in_progress(root)? != Some("Merge in progress")
                    {
                        return Err("The merge changed. Refresh before committing it.".into());
                    }
                }
                input = Some(message.as_bytes().to_vec());
                let mut a = args(&["commit", "--file=-"]);
                if matches!(operation, Operation::Commit { amend: true, .. }) {
                    a.push("--amend".into());
                }
                a
            }
            Operation::StageCommit {
                paths,
                message,
                review,
            } => {
                if message.trim().is_empty() {
                    return Err("Enter a commit message first.".into());
                }
                if self.stage_review(root, paths)? != *review {
                    return Err("The files or checked-out branch changed after review. Review the changes before committing.".into());
                }
                if review.base == review.tree {
                    return Err("There are no reviewed changes to commit.".into());
                }
                // Merge the already-reviewed tree into the index without rereading
                // the worktree or replacing unrelated concurrent index entries.
                self.checked(
                    root,
                    &args(&["read-tree", "-i", "-m", &review.base, &review.tree]),
                    None,
                    false,
                )?;
                if self.command(root, &["write-tree"])?.trim() != review.tree
                    || self.head_oid(root)? != review.head
                    || self.symbolic_head(root)? != review.branch
                {
                    return Err(
                        "The index or HEAD changed. Review the staged changes before committing."
                            .into(),
                    );
                }
                return self.execute(
                    root,
                    &Operation::Commit {
                        message: message.clone(),
                        amend: false,
                    },
                );
            }
            Operation::Switch(branch) => {
                valid_ref(branch)?;
                args(&["switch", "--no-guess", "--", branch])
            }
            Operation::CreateBranch(branch) => {
                valid_ref(branch)?;
                args(&["switch", "-c", branch])
            }
            Operation::TrackBranch {
                local,
                remote: reference,
            } => {
                valid_ref(local)?;
                valid_ref(reference)?;
                let reference = if reference.starts_with("refs/remotes/") {
                    reference.clone()
                } else {
                    format!("refs/remotes/{reference}")
                };
                args(&["switch", "--track", "-c", local, &reference])
            }
            Operation::DeleteBranch(branch) => {
                valid_ref(branch)?;
                args(&["branch", "-d", "--", branch])
            }
            Operation::RenameBranch { old, new } => {
                valid_ref(old)?;
                valid_ref(new)?;
                args(&["branch", "-m", "--", old, new])
            }
            Operation::CreateBranchAt { name, oid } => {
                valid_ref(name)?;
                check_oid(oid)?;
                args(&["branch", "--", name, oid])
            }
            Operation::Rebase(reference) => {
                let oid = self.resolve_commit(root, reference)?;
                // Keep dirty saved files visible instead of silently autostashing them.
                args(&["rebase", "--no-autostash", &oid])
            }
            Operation::Reconcile {
                branch,
                upstream,
                head,
                target,
                rebase,
            } => {
                if self.command(root, &["symbolic-ref", "HEAD"])?.trim()
                    != format!("refs/heads/{branch}")
                    || self
                        .command(root, &["rev-parse", "--symbolic-full-name", "@{upstream}"])?
                        .trim()
                        != upstream
                    || self.resolve_commit(root, "HEAD")? != *head
                    || self.resolve_commit(root, upstream)? != *target
                {
                    return Err(
                        "The branch or its upstream changed. Review the new comparison first."
                            .into(),
                    );
                }
                return self.execute(
                    root,
                    &if *rebase {
                        Operation::Rebase(target.clone())
                    } else {
                        Operation::Merge(target.clone())
                    },
                );
            }
            Operation::SetUpstream { branch, upstream } => {
                valid_ref(branch)?;
                valid_ref(upstream)?;
                args(&[
                    "branch",
                    &format!("--set-upstream-to={upstream}"),
                    "--",
                    branch,
                ])
            }
            Operation::CreateTag { name, oid, message } => {
                valid_ref(name)?;
                check_oid(oid)?;
                if message.trim().is_empty() {
                    return Err("Enter a tag message.".into());
                }
                input = Some(message.as_bytes().to_vec());
                args(&["tag", "-a", "--file=-", "--", name, oid])
            }
            Operation::DeleteTag { name, expected } => {
                valid_ref(name)?;
                check_oid(expected)?;
                let reference = format!("refs/tags/{name}");
                // Compare-and-delete the reviewed object, including annotated tags.
                args(&["update-ref", "-d", &reference, expected])
            }
            Operation::UndoCommit { expected, branch } => {
                check_oid(expected)?;
                let reference = (branch != "(detached)").then(|| format!("refs/heads/{branch}"));
                if self.symbolic_head(root)? != reference
                    || self.head_oid(root)?.as_ref() != Some(expected)
                {
                    return Err(
                        "The branch or HEAD changed. Refresh before undoing the last commit."
                            .into(),
                    );
                }
                let snapshot = self.snapshot(root, 1)?;
                if snapshot.operation.is_some() || snapshot.files.iter().any(|f| f.conflict) {
                    return Err("Finish the current Git operation before undoing a commit.".into());
                }
                let parent = self.first_parent(root, expected)?;
                // Soft-reset semantics, but check HEAD's old value atomically.
                // Updating ORIG_HEAD in the same transaction preserves Git's
                // conventional recovery point without touching index/worktree.
                let transaction = match (reference.as_deref(), parent.as_deref()) {
                    (Some(reference), Some(parent)) => {
                        format!("update {reference} {parent} {expected}\n")
                    }
                    (None, Some(parent)) => {
                        format!("option no-deref\nupdate HEAD {parent} {expected}\n")
                    }
                    (Some(reference), None) => format!("delete {reference} {expected}\n"),
                    (None, None) => {
                        return Err("Switch to a branch before undoing an initial commit.".into())
                    }
                } + &format!("update ORIG_HEAD {expected}\n");
                self.operation_output(
                    root,
                    &args(&["update-ref", "-m", "hedit: undo last commit", "--stdin"]),
                    Some(transaction.as_bytes()),
                    false,
                )?;
                return Ok("Last commit undone. Index and working files preserved; its changes remain staged.".into());
            }
            Operation::Merge(branch) => {
                valid_ref(branch)?;
                args(&["merge", "--no-edit", "--", branch])
            }
            Operation::CherryPick(oid) => {
                check_oid(oid)?;
                args(&["cherry-pick", "--no-edit", oid])
            }
            Operation::Revert(oid) => {
                check_oid(oid)?;
                args(&["revert", "--no-edit", oid])
            }
            Operation::Continue(kind) | Operation::Abort(kind) => {
                let command = match kind.as_str() {
                    "Merge in progress" => "merge",
                    "Cherry-pick in progress" => "cherry-pick",
                    "Revert in progress" => "revert",
                    "Rebase in progress" => "rebase",
                    "Apply patch in progress" => "am",
                    _ => return Err("Unknown Git operation.".into()),
                };
                if self.operation_in_progress(root)? != Some(kind.as_str()) {
                    return Err(
                        "The Git operation changed. Refresh and review the repository.".into(),
                    );
                }
                let flag = if matches!(operation, Operation::Continue(_)) {
                    "--continue"
                } else {
                    "--abort"
                };
                args(&[command, flag])
            }
            Operation::Stash(message) => {
                args(&["stash", "push", "--include-untracked", "--message", message])
            }
            Operation::ApplyStash(oid) => {
                check_oid(oid)?;
                args(&["stash", "apply", "--index", oid])
            }
            Operation::DropStash { name, oid, subject } => {
                self.require_stash(root, name, oid, subject)?;
                args(&["stash", "drop", name])
            }
            Operation::Fetch => {
                remote = true;
                args(&["fetch", "--all", "--prune"])
            }
            Operation::AddRemote { name, url } => {
                valid_ref(name)?;
                if url.trim().is_empty() {
                    return Err("Enter a remote URL.".into());
                }
                args(&["remote", "add", "--", name, url])
            }
            Operation::RemoveRemote(name) => {
                valid_ref(name)?;
                args(&["remote", "remove", name])
            }
            Operation::Pull => {
                remote = true;
                args(&["pull", "--ff-only", "--no-rebase"])
            }
            Operation::Push => {
                remote = true;
                args(&["push"])
            }
            Operation::Sync => {
                return self.sync(root);
            }
            Operation::Publish {
                remote: name,
                branch,
            } => {
                valid_ref(name)?;
                valid_ref(branch)?;
                remote = true;
                args(&[
                    "push",
                    "--set-upstream",
                    name,
                    &format!("refs/heads/{branch}:refs/heads/{branch}"),
                ])
            }
            Operation::Discard {
                selection,
                expected,
                backup,
            } => {
                if selection.kind != DiffKind::Working {
                    return Err("Only tracked working changes can be discarded.".into());
                }
                if self.diff(root, selection)?.patch != *expected {
                    return Err("The file changed. Refresh and review it before discarding.".into());
                }
                let path = safe_path(root, &selection.path)?;
                let saved = backup_file(&path, backup)?;
                if self.diff(root, selection)?.patch != *expected {
                    return Err("The file changed while it was being backed up.".into());
                }
                self.checked(
                    root,
                    &path_args(
                        &["restore", "--worktree"],
                        std::slice::from_ref(&selection.path),
                    )?,
                    None,
                    false,
                )?;
                return Ok(saved.map_or_else(
                    || "Working file restored from the index.".into(),
                    |path| format!("Working file restored. Backup: {}", path.display()),
                ));
            }
            Operation::DiscardUntracked {
                path,
                expected,
                backup,
                prefer_trash,
            } => return self.discard_untracked(root, path, expected, backup, *prefer_trash),
            Operation::DiscardLines {
                selection,
                expected,
                lines,
                backup,
            } => {
                if selection.kind != DiffKind::Working {
                    return Err("Select lines in a working text diff.".into());
                }
                let current = self.diff(root, selection)?;
                if current.patch != *expected {
                    return Err("The file changed. Refresh and review it before discarding.".into());
                }
                let patch = current
                    .lines_patch(lines, true)
                    .ok_or("These lines cannot be discarded separately.")?;
                let path = safe_path(root, &selection.path)?;
                let saved = backup_file(&path, backup)?;
                if self.diff(root, selection)?.patch != *expected {
                    return Err("The file changed while it was being backed up.".into());
                }
                self.checked(
                    root,
                    &args(&["apply", "--whitespace=nowarn"]),
                    Some(patch.as_bytes()),
                    false,
                )?;
                return Ok(saved.map_or_else(
                    || "Selected working changes discarded.".into(),
                    |path| {
                        format!(
                            "Selected working changes discarded. Backup: {}",
                            path.display()
                        )
                    },
                ));
            }
            Operation::Resolve {
                selection,
                ours,
                expected,
                backup,
            } => {
                if selection.kind != DiffKind::Conflict {
                    return Err("This file is not an unresolved conflict.".into());
                }
                let current = self.diff(root, selection)?;
                if current
                    .conflict
                    .as_ref()
                    .is_none_or(|c| &c.expected != expected)
                {
                    return Err(
                        "The conflict file or index changed. Refresh and review both sides again."
                            .into(),
                    );
                }
                let path = safe_path(root, &selection.path)?;
                let saved = backup_file(&path, backup)?;
                self.checked(
                    root,
                    &path_args(
                        &["checkout", if *ours { "--ours" } else { "--theirs" }],
                        std::slice::from_ref(&selection.path),
                    )?,
                    None,
                    false,
                )?;
                return Ok(format!("Conflict side restored. Review, save and stage the file to mark it resolved.{}", saved.map_or(String::new(), |p| format!(" Backup: {}",p.display()))));
            }
            Operation::Init => args(&["init"]),
            Operation::Repository(operation) => return self.execute_repository(root, operation),
        };
        self.operation_output(root, &arguments, input.as_deref(), remote)
    }
    fn sync(&self, root: &Path) -> Result<String> {
        let branch = self.command(root, &["symbolic-ref", "--quiet", "HEAD"])?;
        let branch = branch.trim_end_matches(['\r', '\n']);
        let upstream = self.command(
            root,
            &[
                "for-each-ref",
                "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)",
                branch,
            ],
        )?;
        let fields: Vec<_> = upstream
            .trim_end_matches(['\r', '\n'])
            .split('\0')
            .collect();
        let [remote, target, tracking] = fields.as_slice() else {
            return Err("Set an upstream before syncing this branch.".into());
        };
        if remote.is_empty() || target.is_empty() || tracking.is_empty() {
            return Err("Set an upstream before syncing this branch.".into());
        }
        let pull =
            self.operation_output(root, &args(&["pull", "--", remote, target]), None, true)?;
        let outgoing = self
            .command(
                root,
                &["rev-list", "-1", &format!("{tracking}..{branch}"), "--"],
            )
            .map_err(|error| {
                format!("Pull completed. Could not check outgoing commits.\n{error}")
            })?;
        if outgoing.trim().is_empty() {
            return Ok(pull);
        }
        let push = self
            .operation_output(
                root,
                &args(&["push", "--", remote, &format!("{branch}:{target}")]),
                None,
                true,
            )
            .map_err(|error| format!("Pull completed. Push failed.\n{error}"))?;
        Ok(format!("{pull}\n{push}"))
    }

    fn discard_untracked(
        &self,
        root: &Path,
        relative: &Path,
        expected: &str,
        backup: &Path,
        prefer_trash: bool,
    ) -> Result<String> {
        let path = safe_path(root, relative)?;
        let relative = relative.to_owned();
        let check = || -> Result<()> {
            let listed = self.checked(
                root,
                &path_args(
                    &["ls-files", "--others", "--exclude-standard", "-z"],
                    std::slice::from_ref(&relative),
                )?,
                None,
                false,
            )?;
            if listed
                .strip_suffix(&[0])
                .map(os_path)
                .transpose()?
                .as_deref()
                != Some(relative.as_os_str())
                || untracked_file(&path)?.1.as_deref() != Some(expected)
            {
                return Err(
                    "The untracked file changed. Refresh and review it before discarding.".into(),
                );
            }
            Ok(())
        };
        check()?;
        if prefer_trash {
            match crate::folder::trash_path(&path) {
                Ok(()) => return Ok("Untracked file moved to the system Trash.".into()),
                Err(_) => check()?,
            }
        }
        let saved = backup_file(&path, backup)?.ok_or("The untracked file no longer exists.")?;
        check()?;
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        Ok(format!(
            "Untracked file removed. Backup: {}",
            saved.display()
        ))
    }

    fn operation_output(
        &self,
        root: &Path,
        arguments: &[OsString],
        input: Option<&[u8]>,
        remote: bool,
    ) -> Result<String> {
        let output = self.run(root, arguments, input, remote)?;
        if !output.success {
            return Err(output.error());
        }
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout).trim(),
            output.stderr
        )
        .trim()
        .to_owned();
        Ok(if text.is_empty() {
            "Git operation completed.".into()
        } else {
            text
        })
    }
    fn path_operation(&self, root: &Path, prefix: &[&str], paths: &[PathBuf]) -> Result<String> {
        if paths.is_empty() {
            return Err("No files selected.".into());
        }
        let mut input = Vec::new();
        for path in paths {
            validate_relative(path)?;
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                input.extend_from_slice(path.as_os_str().as_bytes());
            }
            #[cfg(not(unix))]
            input.extend_from_slice(
                path.to_str()
                    .ok_or("This path cannot be passed to Git as UTF-8.")?
                    .as_bytes(),
            );
            input.push(0);
        }
        let mut arguments = args(prefix);
        arguments.extend(args(&["--pathspec-from-file=-", "--pathspec-file-nul"]));
        self.operation_output(root, &arguments, Some(&input), false)
    }
    pub fn clone_repository(&self, url: &str, destination: &Path) -> Result<PathBuf> {
        if let Some(result) = self.remote(crate::backend::task::git::clone_repository(
            destination,
            url.into(),
        )) {
            return result;
        }

        let parent = destination
            .parent()
            .ok_or("Enter a full destination path.")?;
        let name = destination.file_name().ok_or("Enter a new folder name.")?;
        if !destination.is_absolute() || destination.exists() {
            return Err("Choose an absolute path to a new, nonexistent folder.".into());
        }
        if url.trim().is_empty() {
            return Err("Enter a repository URL or local path.".into());
        }
        self.checked(
            parent,
            &["clone".into(), "--".into(), url.into(), name.into()],
            None,
            true,
        )?;
        self.discover(destination)
    }
    /// A selected repository is an exact working-tree root, never a directory
    /// from which Git may silently discover a different enclosing repository.
    fn require_root(&self, root: &Path) -> Result<()> {
        let expected = root
            .canonicalize()
            .map_err(|e| format!("Cannot access the selected repository: {e}"))?;
        let actual = self
            .discover(root)
            .map_err(|e| format!("Cannot access the selected repository: {e}"))?;
        if actual != expected {
            return Err(format!("The selected repository at {} is no longer available. Open the repository again before running Git actions.",root.display()));
        }
        Ok(())
    }
}

fn configured_tracking_ref(config: &str, target: &str) -> Option<String> {
    let capture = |pattern: &str| -> Option<&str> {
        match pattern.split_once('*') {
            Some((start, end)) => target.strip_prefix(start)?.strip_suffix(end),
            None => (pattern == target).then_some(""),
        }
    };
    if config
        .lines()
        .filter_map(|line| line.strip_prefix('^'))
        .any(|pattern| capture(pattern).is_some())
    {
        return None;
    }
    config.lines().find_map(|line| {
        let (source, destination) = line.trim_start_matches('+').split_once(':')?;
        let matched = capture(source)?;
        (!destination.is_empty()).then(|| destination.replacen('*', matched, 1))
    })
}

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}
fn path_args(prefix: &[&str], paths: &[PathBuf]) -> Result<Vec<OsString>> {
    if paths.is_empty() {
        return Err("No files selected.".into());
    }
    let mut out = args(prefix);
    out.push("--".into());
    for path in paths {
        validate_relative(path)?;
        out.push(path.as_os_str().into());
    }
    Ok(out)
}
fn validate_relative(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty()
        || path.as_os_str().as_encoded_bytes().contains(&0)
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Git paths must stay inside the repository.".into());
    }
    Ok(())
}
fn safe_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    validate_relative(relative)?;
    let path = root.join(relative);
    let mut parent = path.parent().ok_or("Invalid file path.")?;
    loop {
        match parent.canonicalize() {
            Ok(parent) => {
                if !parent.starts_with(root.canonicalize().map_err(|e| e.to_string())?) {
                    return Err("This file resolves outside the repository.".into());
                }
                break;
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && parent.symlink_metadata().is_err() =>
            {
                parent = parent.parent().ok_or("Invalid file parent.")?
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(path)
}

fn read_worktree_preview(path: &Path) -> io::Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular file.",
        ));
    }
    let file = crate::file_io::open_regular_nofollow(path)?;
    crate::file_io::read_bounded(file, PREVIEW_LIMIT)
}

fn untracked_file(path: &Path) -> Result<(Option<Vec<u8>>, Option<String>)> {
    let metadata = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Ok((None, None));
    }
    let bytes = if metadata.len() > PREVIEW_LIMIT {
        None
    } else {
        match read_worktree_preview(path) {
            Ok(bytes) => Some(bytes),
            Err(e) if unavailable_preview(&e) => None,
            Err(e) => return Err(e.to_string()),
        }
    };
    // Large files use the entry metadata so previewing them stays bounded.
    let token = untracked_token(&metadata, bytes.as_deref())?;
    Ok((bytes, Some(token)))
}

fn untracked_diff(bytes: Option<&[u8]>) -> Diff {
    let Some(bytes) = bytes else {
        return Diff::message(
            "New file. Preview is unavailable for folders, links, or files larger than 2 MiB.",
        );
    };
    let Some(text) = std::str::from_utf8(bytes)
        .ok()
        .filter(|_| !bytes.contains(&0))
    else {
        return Diff::message("New binary file. Use Stage file to include it in the next commit.");
    };
    let mut patch = format!("New file\n@@ -0,0 +1,{} @@\n", text.lines().count());
    for line in text.split_inclusive('\n') {
        patch.push('+');
        patch.push_str(line);
    }
    if !text.is_empty() && !text.ends_with('\n') {
        patch.push_str("\n\\ No newline at end of file\n");
    }
    Diff::parse(patch, false)
}

fn untracked_token(metadata: &std::fs::Metadata, bytes: Option<&[u8]>) -> Result<String> {
    let modified = metadata.modified().map_err(|e| e.to_string())?;
    let mut token = format!("{}:{modified:?}", metadata.len());
    #[cfg(unix)]
    {
        use std::{fmt::Write as _, os::unix::fs::MetadataExt};
        let _ = write!(
            token,
            ":{}:{}:{}:{}",
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec()
        );
    }
    if let Some(bytes) = bytes {
        use std::fmt::Write as _;
        token.push(':');
        for byte in Sha256::digest(bytes) {
            let _ = write!(token, "{byte:02x}");
        }
    }
    Ok(token)
}

fn unavailable_preview(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData
    )
}

fn backup_file(path: &Path, directory: &Path) -> Result<Option<PathBuf>> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
        Ok(meta) if !meta.is_file() => return Err("Only regular files can be replaced here. Use Git in a terminal for links and submodules.".into()),
        Ok(_) => (),
    }
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut copy = tempfile::Builder::new()
        .prefix("git-file-")
        .tempfile_in(directory)
        .map_err(|e| e.to_string())?;
    let mut source = crate::file_io::open_regular_nofollow(path).map_err(|e| e.to_string())?;
    std::io::copy(&mut source, &mut copy).map_err(|e| e.to_string())?;
    copy.as_file().sync_all().map_err(|e| e.to_string())?;
    let (_, saved) = copy.keep().map_err(|e| e.to_string())?;
    Ok(Some(saved))
}
fn check_oid(oid: &str) -> Result<()> {
    if !(oid.len() == 40 || oid.len() == 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid Git object ID.".into());
    }
    Ok(())
}

/// Git for Windows rejects extended paths in worktree arguments and its
/// index environment variable. Keep the canonical paths for our own checks.
fn git_existing_path(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        use std::path::Prefix;

        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next() {
            let mut ordinary = match prefix.kind() {
                Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:\\", char::from(drive))),
                Prefix::VerbatimUNC(server, share) => {
                    let mut unc = OsString::from(r"\\");
                    unc.push(server);
                    unc.push(r"\");
                    unc.push(share);
                    unc.push(r"\");
                    PathBuf::from(unc)
                }
                _ => return Ok(path.to_owned()),
            };
            if components.next() != Some(Component::RootDir) {
                return Err("Git requires an absolute filesystem path.".into());
            }
            ordinary.push(components.as_path());
            if ordinary.canonicalize().map_err(|error| error.to_string())? != path {
                return Err(
                    "Git cannot address this Windows path without changing its meaning.".into(),
                );
            }
            return Ok(ordinary);
        }
    }
    Ok(path.to_owned())
}

fn valid_ref(name: &str) -> Result<()> {
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
        return Err("Invalid branch or remote name.".into());
    }
    Ok(())
}
#[cfg(unix)]
fn os_path(bytes: &[u8]) -> Result<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes.to_vec()))
}
#[cfg(not(unix))]
fn os_path(bytes: &[u8]) -> Result<OsString> {
    String::from_utf8(bytes.to_vec())
        .map(OsString::from)
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
struct PushRef<'a> {
    branch: &'a str,
    upstream: &'a str,
    remote: &'a str,
    remote_ref: &'a str,
    tracking: &'a str,
    upstream_remote: &'a str,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    #[serde(with = "crate::wire_path")]
    pub root: PathBuf,
    pub branch: String,
    pub oid: String,
    pub upstream: String,
    #[serde(default)]
    pub upstream_missing: bool,
    pub ahead: usize,
    pub behind: usize,
    #[serde(default)]
    pub push_remote: String,
    #[serde(default)]
    pub push_ref: String,
    #[serde(default)]
    pub push_behind: Option<usize>,
    #[serde(default)]
    pub can_undo: bool,
    pub unborn: bool,
    pub files: Vec<FileStatus>,
    pub branches: Vec<Branch>,
    pub commits: Vec<Commit>,
    pub graph: Vec<GraphRow>,
    pub stashes: Vec<Stash>,
    pub remotes: Vec<String>,
    pub operation: Option<String>,
    #[serde(default)]
    pub worktrees: Vec<Worktree>,
    #[serde(default)]
    pub remote_branches: Vec<RemoteBranch>,
}
impl Snapshot {
    pub fn can_push(&self) -> bool {
        !self.unborn
            && self.operation.is_none()
            && !self.push_remote.is_empty()
            && self.push_behind.unwrap_or_default() == 0
    }

    pub fn push_destination(&self) -> &str {
        if !self.push_ref.is_empty() {
            self.push_ref
                .strip_prefix("refs/remotes/")
                .unwrap_or(&self.push_ref)
        } else if !self.push_remote.is_empty() {
            &self.push_remote
        } else {
            "the configured push destination"
        }
    }

    pub fn upstream_reference(&self) -> &str {
        self.branches
            .iter()
            .find(|branch| branch.current && !branch.upstream.is_empty())
            .map_or(&self.upstream, |branch| &branch.upstream)
    }

    pub fn merging(&self) -> bool {
        self.operation.as_deref() == Some("Merge in progress")
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileStatus {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    #[serde(with = "crate::wire_path::option")]
    pub original: Option<PathBuf>,
    pub index: char,
    pub worktree: char,
    pub conflict: bool,
}
impl FileStatus {
    pub fn untracked(&self) -> bool {
        self.index == '?'
    }
    pub fn staged(&self) -> bool {
        !self.conflict && !matches!(self.index, ' ' | '.' | '?')
    }
    pub fn working(&self) -> bool {
        !self.conflict && (self.untracked() || !matches!(self.worktree, ' ' | '.'))
    }
    pub fn paths(&self) -> Vec<PathBuf> {
        let mut p = vec![self.path.clone()];
        if let Some(old) = &self.original {
            p.push(old.clone());
        }
        p
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Branch {
    pub name: String,
    pub reference: String,
    pub oid: String,
    pub upstream: String,
    pub current: bool,
    pub remote: bool,
    #[serde(default)]
    pub checked_out_elsewhere: bool,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Commit {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub date: String,
    pub refs: String,
    pub subject: String,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Stash {
    pub oid: String,
    pub name: String,
    pub subject: String,
}
/// Lanes follow actual parent IDs, including forks and merges. Edges meet at
/// the commit node; ongoing lanes continue through the complete row.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct GraphRow {
    pub node: usize,
    pub width: usize,
    pub edges: Vec<(usize, usize, bool)>,
    pub incoming: bool,
}
pub fn history_graph(commits: &[Commit]) -> Vec<GraphRow> {
    let mut lanes: Vec<String> = Vec::new();
    let mut rows = Vec::new();
    for commit in commits {
        let incoming = lanes.contains(&commit.oid);
        let node = lanes
            .iter()
            .position(|id| id == &commit.oid)
            .unwrap_or_else(|| {
                lanes.push(commit.oid.clone());
                lanes.len() - 1
            });
        let before = lanes.clone();
        lanes.remove(node);
        for (offset, parent) in commit.parents.iter().enumerate() {
            if !lanes.contains(parent) {
                lanes.insert((node + offset).min(lanes.len()), parent.clone());
            }
        }
        let mut edges = Vec::new();
        for (from, oid) in before.iter().enumerate() {
            if from != node {
                if let Some(to) = lanes.iter().position(|id| id == oid) {
                    edges.push((from, to, false));
                }
            }
        }
        for parent in &commit.parents {
            if let Some(to) = lanes.iter().position(|id| id == parent) {
                edges.push((node, to, true));
            }
        }
        rows.push(GraphRow {
            node,
            width: before.len().max(lanes.len()),
            edges,
            incoming,
        });
    }
    rows
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiffKind {
    Working,
    Staged,
    Untracked,
    Commit(String),
    Compare { base: String, head: String },
    Conflict,
}
impl DiffKind {
    pub fn read_only(&self) -> bool {
        matches!(self, Self::Commit(_) | Self::Compare { .. })
    }

    pub fn can_discard(&self) -> bool {
        matches!(self, Self::Working | Self::Untracked)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    pub kind: DiffKind,
    #[serde(default, with = "crate::wire_path::option")]
    pub original: Option<PathBuf>,
}
impl FileStatus {
    pub fn selection(&self, kind: DiffKind) -> Selection {
        let code = if kind == DiffKind::Working {
            self.worktree
        } else {
            self.index
        };
        Selection {
            path: self.path.clone(),
            original: if code == 'R' {
                self.original.clone()
            } else {
                None
            },
            kind,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StageReview {
    branch: Option<String>,
    head: Option<String>,
    base: String,
    tree: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Operation {
    Stage(#[serde(with = "crate::wire_path::vec")] Vec<PathBuf>),
    StageResolved {
        selection: Selection,
        expected_index: Vec<u8>,
        bytes: Vec<u8>,
    },
    Unstage(#[serde(with = "crate::wire_path::vec")] Vec<PathBuf>),
    Hunk {
        selection: Selection,
        expected: String,
        hunk: usize,
    },
    Lines {
        selection: Selection,
        expected: String,
        /// Indices into the reviewed Diff::lines, including only additions/deletions.
        lines: Vec<usize>,
    },
    Commit {
        message: String,
        amend: bool,
    },
    CommitMerge {
        message: String,
        expected_head: String,
    },
    StageCommit {
        #[serde(with = "crate::wire_path::vec")]
        paths: Vec<PathBuf>,
        message: String,
        review: StageReview,
    },
    Switch(String),
    CreateBranch(String),
    TrackBranch {
        local: String,
        remote: String,
    },
    DeleteBranch(String),
    RenameBranch {
        old: String,
        new: String,
    },
    CreateBranchAt {
        name: String,
        oid: String,
    },
    SetUpstream {
        branch: String,
        upstream: String,
    },
    Rebase(String),
    Reconcile {
        branch: String,
        upstream: String,
        head: String,
        target: String,
        rebase: bool,
    },
    CreateTag {
        name: String,
        oid: String,
        message: String,
    },
    DeleteTag {
        name: String,
        expected: String,
    },
    UndoCommit {
        expected: String,
        branch: String,
    },
    Merge(String),
    CherryPick(String),
    Revert(String),
    Continue(String),
    Abort(String),
    Stash(String),
    ApplyStash(String),
    DropStash {
        name: String,
        oid: String,
        subject: String,
    },
    Fetch,
    AddRemote {
        name: String,
        url: String,
    },
    RemoveRemote(String),
    Pull,
    Push,
    Sync,
    Publish {
        remote: String,
        branch: String,
    },
    Discard {
        selection: Selection,
        expected: String,
        #[serde(with = "crate::wire_path")]
        backup: PathBuf,
    },
    DiscardUntracked {
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        expected: String,
        #[serde(with = "crate::wire_path")]
        backup: PathBuf,
        prefer_trash: bool,
    },
    DiscardLines {
        selection: Selection,
        expected: String,
        lines: Vec<usize>,
        #[serde(with = "crate::wire_path")]
        backup: PathBuf,
    },
    Resolve {
        selection: Selection,
        ours: bool,
        expected: String,
        #[serde(with = "crate::wire_path")]
        backup: PathBuf,
    },
    Init,
    Repository(RepositoryOperation),
}
impl Operation {
    pub fn changes_worktree(&self) -> bool {
        if let Self::Repository(operation) = self {
            return operation.changes_worktree();
        }
        matches!(
            self,
            Self::Switch(_)
                | Self::CreateBranch(_)
                | Self::TrackBranch { .. }
                | Self::Merge(_)
                | Self::Rebase(_)
                | Self::Reconcile { .. }
                | Self::CherryPick(_)
                | Self::Revert(_)
                | Self::Continue(_)
                | Self::Abort(_)
                | Self::Stash(_)
                | Self::ApplyStash(_)
                | Self::Pull
                | Self::Sync
                | Self::Discard { .. }
                | Self::DiscardUntracked { .. }
                | Self::DiscardLines { .. }
                | Self::Resolve { .. }
        )
    }
}

fn parse_changed_files(raw: &[u8]) -> Result<Vec<FileStatus>> {
    let mut parts = raw.split(|byte| *byte == 0);
    let mut files = Vec::new();
    while let Some(code) = parts.next().and_then(|code| code.first()) {
        let first = parts.next().ok_or("Incomplete Git file list.")?;
        let (original, path) = if matches!(code, b'R' | b'C') {
            let second = parts.next().ok_or("Incomplete Git rename record.")?;
            (Some(PathBuf::from(os_path(first)?)), second)
        } else {
            (None, first)
        };
        files.push(FileStatus {
            path: PathBuf::from(os_path(path)?),
            original,
            index: *code as char,
            worktree: ' ',
            conflict: false,
        });
    }
    Ok(files)
}

fn parse_status(raw: &[u8]) -> Result<Snapshot> {
    let mut snapshot = Snapshot::default();
    let mut upstream_resolved = false;
    let mut records = raw.split(|b| *b == 0);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if record[0] == b'#' {
            let text = String::from_utf8_lossy(record);
            if let Some(v) = text.strip_prefix("# branch.head ") {
                snapshot.branch = v.into();
            }
            if let Some(v) = text.strip_prefix("# branch.oid ") {
                snapshot.oid = v.into();
                snapshot.unborn = v == "(initial)";
            }
            if let Some(v) = text.strip_prefix("# branch.upstream ") {
                snapshot.upstream = v.into();
            }
            if let Some(v) = text.strip_prefix("# branch.ab ") {
                upstream_resolved = true;
                let mut parts = v.split_whitespace();
                snapshot.ahead = parts
                    .next()
                    .and_then(|v| v.trim_start_matches('+').parse().ok())
                    .unwrap_or(0);
                snapshot.behind = parts
                    .next()
                    .and_then(|v| v.trim_start_matches('-').parse().ok())
                    .unwrap_or(0);
            }
            continue;
        }
        if record.starts_with(b"? ") {
            snapshot.files.push(FileStatus {
                path: PathBuf::from(os_path(&record[2..])?),
                original: None,
                index: '?',
                worktree: '?',
                conflict: false,
            });
            continue;
        }
        let count = match record[0] {
            b'1' => 9,
            b'2' => 10,
            b'u' => 11,
            _ => continue,
        };
        let fields: Vec<_> = record.splitn(count, |b| *b == b' ').collect();
        if fields.len() != count || fields[1].len() != 2 {
            return Err("Invalid Git status response.".into());
        }
        let original = if record[0] == b'2' {
            Some(PathBuf::from(os_path(
                records.next().ok_or("Incomplete rename record.")?,
            )?))
        } else {
            None
        };
        snapshot.files.push(FileStatus {
            path: PathBuf::from(os_path(fields[count - 1])?),
            original,
            index: fields[1][0] as char,
            worktree: fields[1][1] as char,
            conflict: record[0] == b'u',
        });
    }
    snapshot.upstream_missing =
        !snapshot.unborn && !snapshot.upstream.is_empty() && !upstream_resolved;
    Ok(snapshot)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DiffLine {
    pub text: String,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub kind: char,
    pub hunk: Option<usize>,
    /// Changed byte ranges in the source text (excluding the diff prefix).
    pub emphasis: Vec<std::ops::Range<usize>>,
}
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Diff {
    pub patch: String,
    #[serde(default)]
    pub discard_token: Option<String>,
    pub lines: Vec<DiffLine>,
    pub hunks: Vec<(usize, usize)>,
    pub applicable: bool,
    pub additions: usize,
    pub deletions: usize,
    pub max_line_chars: usize,
    pub conflict: Option<Conflict>,
    pub split_rows: Vec<(Option<usize>, Option<usize>)>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Conflict {
    #[serde(default = "default_marker_width")]
    pub marker_width: usize,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    pub expected: String,
}
fn default_marker_width() -> usize {
    7
}
impl Diff {
    fn message(message: &str) -> Self {
        Self::parse(message.into(), false)
    }
    pub fn parse(patch: String, applicable: bool) -> Self {
        let mut result = Self {
            patch,
            applicable,
            ..Default::default()
        };
        let (mut old, mut new, mut offset, mut hunk) = (0, 0, 0, None::<usize>);
        for line in result.patch.split_inclusive('\n') {
            let text = line.trim_end_matches('\n').trim_end_matches('\r');
            result.max_line_chars = result.max_line_chars.max(text.chars().take(16_384).count());
            let mut kind = 'i';
            let mut old_line = None;
            let mut new_line = None;
            if text.starts_with("@@ ") {
                if let Some(index) = hunk {
                    result.hunks[index].1 = offset;
                }
                hunk = Some(result.hunks.len());
                result.hunks.push((offset, result.patch.len()));
                let parts: Vec<_> = text.split_whitespace().collect();
                old = parts
                    .get(1)
                    .and_then(|s| s.trim_start_matches('-').split(',').next()?.parse().ok())
                    .unwrap_or(1);
                new = parts
                    .get(2)
                    .and_then(|s| s.trim_start_matches('+').split(',').next()?.parse().ok())
                    .unwrap_or(1);
                kind = '@';
            } else if hunk.is_some() {
                kind = text.chars().next().unwrap_or(' ');
                match kind {
                    '+' => {
                        new_line = Some(new);
                        new += 1;
                        result.additions += 1;
                    }
                    '-' => {
                        old_line = Some(old);
                        old += 1;
                        result.deletions += 1;
                    }
                    ' ' => {
                        old_line = Some(old);
                        new_line = Some(new);
                        old += 1;
                        new += 1;
                    }
                    _ => (),
                }
            }
            if hunk.is_some()
                || !(text.starts_with("diff --git ")
                    || text.starts_with("index ")
                    || text.starts_with("--- ")
                    || text.starts_with("+++ "))
            {
                result.lines.push(DiffLine {
                    text: text.into(),
                    old: old_line,
                    new: new_line,
                    kind,
                    hunk,
                    emphasis: vec![],
                });
            }
            offset += line.len();
        }
        let mut i = 0;
        while i < result.lines.len() {
            if matches!(result.lines[i].kind, '-' | '+') {
                let (mut removed, mut added, mut markers) = (Vec::new(), Vec::new(), Vec::new());
                while i < result.lines.len() && matches!(result.lines[i].kind, '-' | '+' | '\\') {
                    match result.lines[i].kind {
                        '-' => removed.push(i),
                        '+' => added.push(i),
                        _ => markers.push(i),
                    }
                    i += 1;
                }
                for offset in 0..removed.len().max(added.len()) {
                    result
                        .split_rows
                        .push((removed.get(offset).copied(), added.get(offset).copied()));
                }
                for marker in markers {
                    result.split_rows.push((Some(marker), Some(marker)));
                }
            } else {
                result.split_rows.push((Some(i), Some(i)));
                i += 1;
            }
        }
        // Compute character changes on the worker that parsed the patch. Bound
        // both input size and total time; row backgrounds remain the fallback.
        let deadline = Instant::now() + Duration::from_millis(20);
        for row in 0..result.split_rows.len() {
            let (Some(old), Some(new)) = result.split_rows[row] else {
                continue;
            };
            if old == new || Instant::now() >= deadline {
                continue;
            }
            let before = result.lines[old].text.get(1..).unwrap_or("");
            let after = result.lines[new].text.get(1..).unwrap_or("");
            if before.len() + after.len() > 16_384 {
                continue;
            }
            let changes = similar::TextDiff::configure()
                .deadline(deadline)
                .diff_chars(before, after);
            let (mut old_offset, mut new_offset) = (0, 0);
            let (mut removed, mut added): (
                Vec<std::ops::Range<usize>>,
                Vec<std::ops::Range<usize>>,
            ) = (Vec::new(), Vec::new());
            for change in changes.iter_all_changes() {
                let len = change.value().len();
                match change.tag() {
                    similar::ChangeTag::Delete => {
                        if let Some(last) = removed.last_mut().filter(|r| r.end == old_offset) {
                            last.end += len;
                        } else {
                            removed.push(old_offset..old_offset + len);
                        }
                        old_offset += len;
                    }
                    similar::ChangeTag::Insert => {
                        if let Some(last) = added.last_mut().filter(|r| r.end == new_offset) {
                            last.end += len;
                        } else {
                            added.push(new_offset..new_offset + len);
                        }
                        new_offset += len;
                    }
                    similar::ChangeTag::Equal => {
                        old_offset += len;
                        new_offset += len;
                    }
                }
            }
            result.lines[old].emphasis = removed;
            result.lines[new].emphasis = added;
        }
        result
    }
    pub fn hunk_patch(&self, index: usize) -> Option<String> {
        if !self.supports_partial() {
            return None;
        }
        let (start, end) = *self.hunks.get(index)?;
        let header_end = self.hunks.first()?.0;
        let header = &self.patch[..header_end];
        Some(format!("{}{}", header, &self.patch[start..end]))
    }
    pub fn supports_partial(&self) -> bool {
        let Some(&(header_end, _)) = self.hunks.first() else {
            return false;
        };
        let header = &self.patch[..header_end];
        // Creation/deletion and mode/rename changes must be staged as a whole.
        let has_path = |marker: &str, prefix: &str| {
            header
                .lines()
                .filter_map(|line| line.strip_prefix(marker))
                .any(|path| path.strip_prefix('"').unwrap_or(path).starts_with(prefix))
        };
        self.applicable
            && has_path("--- ", "a/")
            && has_path("+++ ", "b/")
            && !header.lines().any(|line| {
                [
                    "old mode ",
                    "new mode ",
                    "new file mode ",
                    "deleted file mode ",
                    "rename from ",
                    "rename to ",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            })
    }

    /// Build a partial patch for selected changes. A reversed patch applies
    /// to the new side, which is the index for a staged diff and the worktree
    /// for a working diff.
    pub fn lines_patch(&self, selected: &[usize], reverse: bool) -> Option<String> {
        use std::collections::BTreeSet;
        // Reuse the restrictions for modes, renames, binary and new/deleted files.
        if !self.supports_partial() {
            return None;
        }
        let selected: BTreeSet<_> = selected.iter().copied().collect();
        if selected.is_empty()
            || selected.iter().any(|i| {
                self.lines
                    .get(*i)
                    .is_none_or(|line| !matches!(line.kind, '+' | '-'))
            })
        {
            return None;
        }
        let header = &self.patch[..self.hunks.first()?.0];
        let mut patch = String::new();
        // Only file names are needed. Omit the original index object IDs: the
        // selected result intentionally differs from both original blobs.
        let old = header.lines().find_map(|s| s.strip_prefix("--- "))?;
        let new = header.lines().find_map(|s| s.strip_prefix("+++ "))?;
        patch.push_str(&format!("--- {old}\n+++ {new}\n"));
        let mut delta: i64 = 0;
        for (hunk, &(start, end)) in self.hunks.iter().enumerate() {
            let first = self.lines.partition_point(|l| l.hunk < Some(hunk));
            let last = self.lines.partition_point(|l| l.hunk <= Some(hunk));
            let indices = first..last;
            if selected.range(indices.clone()).next().is_none() {
                continue;
            }
            let raw: Vec<_> = self.patch[start..end].split_inclusive('\n').collect();
            if raw.len() != indices.len() {
                return None;
            }
            let mut fields = raw.first()?.split_whitespace();
            fields.next()?;
            let old_range = fields.next()?;
            let new_range = fields.next()?;
            let range = if reverse { new_range } else { old_range };
            let (source_start, source_count) = range
                .get(1..)?
                .split_once(',')
                .unwrap_or((range.get(1..)?, "1"));
            let source_count: usize = source_count.parse().ok()?;
            let source_start: i64 = source_start.parse().ok()?;
            let logical_start = source_start + i64::from(source_count == 0);
            let mut body = String::new();
            let (mut old_count, mut new_count) = (0usize, 0usize);
            // Keep EOF markers attached to their source line, then pair
            // adjacent removals/additions as in the side-by-side review. This
            // keeps unselected neighboring replacements in their original order.
            let mut records: Vec<(usize, &str, &str)> = Vec::new();
            for (index, text) in indices.zip(raw).skip(1) {
                if self.lines[index].kind == '\\' {
                    records.last_mut()?.2 = text;
                } else {
                    records.push((index, text, ""));
                }
            }
            let mut ordered = Vec::with_capacity(records.len());
            let mut at = 0;
            while at < records.len() {
                let start = at;
                if self.lines[records[at].0].kind == '-' {
                    while at < records.len() && self.lines[records[at].0].kind == '-' {
                        at += 1;
                    }
                    let middle = at;
                    while at < records.len() && self.lines[records[at].0].kind == '+' {
                        at += 1;
                    }
                    for offset in 0..(middle - start).max(at - middle) {
                        let old = (start + offset < middle).then_some(start + offset);
                        let new = (middle + offset < at).then_some(middle + offset);
                        ordered.extend(
                            if reverse { [new, old] } else { [old, new] }
                                .into_iter()
                                .flatten(),
                        );
                    }
                } else {
                    ordered.push(at);
                    at += 1;
                }
            }
            for at in ordered {
                let (index, text, marker) = records[at];
                let kind = self.lines[index].kind;
                let (remove, add) = if reverse { ('+', '-') } else { ('-', '+') };
                let output = if kind == ' ' {
                    Some(' ')
                } else if kind == remove {
                    Some(if selected.contains(&index) { '-' } else { ' ' })
                } else if kind == add && selected.contains(&index) {
                    Some('+')
                } else {
                    None
                };
                if let Some(output) = output {
                    body.push(output);
                    body.push_str(text.get(1..)?);
                    body.push_str(marker);
                    old_count += usize::from(output != '+');
                    new_count += usize::from(output != '-');
                }
            }
            if old_count != source_count {
                return None;
            }
            let target_start = logical_start + delta - i64::from(new_count == 0);
            patch.push_str(&format!(
                "@@ -{source_start},{old_count} +{target_start},{new_count} @@\n"
            ));
            patch.push_str(&body);
            delta += new_count as i64 - old_count as i64;
        }
        Some(patch)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn discarding_selected_lines_backs_up_worktree_and_leaves_index_intact() {
        let directory = tempfile::tempdir().unwrap();
        let backup = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = Git::default();
        git.command(root, &["init"]).unwrap();
        let file = root.join("notes.txt");
        let original = "header\nold first\ncontext\nold second\nfooter\n";
        let working = "header\nnew first\ncontext\nnew second\nfooter\n";
        std::fs::write(&file, original).unwrap();
        git.command(root, &["add", "notes.txt"]).unwrap();
        std::fs::write(&file, working).unwrap();
        let selection = Selection {
            path: "notes.txt".into(),
            original: None,
            kind: DiffKind::Working,
        };
        let diff = git.diff(root, &selection).unwrap();
        let lines = diff
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                (matches!(line.kind, '+' | '-') && line.text.ends_with("first")).then_some(index)
            })
            .collect();
        let operation = Operation::DiscardLines {
            selection,
            expected: diff.patch,
            lines,
            backup: backup.path().to_owned(),
        };
        git.execute(root, &operation).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            working.replace("new first", "old first")
        );
        assert_eq!(
            git.command(root, &["show", ":notes.txt"]).unwrap(),
            original
        );
        let saved = std::fs::read_dir(backup.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(std::fs::read_to_string(saved).unwrap(), working);
        assert!(git
            .execute(root, &operation)
            .unwrap_err()
            .contains("file changed"));
    }

    #[test]
    fn undo_initial_commit_restores_an_unborn_branch_and_preserves_index() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = Git::default();
        git.command(root, &["init", "-b", "first"]).unwrap();
        git.command(root, &["config", "user.name", "Test"]).unwrap();
        git.command(root, &["config", "user.email", "test@example.invalid"])
            .unwrap();
        git.command(root, &["config", "commit.gpgsign", "false"])
            .unwrap();
        std::fs::write(root.join("tracked"), "first\n").unwrap();
        git.command(root, &["add", "tracked"]).unwrap();
        git.command(root, &["commit", "-m", "Initial"]).unwrap();
        let snapshot = git.snapshot(root, 1).unwrap();
        assert!(snapshot.can_undo);
        git.execute(
            root,
            &Operation::UndoCommit {
                expected: snapshot.oid.clone(),
                branch: snapshot.branch,
            },
        )
        .unwrap();
        let after = git.snapshot(root, 1).unwrap();
        assert!(after.unborn);
        assert_eq!(after.branch, "first");
        assert!(after
            .files
            .iter()
            .any(|file| file.path == Path::new("tracked") && file.staged()));
        assert_eq!(git.resolve_commit(root, "ORIG_HEAD").unwrap(), snapshot.oid);
        assert_eq!(
            std::fs::read_to_string(root.join("tracked")).unwrap(),
            "first\n"
        );
    }
    #[test]
    fn status_parser_preserves_raw_non_utf8_paths_without_filesystem_io() {
        use std::os::unix::ffi::OsStrExt;
        let snapshot = parse_status(b"? non-utf8-\xff.txt\0? line\nbreak.txt\0").unwrap();
        assert_eq!(snapshot.files.len(), 2);
        assert_eq!(
            snapshot.files[0].path.as_os_str().as_bytes(),
            b"non-utf8-\xff.txt"
        );
        assert_eq!(
            snapshot.files[1].path.as_os_str().as_bytes(),
            b"line\nbreak.txt"
        );
        assert!(snapshot.files.iter().all(FileStatus::untracked));
    }
}
