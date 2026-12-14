//! Background owner for one private viewer run and one document generation.
mod source;
use crate::tool::ViewerRun;
use hedit_plugin::tool::ViewerStream;
pub use hedit_protocol::viewer as wire;
pub use source::Source;
use std::{
    cell::Cell,
    collections::VecDeque,
    io::{self, Read},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver},
        Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};
use wire::{Header, Id, PageRange, PageSize, RenderTile, Reply, Request};

const QUEUE: usize = 8;
const CPU_PIXEL_BYTES: usize = 16 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const POLICY_POLL: Duration = Duration::from_millis(250);
static PIXEL_BYTES: AtomicUsize = AtomicUsize::new(0);
static SUPERVISORS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Busy,
    Unavailable,
    Preparation,
    Unsupported,
    TimedOut,
    Cancelled,
    Revoked,
    InvalidRequest,
    InvalidReply,
    ResourceLimit,
    Crashed,
    Worker(wire::WorkerError),
}

impl Error {
    fn transport(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::TimedOut => Self::TimedOut,
            io::ErrorKind::Interrupted => Self::Cancelled,
            io::ErrorKind::Unsupported => Self::Unsupported,
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => Self::InvalidReply,
            io::ErrorKind::OutOfMemory => Self::ResourceLimit,
            _ => Self::Crashed,
        }
    }

    fn launch(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::WouldBlock => Self::Busy,
            io::ErrorKind::TimedOut => Self::TimedOut,
            io::ErrorKind::Interrupted => Self::Cancelled,
            io::ErrorKind::OutOfMemory => Self::ResourceLimit,
            _ => Self::Unavailable,
        }
    }
}

struct Reservation(usize);

impl Reservation {
    fn new(bytes: usize) -> Result<Self, Error> {
        PIXEL_BYTES
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                current
                    .checked_add(bytes)
                    .filter(|total| *total <= CPU_PIXEL_BYTES)
            })
            .map_err(|_| Error::ResourceLimit)?;
        Ok(Self(bytes))
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        PIXEL_BYTES.fetch_sub(self.0, Ordering::AcqRel);
    }
}

pub struct Tile {
    pixels: Vec<u8>,
    _memory: Reservation,
}

impl Tile {
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }
}

pub enum Demand {
    PageInfo(PageRange),
    RenderTile(RenderTile),
}

pub enum Event {
    Opened {
        pages: u32,
    },
    PageInfo {
        range: PageRange,
        rows: Vec<PageSize>,
    },
    Tile {
        request: RenderTile,
        tile: Tile,
    },
    Rejected(wire::WorkerError),
}

struct Work {
    viewport: u64,
    demand: Demand,
}

#[derive(Default)]
struct Control {
    cancel: AtomicBool,
    close: AtomicBool,
    viewport: AtomicU64,
    queue: Mutex<VecDeque<Work>>,
    results: Mutex<VecDeque<(Option<u64>, Event)>>,
    ready: Condvar,
}

impl Control {
    fn next(&self) -> Result<Option<Work>, Error> {
        let queue = self.queue.lock().map_err(|_| Error::Crashed)?;
        let (mut queue, _) = self
            .ready
            .wait_timeout_while(queue, POLL, |queue| {
                queue.is_empty()
                    && !self.cancel.load(Ordering::Acquire)
                    && !self.close.load(Ordering::Acquire)
            })
            .map_err(|_| Error::Crashed)?;
        Ok(queue.pop_front())
    }

    fn invalidate(&self) {
        let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
        let mut results = self
            .results
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.viewport.fetch_add(1, Ordering::AcqRel);
        queue.clear();
        let stopping = self.cancel.load(Ordering::Acquire) || self.close.load(Ordering::Acquire);
        results.retain(|(viewport, _)| viewport.is_none() && !stopping);
    }

    fn publish(&self, viewport: Option<u64>, event: Event) -> Result<bool, Error> {
        let mut results = self.results.lock().map_err(|_| Error::Crashed)?;
        if self.close.load(Ordering::Acquire)
            || self.cancel.load(Ordering::Acquire)
            || viewport.is_some_and(|id| id != self.viewport.load(Ordering::Acquire))
        {
            return Ok(false);
        }
        if results.len() == QUEUE {
            return Err(Error::Busy);
        }
        results.push_back((viewport, event));
        Ok(true)
    }
}

pub struct Viewer {
    finished: Receiver<Result<(), Error>>,
    terminal: Cell<Option<Result<(), Error>>>,
    control: Arc<Control>,
}

impl Viewer {
    /// Start off-thread. The host supplies a private run prepared from a
    /// sealed viewer grant and an approved snapshot, together with a policy
    /// guard held through the confined launch. Policy is checked before
    /// starting the image, before Open, at publication, and during idle.
    /// The caller also fences delivered results against its current policy
    /// and document when applying them to its view.
    pub fn start<Permit>(
        document: u64,
        generation: u64,
        prepare: impl FnOnce(&AtomicBool) -> Result<(ViewerRun, Permit), Error> + Send + 'static,
        authorized: impl Fn() -> bool + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, Error> {
        if document == 0 || generation == 0 {
            return Err(Error::InvalidRequest);
        }
        let admission = SUPERVISORS.try_acquire().map_err(|_| Error::Busy)?;
        let (done, finished) = mpsc::sync_channel(1);
        let control = Arc::new(Control::default());
        let background = control.clone();
        std::thread::Builder::new()
            .name("hedit-viewer".into())
            .spawn(move || {
                let wake = || {
                    let _ = catch_unwind(AssertUnwindSafe(&wake));
                };
                let check = || check_policy(&background, &authorized);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    check()?;
                    let (run, permit) = prepare(&background.cancel)?;
                    check()?;
                    let startup = Instant::now() + Duration::from_secs(2);
                    let stream = run
                        .launch(&background.cancel, startup)
                        .map_err(Error::launch)?;
                    drop(permit);
                    // Keep the run lease until the stream reaps its child.
                    let mut session = Session {
                        stream,
                        document,
                        generation,
                        request: 0,
                    };
                    run_session(
                        &mut session,
                        &background,
                        startup,
                        |viewport, event| {
                            check()?;
                            if background.publish(viewport, event)? {
                                wake();
                            }
                            Ok(())
                        },
                        &check,
                    )
                }))
                .unwrap_or(Err(Error::Crashed));
                if result.is_err() {
                    background.cancel.store(true, Ordering::Release);
                    background.invalidate();
                }
                drop(admission);
                let _ = done.try_send(result);
                wake();
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            finished,
            terminal: Cell::new(None),
            control,
        })
    }

    pub fn request(&self, demand: Demand) -> Result<(), Error> {
        let mut queue = self.control.queue.lock().map_err(|_| Error::Crashed)?;
        if self.control.cancel.load(Ordering::Acquire) || self.control.close.load(Ordering::Acquire)
        {
            return Err(Error::Cancelled);
        }
        if queue.len() == QUEUE {
            return Err(Error::Busy);
        }
        let viewport = self.control.viewport.load(Ordering::Acquire);
        queue.push_back(Work { viewport, demand });
        self.control.ready.notify_one();
        Ok(())
    }

    pub fn invalidate_viewport(&self) {
        self.control.invalidate();
    }

    /// The frontend takes ownership of a ready event without pipe or disk I/O.
    pub fn take(&self) -> Option<Event> {
        let mut results = self.control.results.lock().ok()?;
        if self.control.cancel.load(Ordering::Acquire) || self.control.close.load(Ordering::Acquire)
        {
            return None;
        }
        results.pop_front().map(|(_, event)| event)
    }

    /// Terminal status is published after the process, native slot and disk
    /// lease have been released. Retrieve it independently of the result queue.
    pub fn finished(&self) -> Option<Result<(), Error>> {
        if let Some(result) = self.terminal.get() {
            return Some(result);
        }
        let result = match self.finished.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Crashed),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        self.terminal.set(Some(result));
        Some(result)
    }

    pub fn close(&self) {
        self.control.close.store(true, Ordering::Release);
        self.invalidate_viewport();
        self.control.ready.notify_one();
    }

    pub fn cancel(&self) {
        self.control.cancel.store(true, Ordering::Release);
        self.control.invalidate();
        self.control.ready.notify_one();
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn check_policy(control: &Control, authorized: &impl Fn() -> bool) -> Result<(), Error> {
    if control.cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    if !authorized() {
        return Err(Error::Revoked);
    }
    Ok(())
}

fn run_session(
    session: &mut Session,
    control: &Control,
    startup: Instant,
    publish: impl Fn(Option<u64>, Event) -> Result<(), Error>,
    policy: &impl Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let cancel = &control.cancel;
    match session.exchange(
        Request::Hello,
        cancel,
        startup.saturating_duration_since(Instant::now()),
        policy,
    )? {
        Response::Control(Reply::HelloAck) => {}
        Response::Control(Reply::Error(error)) => return Err(Error::Worker(error.code)),
        _ => return Err(Error::InvalidReply),
    }
    if control.close.load(Ordering::Acquire) {
        return session.close(cancel, policy);
    }
    policy()?;
    let pages = match session.exchange(Request::Open, cancel, REQUEST_TIMEOUT, policy)? {
        Response::Control(Reply::Opened(pages)) => pages,
        Response::Control(Reply::Error(error)) => return Err(Error::Worker(error.code)),
        _ => return Err(Error::InvalidReply),
    };
    publish(None, Event::Opened { pages })?;
    let mut sizes: Vec<Option<PageSize>> = vec![None; pages as usize];
    let mut idle = Instant::now();
    let mut policy_checked = idle;
    loop {
        if control.close.load(Ordering::Acquire) {
            return session.close(cancel, policy);
        }
        if idle.elapsed() >= IDLE_TIMEOUT {
            control.close.store(true, Ordering::Release);
            control.invalidate();
            return session.close(cancel, policy);
        }
        let work = control.next()?;
        if work.is_some()
            || control.cancel.load(Ordering::Acquire)
            || policy_checked.elapsed() >= POLICY_POLL
        {
            policy()?;
            policy_checked = Instant::now();
        }
        session.check_quiet(cancel)?;
        let Some(work) = work else { continue };
        if control.close.load(Ordering::Acquire)
            || work.viewport != control.viewport.load(Ordering::Acquire)
        {
            continue;
        }
        let result = match work.demand {
            Demand::PageInfo(range) => {
                range.validate(pages).map_err(|_| Error::InvalidRequest)?;
                match session.exchange(
                    Request::PageInfo(range.clone()),
                    cancel,
                    REQUEST_TIMEOUT,
                    policy,
                )? {
                    Response::Control(Reply::PageInfo(rows)) => {
                        for row in &rows {
                            sizes[row.page as usize] = Some(*row);
                        }
                        Event::PageInfo { range, rows }
                    }
                    Response::Control(Reply::Error(error)) => Event::Rejected(error.code),
                    _ => return Err(Error::InvalidReply),
                }
            }
            Demand::RenderTile(request) => {
                let dimensions = sizes
                    .get(request.page as usize)
                    .copied()
                    .flatten()
                    .ok_or(Error::InvalidRequest)?
                    .device_size(request.scale, request.rotation)
                    .map_err(|_| Error::InvalidRequest)?;
                if dimensions != [request.full_width, request.full_height]
                    || request.pixel_len().is_err()
                {
                    return Err(Error::InvalidRequest);
                }
                match session.exchange(
                    Request::RenderTile(request.clone()),
                    cancel,
                    REQUEST_TIMEOUT,
                    policy,
                )? {
                    Response::Tile(tile) => Event::Tile { request, tile },
                    Response::Control(Reply::Error(error)) => Event::Rejected(error.code),
                    _ => return Err(Error::InvalidReply),
                }
            }
        };
        publish(Some(work.viewport), result)?;
        idle = Instant::now();
    }
}

struct Session {
    stream: ViewerStream,
    document: u64,
    generation: u64,
    request: u64,
}

enum Response {
    Control(Reply),
    Tile(Tile),
}

impl Session {
    fn exchange(
        &mut self,
        request: Request,
        cancel: &AtomicBool,
        timeout: Duration,
        policy: &impl Fn() -> Result<(), Error>,
    ) -> Result<Response, Error> {
        let id = self.id(&request)?;
        let bytes = request.encode(id).map_err(|_| Error::InvalidRequest)?;
        let mut pipe = WireRead::new(
            &mut self.stream,
            &bytes,
            cancel,
            Instant::now() + timeout,
            policy,
        );
        let reply = answer(id, &request, &mut pipe).map_err(|error| pipe.error(error))?;
        pipe.finish()?;
        Ok(reply)
    }

    fn id(&mut self, request: &Request) -> Result<Id, Error> {
        self.request = self.request.checked_add(1).ok_or(Error::InvalidRequest)?;
        let (document, generation) = if *request == Request::Hello {
            (0, 0)
        } else {
            (self.document, self.generation)
        };
        Ok(Id {
            request: self.request,
            document,
            generation,
        })
    }

    fn check_quiet(&mut self, cancel: &AtomicBool) -> Result<(), Error> {
        let mut output = [0; 4096];
        let progress = self
            .stream
            .poll(&[], &mut output, cancel, Instant::now() + POLL)
            .map_err(Error::transport)?;
        if progress.read != 0 {
            return Err(Error::InvalidReply);
        }
        if progress.eof {
            return Err(Error::Crashed);
        }
        Ok(())
    }

    fn close(
        &mut self,
        cancel: &AtomicBool,
        policy: &impl Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let id = self.id(&Request::Close)?;
        let bytes = Request::Close
            .encode(id)
            .map_err(|_| Error::InvalidRequest)?;
        let mut pipe = WireRead::new(
            &mut self.stream,
            &bytes,
            cancel,
            Instant::now() + CLOSE_TIMEOUT,
            policy,
        );
        match answer(id, &Request::Close, &mut pipe).map_err(|error| pipe.error(error))? {
            Response::Control(Reply::Closed) => {}
            _ => return Err(Error::InvalidReply),
        }
        pipe.finish()?;
        match pipe.read(&mut [0]).map_err(|error| pipe.error(error))? {
            0 => Ok(()),
            _ => Err(Error::InvalidReply),
        }
    }
}

fn answer(id: Id, request: &Request, pipe: &mut impl Read) -> io::Result<Response> {
    let header = Header::read(pipe)?;
    header.require_reply(id, request)?;
    if let (wire::Kind::Tile, Request::RenderTile(tile)) = (header.kind, request) {
        let mut descriptor = [0; wire::TILE_DESCRIPTOR_SIZE];
        pipe.read_exact(&mut descriptor)?;
        let bytes = tile.require_descriptor(header, &descriptor)?;
        let memory = Reservation::new(bytes).map_err(|_| io::ErrorKind::OutOfMemory)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(bytes)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        pixels.resize(bytes, 0);
        pipe.read_exact(&mut pixels)?;
        if !wire::opaque(&pixels) {
            return Err(wire::invalid());
        }
        return Ok(Response::Tile(Tile {
            pixels,
            _memory: memory,
        }));
    }
    Reply::read(header, request, pipe).map(Response::Control)
}

struct WireRead<'a, P> {
    stream: &'a mut ViewerStream,
    request: &'a [u8],
    sent: usize,
    scratch: [u8; 4096],
    buffered: std::ops::Range<usize>,
    cancel: &'a AtomicBool,
    deadline: Instant,
    policy: &'a P,
    next_policy: Instant,
    policy_error: Option<Error>,
}

impl<'a, P: Fn() -> Result<(), Error>> WireRead<'a, P> {
    fn new(
        stream: &'a mut ViewerStream,
        request: &'a [u8],
        cancel: &'a AtomicBool,
        deadline: Instant,
        policy: &'a P,
    ) -> Self {
        Self {
            stream,
            request,
            sent: 0,
            scratch: [0; 4096],
            buffered: 0..0,
            cancel,
            deadline,
            policy,
            next_policy: Instant::now() + POLICY_POLL,
            policy_error: None,
        }
    }

    fn error(&self, error: io::Error) -> Error {
        self.policy_error.unwrap_or_else(|| Error::transport(error))
    }

    fn finish(&self) -> Result<(), Error> {
        if self.sent != self.request.len() || !self.buffered.is_empty() {
            return Err(Error::InvalidReply);
        }
        Ok(())
    }
}

impl<P: Fn() -> Result<(), Error>> Read for WireRead<'_, P> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        while self.buffered.is_empty() {
            if Instant::now() >= self.next_policy {
                if let Err(error) = (self.policy)() {
                    self.policy_error = Some(error);
                    // read_exact retries Interrupted, so return a fatal I/O error.
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                self.next_policy = Instant::now() + POLICY_POLL;
            }
            let progress = self
                .stream
                .poll(
                    &self.request[self.sent..],
                    &mut self.scratch,
                    self.cancel,
                    self.deadline,
                )
                .map_err(|error| {
                    if error.kind() == io::ErrorKind::Interrupted {
                        self.policy_error = Some(Error::Cancelled);
                        io::ErrorKind::PermissionDenied.into()
                    } else {
                        error
                    }
                })?;
            self.sent += progress.written;
            if progress.eof {
                return Ok(0);
            }
            if progress.read != 0 && self.sent != self.request.len() {
                return Err(wire::invalid());
            }
            self.buffered = 0..progress.read;
            if progress.idle() {
                self.stream.wait(self.sent != self.request.len())?;
            }
        }
        let count = output.len().min(self.buffered.len());
        let end = self.buffered.start + count;
        output[..count].copy_from_slice(&self.scratch[self.buffered.start..end]);
        self.buffered.start = end;
        Ok(count)
    }
}
