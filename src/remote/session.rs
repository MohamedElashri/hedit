//! Owns the primary SSH connection and orders document operations across reconnects.
use super::*;

pub(super) fn run(
    settings: Config,
    mut client: Client,
    shared: Arc<Mutex<State>>,
    rx: mpsc::Receiver<Work>,
) {
    let mut change_cursor = 0usize;
    let mut next_change = Instant::now() + CHANGE_POLL_INTERVAL;
    loop {
        let (connected, retry, deadline) = {
            let mut state = shared.lock().unwrap();
            let now = Instant::now();
            if state.connected {
                (true, false, Some(next_change))
            } else if !state.reconnecting && client.is_failed() {
                let deadline = state.retry.schedule(now);
                (false, state.retry.due(now), deadline)
            } else {
                (false, false, None)
            }
        };
        if retry {
            let _ = reconnect(&settings, &mut client, &shared, true);
            next_change = Instant::now() + CHANGE_POLL_INTERVAL;
            continue;
        }
        // Servicing queued work must not postpone file changes forever.
        if connected && Instant::now() >= next_change {
            poll_changes(&mut client, &shared, &mut change_cursor);
            next_change = Instant::now() + CHANGE_POLL_INTERVAL;
            continue;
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
            Work::Call {
                request,
                epoch,
                deadline,
                reply,
            } => {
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
                let _ = reply.send(result);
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
                state.retry.enabled = false;
                state.retry.next = None;
                state.error = Some(
                    "Disconnected. Pending edits remain in this window; reconnect to resume."
                        .into(),
                );
                state.diagnostics.record(Diagnostic::Disconnected);
                let _ = reply.send(Ok(Response::Pong {}));
            }
            Work::Reconnect(reply) => {
                shared.lock().unwrap().retry = Retry::default();
                let result = reconnect(&settings, &mut client, &shared, false);
                next_change = Instant::now() + CHANGE_POLL_INTERVAL;
                let _ = reply.send(result);
            }
        }
        notify(&shared);
    }
}
