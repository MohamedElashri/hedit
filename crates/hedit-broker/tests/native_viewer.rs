//! Test the actual native viewer role with a deterministic synthetic worker.
use hedit_broker::{
    state::State,
    tool::{Binding, Source, ViewerRun},
    viewer::{Demand, Error, Event, Viewer},
    Handle,
};
use hedit_plugin::tool::{self, Launch, Stream};
use hedit_protocol::viewer as wire;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(ok) = tool::run_if_requested(&args) {
        std::process::exit(i32::from(!ok));
    }
    if args == [tool::VIEWER_ENTRY] {
        return worker();
    }
    if args == ["--fixture-passive"] {
        let _ = io::stdin().read(&mut [0])?;
        return Ok(());
    }
    if args == ["--fixture-filter"] {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes)?;
        return io::stdout().write_all(&bytes);
    }
    if !cfg!(any(
        target_os = "linux",
        target_os = "macos",
        all(windows, target_arch = "x86_64")
    )) {
        println!("Native viewer adapter not tested on this platform.");
        return Ok(());
    }

    let fixture = Fixture::new();
    if let Some(worker) = std::env::var_os("HEDIT_PDF_TEST_WORKER") {
        return real_pdf(fixture, PathBuf::from(worker));
    }
    let viewer = fixture.start("good", Arc::new(AtomicBool::new(true)));
    opened(&viewer);
    let services = [
        Stream::open(
            &fixture.launch("--fixture-passive"),
            &AtomicBool::new(false),
            deadline(),
        )
        .unwrap(),
        Stream::open(
            &fixture.launch("--fixture-passive"),
            &AtomicBool::new(false),
            deadline(),
        )
        .unwrap(),
    ];
    let filter = tool::run(
        &fixture.launch("--fixture-filter"),
        b"fixture foreground",
        &AtomicBool::new(false),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(filter.stdout, b"fixture foreground");
    assert_eq!(
        Stream::open(
            &fixture.launch("--fixture-passive"),
            &AtomicBool::new(false),
            deadline()
        )
        .err()
        .unwrap()
        .kind(),
        io::ErrorKind::WouldBlock
    );
    drop(services);

    // Keep an unused persistent slot so this specifically checks the viewer's
    // own singleton admission across multiple controller instances.
    let other = fixture.start("good", Arc::new(AtomicBool::new(true)));
    assert_eq!(finished(&other), Err(Error::Busy));
    page_info(&viewer);
    for _ in 0..4 {
        viewer.request(Demand::RenderTile(render())).unwrap();
        let Event::Tile { tile, .. } = event(&viewer) else {
            panic!("missing tile")
        };
        assert_eq!(tile.rgba().len(), wire::MAX_PIXELS);
        assert!(tile.rgba().iter().all(|&byte| byte == 255));
    }
    viewer.close();
    assert_eq!(finished(&viewer), Ok(()));

    // The viewer's binary projection has its own cap. The existing native
    // tool and service tree limit is 64 MiB, including on Windows.
    let large = fixture.start("large-snapshot", Arc::new(AtomicBool::new(true)));
    opened(&large);
    large.close();
    assert_eq!(finished(&large), Ok(()));

    for (mode, expected) in [
        ("foreign-id", Error::InvalidReply),
        ("large-frame", Error::InvalidReply),
        ("bad-alpha", Error::InvalidReply),
        ("partial-frame", Error::InvalidReply),
        ("unsolicited-frame", Error::InvalidReply),
        ("stderr-flood", Error::ResourceLimit),
        ("no-reply", Error::InvalidReply),
        ("crash", Error::Crashed),
    ] {
        let viewer = fixture.start(mode, Arc::new(AtomicBool::new(true)));
        opened(&viewer);
        page_info(&viewer);
        viewer.request(Demand::RenderTile(render())).unwrap();
        assert_eq!(finished(&viewer), Err(expected), "{mode}");
        assert!(viewer.take().is_none());
    }

    let viewer = fixture.start("good", Arc::new(AtomicBool::new(true)));
    opened(&viewer);
    page_info(&viewer);
    let retained: Vec<_> = (0..4)
        .map(|_| {
            viewer.request(Demand::RenderTile(render())).unwrap();
            event(&viewer)
        })
        .collect();
    viewer.request(Demand::RenderTile(render())).unwrap();
    assert_eq!(finished(&viewer), Err(Error::ResourceLimit));
    drop(retained);

    let authority = Arc::new(AtomicBool::new(true));
    let viewer = fixture.start("stall", authority.clone());
    opened(&viewer);
    page_info(&viewer);
    viewer.request(Demand::RenderTile(render())).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    authority.store(false, Ordering::Release);
    assert_eq!(finished(&viewer), Err(Error::Revoked));
    assert!(viewer.take().is_none());

    let viewer = fixture.start("stall", Arc::new(AtomicBool::new(true)));
    opened(&viewer);
    page_info(&viewer);
    viewer.request(Demand::RenderTile(render())).unwrap();
    assert_eq!(finished(&viewer), Err(Error::TimedOut));

    let viewer = fixture.start("good", Arc::new(AtomicBool::new(true)));
    opened(&viewer);
    page_info(&viewer);
    viewer.request(Demand::RenderTile(render())).unwrap();
    viewer.invalidate_viewport();
    let mut latest = render();
    latest.level_id = 2;
    viewer.request(Demand::RenderTile(latest)).unwrap();
    match event(&viewer) {
        Event::Tile { request, .. } => assert_eq!(request.level_id, 2),
        _ => panic!("missing active viewport tile"),
    }
    viewer.cancel();
    assert_eq!(finished(&viewer), Err(Error::Cancelled));
    assert!(viewer.take().is_none());
    fixture.assert_reaped();
    println!("Passed native viewer confinement, tile transfer and drain, shared admission, framing, capacity, timeout and generation fencing.");
    Ok(())
}

fn real_pdf(mut fixture: Fixture, worker: PathBuf) -> io::Result<()> {
    fixture.source = worker.canonicalize()?;
    let path = fixture.config.parent().unwrap().join("sample.pdf");
    fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/viewer/geometry.pdf"),
    )?;
    let started = Instant::now();
    let viewer = fixture.start_file(path.clone(), Arc::new(AtomicBool::new(true)));
    assert!(matches!(event(&viewer), Event::Opened { pages: 4 }));
    let open = started.elapsed();
    viewer
        .request(Demand::PageInfo(wire::PageRange { first: 0, count: 1 }))
        .unwrap();
    let Event::PageInfo { rows, .. } = event(&viewer) else {
        panic!("missing real PDF geometry");
    };
    let scale = wire::Scale {
        numerator: 1,
        denominator: 1,
    };
    let [full_width, full_height] = rows[0].device_size(scale, 0)?;
    let tile_request = wire::RenderTile {
        page: 0,
        level_id: 1,
        scale,
        rotation: 0,
        rect: wire::Rect {
            x: 0,
            y: 0,
            width: full_width,
            height: full_height,
        },
        full_width,
        full_height,
    };
    let first = Instant::now();
    viewer
        .request(Demand::RenderTile(tile_request.clone()))
        .unwrap();
    let Event::Tile { tile, .. } = event(&viewer) else {
        panic!("missing real PDF tile");
    };
    assert!(wire::opaque(tile.rgba()));
    assert!(tile.rgba().as_chunks::<4>().0.contains(&[255, 0, 0, 255]));
    let first = first.elapsed();
    if std::env::var_os("HEDIT_PDF_BENCHMARK").is_some() {
        let mut warm = Vec::new();
        for _ in 0..30 {
            let started = Instant::now();
            viewer
                .request(Demand::RenderTile(tile_request.clone()))
                .unwrap();
            assert!(matches!(event(&viewer), Event::Tile { .. }));
            warm.push(started.elapsed().as_micros());
        }
        warm.sort_unstable();
        println!(
            "{{\"open_us\":{},\"first_tile_us\":{},\"warm_tile_p50_us\":{},\"warm_tile_p95_us\":{},\"samples\":{},\"worker_bytes\":{}}}",
            open.as_micros(),
            first.as_micros(),
            warm[14],
            warm[28],
            warm.len(),
            fs::metadata(&fixture.source)?.len(),
        );
    }
    viewer.close();
    assert_eq!(finished(&viewer), Ok(()));
    fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/viewer/encrypted.pdf"),
    )?;
    let viewer = fixture.start_file(path.clone(), Arc::new(AtomicBool::new(true)));
    assert_eq!(
        finished(&viewer),
        Err(Error::Worker(wire::WorkerError::EncryptedUnsupported))
    );
    fs::write(&path, b"%PDF-1.7\ntruncated")?;
    let viewer = fixture.start_file(path, Arc::new(AtomicBool::new(true)));
    assert_eq!(
        finished(&viewer),
        Err(Error::Worker(wire::WorkerError::InvalidPdf))
    );
    if let Some(generated) = std::env::var_os("HEDIT_PDF_GENERATED_FIXTURES") {
        let generated = PathBuf::from(generated).canonicalize()?;
        for (file, pages) in [("long.pdf", 256), ("scan.pdf", 1)] {
            let viewer = fixture.start_file(generated.join(file), Arc::new(AtomicBool::new(true)));
            assert!(matches!(event(&viewer), Event::Opened { pages: count } if count == pages));
            viewer
                .request(Demand::PageInfo(wire::PageRange {
                    first: pages - 1,
                    count: 1,
                }))
                .unwrap();
            let Event::PageInfo { rows, .. } = event(&viewer) else {
                panic!("missing generated PDF metadata");
            };
            let page = rows[0];
            let scale = wire::Scale {
                numerator: 16,
                denominator: 1,
            };
            let [full_width, full_height] = page.device_size(scale, 0)?;
            viewer
                .request(Demand::RenderTile(wire::RenderTile {
                    page: page.page,
                    level_id: 16,
                    scale,
                    rotation: 0,
                    rect: wire::Rect {
                        x: 0,
                        y: 0,
                        width: 256,
                        height: 256,
                    },
                    full_width,
                    full_height,
                }))
                .unwrap();
            assert!(matches!(event(&viewer), Event::Tile { .. }));
            viewer.close();
            assert_eq!(finished(&viewer), Ok(()));
        }
    }
    fixture.assert_reaped();
    println!(
        "Passed real Hayro rendering, encrypted and truncated PDF handling under confinement."
    );
    Ok(())
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[track_caller]
fn wait<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = deadline();
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "viewer test timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn finished(viewer: &Viewer) -> Result<(), Error> {
    wait(|| viewer.finished())
}

#[track_caller]
fn event(viewer: &Viewer) -> Event {
    let caller = std::panic::Location::caller();
    wait(|| {
        if let Some(event) = viewer.take() {
            return Some(event);
        }
        if let Some(result) = viewer.finished() {
            panic!("{caller}: viewer stopped while awaiting event: {result:?}");
        }
        None
    })
}

#[track_caller]
fn opened(viewer: &Viewer) {
    assert!(matches!(event(viewer), Event::Opened { pages: 2 }));
}

#[track_caller]
fn page_info(viewer: &Viewer) {
    viewer
        .request(Demand::PageInfo(wire::PageRange { first: 0, count: 1 }))
        .unwrap();
    assert!(matches!(event(viewer), Event::PageInfo { rows, .. } if rows.len() == 1));
}

fn render() -> wire::RenderTile {
    wire::RenderTile {
        page: 0,
        level_id: 1,
        scale: wire::Scale {
            numerator: 2,
            denominator: 1,
        },
        rotation: 90,
        rect: wire::Rect {
            x: 0,
            y: 0,
            width: 1024,
            height: 1024,
        },
        full_width: 1200,
        full_height: 1200,
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    config: PathBuf,
    source: PathBuf,
    empty: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let config = path.join("config");
        fs::create_dir(&config).unwrap();
        State::open(&config, []).unwrap();
        fs::write(
            config.join("extensions-broker/viewer-sentinel"),
            b"private fixture",
        )
        .unwrap();
        let source = path.join("viewer-image.exe");
        fs::copy(std::env::current_exe().unwrap(), &source).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&source, fs::Permissions::from_mode(0o500)).unwrap();
        }
        let empty = path.join("empty");
        fs::create_dir(&empty).unwrap();
        Self {
            _root: root,
            config,
            source,
            empty,
        }
    }

    fn launch(&self, arg: &str) -> Launch {
        Launch {
            executable: self.source.clone(),
            snapshot: self.empty.clone(),
            arguments: vec![arg.to_owned()],
        }
    }

    fn start(&self, mode: &str, check: Arc<AtomicBool>) -> Viewer {
        let snapshot = self._root.path().join(format!("case-{mode}.pdf"));
        fs::write(&snapshot, mode).unwrap();
        if mode == "large-snapshot" {
            File::options()
                .write(true)
                .open(&snapshot)
                .unwrap()
                .set_len(64 * 1024 * 1024 + 1)
                .unwrap();
        }
        self.start_file(snapshot.canonicalize().unwrap(), check)
    }

    fn start_file(&self, snapshot: PathBuf, check: Arc<AtomicBool>) -> Viewer {
        let config = self.config.clone();
        let source = self.source.clone();
        Viewer::start(
            1,
            2,
            move |cancel| {
                prepare(&config, &source, &snapshot, cancel)
                    .map(|run| (run, ()))
                    .map_err(|error| {
                        eprintln!("viewer fixture preparation: {error}");
                        Error::Preparation
                    })
            },
            move || check.load(Ordering::Acquire),
            || {},
        )
        .unwrap()
    }

    fn assert_reaped(&self) {
        let state = State::open(&self.config, []).unwrap();
        state.viewer_runs().unwrap().reap().unwrap();
        let directory = self.config.join("extensions-broker/viewer-runs");
        assert!(directory
            .read_dir()
            .unwrap()
            .all(|entry| entry.unwrap().file_name() == "index.lock"));
    }
}

fn prepare(
    config: &Path,
    image: &Path,
    snapshot: &Path,
    cancel: &AtomicBool,
) -> io::Result<ViewerRun> {
    let state = State::open(config, [])?;
    let images = state.viewer_images()?;
    let source = Source::select(image)?;
    let digest = "a".repeat(64);
    let binding = Binding::for_pdf_viewer(Handle::fresh()?, &digest)?;
    let _install = state.lock_viewer_install()?;
    let handle = images.import(source, binding.clone(), cancel)?;
    let image = images.resolve(handle, &binding, cancel)?;
    let run = state.viewer_runs()?.prepare_selected_viewer(
        image,
        hedit_broker::viewer::Source::select(snapshot)?,
        cancel,
        deadline(),
    );
    images.remove(handle, &binding)?;
    run
}

fn worker() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let (id, request) = wire::Request::read(&mut input)?;
    assert_eq!(request, wire::Request::Hello);
    output.write_all(&wire::Reply::HelloAck.encode(id)?)?;
    output.flush()?;
    let (id, request) = wire::Request::read(&mut input)?;
    assert_eq!(request, wire::Request::Open);
    assert!(fs::read("../../../viewer-sentinel").is_err());
    assert!(fs::read("../lease").is_err());
    assert!(fs::write("unexpected-output", b"test").is_err());
    let mut mode = String::new();
    File::open(wire::DOCUMENT)?
        .take(32)
        .read_to_string(&mut mode)?;
    output.write_all(&wire::Reply::Opened(2).encode(id)?)?;
    output.flush()?;
    loop {
        let (mut id, request) = wire::Request::read(&mut input)?;
        match request {
            wire::Request::PageInfo(range) => {
                let rows = (range.first..range.first + range.count)
                    .map(|page| wire::PageSize {
                        page,
                        width: 600.0,
                        height: 600.0,
                    })
                    .collect();
                output.write_all(&wire::Reply::PageInfo(rows).encode(id)?)?;
            }
            wire::Request::RenderTile(tile) => match mode.as_str() {
                "stall" => loop {
                    std::thread::sleep(Duration::from_millis(200));
                },
                "no-reply" => return Ok(()),
                "crash" => std::process::exit(42),
                "partial-frame" => {
                    output.write_all(b"HVP1")?;
                    return output.flush();
                }
                "unsolicited-frame" => {
                    let mut frame = Vec::new();
                    wire::TileReply::new(id, &tile, &vec![255; tile.pixel_len()?])?
                        .write(&mut frame)?;
                    frame.extend_from_slice(b"HVP1");
                    output.write_all(&frame)?;
                }
                "stderr-flood" => {
                    io::stderr().write_all(&[b'x'; 16 * 1024])?;
                }
                "large-frame" => {
                    let header = wire::Header {
                        id,
                        kind: wire::Kind::Tile,
                        body_len: tile.pixel_len()? + wire::TILE_DESCRIPTOR_SIZE,
                    };
                    let mut bytes = header.encode()?;
                    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
                    output.write_all(&bytes)?;
                }
                "bad-alpha" => {
                    let mut frame = Vec::new();
                    wire::TileReply::new(id, &tile, &vec![255; tile.pixel_len()?])?
                        .write(&mut frame)?;
                    *frame.last_mut().unwrap() = 0;
                    output.write_all(&frame)?;
                }
                _ => {
                    if mode == "foreign-id" {
                        id.generation += 1;
                    }
                    wire::TileReply::new(id, &tile, &vec![255; tile.pixel_len()?])?
                        .write(&mut output)?;
                }
            },
            wire::Request::Close => {
                output.write_all(&wire::Reply::Closed.encode(id)?)?;
                return output.flush();
            }
            _ => panic!("unexpected fixture request"),
        }
        output.flush()?;
    }
}
