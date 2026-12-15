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

#[derive(Default)]
pub(super) struct BuildState {
    pub open: bool,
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
            .folders
            .iter()
            .map(|f| PathBuf::from(&f.path))
            .filter(|f| file.starts_with(f))
            .max_by_key(|f| f.components().count())
            .or_else(|| file.parent().map(Path::to_path_buf))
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
        let dir = if let Some(remote) = &self.workspace.remote {
            match remote.path(&dir.to_string_lossy()) {
                Ok(path) => path,
                Err(error) => {
                    self.error = Some(error);
                    return;
                }
            }
        } else {
            dir
        };
        self.launch_build(
            ctx,
            format!("Building with {}…", system.name),
            (&system.name, &system.shell_cmd, &system.file_regex),
            dir,
            &variables,
        );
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

    pub(super) fn run_project_task(&mut self, ctx: &egui::Context, name: &str) {
        if self.workspace.remote.is_some() || self.jobs.is_running() || self.closing {
            return;
        }
        let Some(project) = self.quality.project_path.as_ref() else {
            return;
        };
        let Some(task) = self
            .quality
            .project_tasks
            .iter()
            .find(|task| task.name == name)
            .cloned()
        else {
            return;
        };
        let Some(root) = project.parent() else { return };
        let resolved = (|| {
            let root = root.canonicalize()?;
            let directory = root.join(&task.working_dir).canonicalize()?;
            if !directory.starts_with(&root) || !directory.is_dir() {
                return Err(std::io::Error::other(
                    "Task working directory must be inside the project directory.",
                ));
            }
            Ok::<_, std::io::Error>((root, directory))
        })();
        let (folder, dir) = match resolved {
            Ok(resolved) => resolved,
            Err(error) => {
                self.error = Some(format!("{}: {error}", task.name));
                return;
            }
        };
        let variables = build::Variables {
            file: self
                .active()
                .page
                .info
                .path
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_default(),
            folder,
        };
        if self.launch_build(
            ctx,
            format!("Running {}…", task.name),
            (&task.name, &task.shell_cmd, &task.file_regex),
            dir,
            &variables,
        ) {
            self.quality.last_project_task = Some(task.name);
        }
    }

    pub(super) fn start_rust_tests(&mut self, ctx: &egui::Context, run: super::rust_tests::Run) {
        let variables = build::Variables {
            file: run.file,
            folder: run.directory.clone(),
        };
        self.launch_build(
            ctx,
            format!("Running {}…", run.name),
            (&run.name, &run.command, r"^\s*--> (.+?):(\d+):(\d+)$"),
            run.directory,
            &variables,
        );
    }

    fn launch_build(
        &mut self,
        ctx: &egui::Context,
        status: String,
        (name, command, regex): (&str, &str, &str),
        dir: PathBuf,
        variables: &build::Variables,
    ) -> bool {
        self.cancel_build();
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match Running::start_with_variables(command, &dir, variables, wake) {
            Ok(running) => {
                self.present_build(running, name, regex, dir, status);
                true
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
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
            open: true,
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
        if self.build.open {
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
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.build.name).strong());
            if self.build.running() {
                ui.spinner();
            }
            ui.label(RichText::new(&self.build.status).color(self.theme.muted.color()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.build.running() {
                    cancel = ui
                        .add_enabled(self.build.can_cancel(), egui::Button::new("Cancel"))
                        .clicked();
                }
            });
        });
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
        assert!(!app.build.open);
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

    #[test]
    fn project_task_runs_and_repeats_from_its_working_directory() {
        let directory = tempfile::tempdir().unwrap();
        let working = directory.path().join("scripts");
        std::fs::create_dir(&working).unwrap();
        let path = directory.path().join("sample.hedit-project");
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.quality.project_path = Some(path);
        app.quality.project_tasks.push(hedit::projects::Task {
            name: "Record run".into(),
            shell_cmd: "printf 'task\\n' >> runs.txt".into(),
            working_dir: "scripts".into(),
            file_regex: String::new(),
        });

        app.run_project_task(&ctx, "Record run");
        for invocation in 1..=2 {
            let started = Instant::now();
            while app.build.running.is_some() {
                app.poll_build(&ctx);
                assert!(started.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.error.is_none(), "{:?}", app.error);
            assert_eq!(
                std::fs::read_to_string(working.join("runs.txt")).unwrap(),
                "task\n".repeat(invocation)
            );
            if invocation == 1 {
                use crate::app::tests::{frame, key};
                frame(
                    &ctx,
                    &mut app,
                    vec![key(
                        Key::B,
                        Modifiers::COMMAND | Modifiers::ALT | Modifiers::SHIFT,
                    )],
                );
            }
        }
    }
}
