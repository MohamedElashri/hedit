//! Foreground operation ownership and worker completion.
use super::*;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Id(u64);

pub(super) struct Completion {
    pub id: Id,
    pub event: Result<Action, String>,
}

#[derive(Clone)]
pub(super) struct CheckpointWorker(Arc<Mutex<Option<thread::JoinHandle<()>>>>);

impl CheckpointWorker {
    pub(super) fn wait(&self) {
        let mut worker = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(worker) = worker.take() {
            let _ = worker.join();
        }
    }

    #[cfg(test)]
    pub(super) fn is_finished(&self) -> bool {
        self.0
            .try_lock()
            .is_ok_and(|worker| worker.as_ref().is_none_or(thread::JoinHandle::is_finished))
    }
}

struct Active {
    id: Id,
    cancel: Arc<AtomicBool>,
    editor_focus: Option<egui::Id>,
}

#[derive(Default)]
pub(super) struct Foreground {
    last_id: u64,
    active: Option<Active>,
}

impl Foreground {
    pub(super) fn is_running(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn active_id(&self) -> Option<Id> {
        self.active.as_ref().map(|active| active.id)
    }

    fn start(&mut self, editor_focus: Option<egui::Id>) -> Option<(Id, Arc<AtomicBool>)> {
        if self.is_running() {
            return None;
        }
        self.last_id = self.last_id.wrapping_add(1);
        let id = Id(self.last_id);
        let cancel = Arc::new(AtomicBool::new(false));
        self.active = Some(Active {
            id,
            cancel: cancel.clone(),
            editor_focus,
        });
        Some((id, cancel))
    }

    pub(super) fn owns(&self, id: Id) -> bool {
        self.active.as_ref().is_some_and(|active| active.id == id)
    }

    pub(super) fn finish(&mut self, id: Id) -> Option<egui::Id> {
        if !self.owns(id) {
            return None;
        }
        self.active.take().and_then(|active| active.editor_focus)
    }

    /// Keep a focus restore request with a follow-up foreground operation.
    pub(super) fn pass_focus_to_active(&mut self, editor_focus: egui::Id) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        active.editor_focus.get_or_insert(editor_focus);
        true
    }

    pub(super) fn cancel(&self) {
        if let Some(active) = &self.active {
            active.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Foreground {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) fn run<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("The background operation stopped unexpectedly.".into()))
}

impl HeditApp {
    pub(super) fn saving_document(&self) -> bool {
        self.notifications
            .pending_save
            .as_ref()
            .is_some_and(|(id, _)| self.jobs.owns(*id))
    }

    pub(super) fn job(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> Result<Action, String> + Send + 'static,
    ) {
        self.job_with_cancel(ctx, move |_| work());
    }

    pub(super) fn job_with_cancel(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<Action, String> + Send + 'static,
    ) {
        let editor_id = self.editor_id();
        let focus = ctx
            .memory(|memory| memory.has_focus(editor_id))
            .then_some(editor_id);
        let Some((id, cancel)) = self.jobs.start(focus) else {
            return;
        };
        self.opens.interrupt_focus();
        let sender = self.tx.clone();
        let wake = ctx.clone();
        if let Err(error) = thread::Builder::new()
            .name("hedit-job".into())
            .spawn(move || {
                let event = run(|| work(cancel));
                let _ = sender.send(Ok(Action::JobCompleted(Box::new(Completion { id, event }))));
                wake.request_repaint();
            })
        {
            let event = Err(format!("The operation could not start: {error}"));
            let _ = self
                .tx
                .send(Ok(Action::JobCompleted(Box::new(Completion { id, event }))));
            ctx.request_repaint();
        }
    }

    /// Capture the current tab set before the foreground operation starts.
    /// Its worker waits for older writes, then checks the session before
    /// modifying the filesystem or applying a reviewed refactor.
    pub(super) fn preflight_checkpoint(
        &self,
    ) -> impl FnOnce() -> Result<(), String> + Send + 'static {
        let previous = self.checkpoint_worker.clone();
        let store = self.workspace.store.clone();
        let editor = self.workspace.editor.clone();
        let remote = self.workspace.remote.clone();
        let view = self.session_view();
        let metadata = remote.as_ref().map(|_| self.workspace.remote_view());
        move || {
            if let Some(worker) = previous {
                worker.wait();
            }
            if let (Some(remote), Some(metadata)) = (remote, metadata) {
                remote.metadata(Some(metadata?)).map(|_| ())
            } else {
                store.save(&editor, view)
            }
        }
    }

    pub(super) fn checkpoint_job(
        &mut self,
        ctx: &egui::Context,
        generation: u64,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        let sender = self.checkpoint_tx.clone();
        let ctx = ctx.clone();
        self.checkpoint_pending = true;
        let worker = thread::spawn(move || {
            let result = run(work);
            let _ = sender.send(Checkpoint { generation, result });
            ctx.request_repaint();
        });
        self.checkpoint_worker = Some(CheckpointWorker(Arc::new(Mutex::new(Some(worker)))));
    }
}

#[cfg(test)]
impl HeditApp {
    pub(super) fn start_test_job(&mut self, focus: Option<egui::Id>) -> (Id, Arc<AtomicBool>) {
        self.jobs.start(focus).expect("a job is already running")
    }

    pub(super) fn clear_test_job(&mut self) {
        self.jobs.active = None;
    }

    pub(super) fn test_job_focus(&self) -> Option<egui::Id> {
        self.jobs
            .active
            .as_ref()
            .and_then(|active| active.editor_focus)
    }

    pub(super) fn send_test_job_result(&self, event: Result<Action, String>) {
        let id = self.jobs.active.as_ref().expect("no running job").id;
        self.tx
            .send(Ok(Action::JobCompleted(Box::new(Completion { id, event }))))
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::finish_app_job;

    const TEXT: &str = "Keep this draft: café / 東京 / 😀\n";

    fn app() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.workspace.open[0].page.text = TEXT.into();
        app.workspace.edit(0, "").unwrap();
        app.changed();
        (dir, ctx, app)
    }

    #[test]
    fn a_panicked_operation_releases_busy_preserves_text_and_allows_saving() {
        let (dir, ctx, mut app) = app();
        let id = app.active().view.id;
        app.job(&ctx, || panic!("injected background operation failure"));
        app.request_quit();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.jobs.is_running() {
            assert!(Instant::now() < deadline, "panicked job did not complete");
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.jobs.is_running() && !app.closing && !app.exit_ready);
        assert!(app.error.take().unwrap().contains("stopped unexpectedly"));
        assert_eq!(app.active().page.text, TEXT);
        let target = dir.path().join("rescued.txt");
        app.save_to_path(&ctx, id, Some(target.clone()));
        finish_app_job(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(target).unwrap(), TEXT);
    }

    #[test]
    fn stale_and_background_results_do_not_finish_the_current_job_or_interrupt_quit() {
        let (_dir, ctx, mut app) = app();
        let (old_id, old_cancel) = app.start_test_job(None);
        app.jobs.cancel();
        app.send_test_job_result(Ok(Action::Nothing));
        app.receive(&ctx);
        assert!(old_cancel.load(Ordering::Relaxed));

        let focus = egui::Id::unique("foreground editor");
        let (current_id, current_cancel) = app.start_test_job(Some(focus));
        app.request_quit();
        app.tx.send(Err("Background result".into())).unwrap();
        app.tx
            .send(Ok(Action::JobCompleted(Box::new(Completion {
                id: old_id,
                event: Err("Stale result".into()),
            }))))
            .unwrap();
        app.receive(&ctx);

        assert!(app.jobs.owns(current_id));
        assert!(!current_cancel.load(Ordering::Relaxed));
        assert_eq!(app.test_job_focus(), Some(focus));
        assert_eq!(app.error.as_deref(), Some("Background result"));
        assert!(app.closing);
    }

    #[test]
    fn a_panicked_checkpoint_cancels_exit_and_can_be_retried() {
        let (dir, ctx, mut app) = app();
        let persisted = app.persisted;
        app.request_quit();
        // Observe the failure before any automatic checkpoint retry is due.
        app.checkpoint_at = Instant::now() + Duration::from_secs(60);
        app.checkpoint_job(&ctx, app.generation, || {
            panic!("injected checkpoint failure")
        });
        app.checkpoint_worker.take().unwrap().wait();
        app.receive(&ctx);
        assert!(!app.checkpoint_pending && !app.closing && !app.exit_ready);
        assert_eq!(app.persisted, persisted);
        assert!(app.error.as_deref().unwrap().contains(CHECKPOINT_FAILED));
        assert_eq!(app.active().page.text, TEXT);

        app.checkpoint(&ctx);
        app.checkpoint_worker.take().unwrap().wait();
        app.receive(&ctx);
        assert_eq!(app.persisted, app.generation);
        drop(app);
        let (restored, errors) = Workspace::restore(dir.path().join("session")).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(restored.open[restored.active].page.text, TEXT);
    }
}
