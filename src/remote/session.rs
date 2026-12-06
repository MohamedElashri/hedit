//! Owns the primary SSH connection and orders document operations across reconnects.
use super::*;
use hedit_remote::protocol::{Error, SaveOutcome};

type SaveReply = mpsc::SyncSender<Result<PathBuf, String>>;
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
    pub(super) reply: mpsc::SyncSender<Result<Value, String>>,
}

struct RunningTask {
    id: u64,
    stop: Arc<AtomicBool>,
    reply: mpsc::SyncSender<Result<Value, String>>,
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
        match rpc(
            client,
            Request::TaskStart {
                session,
                epoch,
                call,
            },
        ) {
            Ok(Response::Started { id }) => {
                self.running.push_back(RunningTask { id, stop, reply });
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

    fn poll(&mut self, client: &mut Client) -> Result<(), String> {
        let Some(task) = self.running.pop_front() else {
            self.next = None;
            return Ok(());
        };
        let result = if task.stop.load(Ordering::Acquire) {
            rpc(client, Request::TaskCancel { id: task.id }).map(|_| ())
        } else {
            match rpc(client, Request::TaskPoll { id: task.id }) {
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
            operation: self.operation.clone(),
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
                sequence: waiting.attempt.sequence,
                from: waiting.attempt.from,
                target: target.clone(),
            });
        }
        target
    });
    if let Some(reply) = waiting.reply {
        let _ = reply.send(result);
    } else if let Err(error) = result {
        state.save_notice = Some(error);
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
        operation: attempt.operation.clone(),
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
            let _ = reply.send(Err(
                "Save remains unconfirmed. Reconnect to check its outcome.".into(),
            ));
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

pub(super) fn run(
    settings: Config,
    mut client: Client,
    shared: Arc<Mutex<State>>,
    prefix: String,
    rx: mpsc::Receiver<Work>,
) {
    let mut pending_save = None;
    let mut tasks = Tasks::default();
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
        // Servicing queued work must not postpone file changes forever.
        if connected && Instant::now() >= next_change {
            poll_changes(&mut client, &shared, &mut change_cursor);
            next_change = Instant::now() + CHANGE_POLL_INTERVAL;
            continue;
        }
        if connected && tasks.next.is_some_and(|next| Instant::now() >= next) {
            let result = tasks.poll(&mut client);
            if client.is_failed() {
                shared.lock().unwrap().record_connection_loss(result.err());
                notify(&shared);
                continue;
            }
            // Give queued edits and control requests a turn between job polls.
        }
        // A disconnected workspace without a scheduled retry can sleep
        // until the next user action arrives.
        let next_work = match deadline {
            Some(deadline) => rx.recv_timeout(deadline.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        let work = match next_work {
            Ok(w) => w,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        };
        match work {
            Work::Task(task) => {
                let epoch = connected.then(|| shared.lock().unwrap().epoch);
                let result = tasks.start(task, &mut client, epoch);
                if client.is_failed() {
                    shared.lock().unwrap().record_connection_loss(result.err());
                }
            }
            Work::Save(save, reply) => {
                if pending_save.is_some() {
                    let _ = reply.send(Err("An earlier save is awaiting reconciliation.".into()));
                } else if !connected || save.epoch != shared.lock().unwrap().epoch {
                    shared.lock().unwrap().save_pending = false;
                    let _ = reply.send(Err("The SSH session changed before Save started.".into()));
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
                deadline,
                reply,
            } => {
                let starts_process = matches!(&request, Request::ProcessStart { .. });
                let result = if !connected || epoch != shared.lock().unwrap().epoch {
                    Err("The SSH session changed before sending this request.".into())
                } else if Instant::now() >= deadline {
                    Err("The SSH request expired before it was sent.".into())
                } else {
                    let trust = match &request {
                        Request::Trust { allow, .. } => Some(*allow),
                        _ => None,
                    };
                    let result = rpc(&mut client, request);
                    if client.is_failed() {
                        shared
                            .lock()
                            .unwrap()
                            .record_connection_loss(result.as_ref().err().cloned());
                    } else if let (Some(allow), Ok(Response::Pong {})) = (trust, &result) {
                        // Publish trust on the serialized transport worker
                        // before the caller can observe the acknowledgement.
                        shared.lock().unwrap().trusted = allow;
                    }
                    result
                };
                if let Err(mpsc::SendError(Ok(Response::Started { id }))) = reply.send(result) {
                    if starts_process {
                        release(&mut client, &shared, Request::ProcessStop { id });
                    }
                }
            }
            Work::Release { epoch, request } => {
                if connected && epoch == shared.lock().unwrap().epoch {
                    release(&mut client, &shared, request);
                }
            }
            Work::Edit(request, path) => {
                {
                    let state = shared.lock().unwrap();
                    // Reconnect may already have replayed this queued edit.
                    if !state.connected || !queued_edit_pending(&state, &request) {
                        continue;
                    }
                }
                let result = rpc(&mut client, request.clone())
                    .and_then(|response| durable_info(&request, response));
                let mut s = shared.lock().unwrap();
                match result {
                    Ok(info) => s.acknowledge_edit(&path, info),
                    other => {
                        s.record_connection_loss(Some(
                            other
                                .err()
                                .unwrap_or_else(|| "Invalid durability receipt.".into()),
                        ));
                    }
                }
            }
            Work::Barrier(through, reply) => {
                let result = barrier_result(&shared.lock().unwrap(), &through);
                let _ = reply.send(result);
            }
            Work::Disconnect(reply) => {
                client.disconnect();
                let mut state = shared.lock().unwrap();
                state.connected = false;
                state.trusted = false;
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
    fn reconnect_resolves_the_original_save_without_sending_it_again() {
        let attempt = SaveAttempt {
            epoch: 1,
            session: "fixture".into(),
            document: 4,
            sequence: 2,
            operation: "a".repeat(64),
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
            assert_eq!(operation, attempt.operation);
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
