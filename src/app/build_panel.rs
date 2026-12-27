//! Running builds and the build results panel, as in Sublime Text.
use super::*;

pub(in crate::app) fn location_severity(message: &str) -> u8 {
    let message = message.trim_start();
    let starts_with = |prefix: &str| {
        message
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            && message
                .as_bytes()
                .get(prefix.len())
                .is_none_or(|next| !next.is_ascii_alphanumeric() && *next != b'_')
    };
    if starts_with("error") || starts_with("fatal error") {
        1
    } else if starts_with("warning") || starts_with("warn") {
        2
    } else {
        3
    }
}
use hedit::build::{self, Event, Location, Running};
use hedit_broker::workspace::LocalDirectory;
use hedit_core::project_tasks::{self, Catalog};
use std::path::Path;

#[cfg(all(test, unix))]
#[path = "literal_build_path_tests.rs"]
mod literal_path_tests;

/// Output beyond this is dropped, with a note, so a runaway build cannot
/// exhaust memory.
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const EVENTS_PER_FRAME: usize = 32;

#[derive(Clone, Debug)]
pub(super) struct RemoteTaskReview {
    pub project: PathBuf,
    pub task: hedit::projects::Task,
    pub digest: [u8; 32],
}

struct RunPlan {
    name: String,
    command: RunCommand,
    regex: String,
    status: String,
    action: &'static str,
    variables: build::Variables,
}

enum RunCommand {
    Builtin(build::BuiltinBuild),
    Shell(String),
}

enum LocalRunSource {
    ProjectTask {
        project: PathBuf,
        digest: [u8; 32],
        root: LocalDirectory,
    },
    Document {
        document: u64,
        revision: u64,
        disk: Option<DiskChangeProbe>,
    },
}

enum RunDirectory {
    Local(LocalDirectory),
    Remote {
        connection: Arc<hedit::remote::Connection>,
        authority: hedit::remote::ExecutionAuthority,
        directory: PathBuf,
        display: String,
        host_file: Vec<u8>,
    },
}

pub(super) struct LocalRunReview {
    plan: RunPlan,
    source: LocalRunSource,
    directory: RunDirectory,
}

fn local_task_catalog(project: &Path) -> Result<Catalog, String> {
    let definition = hedit::projects::read_text(project, project_tasks::DEFINITION_LIMIT)?;
    project_tasks::parse_definition(definition.as_bytes())
}

impl LocalRunReview {
    fn project_task(project: PathBuf, name: &str, file: PathBuf) -> Result<Self, String> {
        let catalog = local_task_catalog(&project)?;
        let task = catalog
            .tasks
            .into_iter()
            .find(|task| task.name == name)
            .ok_or_else(|| format!("The project no longer defines '{name}'."))?;
        let parent = project
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let root = LocalDirectory::open(parent).map_err(|error| error.to_string())?;
        let directory = LocalDirectory::open(&root.canonical().join(&task.working_dir))
            .map_err(|error| error.to_string())?;
        if !directory.canonical().starts_with(root.canonical()) {
            return Err("Task working directory must be inside the project directory.".into());
        }
        let plan = RunPlan {
            status: format!("Running {}...", task.name),
            name: task.name,
            command: RunCommand::Shell(task.shell_cmd),
            regex: task.file_regex,
            action: "Run task",
            variables: build::Variables {
                file,
                folder: root.canonical().to_owned(),
            },
        };
        Ok(Self {
            plan,
            source: LocalRunSource::ProjectTask {
                project,
                digest: catalog.digest,
                root,
            },
            directory: RunDirectory::Local(directory),
        })
    }

    fn check(&self) -> Result<(), String> {
        match &self.directory {
            RunDirectory::Local(directory) if !directory.is_current() => {
                return Err(
                    "The working directory changed. Run the command again to review it.".into(),
                );
            }
            RunDirectory::Remote {
                connection,
                authority,
                ..
            } if connection.execution_authority().ok() != Some(*authority) => {
                return Err("SSH execution trust changed. Start the build again.".into());
            }
            _ => {}
        }
        match &self.source {
            LocalRunSource::ProjectTask {
                project,
                digest,
                root,
            } if !root.is_current()
                || !local_task_catalog(project).is_ok_and(|catalog| catalog.digest == *digest) =>
            {
                Err("The project task changed. Run it again to review it.".into())
            }
            LocalRunSource::Document {
                disk: Some(disk), ..
            } if disk.changed() => {
                Err("The file changed on disk. Reload it before running this command.".into())
            }
            _ => Ok(()),
        }
    }

    fn location(&self) -> String {
        match &self.directory {
            RunDirectory::Local(directory) => directory.canonical().display().to_string(),
            RunDirectory::Remote { display, .. } => display.clone(),
        }
    }

    fn working_directory(&self) -> &Path {
        match &self.directory {
            RunDirectory::Local(directory) => directory.canonical(),
            RunDirectory::Remote { directory, .. } => directory,
        }
    }

    fn command_text(&self) -> std::borrow::Cow<'_, str> {
        match (&self.plan.command, &self.directory) {
            (RunCommand::Shell(command), _) => command.as_str().into(),
            (RunCommand::Builtin(build), RunDirectory::Local(_)) => {
                build.display_command(&self.plan.variables).into()
            }
            (RunCommand::Builtin(build), RunDirectory::Remote { host_file, .. }) => {
                build.display_unix_command(host_file).into()
            }
        }
    }

    fn start(&self, wake: egui::Context) -> Result<Running, String> {
        match &self.directory {
            RunDirectory::Local(directory) => match &self.plan.command {
                RunCommand::Builtin(build) => Running::start_builtin(
                    *build,
                    directory.canonical(),
                    &self.plan.variables,
                    move || wake.request_repaint(),
                ),
                RunCommand::Shell(command) => Running::start_with_variables(
                    command,
                    directory.canonical(),
                    &self.plan.variables,
                    move || wake.request_repaint(),
                ),
            },
            RunDirectory::Remote {
                connection,
                authority,
                directory,
                ..
            } => {
                let wake = Box::new(move || wake.request_repaint());
                match &self.plan.command {
                    RunCommand::Builtin(build) => connection.run_builtin_build(
                        *authority,
                        directory,
                        *build,
                        &self.plan.variables.file,
                        wake,
                    ),
                    RunCommand::Shell(command) => connection.run_build(
                        *authority,
                        directory,
                        command,
                        Some(&self.plan.variables),
                        wake,
                    ),
                }
                .map(Running::from_remote)
            }
        }
    }
}

// Keep cancellation ownership until the UI accepts the worker result.
pub(super) struct StartedLocalRun(Option<(Running, LocalRunReview)>);

impl Drop for StartedLocalRun {
    fn drop(&mut self) {
        if let Some((running, _)) = &self.0 {
            running.cancel();
        }
    }
}

#[derive(Default)]
pub(super) struct BuildState {
    running: Option<Running>,
    cancelling: bool,
    pending: Option<PendingBuild>,
    pub name: String,
    pub(super) previous_workspace: bool,
    pub output: String,
    output_truncated: bool,
    /// Append-only byte offset and row ranges for the running build.
    indexed_output: usize,
    output_rows: Vec<std::ops::Range<usize>>,
    /// Bytes of `output` already searched for locations.
    parsed: usize,
    parsed_lines: usize,
    diagnostics: DiagnosticSummary,
    pub locations: Vec<Location>,
    pub run_id: u64,
    pub problems_revision: u64,
    pub current: Option<usize>,
    regex: Option<regex::Regex>,
    dir: PathBuf,
    pub status: String,
}

struct PendingBuild {
    operation: hedit::remote::SaveId,
    document: u64,
    revision: u64,
    path: Option<String>,
    saved: bool,
}

enum BuildEnd {
    Finished(Option<i32>, Duration),
    Disconnected,
}

#[derive(Default)]
struct DiagnosticSummary {
    warnings: usize,
    errors: bool,
}

fn build_outcome(
    code: Option<i32>,
    cancelling: bool,
    time: &str,
    diagnostics: &DiagnosticSummary,
) -> (notifications::Kind, String) {
    use notifications::Kind;
    match code {
        None if cancelling => (Kind::Info, format!("Cancelled after {time}")),
        None => (
            Kind::Error,
            format!("Stopped without an exit code after {time}"),
        ),
        Some(0) if diagnostics.errors => (Kind::Error, format!("Reported errors in {time}")),
        Some(0) if diagnostics.warnings == 0 => (Kind::Success, format!("Finished in {time}")),
        Some(0) => {
            let warnings = diagnostics.warnings;
            let label = if warnings == 1 { "warning" } else { "warnings" };
            (
                Kind::Warning,
                format!("Finished in {time} with {warnings} {label}"),
            )
        }
        Some(code) => (
            Kind::Error,
            format!("Failed in {time} with exit code {code}"),
        ),
    }
}

impl BuildState {
    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn can_cancel(&self) -> bool {
        self.running() && !self.cancelling
    }

    pub(super) fn wait_for_save(
        &mut self,
        info: &hedit::document::Info,
        operation: hedit::remote::SaveId,
    ) {
        self.pending = Some(PendingBuild {
            operation,
            document: info.id,
            revision: info.revision,
            path: info.path.clone(),
            saved: false,
        });
    }

    pub(super) fn saved(
        &mut self,
        operation: Option<&hedit::remote::SaveId>,
        source_revision: u64,
        info: &hedit::document::Info,
    ) {
        if let Some(pending) = self.pending.as_mut().filter(|pending| {
            operation == Some(&pending.operation)
                && pending.document == info.id
                && pending.revision == source_revision
                && pending.path == info.path
        }) {
            pending.revision = info.revision;
            pending.saved = !info.dirty;
        }
    }

    pub(super) fn cancel_save(&mut self, operation: &hedit::remote::SaveId) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| &pending.operation == operation)
        {
            self.pending = None;
        }
    }
    fn append_output(&mut self, text: &str) {
        if self.output_truncated {
            return;
        }
        let remaining = OUTPUT_LIMIT.saturating_sub(self.output.len());
        if text.len() <= remaining {
            self.output.push_str(text);
        } else {
            self.output
                .push_str(&text[..text.floor_char_boundary(remaining)]);
            self.output.push_str("\n[Output truncated]\n");
            self.output_truncated = true;
        }
    }

    fn index_output(&mut self) {
        if self.indexed_output >= self.output.len() {
            return;
        }
        let mut offset = self.indexed_output;
        let mut start = offset;
        if offset > 0 && self.output.as_bytes()[offset - 1] != b'\n' {
            start = self.output_rows.pop().unwrap().start;
        }
        for line in self.output[offset..].split_inclusive('\n') {
            offset += line.len();
            let end = start
                + self.output[start..offset]
                    .trim_end_matches(['\r', '\n'])
                    .len();
            self.output_rows.push(start..end);
            start = offset;
        }
        self.indexed_output = offset;
    }

    /// Find locations in newly completed lines.
    fn parse(&mut self, appended_at: usize, all: bool) {
        let Some(regex) = &self.regex else {
            return;
        };
        let end = if all {
            self.output.len()
        } else {
            let Some(newline) = self.output[appended_at..].rfind('\n') else {
                return;
            };
            appended_at + newline + 1
        };
        if end <= self.parsed {
            return;
        }
        let text = &self.output[self.parsed..end];
        let locations = build::locations_with_regex(text, regex, &self.dir, self.parsed_lines);
        for location in &locations {
            match location_severity(&location.message) {
                1 => self.diagnostics.errors = true,
                2 => self.diagnostics.warnings += 1,
                _ => (),
            }
        }
        if !self.previous_workspace && !locations.is_empty() {
            self.locations.extend(locations);
            self.problems_revision = self.problems_revision.wrapping_add(1);
        }
        self.parsed_lines += text.lines().count();
        self.parsed = end;
    }
}

impl HeditApp {
    /// Build the active file with the chosen (or automatic) build system,
    /// saving it first.
    pub(super) fn build(&mut self, ctx: &egui::Context) {
        if self.jobs.is_running() || self.closing || self.close_flow.is_some() {
            return;
        }
        self.build.pending = None;
        let b = self.active();
        if b.page.info.path.is_none() {
            self.error = Some("Save the file before building it.".into());
            return;
        }
        if b.page.info.dirty {
            self.save_to_path_then(ctx, b.view.id, None, true);
            return;
        }
        self.build_file(ctx, self.workspace.active);
    }

    fn build_file(&mut self, ctx: &egui::Context, index: usize) {
        let b = &self.workspace.open[index];
        let Some(path) = b.page.info.path.clone() else {
            return;
        };
        let systems = build::all(&self.settings.build_systems);
        let language = b.language();
        let Some(system) =
            build::choose(&systems, &self.settings.build_system, language.id()).cloned()
        else {
            self.error = Some(format!(
                "No build system for {}. Choose one with Tools → Build with… (Ctrl+Shift+B).",
                language.label()
            ));
            return;
        };
        let file = PathBuf::from(&path);
        let folder = self
            .workspace
            .containing_root(&file)
            .or_else(|| file.parent())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let variables = build::Variables { file, folder };
        let dir = if system.working_dir.is_empty() {
            variables
                .file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
        } else {
            PathBuf::from(variables.expand(&system.working_dir))
        };
        let builtin = build::BuiltinBuild::named(&system.name).filter(|_| {
            !self
                .settings
                .build_systems
                .iter()
                .any(|configured| configured.name == system.name)
        });
        let command =
            builtin.map_or_else(|| RunCommand::Shell(system.shell_cmd), RunCommand::Builtin);
        let plan = RunPlan {
            status: format!("Building with {}…", system.name),
            name: system.name,
            command,
            regex: system.file_regex,
            action: "Run build",
            variables,
        };
        let (document, revision) = (b.page.info.id, b.page.info.revision);
        if let Some(remote) = &self.workspace.remote {
            let prepare = || {
                let authority = remote.execution_authority()?;
                let directory = remote.path(&dir.to_string_lossy())?;
                let host_directory = remote.host_path_bytes(&directory)?;
                let host_file = remote.host_path_bytes(&plan.variables.file)?;
                let display = format!(
                    "{}:{}",
                    remote.config.target.host,
                    String::from_utf8_lossy(&host_directory)
                );
                Ok::<_, String>(LocalRunReview {
                    plan,
                    source: LocalRunSource::Document {
                        document,
                        revision,
                        disk: None,
                    },
                    directory: RunDirectory::Remote {
                        connection: Arc::clone(remote),
                        authority,
                        directory,
                        display,
                        host_file,
                    },
                })
            };
            match prepare() {
                Ok(review) => {
                    self.close_transient(ctx);
                    self.receive_local_run_review(ctx, review);
                }
                Err(error) => self.error = Some(error),
            }
        } else {
            self.request_document_run(ctx, document, revision, dir, plan);
        }
    }

    pub(super) fn pick_project_task(&mut self, ctx: &egui::Context) {
        if self.workspace.remote.is_some() {
            let active = self.active().page.info.path.as_deref().map(PathBuf::from);
            if let Some(path) = active.filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("hedit-project"))
            }) {
                self.load_remote_project_tasks(ctx, path, None);
            } else {
                self.close_transient(ctx);
                self.remote_ui.path.clear();
                self.remote_ui.picker = Some(super::remote::Picker::ProjectTasks);
            }
            return;
        }
        let items = self
            .quality
            .project_tasks
            .iter()
            .map(|task| {
                (
                    task.name.clone(),
                    task.shell_cmd.clone(),
                    commands::Pick::ProjectTask(task.name.clone()),
                )
            })
            .collect();
        self.open_pick_list(ctx, "Project Tasks", "Search project tasks…", items);
    }

    pub(super) fn load_remote_project_tasks(
        &mut self,
        ctx: &egui::Context,
        project: PathBuf,
        task: Option<String>,
    ) {
        self.job(ctx, move || {
            let catalog =
                hedit_core::backend::file(hedit_core::backend::task::file::project_tasks(&project))
                    .ok_or("Choose a project definition in the SSH workspace.")??;
            if catalog.tasks.is_empty() {
                return Err("The SSH project definition has no tasks.".into());
            }
            Ok(Action::Quality(Box::new(
                quality::Event::RemoteProjectTasks {
                    project,
                    catalog,
                    task,
                },
            )))
        });
    }

    pub(super) fn show_remote_project_tasks(
        &mut self,
        ctx: &egui::Context,
        project: PathBuf,
        catalog: hedit_core::project_tasks::Catalog,
        selected: Option<String>,
    ) {
        let reviews = catalog.tasks.into_iter().map(|task| RemoteTaskReview {
            project: project.clone(),
            task,
            digest: catalog.digest,
        });
        if let Some(name) = selected {
            self.remote_ui.task_review =
                reviews.into_iter().find(|review| review.task.name == name);
            if self.remote_ui.task_review.is_none() {
                self.error = Some(format!("The SSH project no longer defines '{name}'."));
            }
        } else {
            let items = reviews
                .map(|review| {
                    (
                        review.task.name.clone(),
                        review.task.shell_cmd.clone(),
                        commands::Pick::RemoteTask(Box::new(review)),
                    )
                })
                .collect();
            self.open_pick_list(ctx, "SSH Project Tasks", "Search project tasks…", items);
        }
    }

    pub(super) fn start_remote_project_task(
        &mut self,
        ctx: &egui::Context,
        review: RemoteTaskReview,
    ) {
        let Some(remote) = &self.workspace.remote else {
            return;
        };
        let directory = hedit::remote::join(
            review.project.parent().unwrap_or(&remote.root()),
            &review.task.working_dir,
        );
        let file = self.active().page.info.path.as_deref().map(Path::new);
        let wake = ctx.clone();
        match remote.run_project_task(
            &review.project,
            review.task.name.clone(),
            review.digest,
            file,
            Box::new(move || wake.request_repaint()),
        ) {
            Ok(running) => {
                self.present_build(
                    Running::from_remote(running),
                    &review.task.name,
                    &review.task.file_regex,
                    directory,
                    format!("Running {}…", review.task.name),
                );
                self.quality.last_remote_project_task = Some((review.project, review.task.name));
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn request_local_project_task(&mut self, ctx: &egui::Context, name: String) {
        if !self.local_run_available(ctx) || self.jobs.is_running() {
            return;
        }
        let Some(project) = self.quality.project_path.clone() else {
            return;
        };
        let file = self
            .active()
            .page
            .info
            .path
            .as_deref()
            .map_or_else(PathBuf::new, PathBuf::from);
        self.close_transient(ctx);
        self.job(ctx, move || {
            let review = LocalRunReview::project_task(project, &name, file)?;
            Ok(Action::Quality(Box::new(quality::Event::LocalRunReview(
                review,
            ))))
        });
    }

    fn request_document_run(
        &mut self,
        ctx: &egui::Context,
        document: u64,
        revision: u64,
        directory: PathBuf,
        plan: RunPlan,
    ) {
        if !self.local_run_available(ctx) || self.jobs.is_running() {
            return;
        }
        if !self.current_run_document(document, revision, &plan.variables.file) {
            self.notice = "The file changed before its command could start.".into();
            return;
        }
        let disk = self.workspace.editor.get(document).ok().and_then(|source| {
            let source = source.try_lock().ok()?;
            source.disk_change_probe()
        });
        let Some(disk) = disk else {
            self.error = Some(
                "The saved file is unavailable. Reopen it before running this command.".into(),
            );
            return;
        };
        self.close_transient(ctx);
        self.job(ctx, move || {
            let directory = LocalDirectory::open(&directory).map_err(|error| error.to_string())?;
            let review = LocalRunReview {
                plan,
                source: LocalRunSource::Document {
                    document,
                    revision,
                    disk: Some(disk),
                },
                directory: RunDirectory::Local(directory),
            };
            review.check()?;
            Ok(Action::Quality(Box::new(quality::Event::LocalRunReview(
                review,
            ))))
        });
    }

    pub(super) fn receive_local_run_review(&mut self, ctx: &egui::Context, review: LocalRunReview) {
        if self.can_review_local_run(ctx, &review) {
            self.quality.local_run_review = Some(review);
        }
    }

    fn local_run_available(&self, ctx: &egui::Context) -> bool {
        self.workspace.remote.is_none() && self.command_review_available(ctx)
    }

    fn command_review_available(&self, ctx: &egui::Context) -> bool {
        !self.closing
            && self.close_flow.is_none()
            && !ctx.input(|input| input.viewport().close_requested())
    }

    fn current_run_document(&self, document: u64, revision: u64, file: &Path) -> bool {
        self.workspace.open.iter().any(|buffer| {
            let info = &buffer.page.info;
            info.id == document
                && info.revision == revision
                && info.path.as_deref().map(Path::new) == Some(file)
                && !info.dirty
                && !buffer.follow
        })
    }

    fn can_review_local_run(&self, ctx: &egui::Context, review: &LocalRunReview) -> bool {
        let current_workspace = match (&review.directory, self.workspace.remote.as_ref()) {
            (RunDirectory::Local(_), None) => true,
            (
                RunDirectory::Remote {
                    connection,
                    authority,
                    ..
                },
                Some(current),
            ) => {
                Arc::ptr_eq(connection, current)
                    && current.execution_authority().ok() == Some(*authority)
            }
            _ => false,
        };
        self.command_review_available(ctx)
            && current_workspace
            && match &review.source {
                LocalRunSource::ProjectTask { project, .. } => {
                    self.quality.project_path.as_ref() == Some(project)
                }
                LocalRunSource::Document {
                    document, revision, ..
                } => self.current_run_document(*document, *revision, &review.plan.variables.file),
            }
    }

    pub(super) fn review_local_run(&mut self, ctx: &egui::Context) {
        let Some(review) = self.quality.local_run_review.take() else {
            return;
        };
        if !self.can_review_local_run(ctx, &review) {
            return;
        }
        let location = review.location();
        let command = review.command_text();
        let modal =
            controls::command_review(ctx, &review.plan.name, Some(&location), &command, |ui| {
                // The key opening a task review must never also run it.
                let run = controls::primary_button(
                    ui,
                    &self.theme,
                    review.plan.action,
                    !self.jobs.is_running(),
                );
                (
                    run.clicked(),
                    controls::secondary_button(ui, "Cancel", true).clicked(),
                )
            });
        let (run, cancel) = modal.inner;
        if run {
            let wake = ctx.clone();
            self.job_with_cancel(ctx, move |cancel| {
                review.check()?;
                if cancel.load(Ordering::Relaxed) {
                    return Ok(Action::Nothing);
                }
                let running = review.start(wake)?;
                let started = StartedLocalRun(Some((running, review)));
                if cancel.load(Ordering::Relaxed) {
                    return Ok(Action::Nothing);
                }
                Ok(Action::Quality(Box::new(quality::Event::LocalRunStarted(
                    started,
                ))))
            });
        } else if cancel || modal.should_close() {
            self.focus_editor = true;
        } else {
            self.quality.local_run_review = Some(review);
        }
    }

    pub(super) fn finish_local_run(&mut self, ctx: &egui::Context, mut started: StartedLocalRun) {
        let (_, review) = started.0.as_ref().unwrap();
        if !self.can_review_local_run(ctx, review) {
            return;
        }
        let (running, review) = started.0.take().unwrap();
        self.present_build(
            running,
            &review.plan.name,
            &review.plan.regex,
            review.working_directory().to_owned(),
            review.plan.status,
        );
        if matches!(review.source, LocalRunSource::ProjectTask { .. }) {
            self.quality.last_project_task = Some(review.plan.name);
        }
    }

    pub(super) fn start_rust_tests(
        &mut self,
        ctx: &egui::Context,
        run: super::rust_tests::Run,
        document: u64,
        revision: u64,
    ) {
        self.request_document_run(
            ctx,
            document,
            revision,
            run.directory.clone(),
            RunPlan {
                status: format!("Running {}…", run.name),
                name: run.name,
                command: RunCommand::Shell(run.command),
                regex: r"^\s*--> (.+?):(\d+):(\d+)$".into(),
                action: "Run tests",
                variables: build::Variables {
                    file: run.file,
                    folder: run.directory,
                },
            },
        );
    }

    fn present_build(
        &mut self,
        running: Running,
        name: &str,
        regex: &str,
        dir: PathBuf,
        status: String,
    ) {
        self.cancel_build();
        self.notifications.end_scope(
            notifications::Scope::Build(self.build.run_id),
            notifications::Lifecycle::Superseded,
        );
        self.quality.results_newer = false;
        self.build = BuildState {
            run_id: self.build.run_id.wrapping_add(1),
            problems_revision: self.build.problems_revision.wrapping_add(1),
            running: Some(running),
            name: name.to_owned(),
            regex: regex::Regex::new(regex)
                .ok()
                .filter(|regex| regex.captures_len() >= 3),
            dir,
            status,
            ..Default::default()
        };
        self.show_build_output();
    }
    /// Run only the build whose saved revision is still current.
    pub(super) fn run_saved_build(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.build.pending else {
            return;
        };
        let Some(index) = self.workspace.open.iter().position(|buffer| {
            buffer.page.info.id == pending.document
                && buffer.page.info.revision == pending.revision
                && buffer.page.info.path == pending.path
        }) else {
            self.build.pending = None;
            return;
        };
        if self.closing {
            self.build.pending = None;
        } else if pending.saved && !self.jobs.is_running() && self.close_flow.is_none() {
            self.build.pending = None;
            if !self.workspace.open[index].page.info.dirty {
                self.build_file(ctx, index);
            }
        }
    }
    pub(super) fn cancel_build(&mut self) {
        if let Some(running) = self
            .build
            .running
            .as_ref()
            .filter(|_| !self.build.cancelling)
        {
            self.build.cancelling = true;
            running.cancel();
            self.build.status = "Cancelling…".into();
        }
    }

    pub(super) fn detach_workspace_build(&mut self) {
        self.notifications.end_scope(
            notifications::Scope::Build(self.build.run_id),
            notifications::Lifecycle::Superseded,
        );
        self.build.previous_workspace = true;
        self.build.pending = None;
        self.build.current = None;
        self.build.locations.clear();
        self.build.problems_revision = self.build.problems_revision.wrapping_add(1);
        if self.active_panel() == Some(super::workbench_panel::Panel::Output) {
            self.hide_panel();
        }
    }

    /// Take new output and the result of a running build.
    pub(super) fn poll_build(&mut self, ctx: &egui::Context) {
        if self.build.running.is_none() {
            return;
        }
        let appended_at = self.build.output.len();
        let mut finished = None;
        let mut drained = 0;
        for _ in 0..EVENTS_PER_FRAME {
            match self.build.running.as_ref().unwrap().events.try_recv() {
                Ok(Event::Output(text)) => {
                    drained += 1;
                    self.build.append_output(&text);
                }
                Ok(Event::Finished(code, elapsed)) => {
                    finished = Some(BuildEnd::Finished(code, elapsed));
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished = Some(BuildEnd::Disconnected);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if finished.is_none() && drained == EVENTS_PER_FRAME {
            ctx.request_repaint();
        }
        let added = self.build.locations.len();
        self.build.parse(appended_at, finished.is_some());
        if let Some(remote) = &self.workspace.remote {
            for location in &mut self.build.locations[added..] {
                if !hedit_core::backend::is_remote(&location.file) {
                    if let Ok(path) = remote.path(&location.file.to_string_lossy()) {
                        location.file = path;
                    }
                }
            }
        }
        if let Some(end) = finished {
            self.build.running = None;
            let cancelling = std::mem::take(&mut self.build.cancelling);
            let (kind, outcome) = match end {
                BuildEnd::Finished(code, elapsed) => {
                    let time = format!("{:.1}s", elapsed.as_secs_f32());
                    build_outcome(code, cancelling, &time, &self.build.diagnostics)
                }
                BuildEnd::Disconnected => (
                    notifications::Kind::Error,
                    "Build worker stopped before reporting an exit status".into(),
                ),
            };
            let summary = format!("[{outcome}]");
            if !self.build.output.is_empty() && !self.build.output.ends_with('\n') {
                self.build.output.push('\n');
            }
            self.build.output.push_str(&summary);
            self.build.status = match self.build.locations.len() {
                0 => summary,
                1 => format!("{summary} · 1 location; F4 jumps to it"),
                n => format!("{summary} · {n} locations; F4 jumps to the next"),
            };
            let run = self.build.run_id;
            self.publish_notification(
                notifications::Event {
                    scope: notifications::Scope::Build(run),
                    kind,
                    message: format!("{} · {outcome}", self.build.name),
                    context: Some(self.build.dir.display().to_string().into()),
                    action: Some(notifications::Action::Output { run }),
                },
                Some(self.build.output.clone()),
            );
            if self.build.previous_workspace {
                self.notifications.end_scope(
                    notifications::Scope::Build(run),
                    notifications::Lifecycle::Superseded,
                );
            }
        }
    }
    /// Jump to the next (or previous) location in the build output.
    pub(super) fn next_result(&mut self, ctx: &egui::Context, forward: bool) {
        // Find in folders results, when they are newer than the build's.
        let hits = self.quality.results.hits.len();
        if self.quality.results_newer && hits > 0 {
            let next = match (self.quality.result_current, forward) {
                (None, true) => 0,
                (None, false) => hits - 1,
                (Some(i), true) => (i + 1) % hits,
                (Some(i), false) => (i + hits - 1) % hits,
            };
            self.quality.result_current = Some(next);
            let hit = &self.quality.results.hits[next];
            self.open_existing_location(ctx, hit.path.clone(), hit.line as u64, hit.column as u64);
            self.notice = format!("Match {} of {hits}", next + 1);
            return;
        }
        let count = self.build.locations.len();
        if count == 0 {
            self.notice = "No build results to go to.".into();
            return;
        }
        let next = match (self.build.current, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        };
        self.go_to_location(ctx, next);
    }
    fn go_to_location(&mut self, ctx: &egui::Context, index: usize) {
        let Some(location) = self.build.locations.get(index).cloned() else {
            return;
        };
        self.build.current = Some(index);
        self.show_build_output();
        self.open_existing_location(
            ctx,
            location.file,
            location.line as u64,
            location.column.unwrap_or(1) as u64,
        );
        if !location.message.is_empty() {
            self.notice = location.message;
        }
    }
    /// Only the selected output tab is laid out; jobs are polled separately.
    pub(super) fn build_contents(&mut self, ui: &mut egui::Ui) {
        let mut jump = None;
        // Reserve Cancel first. A long task name or path must not push it
        // outside the panel or grow the header over the output.
        let (_, cancel) = egui::containers::Sides::new().shrink_left().show(
            ui,
            |ui| {
                if self.build.running() {
                    ui.spinner();
                }
                let mut header = egui::text::LayoutJob::default();
                for text in [
                    RichText::new(&self.build.name).strong(),
                    RichText::new(format!("  {}", self.build.status))
                        .color(self.theme.muted.color()),
                ] {
                    text.append_to(
                        &mut header,
                        ui.style(),
                        egui::FontSelection::Default,
                        egui::Align::Center,
                    );
                }
                ui.add(egui::Label::new(header).truncate());
            },
            |ui| {
                self.build.running()
                    && controls::secondary_button(ui, "Cancel", self.build.can_cancel()).clicked()
            },
        );
        self.build.index_output();
        let rows = &self.build.output_rows;
        let current_line = self
            .build
            .current
            .and_then(|i| self.build.locations.get(i))
            .map(|location| location.output_line);
        let row = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(self.build.running())
            .show_rows(ui, row, rows.len(), |ui, range| {
                for n in range {
                    let location = self
                        .build
                        .locations
                        .binary_search_by_key(&n, |l| l.output_line)
                        .ok();
                    let backdrop = ui.painter().add(egui::Shape::Noop);
                    let mut text = RichText::new(&self.build.output[rows[n].clone()]).monospace();
                    if let Some(index) = location {
                        let kind = notifications::Kind::diagnostic(location_severity(
                            &self.build.locations[index].message,
                        ));
                        if kind != notifications::Kind::Info {
                            text = text.color(kind.color(&self.theme));
                        }
                    }
                    let response = ui.add(
                        egui::Label::new(text)
                            .sense(if location.is_some() {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            })
                            .truncate(),
                    );
                    if current_line == Some(n) {
                        ui.painter().set(
                            backdrop,
                            egui::Shape::rect_filled(
                                response.rect,
                                2.0,
                                self.theme.selection.color(),
                            ),
                        );
                    }
                    if let Some(index) = location {
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            jump = Some(index);
                        }
                    }
                }
            });
        if cancel {
            self.cancel_build();
        }
        if let Some(index) = jump {
            self.go_to_location(ui.ctx(), index);
        }
    }
}

#[cfg(test)]
mod nested_root_tests {
    use super::*;

    #[test]
    fn local_build_confirmation_rejects_a_file_changed_on_disk() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.py");
        std::fs::write(&path, "pass\n").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.build_systems.push(build::BuildSystem {
            name: "Check".into(),
            shell_cmd: "echo unexpected run".into(),
            selector: vec!["python".into()],
            ..Default::default()
        });
        app.open(&ctx, Some(path.clone()));
        tests::finish_app_job(&mut app, &ctx);
        app.build(&ctx);
        tests::finish_app_job(&mut app, &ctx);
        let review = app.quality.local_run_review.as_ref().unwrap();
        assert!(
            matches!(&review.plan.command, RunCommand::Shell(command) if command == "echo unexpected run")
        );
        assert_eq!(
            review.working_directory(),
            directory.path().canonicalize().unwrap()
        );
        assert!(!app.build.running());

        std::fs::write(&path, "# externally changed\n").unwrap();
        tests::frame(&ctx, &mut app, vec![]);
        tests::click_label(&ctx, &mut app, "Run build");
        let started = Instant::now();
        while app.jobs.is_running() {
            app.receive(&ctx);
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.error.take().unwrap().contains("changed on disk"));
        assert!(!app.build.running());
        assert_eq!(app.active().page.text, "pass\n");
    }

    #[test]
    fn long_build_headers_keep_cancel_visible_and_disable_it_after_one_click() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.ui_font_size = 20.0;
        app.settings.show_sidebar = false;
        let (_send, events) = mpsc::channel();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(move || {
                    count.fetch_add(1, Ordering::Relaxed);
                }),
            }),
            &"Project task ".repeat(30),
            "",
            directory.path().into(),
            "Running a long command".repeat(30),
        );
        let size = egui::vec2(440.0, 480.0);
        tests::frame_size(&ctx, &mut app, vec![], size);
        let output = tests::frame_size(&ctx, &mut app, vec![], size);
        let cancel = output
            .shapes
            .iter()
            .find_map(|shape| {
                tests::text_rect(&shape.shape, "Cancel")
                    .filter(|&rect| shape.clip_rect.contains_rect(rect))
            })
            .expect("visible Cancel button");
        tests::click_at(&ctx, &mut app, cancel.center(), size);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let output = tests::frame_size(&ctx, &mut app, vec![], size);
        let tree = output.platform_output.accesskit_update.unwrap();
        assert!(tree
            .nodes
            .iter()
            .any(|(_, node)| { node.label() == Some("Cancel") && node.is_disabled() }));
        tests::click_at(&ctx, &mut app, cancel.center(), size);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn repeating_cancel_does_not_send_another_build_cancel() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let (_send, events) = mpsc::channel();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(move || {
                    count.fetch_add(1, Ordering::Relaxed);
                }),
            }),
            "Test",
            "",
            directory.path().into(),
            "Running".into(),
        );
        app.cancel_build();
        app.cancel_build();
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        let (_next_send, events) = mpsc::channel();
        let count = calls.clone();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(move || {
                    count.fetch_add(1, Ordering::Relaxed);
                }),
            }),
            "Next test",
            "",
            directory.path().into(),
            "Running".into(),
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(app.build.can_cancel());
        app.cancel_build();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_build_without_an_exit_code_is_a_failure_unless_cancelled() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        for cancel in [false, true] {
            app.notifications = Default::default();
            let (send, events) = mpsc::channel();
            app.present_build(
                Running::from_remote(hedit_core::backend::RemoteBuild {
                    events,
                    cancel: Arc::new(|| {}),
                }),
                "Test",
                "",
                directory.path().into(),
                "Running".into(),
            );
            if cancel {
                app.cancel_build();
            }
            send.send(Event::Finished(None, Duration::ZERO)).unwrap();
            app.poll_build(&ctx);
            let (kind, message) = if cancel {
                (notifications::Kind::Info, "Cancelled after")
            } else {
                (notifications::Kind::Error, "Stopped without an exit code")
            };
            assert_eq!(app.notifications.unread_kind(), kind);
            assert!(app.build.output.contains(message));
            assert!(app.build.status.contains(message));
        }
    }

    #[test]
    fn a_build_from_the_previous_workspace_cannot_publish_current_problems() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let (send, events) = mpsc::channel();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(|| {}),
            }),
            "Test",
            r"^([^:]+):(\d+): (.*)$",
            directory.path().into(),
            "Running".into(),
        );
        let unread = app.notifications.unread();
        app.detach_workspace_build();
        send.send(Event::Output("file:1: error: old workspace\n".into()))
            .unwrap();
        send.send(Event::Finished(Some(1), Duration::ZERO)).unwrap();
        app.poll_build(&ctx);
        assert!(app.build.locations.is_empty());
        assert!(app.build.output.contains("old workspace"));
        assert_ne!(
            app.active_panel(),
            Some(super::workbench_panel::Panel::Output)
        );
        assert_eq!(app.notifications.unread(), unread);
    }

    #[test]
    fn archived_build_reports_warnings_from_before_and_after_a_workspace_switch() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let (send, events) = mpsc::channel();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(|| {}),
            }),
            "Test",
            r"^([^:]+):(\d+): (.*)$",
            directory.path().into(),
            "Running".into(),
        );
        send.send(Event::Output("file:1: warning: first\n".into()))
            .unwrap();
        app.poll_build(&ctx);
        assert_eq!(app.build.locations.len(), 1);
        app.detach_workspace_build();
        send.send(Event::Output("file:2: warning: second".into()))
            .unwrap();
        send.send(Event::Finished(Some(0), Duration::ZERO)).unwrap();
        app.poll_build(&ctx);
        assert!(app.build.locations.is_empty());
        assert!(app.build.output.ends_with("with 2 warnings]"));
        assert_eq!(app.notifications.unread(), 0);
    }

    #[test]
    fn a_disconnected_build_leaves_output_available_and_reports_a_failure() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let (send, events) = mpsc::channel();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(|| {}),
            }),
            "Test",
            r"^([^:]+):(\d+): (.*)$",
            directory.path().into(),
            "Running".into(),
        );
        send.send(Event::Output("file:1: error: incomplete output".into()))
            .unwrap();
        drop(send);
        app.poll_build(&ctx);
        assert!(!app.build.running());
        assert_eq!(app.build.locations.len(), 1);
        assert!(app.build.output.contains("incomplete output"));
        assert_eq!(app.notifications.unread_kind(), notifications::Kind::Error);
    }

    #[test]
    fn a_successful_build_reports_compiler_warnings() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let (send, events) = mpsc::channel();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(|| {}),
            }),
            "Test",
            r"^([^:]+):(\d+): (.*)$",
            directory.path().into(),
            "Running".into(),
        );
        send.send(Event::Output("file:1: Warning: unused value\n".into()))
            .unwrap();
        send.send(Event::Finished(Some(0), Duration::ZERO)).unwrap();
        app.poll_build(&ctx);
        assert_eq!(
            app.notifications.unread_kind(),
            notifications::Kind::Warning
        );
        assert!(app.build.status.contains("with 1 warning"));
        assert!(app.build.output.ends_with("with 1 warning]"));
    }

    #[test]
    fn streaming_build_indexes_split_lines_and_bounds_work_per_frame() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let (send, events) = mpsc::channel();
        app.present_build(
            Running::from_remote(hedit_core::backend::RemoteBuild {
                events,
                cancel: Arc::new(|| {}),
            }),
            "Test",
            r"^([^:]+):(\d+): (.*)$",
            directory.path().into(),
            "Running".into(),
        );
        for _ in 1..EVENTS_PER_FRAME {
            send.send(Event::Output("log\n".into())).unwrap();
        }
        send.send(Event::Output("file:1: first\r".into())).unwrap();
        send.send(Event::Output("\nfile:2: é".into())).unwrap();
        send.send(Event::Finished(Some(0), Duration::ZERO)).unwrap();

        app.poll_build(&ctx);
        assert!(app.build.running());
        assert!(app.build.locations.is_empty());
        app.build.index_output();
        assert_eq!(app.build.output_rows.len(), EVENTS_PER_FRAME);
        assert_eq!(
            &app.build.output[app.build.output_rows.last().unwrap().clone()],
            "file:1: first"
        );

        app.poll_build(&ctx);
        assert!(!app.build.running());
        app.build.index_output();
        assert_eq!(app.build.output_rows.len(), EVENTS_PER_FRAME + 2);
        for (index, message) in ["first", "é"].into_iter().enumerate() {
            let line = EVENTS_PER_FRAME - 1 + index;
            let location = &app.build.locations[index];
            assert_eq!(location.output_line, line);
            assert_eq!(location.message, message);
            assert_eq!(
                &app.build.output[app.build.output_rows[line].clone()],
                format!("file:{}: {message}", index + 1)
            );
        }
    }

    #[test]
    fn output_limit_does_not_split_a_utf8_character_or_repeat_the_notice() {
        let mut build = BuildState {
            output: "a".repeat(OUTPUT_LIMIT - 1),
            ..Default::default()
        };
        build.append_output("é");
        build.append_output("discarded");
        assert_eq!(&build.output[OUTPUT_LIMIT - 1..], "\n[Output truncated]\n");
    }

    #[test]
    fn a_deleted_diagnostic_target_does_not_open_an_unsaved_file() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let id = app.active().view.id;
        app.build.locations.push(build::Location {
            output_line: 0,
            file: directory.path().join("deleted.rs"),
            line: 2,
            column: Some(3),
            message: "problem".into(),
        });

        app.next_result(&ctx, true);
        let started = Instant::now();
        while app.opens.pending() || !app.pending_paths.is_empty() {
            assert!(started.elapsed() < Duration::from_secs(5));
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.workspace.open.len(), 1);
        assert_eq!(app.active().view.id, id);
    }

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn ssh_builtin_build_starts_from_the_host_command_review() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = super::super::remote::live_test_workspace(directory.path());
        let remote = workspace.remote.clone().unwrap();
        remote.trust(true).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        if app.terminal_onboarding_due() {
            app.choose_terminal(false);
        }
        app.settings.build_system = "Python".into();
        app.settings.build_systems.clear();

        app.open(&ctx, Some(remote.path("build report.py").unwrap()));
        tests::finish_app_job(&mut app, &ctx);
        app.execute(&ctx, Command::Build);
        let review = app.quality.local_run_review.as_ref().unwrap();
        assert!(matches!(
            review.plan.command,
            RunCommand::Builtin(build::BuiltinBuild::Python)
        ));
        let host_path = format!(
            "{}/build report.py",
            remote.config.root.trim_end_matches('/')
        );
        assert_eq!(
            review.command_text(),
            format!("\"python3\" \"-u\" {host_path:?}")
        );
        assert_eq!(review.location(), format!("lab:{}", remote.config.root));
        assert!(!app.build.running());
        tests::frame(&ctx, &mut app, vec![]);
        tests::click_label(&ctx, &mut app, "Run build");
        tests::finish_app_job(&mut app, &ctx);
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.build.running() {
            app.poll_build(&ctx);
            assert!(Instant::now() < deadline, "{}", app.build.output);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            app.build.output.contains("build report.py\n"),
            "{}",
            app.build.output
        );
        assert!(
            app.build.status.contains("exit code 7"),
            "{}",
            app.build.status
        );

        app.settings.build_systems.push(build::BuildSystem {
            name: "Python".into(),
            shell_cmd: "printf 'custom\\n'".into(),
            selector: vec!["python".into()],
            ..Default::default()
        });
        app.execute(&ctx, Command::Build);
        let review = app.quality.local_run_review.as_ref().unwrap();
        assert!(matches!(review.plan.command, RunCommand::Shell(_)));
        assert_eq!(review.command_text(), "printf 'custom\\n'");
        remote.disconnect().unwrap();
    }

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn remote_project_tasks_review_rerun_cancel_and_publish_problems() {
        use crate::app::tests::finish_app_job;

        let directory = tempfile::tempdir().unwrap();
        let workspace = super::super::remote::live_test_workspace(directory.path());
        let remote = workspace.remote.clone().unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let host_definition = PathBuf::from(&remote.config.root).join("nested/demo.hedit-project");
        let project = remote.path("nested/demo.hedit-project").unwrap();
        let write_task = |command: &str| {
            let definition = serde_json::json!({"tasks": [{
                "name": "Check", "working_dir": "src", "shell_cmd": command,
                "file_regex": r"^([^:]+):(\d+): (.*)$"
            }]});
            std::fs::write(&host_definition, definition.to_string()).unwrap();
        };
        let wait = |app: &mut HeditApp, ready: fn(&HeditApp) -> bool| {
            let started = Instant::now();
            while !ready(app) {
                app.poll_build(&ctx);
                assert!(
                    started.elapsed() < Duration::from_secs(8),
                    "{}",
                    app.build.output
                );
                thread::sleep(Duration::from_millis(10));
            }
        };
        write_task(
            r#"printf '%s' 'main.rs:2: problem '; printf '\303'; sleep 0.25; printf '\251\n'; pwd; printf '%s' "$PWD/main.rs:3: final diagnostic""#,
        );
        assert!(app.command_enabled(Command::RunProjectTask));
        app.load_remote_project_tasks(&ctx, project.clone(), Some("Check".into()));
        finish_app_job(&mut app, &ctx);
        let review = app.remote_ui.task_review.take().unwrap();
        app.start_remote_project_task(&ctx, review.clone());
        assert!(!app.build.running());
        assert!(app.error.take().unwrap().contains("Trust"));
        remote.trust(true).unwrap();
        app.start_remote_project_task(&ctx, review.clone());
        wait(&mut app, |app| !app.build.running());
        assert!(
            app.build.output.contains("/nested/src"),
            "{}",
            app.build.output
        );
        assert_eq!(
            app.build.locations[0].file,
            remote.path("nested/src/main.rs").unwrap()
        );
        assert_eq!(app.build.locations[0].message, "problem é");
        assert_eq!(
            app.build.locations[1].file,
            remote.path("nested/src/main.rs").unwrap()
        );
        assert_eq!(app.build.locations[1].line, 3);

        write_task("printf '%s\\n' TASK_READY; sleep 40");
        app.start_remote_project_task(&ctx, review.clone());
        wait(&mut app, |app| !app.build.running());
        assert!(app.build.output.contains("changed"), "{}", app.build.output);
        assert!(!app.build.output.contains("TASK_READY"));

        app.execute(&ctx, Command::RerunProjectTask);
        finish_app_job(&mut app, &ctx);
        let updated = app.remote_ui.task_review.take().unwrap();
        assert_ne!(review.digest, updated.digest);
        assert!(updated.task.shell_cmd.contains("TASK_READY"));
        app.start_remote_project_task(&ctx, updated);
        wait(&mut app, |app| app.build.output.contains("TASK_READY"));
        app.cancel_build();
        wait(&mut app, |app| !app.build.running());
        remote.disconnect().unwrap();
    }

    #[test]
    fn builds_use_the_innermost_project_folder_in_any_root_order() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let file = inner.join("file.txt");
        std::fs::write(&file, "nested project\n").unwrap();
        let ctx = egui::Context::default();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        for root in [&outer, &inner] {
            app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
        }
        app.open(&ctx, Some(file));
        tests::finish_app_job(&mut app, &ctx);
        app.settings.build_system = "show directory".into();
        app.settings.build_systems.push(build::BuildSystem {
            name: "show directory".into(),
            shell_cmd: if cfg!(windows) { "cd" } else { "pwd" }.into(),
            working_dir: "$folder".into(),
            ..Default::default()
        });
        for _ in 0..2 {
            app.build(&ctx);
            tests::approve_local_run(&ctx, &mut app, "Run build");
            let started = Instant::now();
            while app.build.running() {
                assert!(started.elapsed() < Duration::from_secs(5));
                app.poll_build(&ctx);
                thread::sleep(Duration::from_millis(5));
            }
            let reported = PathBuf::from(app.build.output.lines().next().unwrap());
            assert_eq!(
                reported.canonicalize().unwrap(),
                inner.canonicalize().unwrap()
            );
            app.workspace.folders.reverse();
        }
    }
}

#[cfg(all(test, unix))]
mod project_task_tests {
    use super::*;
    use crate::app::tests::{click_label, finish_app_job, frame, key, text_rect};

    #[test]
    fn task_review_rejects_a_replacement_working_directory() {
        let directory = tempfile::tempdir().unwrap();
        let project = directory.path().join("sample.hedit-project");
        let working = directory.path().join("working");
        std::fs::create_dir(&working).unwrap();
        std::fs::write(
            &project,
            r#"{"tasks":[{"name":"Check","shell_cmd":"echo checked","working_dir":"working"}]}"#,
        )
        .unwrap();
        let review = LocalRunReview::project_task(project, "Check", PathBuf::new()).unwrap();
        assert!(review.check().is_ok());

        std::fs::rename(&working, directory.path().join("original")).unwrap();
        std::fs::create_dir(&working).unwrap();
        assert!(review.check().is_err());
    }

    #[test]
    fn local_task_review_gates_the_picker_and_the_rerun_shortcut() {
        let directory = tempfile::tempdir().unwrap();
        let working = directory.path().join("scripts");
        let next = directory.path().join("next");
        std::fs::create_dir(&working).unwrap();
        std::fs::create_dir(&next).unwrap();
        let path = directory.path().join("sample.hedit-project");
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.quality.project_path = Some(path.clone());
        let mut project = hedit::projects::Project::default();
        project.tasks.push(hedit::projects::Task {
            name: "Record run".into(),
            shell_cmd: "printf 'task\\n' >> runs.txt".into(),
            working_dir: "scripts".into(),
            file_regex: String::new(),
        });
        let save = |project: &hedit::projects::Project| {
            std::fs::write(&path, serde_json::to_vec(project).unwrap()).unwrap();
        };
        save(&project);
        app.quality.project_tasks = project.tasks.clone();

        let choose_task = |app: &mut HeditApp| {
            app.execute(&ctx, Command::RunProjectTask);
            frame(&ctx, app, vec![]);
            frame(&ctx, app, vec![key(Key::Enter, Modifiers::NONE)]);
            finish_app_job(app, &ctx);
        };
        let wait_for_build = |app: &mut HeditApp| {
            let started = Instant::now();
            while app.build.running() {
                app.poll_build(&ctx);
                assert!(started.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(5));
            }
        };
        let rerun = |app: &mut HeditApp| {
            frame(
                &ctx,
                app,
                vec![key(
                    Key::B,
                    Modifiers::COMMAND | Modifiers::ALT | Modifiers::SHIFT,
                )],
            );
            finish_app_job(app, &ctx);
        };
        let click_run = |app: &mut HeditApp| {
            frame(&ctx, app, vec![]);
            click_label(&ctx, app, "Run task");
        };

        choose_task(&mut app);
        assert!(app.quality.local_run_review.is_some());
        assert!(!app.build.running());
        frame(&ctx, &mut app, vec![]);
        let output = frame(&ctx, &mut app, vec![]);
        for label in [
            working.canonicalize().unwrap().to_string_lossy().as_ref(),
            &project.tasks[0].shell_cmd,
            "Run task",
        ] {
            assert!(
                output.shapes.iter().any(|shape| {
                    text_rect(&shape.shape, label)
                        .is_some_and(|rect| shape.clip_rect.contains_rect(rect))
                }),
                "missing visible task review field {label:?}"
            );
        }
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(app.quality.local_run_review.is_none());
        assert!(!working.join("runs.txt").exists());
        assert!(app.quality.last_project_task.is_none());

        choose_task(&mut app);
        click_run(&mut app);
        finish_app_job(&mut app, &ctx);
        wait_for_build(&mut app);
        assert_eq!(
            std::fs::read_to_string(working.join("runs.txt")).unwrap(),
            "task\n"
        );

        rerun(&mut app);
        assert!(app.quality.local_run_review.is_some());
        let run_id = app.build.run_id;
        project.tasks[0].shell_cmd = "printf 'updated\n' >> runs.txt".into();
        project.tasks[0].working_dir = "next".into();
        save(&project);
        click_run(&mut app);
        let started = Instant::now();
        while app.jobs.is_running() {
            app.receive(&ctx);
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.error.take().unwrap().contains("changed"));
        assert_eq!(app.build.run_id, run_id);
        assert!(!next.join("runs.txt").exists());

        rerun(&mut app);
        let review = app.quality.local_run_review.as_ref().unwrap();
        assert_eq!(review.working_directory(), next.canonicalize().unwrap());
        assert!(
            matches!(&review.plan.command, RunCommand::Shell(command) if *command == project.tasks[0].shell_cmd)
        );
        assert_eq!(app.build.run_id, run_id);
        click_run(&mut app);
        finish_app_job(&mut app, &ctx);
        wait_for_build(&mut app);
        assert_eq!(
            std::fs::read_to_string(working.join("runs.txt")).unwrap(),
            "task\n"
        );
        assert_eq!(
            std::fs::read_to_string(next.join("runs.txt")).unwrap(),
            "updated\n"
        );
    }
}
