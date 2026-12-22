//! Owns the primary SSH connection and orders document operations across reconnects.
use super::*;
use hedit_core::backend::FsQuery;
use hedit_remote::client::DownloadSchedule;
use hedit_remote::protocol::{Error, SaveOutcome};

type SaveReply = mpsc::SyncSender<Result<PathBuf, SaveFailure>>;
type SaveResolution = Result<DocumentInfo, String>;

struct WaitingSave {
    attempt: SaveAttempt,
    reply: Option<SaveReply>,
}

pub(super) struct TaskRequest {
    pub(super) session: String,
    pub(super) epoch: u64,
    pub(super) call: Call,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) reply: mpsc::SyncSender<Result<TaskReply, String>>,
}

struct RunningTask {
    id: u64,
    read_only: bool,
    stop: Arc<AtomicBool>,
    reply: mpsc::SyncSender<Result<TaskReply, String>>,
}

#[derive(Default)]
struct Tasks {
    running: VecDeque<RunningTask>,
    next: Option<Instant>,
}

impl Tasks {
    fn start(
        &mut self,
        task: TaskRequest,
        client: &mut Client,
        current_epoch: Option<u64>,
        schedule: &mut dyn DownloadSchedule,
    ) -> Result<(), String> {
        let TaskRequest {
            session,
            epoch,
            call,
            stop,
            reply,
        } = task;
        if stop.load(Ordering::Acquire) {
            let _ = reply.send(Err("Remote operation cancelled.".into()));
            return Ok(());
        }
        if current_epoch != Some(epoch) {
            let _ = reply.send(Err(
                "The SSH session changed before sending this operation.".into(),
            ));
            return Ok(());
        }
        if matches!(
            &call,
            Call::File {
                query: FsQuery::NotebookProjection { .. } | FsQuery::NotebookRange { .. },
                ..
            }
        ) {
            match client.supports_notebook_projection() {
                Ok(true) => (),
                Ok(false) => {
                    let _ = reply.send(Err(
                        "This SSH helper does not support compact notebook reads.".into(),
                    ));
                    return Ok(());
                }
                Err(error) => {
                    let _ = reply.send(Err(error.to_string()));
                    return Err(error.to_string());
                }
            }
        }
        let read_only = matches!(
            &call,
            Call::Search { .. }
                | Call::Git {
                    query: hedit_core::backend::GitQuery::NotebookReview(_),
                    ..
                }
                | Call::File {
                    query: FsQuery::List
                        | FsQuery::QuickOpen { .. }
                        | FsQuery::Entry
                        | FsQuery::Read { .. }
                        | FsQuery::SourceSnapshot
                        | FsQuery::NotebookOutline { .. }
                        | FsQuery::NotebookProjection { .. }
                        | FsQuery::NotebookRange { .. }
                        | FsQuery::ProjectTasks,
                    ..
                }
        );
        match rpc_scheduled(
            client,
            Request::TaskStart {
                session,
                epoch,
                call,
            },
            read_only.then_some(schedule),
        ) {
            Ok(Response::Started { id }) => {
                self.running.push_back(RunningTask {
                    id,
                    read_only,
                    stop,
                    reply,
                });
                self.next.get_or_insert_with(Instant::now);
                Ok(())
            }
            other => {
                let error = other
                    .err()
                    .unwrap_or_else(|| "Invalid remote task start reply.".into());
                let _ = reply.send(Err(error.clone()));
                Err(error)
            }
        }
    }

    fn poll(
        &mut self,
        client: &mut Client,
        schedule: &mut dyn DownloadSchedule,
    ) -> Result<(), String> {
        let Some(task) = self.running.pop_front() else {
            self.next = None;
            return Ok(());
        };
        let result = if task.stop.load(Ordering::Acquire) {
            rpc(client, Request::TaskCancel { id: task.id }).map(|_| ())
        } else {
            match rpc_scheduled(
                client,
                Request::TaskPoll { id: task.id },
                task.read_only.then_some(schedule),
            ) {
                Ok(Response::Pending {}) => {
                    self.running.push_back(task);
                    Ok(())
                }
                Ok(Response::TaskResult { result }) => {
                    let _ = task.reply.send(result);
                    Ok(())
                }
                other => {
                    let error = other
                        .err()
                        .unwrap_or_else(|| "Invalid remote task reply.".into());
                    let _ = task.reply.send(Err(error.clone()));
                    Err(error)
                }
            }
        };
        self.next = (!self.running.is_empty()).then(|| Instant::now() + Duration::from_millis(20));
        result
    }

    fn disconnected(&mut self) {
        self.next = None;
        for task in self.running.drain(..) {
            let _ = task.reply.send(Err(
                "The SSH connection ended during the operation. Refresh to inspect its outcome."
                    .into(),
            ));
        }
    }
}

impl SaveAttempt {
    fn status_request(&self, epoch: u64) -> Request {
        Request::SaveStatus {
            session: self.session.clone(),
            epoch,
            document: self.document,
            sequence: self.sequence,
            operation: self.operation.0.clone(),
            path: self.path.clone(),
        }
    }

    fn validate(&self, info: DocumentInfo) -> Result<DocumentInfo, String> {
        if info.document == self.document
            && info.revision == self.sequence
            && info.saved_revision == self.sequence
            && info.path == self.path
            && !info.dirty
        {
            Ok(info)
        } else {
            Err("Invalid SSH save receipt. Your text remains in the editor.".into())
        }
    }
}

fn finish_save(waiting: WaitingSave, result: SaveResolution, shared: &Mutex<State>, prefix: &str) {
    let mut state = shared.lock().unwrap();
    state.save_pending = false;
    let result = result.map(|info| {
        let target = remote_uri(prefix, &info.path);
        state
            .infos
            .remove(waiting.attempt.from.to_string_lossy().as_ref());
        state.changed.remove(&info.document);
        state
            .infos
            .insert(target.to_string_lossy().into_owned(), info);
        if waiting.reply.is_none() {
            state.recovered_save = Some(RecoveredSave {
                operation: waiting.attempt.operation.clone(),
                sequence: waiting.attempt.sequence,
                from: waiting.attempt.from,
                target: target.clone(),
            });
        }
        target
    });
    if let Some(reply) = waiting.reply {
        let _ = reply.send(result.map_err(SaveFailure::Definitive));
    } else if let Err(error) = result {
        state.save_notice = Some((waiting.attempt.operation, error));
    }
}

fn submit_save(
    attempt: SaveAttempt,
    reply: SaveReply,
    pending: &mut Option<WaitingSave>,
    client: &mut Client,
    shared: &Mutex<State>,
    prefix: &str,
) {
    let result = client.call(Request::Save {
        session: attempt.session.clone(),
        epoch: attempt.epoch,
        document: attempt.document,
        sequence: attempt.sequence,
        operation: attempt.operation.0.clone(),
        target: attempt.target.clone(),
        expected_source: attempt.expected_source.clone(),
    });
    let epoch = attempt.epoch;
    let waiting = WaitingSave {
        attempt,
        reply: Some(reply),
    };
    match result {
        Ok(Response::Document { info }) => {
            let result = waiting.attempt.validate(info);
            if result.is_ok() {
                finish_save(waiting, result, shared, prefix);
                return;
            }
        }
        Err(error) if !client.is_failed() && error != Error::Storage => {
            let message = if error == Error::Conflict && waiting.attempt.expected_source.is_some() {
                "The file on the SSH host changed. Compare it again before saving.".into()
            } else {
                format!("SSH Save: {error}.")
            };
            finish_save(waiting, Err(message), shared, prefix);
            return;
        }
        _ => (),
    }
    *pending = Some(waiting);
    if client.is_failed() {
        shared
            .lock()
            .unwrap()
            .record_connection_loss(Some("The SSH Save reply was lost.".into()));
    } else {
        match query_save(pending.as_ref(), client, epoch) {
            Ok(Some(result)) => finish_save(pending.take().unwrap(), result, shared, prefix),
            Ok(None) => (),
            Err(error) => {
                shared.lock().unwrap().record_connection_loss(Some(error));
                client.disconnect();
            }
        }
    }
}

fn query_save(
    pending: Option<&WaitingSave>,
    client: &mut Client,
    epoch: u64,
) -> Result<Option<SaveResolution>, String> {
    let Some(waiting) = pending else {
        return Ok(None);
    };
    let request = waiting.attempt.status_request(epoch);
    resolve_save(&waiting.attempt, request, |request| rpc(client, request)).map(Some)
}

fn resolve_save(
    attempt: &SaveAttempt,
    request: Request,
    call: impl FnOnce(Request) -> Result<Response, String>,
) -> Result<SaveResolution, String> {
    let Response::SaveStatus { outcome } = call(request)? else {
        return Err("Invalid SSH Save status reply.".into());
    };
    Ok(match outcome {
        SaveOutcome::Committed { info } => attempt.validate(info),
        SaveOutcome::Absent {} => {
            Err("The host did not publish this Save. Your edits are still in the editor.".into())
        }
        SaveOutcome::Unresolved {} => Err(
            "The host could not confirm this Save. Review the destination before trying again."
                .into(),
        ),
    })
}

fn finish_waiting_if_offline(pending: &mut Option<WaitingSave>, shared: &Mutex<State>) {
    let state = shared.lock().unwrap();
    if !state.connected && (!state.retry.enabled || state.retry.attempts >= 5) {
        if let Some(reply) = pending.as_mut().and_then(|save| save.reply.take()) {
            let _ = reply.send(Err(SaveFailure::Unconfirmed));
        }
    }
}

fn resume(
    settings: &Config,
    client: &mut Client,
    shared: &Mutex<State>,
    prefix: &str,
    pending: &mut Option<WaitingSave>,
    automatic: bool,
) -> Result<Response, String> {
    let mut resolution = None;
    let result = reconnect(settings, client, shared, automatic, |client, epoch| {
        resolution = query_save(pending.as_ref(), client, epoch)?;
        Ok(())
    });
    // Let the waiting Save complete only after the new epoch is ready.
    if let Some(resolution) = resolution {
        finish_save(pending.take().unwrap(), resolution, shared, prefix);
        notify(shared);
    }
    finish_waiting_if_offline(pending, shared);
    result
}

fn apply_edit(client: &mut Client, shared: &Mutex<State>, request: Request, path: &str) {
    {
        let state = shared.lock().unwrap();
        // Reconnect may already have replayed this queued edit.
        if !state.connected || !queued_edit_pending(&state, &request) {
            return;
        }
    }
    let result = rpc(client, request.clone());
    finish_edit(shared, &request, path, result);
}

fn finish_edit(
    shared: &Mutex<State>,
    request: &Request,
    path: &str,
    result: Result<Response, String>,
) {
    let result = result.and_then(|response| durable_info(request, response));
    let mut state = shared.lock().unwrap();
    match result {
        Ok(info) => state.acknowledge_edit(path, info),
        Err(error) => state.record_connection_loss(Some(error)),
    }
}

fn control_call(
    client: &mut Client,
    shared: &Mutex<State>,
    request: Request,
    authority: (u64, Option<ExecutionAuthority>),
    deadline: Instant,
    reply: Reply,
    schedule: &mut dyn DownloadSchedule,
) {
    let (epoch, execution) = authority;
    let starts_process = request.starts_process();
    let current = {
        let state = shared.lock().unwrap();
        state.connected
            && state.epoch == epoch
            && (!starts_process || execution.is_some() && state.execution_authority() == execution)
    };
    let result = if !current {
        Err("The SSH session changed before sending this request.".into())
    } else if Instant::now() >= deadline {
        Err("The SSH request expired before it was sent.".into())
    } else {
        let trust = match &request {
            Request::Trust { allow, .. } => Some(*allow),
            _ => None,
        };
        let notebook_content = if let Request::Content { document } = &request {
            shared
                .lock()
                .unwrap()
                .infos
                .values()
                .any(|info| info.document == *document && info.is_notebook())
        } else {
            false
        };
        let schedule = (process_control(&request) || notebook_content).then_some(schedule);
        let result = rpc_scheduled(client, request, schedule);
        if client.is_failed() {
            shared
                .lock()
                .unwrap()
                .record_connection_loss(result.as_ref().err().cloned());
        } else if let (Some(allow), Ok(Response::Pong {})) = (trust, &result) {
            shared.lock().unwrap().set_execution_trust(allow);
        }
        result
    };
    if let Err(mpsc::SendError(Ok(Response::Started { id }))) = reply.send(result) {
        if starts_process {
            release(client, shared, Request::ProcessStop { id });
        }
    }
}

fn process_control(request: &Request) -> bool {
    matches!(
        request,
        Request::ProcessPoll { .. } | Request::ProcessInput { .. } | Request::ProcessResize { .. }
    )
}

struct TransferTurn<'a> {
    shared: &'a Mutex<State>,
    rx: &'a mpsc::Receiver<Work>,
    deferred: &'a mut Option<Work>,
    sent: Vec<Work>,
}

impl DownloadSchedule for TransferTurn<'_> {
    fn take_controls(&mut self) -> Vec<Request> {
        let mut requests = Vec::new();
        let state = self.shared.lock().unwrap();
        if !state.connected {
            return requests;
        }
        // Keep FIFO ordering. Once an edit enters the window, wait for its
        // receipt before pulling more work that might depend on that edit.
        for _ in 0..8 {
            let Some(work) = self.deferred.take().or_else(|| self.rx.try_recv().ok()) else {
                break;
            };
            match &work {
                Work::Barrier(through, reply) if requests.is_empty() => {
                    let _ = reply.send(barrier_result(&state, through));
                }
                Work::Edit(request, _) if edit_cost(request) <= 8192 => {
                    if queued_edit_pending(&state, request) {
                        requests.push(request.clone());
                        self.sent.push(work);
                        break;
                    }
                }
                Work::Call {
                    request,
                    epoch,
                    deadline,
                    reply,
                    ..
                } if process_control(request) => {
                    if *epoch != state.epoch || Instant::now() >= *deadline {
                        let _ = reply.send(Err(
                            "The SSH process request expired or belongs to an earlier session."
                                .into(),
                        ));
                    } else {
                        requests.push(request.clone());
                        self.sent.push(work);
                    }
                    if requests.len() == 2 {
                        break;
                    }
                }
                _ => {
                    *self.deferred = Some(work);
                    break;
                }
            }
        }
        requests
    }

    fn complete_controls(&mut self, replies: Vec<hedit_remote::protocol::Result<Response>>) {
        for (work, reply) in self.sent.drain(..).zip(replies) {
            let result = reply.map_err(|error| format!("SSH workspace: {error}."));
            match work {
                Work::Edit(request, path) => finish_edit(self.shared, &request, &path, result),
                Work::Call { reply, .. } => {
                    let _ = reply.send(result);
                }
                _ => unreachable!("a bulk window only accepts edits and process traffic"),
            }
        }
        // A caller waiting at the front of the queue can now use the receipt.
        // Preserve the first other work item for the ordinary FIFO loop.
        for _ in 0..8 {
            match self.deferred.take().or_else(|| self.rx.try_recv().ok()) {
                Some(Work::Barrier(through, reply)) => {
                    let _ = reply.send(barrier_result(&self.shared.lock().unwrap(), &through));
                }
                work => {
                    *self.deferred = work;
                    break;
                }
            }
        }
        notify(self.shared);
    }
}

pub(super) fn run(
    settings: Config,
    mut client: Client,
    shared: Arc<Mutex<State>>,
    prefix: String,
    rx: mpsc::Receiver<Work>,
) {
    let mut pending_save = None;
    let mut tasks = Tasks::default();
    let mut deferred = None;
    let mut consecutive_interactive = 0;
    let mut change_cursor = 0usize;
    let mut next_change = Instant::now() + CHANGE_POLL_INTERVAL;
    loop {
        let (connected, retry, deadline) = {
            let mut state = shared.lock().unwrap();
            let now = Instant::now();
            if state.connected {
                (
                    true,
                    false,
                    Some(tasks.next.map_or(next_change, |next| next.min(next_change))),
                )
            } else if !state.reconnecting && client.is_failed() {
                let deadline = state.retry.schedule(now);
                (false, state.retry.due(now), deadline)
            } else {
                (false, false, None)
            }
        };
        if !connected {
            tasks.disconnected();
        }
        if retry {
            let _ = resume(
                &settings,
                &mut client,
                &shared,
                &prefix,
                &mut pending_save,
                true,
            );
            next_change = Instant::now() + CHANGE_POLL_INTERVAL;
            continue;
        }
        deferred = deferred.or_else(|| rx.try_recv().ok());
        let prefer_interactive = consecutive_interactive < 4
            && matches!(&deferred, Some(Work::Edit(..) | Work::Barrier(..)));
        // Let edits and their receipts through before starting another poll.
        // The streak limit keeps file changes and task results moving.
        if connected && !prefer_interactive {
            let mut schedule = TransferTurn {
                shared: &shared,
                rx: &rx,
                deferred: &mut deferred,
                sent: Vec::new(),
            };
            if Instant::now() >= next_change {
                poll_changes(&mut client, &shared, &mut change_cursor, &mut schedule);
                next_change = Instant::now() + CHANGE_POLL_INTERVAL;
                consecutive_interactive = 0;
                continue;
            }
            if tasks.next.is_some_and(|next| Instant::now() >= next) {
                let result = tasks.poll(&mut client, &mut schedule);
                consecutive_interactive = 0;
                if client.is_failed() {
                    shared.lock().unwrap().record_connection_loss(result.err());
                    notify(&shared);
                    continue;
                }
                // Give queued edits and controls a turn between job polls.
            }
        }
        // A disconnected workspace without a scheduled retry can sleep
        // until the next user action arrives.
        let next_work = if let Some(work) = deferred.take() {
            Ok(work)
        } else {
            match deadline {
                Some(deadline) => {
                    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                }
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            }
        };
        let work = match next_work {
            Ok(w) => w,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        };
        consecutive_interactive = if matches!(&work, Work::Edit(..) | Work::Barrier(..)) {
            (consecutive_interactive + 1).min(4)
        } else {
            0
        };
        let mut schedule = TransferTurn {
            shared: &shared,
            rx: &rx,
            deferred: &mut deferred,
            sent: Vec::new(),
        };
        match work {
            Work::Task(task) => {
                let epoch = connected.then(|| shared.lock().unwrap().epoch);
                let result = tasks.start(task, &mut client, epoch, &mut schedule);
                if client.is_failed() {
                    shared.lock().unwrap().record_connection_loss(result.err());
                }
            }
            Work::Save(save, reply) => {
                if pending_save.is_some() {
                    let _ = reply.send(Err(SaveFailure::Definitive(
                        "An earlier save is awaiting reconciliation.".into(),
                    )));
                } else if !connected || save.epoch != shared.lock().unwrap().epoch {
                    shared.lock().unwrap().save_pending = false;
                    let _ = reply.send(Err(SaveFailure::Definitive(
                        "The SSH session changed before Save started.".into(),
                    )));
                } else {
                    submit_save(
                        save,
                        reply,
                        &mut pending_save,
                        &mut client,
                        &shared,
                        &prefix,
                    );
                }
            }
            Work::Call {
                request,
                epoch,
                execution,
                deadline,
                reply,
            } => {
                control_call(
                    &mut client,
                    &shared,
                    request,
                    (epoch, execution),
                    deadline,
                    reply,
                    &mut schedule,
                );
            }
            Work::Release { epoch, request } => {
                if connected && epoch == shared.lock().unwrap().epoch {
                    release(&mut client, &shared, request);
                }
            }
            Work::Edit(request, path) => {
                apply_edit(&mut client, &shared, request, &path);
            }
            Work::Barrier(through, reply) => {
                let result = barrier_result(&shared.lock().unwrap(), &through);
                let _ = reply.send(result);
            }
            Work::Disconnect(reply) => {
                client.disconnect();
                let mut state = shared.lock().unwrap();
                state.connected = false;
                state.set_execution_trust(false);
                state.watch = None;
                state.retry.enabled = false;
                state.retry.next = None;
                state.error = Some(
                    "Disconnected. Pending edits remain in this window; reconnect to resume."
                        .into(),
                );
                state.diagnostics.record(Diagnostic::Disconnected);
                drop(state);
                finish_waiting_if_offline(&mut pending_save, &shared);
                let _ = reply.send(Ok(Response::Pong {}));
            }
            Work::Reconnect(reply) => {
                tasks.disconnected();
                shared.lock().unwrap().retry = Retry::default();
                let result = resume(
                    &settings,
                    &mut client,
                    &shared,
                    &prefix,
                    &mut pending_save,
                    false,
                );
                next_change = Instant::now() + CHANGE_POLL_INTERVAL;
                let _ = reply.send(result);
            }
        }
        notify(&shared);
    }
}

fn release(client: &mut Client, shared: &Mutex<State>, request: Request) {
    let result = rpc(client, request);
    if client.is_failed() {
        shared.lock().unwrap().record_connection_loss(result.err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_confirms_an_edit_before_its_barrier_and_stops_at_disconnect() {
        let connection = super::super::tests::disconnected();
        let edit = Request::Apply {
            session: "fixture".into(),
            epoch: 0,
            document: 1,
            sequence: 1,
            base_revision: 0,
            action: Action::Undo {},
        };
        {
            let mut state = connection.state.lock().unwrap();
            state.connected = true;
            state.pending_bytes = edit_cost(&edit);
            state.pending.push_back(PendingEdit {
                request: edit.clone(),
                path: "file".into(),
                queued_at: Instant::now(),
            });
        }
        let (tx, rx) = mpsc::sync_channel(4);
        let (poll_reply, poll) = mpsc::sync_channel(1);
        let (barrier_reply, barrier) = mpsc::sync_channel(1);
        let (disconnect, _) = mpsc::sync_channel(1);
        assert!(tx
            .send(Work::Call {
                request: Request::ProcessPoll { id: 2 },
                epoch: 0,
                execution: None,
                deadline: Instant::now() + Duration::from_secs(10),
                reply: poll_reply,
            })
            .is_ok());
        assert!(tx.send(Work::Edit(edit, "file".into())).is_ok());
        assert!(tx.send(Work::Barrier(vec![(1, 1)], barrier_reply)).is_ok());
        assert!(tx.send(Work::Disconnect(disconnect)).is_ok());
        let mut deferred = None;
        let mut schedule = TransferTurn {
            shared: &connection.state,
            rx: &rx,
            deferred: &mut deferred,
            sent: Vec::new(),
        };
        assert!(matches!(
            schedule.take_controls().as_slice(),
            [
                Request::ProcessPoll { id: 2 },
                Request::Apply { sequence: 1, .. }
            ]
        ));
        assert!(barrier.try_recv().is_err());
        schedule.complete_controls(vec![
            Err(Error::Missing),
            Ok(Response::Durable {
                info: DocumentInfo {
                    document: 1,
                    revision: 1,
                    bytes: 42,
                    path: b"file".to_vec(),
                    saved_revision: 0,
                    encoding: "UTF-8".into(),
                    bom: false,
                    dirty: true,
                },
                sequence: 1,
            }),
        ]);
        assert!(poll.try_recv().unwrap().is_err());
        assert!(barrier.try_recv().unwrap().is_ok());
        assert!(schedule.take_controls().is_empty());
        assert!(matches!(deferred, Some(Work::Disconnect(_))));
    }

    #[test]
    fn reconnect_resolves_the_original_save_without_sending_it_again() {
        let attempt = SaveAttempt {
            epoch: 1,
            session: "fixture".into(),
            document: 4,
            sequence: 2,
            operation: SaveId("a".repeat(64)),
            from: PathBuf::from("hedit-ssh://fixture/old"),
            path: b"expected".to_vec(),
            target: Some(b"expected".to_vec()),
            expected_source: None,
        };
        let mut info = DocumentInfo {
            document: 4,
            revision: 2,
            bytes: 42,
            path: b"expected".to_vec(),
            saved_revision: 2,
            encoding: "UTF-8".into(),
            bom: false,
            dirty: false,
        };
        let query = attempt.status_request(3);
        assert!(resolve_save(&attempt, query.clone(), |_| Err("lost connection".into())).is_err());
        let saved = resolve_save(&attempt, query.clone(), |request| {
            let Request::SaveStatus {
                session,
                epoch,
                document,
                sequence,
                operation,
                path,
            } = request
            else {
                panic!("expected operation status lookup");
            };
            assert_eq!(
                (session, epoch, document, sequence),
                ("fixture".into(), 3, 4, 2)
            );
            assert_eq!(operation, attempt.operation.0);
            assert_eq!(path, attempt.path);
            Ok(Response::SaveStatus {
                outcome: SaveOutcome::Committed { info: info.clone() },
            })
        })
        .unwrap()
        .unwrap();
        assert_eq!(saved, info);
        info.path = b"different".to_vec();
        assert!(resolve_save(&attempt, query, |_| {
            Ok(Response::SaveStatus {
                outcome: SaveOutcome::Committed { info },
            })
        })
        .unwrap()
        .is_err());
        assert!(resolve_save(&attempt, attempt.status_request(4), |_| {
            Ok(Response::SaveStatus {
                outcome: SaveOutcome::Absent {},
            })
        })
        .unwrap()
        .is_err());
    }
}
