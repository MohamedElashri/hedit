//! `hedit -w`: signal the waiting terminal once the files are closed.
use super::pdf_viewer::TabTarget;
use super::*;
#[cfg(test)]
use std::io::{ErrorKind, Write};
use std::path::Path;

pub(super) struct Wait {
    /// The files to wait for; empty waits for the window to close.
    paths: Vec<PathBuf>,
    /// Created to release the terminal.
    marker: Marker,
    /// IDs of opened files, which stay stable through rename and Save As.
    documents: std::collections::HashSet<TabTarget>,
    seen: std::collections::HashSet<PathBuf>,
    since: Instant,
    retry_release: bool,
}

enum Marker {
    Launch(hedit::ipc::WaitHandoff),
    #[cfg(test)]
    TestPath(PathBuf),
}

impl Marker {
    fn release(&self) -> bool {
        match self {
            Self::Launch(marker) => marker.complete(),
            #[cfg(test)]
            Self::TestPath(file) => release(file),
        }
    }
}

/// The path part of `file:line:column`, resolved like an open file's path.
fn resolve(path: &Path) -> PathBuf {
    if hedit_core::backend::is_remote(path) {
        return opening::remote_location(path).0;
    }
    let (path, _, _) = hedit::cli::location(path);
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().map_or_else(|_| path.clone(), |cwd| cwd.join(&path))
    };
    std::fs::canonicalize(&path)
        .ok()
        .or_else(|| {
            // New files have no canonical path yet; match open_or_new, which
            // resolves their parent before assigning the document's path.
            Some(
                std::fs::canonicalize(path.parent()?)
                    .ok()?
                    .join(path.file_name()?),
            )
        })
        .unwrap_or(path)
}

#[cfg(test)]
fn release(file: &Path) -> bool {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
    {
        Ok(mut marker) => marker.write_all(b"closed").is_ok(),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => file.exists(),
        Err(_) => false,
    }
}

fn open_targets<'a>(
    workspace: &'a Workspace,
    pdfs: &'a pdf_viewer::Tabs,
) -> impl Iterator<Item = (TabTarget, Option<&'a Path>)> {
    workspace
        .open
        .iter()
        .map(|buffer| {
            (
                TabTarget::Text(buffer.view.id),
                buffer.page.info.path.as_deref().map(Path::new),
            )
        })
        .chain(
            pdfs.open_paths()
                .filter(|(_, path)| !pdfs.refused_path(path))
                .map(|(id, path)| (TabTarget::Pdf(id), Some(path))),
        )
}

impl Wait {
    fn record_open<'a>(&mut self, open: impl IntoIterator<Item = (TabTarget, Option<&'a Path>)>) {
        for (id, path) in open {
            if let Some(path) = path.filter(|path| self.paths.iter().any(|target| target == path)) {
                self.documents.insert(id);
                self.seen.insert(path.to_owned());
            }
        }
    }
}

impl HeditApp {
    /// Release `file` once every one of `paths` has been opened and closed.
    #[cfg(test)]
    pub fn wait_for(&mut self, paths: &[PathBuf], file: PathBuf) {
        self.add_wait(paths, Marker::TestPath(file));
    }

    pub fn wait_for_handoff(&mut self, paths: &[PathBuf], marker: hedit::ipc::WaitHandoff) {
        self.add_wait(paths, Marker::Launch(marker));
    }

    fn add_wait(&mut self, paths: &[PathBuf], marker: Marker) {
        let mut wait = Wait {
            paths: paths.iter().map(|p| resolve(p)).collect(),
            marker,
            documents: Default::default(),
            seen: Default::default(),
            since: Instant::now(),
            retry_release: false,
        };
        wait.record_open(open_targets(&self.workspace, &self.pdf_tabs));
        self.waits.push(wait);
    }
    /// Release waits whose files are no longer open.
    pub(super) fn track_waits(&mut self) {
        if self.waits.is_empty() {
            return;
        }
        let open: Vec<_> = open_targets(&self.workspace, &self.pdf_tabs).collect();
        let loading = self.jobs.is_running()
            || self.opens.pending()
            || !self.pending_paths.is_empty()
            || self.pdf_tabs.starting();
        self.waits.retain_mut(|wait| {
            if wait.paths.is_empty() {
                return true; // Released when the window closes.
            }
            wait.record_open(open.iter().copied());
            wait.seen.extend(
                wait.paths
                    .iter()
                    .filter(|path| self.pdf_tabs.refused_path(path))
                    .cloned(),
            );
            if open.iter().any(|(id, _)| wait.documents.contains(id)) {
                return true;
            }
            // A file that never opened (for example, it was refused) must not
            // keep the terminal waiting forever.
            let gave_up = !loading && wait.since.elapsed() > Duration::from_secs(5);
            let resolved = wait.paths.iter().all(|path| wait.seen.contains(path));
            if resolved || gave_up || wait.retry_release {
                wait.retry_release = !wait.marker.release();
                return wait.retry_release;
            }
            true
        });
    }
    /// Release every wait, as the window closes.
    pub(super) fn release_waits(&mut self) {
        for wait in self.waits.drain(..) {
            let _ = wait.marker.release();
        }
    }
    /// When to check again for files that have not opened yet.
    pub(super) fn wait_due(&self) -> Option<Duration> {
        self.waits
            .iter()
            .any(|w| w.retry_release || w.paths.iter().any(|path| !w.seen.contains(path)))
            .then_some(Duration::from_millis(500))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{close::Choice, tests::finish_app_job};

    #[test]
    fn releasing_a_wait_preserves_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wait-marker");
        std::fs::write(&path, "existing content").unwrap();

        assert!(release(&path));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "existing content");
    }

    #[cfg(unix)]
    #[test]
    fn releasing_a_wait_leaves_an_existing_link_intact() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("missing");
        let path = directory.path().join("wait-marker");
        std::os::unix::fs::symlink(&target, &path).unwrap();

        assert!(!release(&path));
        assert!(!target.exists());
        assert_eq!(std::fs::read_link(path).unwrap(), target);
    }

    #[test]
    fn a_remote_wait_preserves_the_remote_path_and_removes_location_suffixes() {
        let path = PathBuf::from("hedit-ssh:project/src/name%3Avalue.rs:19:2");
        assert_eq!(
            resolve(&path),
            PathBuf::from("hedit-ssh:project/src/name%3Avalue.rs")
        );
    }

    #[test]
    fn closing_a_known_file_releases_its_wait_during_unrelated_work() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("notes.txt");
        let released = directory.path().join("released");
        std::fs::write(&file, "notes").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open_existing(&ctx, file.clone());
        finish_app_job(&mut app, &ctx);
        app.wait_for(&[file], released.clone());
        app.track_waits();
        app.execute(&ctx, Command::Close);
        app.start_test_job(None);
        app.track_waits();
        assert!(released.exists());
    }

    #[test]
    fn a_wait_follows_an_already_open_file_that_is_renamed_before_the_next_poll() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.txt");
        let new = directory.path().join("new.txt");
        let released = directory.path().join("released");
        std::fs::write(&old, "notes").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open_existing(&ctx, old.clone());
        finish_app_job(&mut app, &ctx);
        app.wait_for(&[old], released.clone());
        let doc = app.workspace.editor.get(app.active().view.id).unwrap();
        let info = doc.lock().unwrap().save(Some(new)).unwrap();
        app.workspace.open[app.workspace.active].page.info = info;
        app.waits[0].since = Instant::now() - Duration::from_secs(6);
        app.track_waits();
        assert!(!released.exists(), "the original document is still open");
    }

    #[test]
    fn a_wait_retries_a_release_marker_that_could_not_be_written() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("notes.txt");
        let parent = directory.path().join("wait-markers");
        let released = parent.join("released");
        std::fs::write(&file, "notes").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open_existing(&ctx, file.clone());
        finish_app_job(&mut app, &ctx);
        app.wait_for(&[file], released.clone());
        app.track_waits();
        app.execute(&ctx, Command::Close);
        app.track_waits();
        assert_eq!(app.waits.len(), 1);
        assert!(app.wait_due().is_some());

        std::fs::create_dir(&parent).unwrap();
        app.track_waits();
        assert!(released.exists());
        assert!(app.waits.is_empty());
    }

    #[test]
    fn a_refused_pdf_does_not_keep_polling_while_another_waited_file_is_open() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let notes = root.join("notes.txt");
        let pdf = root.join("book.pdf");
        std::fs::write(&notes, "notes").unwrap();
        std::fs::write(&pdf, "%PDF-1.7\n").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let released = directory.path().join("released");
        app.settings_files.dir = None;
        app.wait_for(&[notes.clone(), pdf.clone()], released.clone());
        app.open_existing(&ctx, notes);
        finish_app_job(&mut app, &ctx);
        app.open_existing(&ctx, pdf.clone());
        finish_app_job(&mut app, &ctx);
        app.pdf_tick(&ctx);
        assert!(app.pdf_tabs.refused_path(&pdf));
        app.track_waits();

        assert!(!released.exists());
        assert_eq!(app.wait_due(), None);
    }

    #[test]
    fn closing_one_of_two_waited_files_does_not_release_the_other() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.txt");
        let second = directory.path().join("second.txt");
        let released = directory.path().join("released");
        std::fs::write(&first, "first").unwrap();
        std::fs::write(&second, "second").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.wait_for(&[first.clone(), second.clone()], released.clone());

        app.open_existing(&ctx, first);
        finish_app_job(&mut app, &ctx);
        app.track_waits();
        app.execute(&ctx, Command::Close);
        finish_app_job(&mut app, &ctx);
        app.track_waits();
        assert!(!released.exists());
        assert!(app.wait_due().is_some());

        app.open_existing(&ctx, second);
        finish_app_job(&mut app, &ctx);
        app.track_waits();
        assert!(!released.exists());
        app.execute(&ctx, Command::Close);
        finish_app_job(&mut app, &ctx);
        app.track_waits();
        assert!(released.exists());
    }

    #[test]
    fn a_slow_open_does_not_release_a_wait_before_the_result_arrives() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("slow.txt");
        std::fs::write(&path, "text").unwrap();
        let released = directory.path().join("released");
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.wait_for(&[path], released.clone());
        app.waits[0].since = Instant::now() - Duration::from_secs(6);
        let (tx, rx) = mpsc::channel();
        app.read_open(&ctx, "slow.txt".into(), move || {
            rx.recv().unwrap();
            Ok(Action::Nothing)
        });
        app.track_waits();
        assert!(!released.exists());
        tx.send(()).unwrap();
        finish_app_job(&mut app, &ctx);
        app.track_waits();
        assert!(released.exists());
    }

    #[test]
    fn waiting_for_a_new_relative_path_does_not_release_while_it_is_open() {
        let directory = tempfile::tempdir().unwrap();
        let name = format!(
            "hedit-wait-{}.txt",
            directory.path().file_name().unwrap().to_string_lossy()
        );
        let relative = PathBuf::from(".").join(name);
        let absolute = std::env::current_dir().unwrap().join(&relative);
        assert!(!absolute.exists());
        let released = directory.path().join("released");
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.wait_for(std::slice::from_ref(&relative), released.clone());
        app.open(&ctx, Some(relative));
        finish_app_job(&mut app, &ctx);
        app.waits[0].since = Instant::now() - Duration::from_secs(6);
        app.track_waits();
        assert!(!released.exists(), "the new file is still open");
        app.execute(&ctx, Command::Close);
        app.choose_close(&ctx, Choice::Discard);
        finish_app_job(&mut app, &ctx);
        app.track_waits();
        assert!(released.exists(), "closing releases the waiting terminal");
        assert!(!absolute.exists());
    }
}
