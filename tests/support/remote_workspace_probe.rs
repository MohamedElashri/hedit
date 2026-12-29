//! Production workspace regression driver for the disposable SSH harness.
use hedit::{
    document::Document,
    remote::{Config, Connection},
};
use hedit_core::backend::{Backend, Call, FsQuery, PtyEvent, RemoteBuild};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
fn main() {
    if let Err(e) = run() {
        eprintln!("REMOTE PROBE FAILED: {e}");
        std::process::exit(1)
    }
}

fn build_result(build: RemoteBuild) -> Result<(String, Option<i32>), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut output = String::new();
    loop {
        match build
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| error.to_string())?
        {
            hedit::build::Event::Output(text) => output.push_str(&text),
            hedit::build::Event::Finished(code, _) => return Ok((output, code)),
        }
    }
}

fn run() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if ![5, 6].contains(&args.len()) {
        return Err("Expected SSH config, helper, state, root".into());
    }
    let managed_timings = args.get(5).is_some_and(|mode| mode == "managed_timings");
    let started = Instant::now();
    let settings = Config {
        target: hedit_remote::client::SshTarget {
            routing: Default::default(),
            host: "lab".into(),
            user: None,
            port: args[4].parse().map_err(|_| "Invalid port")?,
            config: Some(PathBuf::from(&args[0])),
            helper: args[1].clone(),
            state: args[2].clone(),
        },
        root: args[3].clone(),
        managed: managed_timings,
        interactive_auth: false,
        takeover: false,
    };
    if args.get(5).is_some_and(|mode| mode == "reopen_workspace") {
        return reopen_workspace(settings);
    }
    if let Some(mode @ ("warm_workspace_timings" | "mixed_workspace_timings")) =
        args.get(5).map(String::as_str)
    {
        return warm_workspace_timings(settings, mode == "mixed_workspace_timings");
    }
    let remote = Connection::connect(settings)?;
    if args.get(5).is_some_and(|mode| mode == "notebook_timings") {
        return notebook_timings(remote);
    }
    let connected = started.elapsed();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    remote.set_wake(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let path = remote.path("file")?;
    let mut doc = remote.open(1, &path)?;
    assert!(doc.is_ephemeral());
    assert!(doc.info().name == "file");
    let original = doc.text(10 * 1024 * 1024)?;
    if args.get(5).is_some_and(|mode| mode == "session_terminal") {
        remote.trust(true)?;
        let terminal = Backend::terminal(remote.as_ref(), &remote.root())?;
        (terminal.resize)(100, 30, 0, 0)?;
        terminal
            .input
            .send(b"printf 'HEDIT_%s\\n' PTY_OK; stty size; exit\r".to_vec())
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut output = Vec::new();
        loop {
            match terminal
                .output
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| error.to_string())?
            {
                PtyEvent::Bytes(bytes) => output.extend(bytes),
                PtyEvent::Exit => break,
                PtyEvent::Error(error) => return Err(error),
            }
        }
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("HEDIT_PTY_OK"), "{output}");
        assert!(output.contains("30 100"), "{output}");
        remote.disconnect()?;
        println!("SESSION_TERMINAL_OK");
        return Ok(());
    }
    if args.get(5).is_some_and(|mode| mode == "session_build") {
        remote.trust(true)?;
        let build = Backend::build(
            remote.as_ref(),
            &remote.root(),
            "printf 'SESSION_BUILD_READY\\n'; sleep 60",
            None,
            Box::new(|| {}),
        )?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let event = build
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| error.to_string())?;
            if matches!(event, hedit::build::Event::Output(text) if text.contains("SESSION_BUILD_READY"))
            {
                break;
            }
        }
        (build.cancel)();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let event = build
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| error.to_string())?;
            if matches!(event, hedit::build::Event::Finished(None, _)) {
                break;
            }
        }
        let build = Backend::build(
            remote.as_ref(),
            &remote.root(),
            "printf 'SESSION_BUILD_RERUN\\n'",
            None,
            Box::new(|| {}),
        )?;
        let (output, code) = build_result(build)?;
        assert_eq!(code, Some(0), "{output}");
        assert!(output.contains("SESSION_BUILD_RERUN"));

        let build = remote.run_builtin_build(
            remote.execution_authority()?,
            &remote.root(),
            hedit::build::BuiltinBuild::Python,
            &remote.path("build report.py")?,
            Box::new(|| {}),
        )?;
        let (output, code) = build_result(build)?;
        assert_eq!(code, Some(7), "{output}");
        assert_eq!(output, "build report.py\n");
        remote.disconnect()?;
        println!("SESSION_BUILD_OK");
        return Ok(());
    }
    if args.get(5).is_some_and(|mode| mode == "session_git") {
        let git = hedit::git::Git::default();
        let root = remote.root();
        assert!(git
            .discover(&root)
            .unwrap_err()
            .contains("Trust this SSH workspace"));
        remote.trust(true)?;
        assert_eq!(git.discover(&root)?, root);
        let status = git.status_files(&root)?;
        assert!(status
            .iter()
            .any(|entry| entry.path == Path::new("file") && entry.working()));
        remote.disconnect()?;
        println!("SESSION_GIT_OK");
        return Ok(());
    }
    if args
        .get(5)
        .is_some_and(|mode| mode == "session_file_search")
    {
        let listing = hedit::folder::read_directory(remote.root())?;
        assert!(listing.entries.iter().any(|entry| entry.name == "file"));
        doc.replace(0, 0, "queued_needle🦀 ".into(), doc.info().revision)?;
        let results = hedit::search::folders(
            &[remote.root()],
            "",
            "queued_needle",
            None,
            &Default::default(),
            &Default::default(),
            &AtomicBool::new(false),
        )?;
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].path, path);
        assert!(results.hits[0].text.contains("queued_needle🦀"));
        remote.disconnect()?;
        println!("SESSION_FILE_SEARCH_OK");
        return Ok(());
    }
    if matches!(
        args.get(5).map(String::as_str),
        Some("recover_saved" | "recover_unsaved")
    ) {
        let target = remote.path("save-result.txt")?;
        doc.replace(0, 0, "SAVED_ONCE".into(), doc.info().revision)?;
        let requested = remote.path(&format!("{}%73ave-result.txt", remote.root().display()))?;
        let result = doc.save(Some(requested));
        assert_eq!(doc.text(128)?, format!("SAVED_ONCE{original}"));
        assert!(remote.writable());
        if args[5] == "recover_saved" {
            result?;
            assert!(!doc.info().dirty);
            assert_eq!(doc.remote_location(), Some(target.as_path()));
        } else {
            let error = result.err().ok_or("Save unexpectedly succeeded.")?;
            assert!(error.contains("did not publish"), "{error}");
            assert!(doc.info().dirty);
            assert_eq!(doc.remote_location(), Some(path.as_path()));
        }
        remote.disconnect()?;
        println!("SAVE_RECONCILIATION_OK");
        return Ok(());
    }
    if args
        .get(5)
        .is_some_and(|mode| mode == "recover_saved_manually")
    {
        use std::io::Read;
        let target = remote.path("save-result.txt")?;
        doc.replace(0, 0, "SAVED_ONCE".into(), doc.info().revision)?;
        let requested = target.clone();
        let pending = std::thread::spawn(move || {
            let result = doc.save(Some(requested));
            (doc, result)
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while remote.status().0 {
            if Instant::now() >= deadline {
                return Err("The Save connection did not fail.".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        remote.disconnect()?;
        let (mut doc, result) = pending.join().unwrap();
        assert!(result.is_err());
        assert!(doc.info().dirty);
        println!("READY_TO_RECONNECT");
        std::io::stdin()
            .read_exact(&mut [0])
            .map_err(|error| error.to_string())?;
        remote.reconnect()?;
        let receipt = remote
            .recovered_save()
            .ok_or("Missing recovered Save receipt.")?;
        let info = doc
            .confirm_remote_save(&receipt.from, &receipt.target, receipt.sequence)
            .ok_or("Cannot apply recovered Save receipt.")?;
        remote.acknowledge_recovered_save();
        assert!(!info.dirty);
        assert_eq!(doc.remote_location(), Some(target.as_path()));
        assert!(remote.writable());
        remote.disconnect()?;
        println!("SAVE_RECONCILIATION_OK");
        return Ok(());
    }
    if managed_timings {
        let first_document = started.elapsed();
        remote.disconnect()?;
        assert!(!remote.status().0);
        let reconnecting = Instant::now();
        remote.reconnect()?;
        assert!(remote.writable());
        assert_eq!(remote.open(2, &path)?.text(10 * 1024 * 1024)?, original);
        println!(
            "Managed SSH ms: setup_and_connect={:.2} first_document={:.2} reconnect_and_open={:.2}",
            connected.as_secs_f64() * 1000.0,
            first_document.as_secs_f64() * 1000.0,
            reconnecting.elapsed().as_secs_f64() * 1000.0,
        );
        remote.disconnect()?;
        return Ok(());
    }
    if args.get(5).is_some_and(|mode| mode == "continuous_work") {
        use std::io::Read;
        println!("CHANGE_POLL_READY");
        std::io::stdin()
            .read_exact(&mut [0u8])
            .map_err(|e| e.to_string())?;
        let end = Instant::now() + Duration::from_secs(6);
        while !remote.changed(&path).0 {
            if Instant::now() >= end {
                return Err("External change was not detected while work stayed active.".into());
            }
            remote.flush()?;
            std::thread::sleep(Duration::from_millis(25));
        }
        println!("CHANGE_POLL_OK");
        remote.disconnect()?;
        return Ok(());
    }
    if args.get(5).is_some_and(|mode| mode == "language_servers") {
        use hedit::language_server::{
            manager::{Launch, Registration},
            Document as LspDocument, Event, Feature, Operation, Reply,
        };
        remote.trust(true)?;
        let service = remote.language_servers(Arc::new(|| {}));
        let collect = |ticket: u64| -> Result<Vec<Event>, String> {
            let start = Instant::now();
            let mut events = vec![];
            loop {
                let mut completed = false;
                for event in service.poll() {
                    match &event {
                        Event::Disconnected(e) => return Err(e.clone()),
                        Event::Result { ticket: t, result } if *t == ticket => {
                            result.as_ref().map_err(Clone::clone)?;
                            completed = true;
                        }
                        Event::Response { ticket: t, result } if *t == ticket => {
                            result.as_ref().map_err(Clone::clone)?;
                            completed = true;
                        }
                        _ => (),
                    }
                    events.push(event);
                }
                if completed {
                    return Ok(events);
                }
                if start.elapsed() > Duration::from_secs(15) {
                    return Err(format!("LSP bridge timed out: {events:?}"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let registration = Registration {
            languages: vec!["rust".into()],
            external: Some(Launch {
                executable: PathBuf::from("/usr/bin/python3"),
                arguments: vec![
                    format!("{}/fake-language-server.py", remote.config.root),
                    "--encoding".into(),
                    "utf-8".into(),
                ],
            }),
            ..Registration::default()
        };
        let mut registration = registration;
        registration.priority = 30;
        registration
            .environment
            .insert("HEDIT_LSP_TEST_FLAG".into(), "host-value".into());
        registration.root_markers = vec![".hedit-project".into()];
        registration.initialization_options = Some(serde_json::json!({"hostInit":true}));
        registration.arguments = registration.external.as_ref().map(|l| l.arguments.clone());
        let mut companion = registration.clone();
        companion.priority = -1;
        companion.features.hover = false;
        companion.features.completion = false;
        companion.features.definition = false;
        companion.features.references = false;
        service.submit(
            1,
            Operation::Configure {
                id: "fixture".into(),
                registration: Box::new(registration),
            },
        )?;
        collect(1)?;
        service.submit(
            1000,
            Operation::Configure {
                id: "companion".into(),
                registration: Box::new(companion),
            },
        )?;
        collect(1000)?;
        service.submit(1001, Operation::List)?;
        let registered = collect(1001)?;
        assert!(registered.iter().any(|e| matches!(e, Event::Result { result: Ok(value), .. } if value["installed"].as_array().is_some_and(|servers| servers.iter().any(|server| server["id"] == "fixture" && server["registration"]["priority"] == 30 && server["registration"]["environment"]["HEDIT_LSP_TEST_FLAG"] == "host-value" && server["registration"]["initialization_options"]["hostInit"] == true)))));
        let path = remote.path("main.rs")?;
        let document = LspDocument {
            path: path.clone(),
            root: remote.root(),
            language: "rust".into(),
            revision: 1,
            text: "fo".into(),
            dirty: true,
        };
        service.submit(
            2,
            Operation::Sync {
                documents: vec![document.clone()],
            },
        )?;
        let mut events = collect(2)?;
        service.submit(
            3,
            Operation::Request {
                path: path.clone(),
                revision: 1,
                scalar: 2,
                feature: Feature::Hover,
                tab_size: 4,
                spaces: true,
            },
        )?;
        events.extend(collect(3)?);
        assert!(events.iter().any(|event|matches!(event,Event::Response{result:Ok(reply),..} if reply.path==path && reply.value["contents"]["value"]=="Fixture hover information")));
        let started = Instant::now();
        while !events.iter().any(|event| {
            matches!(event,
                Event::Diagnostics { server, root, path: source, .. }
                    if server == "fixture" && *root == remote.root() && *source == path
            )
        }) {
            if started.elapsed() > Duration::from_secs(5) {
                return Err(format!("Missing mapped diagnostic ownership: {events:?}"));
            }
            events.extend(service.poll());
            std::thread::sleep(Duration::from_millis(10));
        }
        let until = Instant::now() + Duration::from_secs(5);
        while !events.iter().any(|e| matches!(e, Event::Diagnostics { server, path: source, .. } if server == "companion" && *source == path)) {
            assert!(Instant::now() < until, "missing companion diagnostics over SSH");
            events.extend(service.poll());
            std::thread::sleep(Duration::from_millis(10));
        }
        service.submit(
            4,
            Operation::Request {
                path: path.clone(),
                revision: 1,
                scalar: 2,
                feature: Feature::Definition,
                tab_size: 4,
                spaces: true,
            },
        )?;
        let events = collect(4)?;
        let reply: Reply = events
            .into_iter()
            .find_map(|e| match e {
                Event::Response {
                    result: Ok(reply), ..
                } => Some(reply),
                _ => None,
            })
            .ok_or("No definition response.")?;
        assert_eq!(
            reply.value[0]["targetUri"],
            remote.path("target.rs")?.to_string_lossy().as_ref()
        );
        assert_eq!(reply.value[0]["heditColumn16"], 4);
        service.submit(
            40,
            Operation::Rename {
                path: path.clone(),
                revision: 1,
                scalar: 2,
                name: "renamed".into(),
            },
        )?;
        let renamed = collect(40)?
            .into_iter()
            .find_map(|event| match event {
                Event::Response {
                    result: Ok(reply), ..
                } => Some(reply),
                _ => None,
            })
            .ok_or("No rename response.")?;
        let preview: hedit::language_server::workspace_edit::Preview =
            serde_json::from_value(renamed.value).map_err(|e| e.to_string())?;
        assert_eq!(preview.files.len(), 2);
        for (index, file) in preview.files.into_iter().enumerate() {
            remote.relative(&file.path)?;
            assert!(file.path.to_string_lossy().starts_with("hedit-ssh:"));
            let mut edited = remote.open(70 + index as u64, &file.path)?;
            assert_eq!(edited.text(2 * 1024 * 1024)?, file.original);
            let revision = edited.info().revision;
            edited.replace(
                0,
                file.original.len() as u64,
                file.updated.clone(),
                revision,
            )?;
            assert_eq!(edited.text(2 * 1024 * 1024)?, file.updated);
            let revision = edited.info().revision;
            let undone = edited.history(false, 0, revision)?;
            assert_eq!(undone.text, file.original);
        }
        service.submit(
            41,
            Operation::Request {
                path: path.clone(),
                revision: 1,
                scalar: 2,
                feature: Feature::QuickFixes,
                tab_size: 4,
                spaces: true,
            },
        )?;
        let fixed = collect(41)?
            .into_iter()
            .find_map(|event| match event {
                Event::Response {
                    result: Ok(reply), ..
                } => Some(reply),
                _ => None,
            })
            .ok_or("No quick-fix response.")?;
        let fixes: Vec<hedit::language_server::workspace_edit::QuickFix> =
            serde_json::from_value(fixed.value).map_err(|e| e.to_string())?;
        assert!(fixes[0]
            .preview
            .as_ref()
            .is_some_and(|p| p.files[0].path == path));
        assert!(fixes[1].preview.is_none());
        let mut large = document;
        large.revision = 2;
        large.text = "x".repeat(100_000).into();
        service.submit(
            5,
            Operation::Sync {
                documents: vec![large],
            },
        )?;
        collect(5)?;
        let mut registration = Registration {
            languages: vec!["rust".into()],
            ..Registration::default()
        };
        registration
            .workspaces
            .insert(remote.root().to_string_lossy().into_owned(), false);
        // Keep the explicit host executable while updating the workspace override.
        registration.external = Some(Launch {
            executable: "/usr/bin/python3".into(),
            arguments: vec![format!("{}/fake-language-server.py", remote.config.root)],
        });
        service.submit(
            6,
            Operation::Configure {
                id: "fixture".into(),
                registration: Box::new(registration),
            },
        )?;
        collect(6)?;
        service.submit(7, Operation::List)?;
        let events = collect(7)?;
        assert!(events.iter().any(|e|matches!(e,Event::Result{result:Ok(value),..} if value["installed"].as_array().is_some_and(|servers| servers.iter().any(|server| server["id"] == "fixture" && server["registration"]["workspaces"][remote.root().to_string_lossy().as_ref()] == false)))));
        service.submit(
            8,
            Operation::Remove {
                id: "fixture".into(),
            },
        )?;
        collect(8)?;
        let script = remote.path("fake-language-server.py")?;
        assert!(Backend::request(
            remote.as_ref(),
            Call::File {
                path: script,
                query: FsQuery::Entry
            },
            &AtomicBool::new(false)
        )
        .is_ok());
        remote.trust(false)?;
        let started = Instant::now();
        loop {
            if service
                .poll()
                .iter()
                .any(|e| matches!(e, Event::Disconnected(_)))
            {
                break;
            }
            if started.elapsed() > Duration::from_secs(5) {
                return Err("LSP bridge ignored trust revocation.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("LANGUAGE_SERVER_REMOTE_OK");
        return Ok(());
    }
    if args.get(5).is_some_and(|mode| mode == "last_tab_refusal") {
        let directory = tempfile::tempdir().map_err(|e| e.to_string())?;
        let mut config = remote.config.clone();
        config.takeover = true;
        let (mut workspace, errors) =
            hedit::workspace::Workspace::connect_remote(directory.path().join("client"), config)?;
        assert!(errors.is_empty());
        assert_eq!(workspace.open.len(), 1);
        let owner = workspace.remote.as_ref().unwrap().clone();
        for n in 0..50 {
            let path = owner.path(&format!("shelf-{n}.txt"))?;
            let mut document = owner.open(workspace.editor.id(), &path)?;
            let page = document.page(0)?;
            workspace.add(document, page)?;
            workspace.close(1)?;
        }
        let ids: Vec<_> = workspace.closed.iter().map(|view| view.id).collect();
        assert!(workspace.close(0).is_err());
        assert_eq!(
            workspace
                .closed
                .iter()
                .map(|view| view.id)
                .collect::<Vec<_>>(),
            ids,
            "refusing the last tab must not evict shelf history"
        );
        for id in ids {
            assert!(workspace.editor.get(id).is_ok());
        }
        let id = workspace.open[0].view.id;
        assert!(workspace.forget(0).is_err());
        assert!(
            workspace.editor.get(id).is_ok(),
            "refusing discard must retain the live document"
        );
        workspace.open[0].page.text = format!("LAST_TAB_ALIVE{original}");
        workspace.edit(0, &original)?;
        owner.flush()?;
        workspace
            .editor
            .get(id)?
            .lock()
            .map_err(|e| e.to_string())?
            .save(None)?;
        assert!(!directory.path().join("client").exists());
        println!("LAST_TAB_REFUSAL_OK");
        return Ok(());
    }
    if args
        .get(5)
        .is_some_and(|mode| mode == "recover_pending" || mode == "recover_pending_auto")
    {
        let automatic = args[5] == "recover_pending_auto";
        if automatic {
            remote.trust(true)?;
        }
        doc.replace(0, 0, "PENDING_ONCE".into(), doc.info().revision)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while remote.status().0 {
            if Instant::now() > deadline {
                return Err("Test transport was not interrupted.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(remote.status().2, 1);
        if automatic {
            let disconnected = Instant::now();
            let deadline = Instant::now() + Duration::from_secs(30);
            while !remote.status().0 {
                if Instant::now() > deadline {
                    return Err(format!("Automatic reconnect failed: {}", remote.status().3));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!remote.status().1, "reconnect must reset execution trust");
            println!(
                "SSH ms from detected loss to automatic reconciliation: {:.2}",
                disconnected.elapsed().as_secs_f64() * 1000.0,
            );
        } else {
            remote.reconnect()?;
        }
        remote.flush()?;
        let recovered = remote.open(2, &path)?.text(10 * 1024 * 1024)?;
        assert_eq!(recovered, format!("PENDING_ONCE{original}"));
        doc.save(None)?;
        println!("PENDING_RECONCILIATION_OK");
        return Ok(());
    }

    if args.get(5).is_some_and(|mode| mode == "unlisted_recovery") {
        let mut draft = remote.scratch(2)?;
        draft.replace(0, 0, "UNLISTED_PRIVATE_DRAFT".into(), draft.info().revision)?;
        remote.flush()?;
        let view = hedit::session::SessionView {
            pane_views: None,
            project_path: None,
            recently_closed: vec![],
            open: vec![],
            closed: vec![],
            active: None,
            secondary: None,
            folder: None,
            folders: vec![],
        };
        remote.metadata(Some(serde_json::to_value(view).map_err(|e| e.to_string())?))?;
        let directory = tempfile::tempdir().map_err(|e| e.to_string())?;
        let mut config = remote.config.clone();
        config.takeover = true;
        let (workspace, _) =
            hedit::workspace::Workspace::connect_remote(directory.path().join("client"), config)?;
        assert!(workspace
            .open
            .iter()
            .any(|b| b.page.text == "UNLISTED_PRIVATE_DRAFT"));
        assert!(!workspace.open.iter().any(|b| b.page.info.name == "file"));
        assert!(workspace.closed.iter().any(|v| v.name == "file"));
        assert!(
            !directory.path().join("client").exists(),
            "remote recovery must not create client storage"
        );
        println!("UNLISTED_RECOVERY_OK");
        return Ok(());
    }

    if args.get(5).is_some_and(|mode| mode == "barrier_frontier") {
        use std::io::Read;
        println!("FRONTIER_READY");
        std::io::stdin()
            .read_exact(&mut [0u8])
            .map_err(|e| e.to_string())?;
        let reader = remote.clone();
        let metadata = std::thread::spawn(move || reader.metadata(None));
        std::thread::sleep(Duration::from_millis(100));
        let reader = remote.clone();
        let barrier = std::thread::spawn(move || reader.flush());
        std::thread::sleep(Duration::from_millis(100));
        doc.replace(0, 0, "FRONTIER_ONCE".into(), doc.info().revision)?;
        println!("EDIT_QUEUED");
        barrier.join().map_err(|_| "Barrier worker panicked")??;
        metadata.join().map_err(|_| "Metadata worker panicked")??;
        remote.flush()?;
        doc.save(None)?;
        println!("BARRIER_FRONTIER_OK");
        return Ok(());
    }

    // Work receipts wake the UI, while unchanged periodic host checks stay quiet.
    remote.flush()?;
    std::thread::sleep(Duration::from_millis(100));
    let idle_wakes = wakes.load(Ordering::Relaxed);
    assert!(idle_wakes > 0);
    std::thread::sleep(Duration::from_millis(1600));
    assert_eq!(wakes.load(Ordering::Relaxed), idle_wakes);
    for _ in 0..24 {
        doc.replace(0, 0, "ب🦀".into(), doc.info().revision)?;
        std::thread::sleep(Duration::from_millis(2));
    }
    remote.flush()?;
    let text = doc.text(10 * 1024 * 1024)?;
    assert_eq!(text, format!("{}{}", "ب🦀".repeat(24), original));
    doc.save(None)?;
    assert!(!doc.info().dirty);
    doc.history(false, 0, doc.info().revision)?;
    assert!(doc.info().dirty);
    remote.flush()?;
    doc.history(true, 0, doc.info().revision)?;
    assert!(!doc.info().dirty);
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let editor = hedit::Editor::default();
    let page = doc.page(0)?;
    let buffer = hedit::workspace::Buffer::new(page, None);
    editor.insert(doc)?;
    let view = hedit::session::SessionView {
        pane_views: None,
        project_path: None,
        recently_closed: vec![],
        open: vec![buffer.view],
        closed: vec![],
        active: Some(1),
        secondary: None,
        folder: None,
        folders: vec![],
    };
    assert!(hedit::session::SessionSnapshot::capture(&editor, view).is_err());
    assert!(std::fs::read_dir(tmp.path()).unwrap().next().is_none());
    assert!(Document::open(9, &path).is_err());
    let listing = hedit::folder::read_directory(remote.root())?;
    assert!(listing
        .entries
        .iter()
        .any(|e| e.path == path.to_string_lossy()));
    let created = hedit::folder::create_file(
        remote.root().to_string_lossy().into_owned(),
        "percent%41 space.rs".into(),
    )?;
    let mut newdoc = remote.open(2, Path::new(&created))?;
    assert_eq!(newdoc.info().name, "percent%41 space.rs");
    newdoc.replace(0, 0, "needle remote\n".into(), 0)?;
    remote.flush()?;
    newdoc.save(None)?;
    let results = hedit::search::folders(
        &[remote.root()],
        "",
        "needle",
        None,
        &Default::default(),
        &Default::default(),
        &AtomicBool::new(false),
    )?;
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].path, PathBuf::from(&created));
    let big = remote.path("large.txt")?;
    let large = remote.open(50, &big)?;
    let large_size = 2 * 1024 * 1024 + 1;
    assert_eq!(large.info().size, large_size as u64);
    assert!(large.info().paged);
    assert_eq!(large.text(4 * 1024 * 1024)?.len(), large_size);
    let overlay = std::collections::HashMap::from([(
        big.clone(),
        format!("BULK_OVERLAY_CANARY\n{}", "x".repeat(2 * 1024 * 1024)),
    )]);
    let results = hedit::search::folders(
        &[remote.root()],
        "",
        "BULK_OVERLAY_CANARY",
        None,
        &Default::default(),
        &overlay,
        &AtomicBool::new(false),
    )?;
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].path, big);
    let mut stale = remote.open(51, &path)?;
    {
        let shared = editor.get(1)?;
        let mut doc = shared.lock().map_err(|e| e.to_string())?;
        let revision = doc.info().revision;
        doc.replace(0, 0, "temporary".into(), revision)?;
    }
    remote.flush()?;
    let revision = stale.info().revision;
    assert!(stale
        .replace(0, 0, "STALE MUST FAIL".into(), revision)
        .is_err());
    {
        let shared = editor.get(1)?;
        let mut doc = shared.lock().map_err(|e| e.to_string())?;
        let revision = doc.info().revision;
        doc.history(false, 0, revision)?;
    }
    remote.flush()?;
    let git = hedit::git::Git::default();
    assert!(git.snapshot(&remote.root(), 100).is_err());
    remote.trust(true)?;
    let root = git.discover(&remote.root())?;
    assert_eq!(root, remote.root());
    let snapshot = git.snapshot(&root, 100)?;
    assert_eq!(snapshot.root, root);
    git.execute(
        &root,
        &hedit::git::Operation::Stage(vec!["file".into(), "percent%41 space.rs".into()]),
    )?;
    git.execute(
        &root,
        &hedit::git::Operation::Commit {
            message: "Remote integration".into(),
            amend: false,
        },
    )?;
    let run = hedit::build::Running::start("printf BUILD_ON_HOST; pwd", &remote.root(), || {})?;
    let mut out = String::new();
    loop {
        match run
            .events
            .recv_timeout(Duration::from_secs(20))
            .map_err(|e| e.to_string())?
        {
            hedit::build::Event::Output(s) => out.push_str(&s),
            hedit::build::Event::Finished(code, _) => {
                assert_eq!(code, Some(0));
                break;
            }
        }
    }
    assert!(out.contains("BUILD_ON_HOST"));
    assert!(out.contains(&args[3]));
    let terminal = remote.terminal(&remote.root())?;
    terminal
        .input
        .send(b"printf 'PTY_TAIL_CANARY\\n'; exit\n".to_vec())
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if Instant::now() > deadline {
            return Err("PTY timed out".into());
        }
        match terminal
            .output
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?
        {
            PtyEvent::Bytes(b) => bytes.extend(b),
            PtyEvent::Exit => break,
            PtyEvent::Error(e) => return Err(e),
        }
    }
    assert!(String::from_utf8_lossy(&bytes).contains("PTY_TAIL_CANARY"));
    let mut scratch = remote.scratch(3)?;
    scratch.replace(0, 0, "SCRATCH_HOST_ONLY".into(), 0)?;
    remote.flush()?;
    let target = remote.path("scratch-saved.txt")?;
    scratch.save(Some(target))?;
    remote.reconnect()?;
    assert!(!remote.status().1);
    assert!(git.snapshot(&root, 10).is_err());
    let memory = remote.open(4, &path)?.text(10 * 1024 * 1024)?;
    assert_eq!(memory, text);
    assert!(remote
        .request(
            Call::File {
                path: remote.root().join("%2e%2e/escape"),
                query: FsQuery::Entry
            },
            &AtomicBool::new(false)
        )
        .is_err());
    let metadata = serde_json::json!({"bulk_view_state":"x".repeat(100_000)});
    assert_eq!(remote.metadata(Some(metadata.clone()))?, metadata);
    let expected = "x".repeat(large_size);
    let reloaded = remote.reload(
        &big,
        false,
        Some(hedit_core::backend::DiskCheck::Text(&expected)),
        0,
    )?;
    assert_eq!(reloaded.text, expected);
    let tail = remote.open(5, &big)?.reload(u64::MAX)?;
    assert_eq!(tail.end, expected.len() as u64);
    assert!(!tail.text.is_empty() && tail.start > 0);
    println!("EDITOR_REMOTE_OK: edit/save/undo/redo/privacy/files/search/Git/build/PTY/scratch/reconnect");
    Ok(())
}

fn notebook_timings(remote: Arc<Connection>) -> Result<(), String> {
    use hedit::git::{DiffKind, Git, NotebookSelection, Selection};
    let mut other = remote.open(3, &remote.path("while-loading.txt")?)?;
    let path = remote.path("plot.ipynb")?;
    let start = Instant::now();
    let mut document = remote.open_notebook(1, &path)?;
    assert!(document.unloaded_page().is_some());
    let info = document.info();
    let task = document
        .notebook_projection_task()
        .ok_or("Notebook was already hydrated.")?;
    let notebook =
        hedit_core::backend::file(task).ok_or("Notebook projection did not route to SSH.")??;
    notebook.validate_projection(info.size)?;
    let raw = notebook
        .projected_source(0)
        .ok_or("Notebook source was missing.")?;
    assert_eq!(notebook.cells[0].source, "before\n");
    let editable = start.elapsed().as_millis();
    let edit = notebook.edit_source(0, raw, "after\n")?;
    let started = Instant::now();
    document.replace_projected_notebook(&edit, info.revision)?;
    assert!(document.unloaded_page().is_some());
    remote.flush()?;
    let durable = started.elapsed().as_millis();
    let started = Instant::now();
    document.save(None)?;
    let saved = started.elapsed().as_millis();
    remote.trust(true)?;
    let started = Instant::now();
    let review = Git::default().notebook_review(
        &remote.root(),
        NotebookSelection {
            selection: Selection {
                path: "plot.ipynb".into(),
                original: None,
                kind: DiffKind::Working,
            },
            offset: 0,
            identity: None,
        },
    )?;
    let reviewed = started.elapsed().as_millis();
    assert_eq!(review.page.total, 1);
    assert_eq!(review.page.changes[0].after, "after\n");
    assert!(!review.page.changes[0].outputs);
    let restored = remote
        .manifest()?
        .0
        .into_iter()
        .find(|info| info.path == b"plot.ipynb")
        .ok_or("The saved notebook was missing from the SSH manifest.")?;
    assert!(remote.recover(2, restored)?.unloaded_page().is_some());
    let (mixed_durable, mixed_edits) = std::thread::scope(|scope| {
        let load = scope.spawn(|| document.load_remote_content());
        std::thread::sleep(Duration::from_millis(220));
        let mut worst_receipt = 0;
        let mut confirmed = 0;
        for index in 0..6 {
            if load.is_finished() {
                break;
            }
            let began = Instant::now();
            other.replace(0, 0, "queued ".into(), other.info().revision)?;
            remote.flush()?;
            if !load.is_finished() {
                worst_receipt = worst_receipt.max(began.elapsed().as_millis());
                confirmed += 1;
            }
            std::thread::sleep(Duration::from_millis(55 + index * 19));
        }
        load.join().map_err(|_| "The notebook loader stopped.")??;
        Ok::<_, String>((worst_receipt, confirmed))
    })?;
    let overlap = u8::from(mixed_edits != 0);
    println!("SSH notebook ms: editable={editable} durable_edit={durable} save={saved} review={reviewed} mixed_durable={mixed_durable} mixed_edits={mixed_edits} overlap={overlap}");
    remote.disconnect()
}

fn warm_workspace_timings(config: Config, mixed: bool) -> Result<(), String> {
    use hedit::workspace::Workspace;
    let client = tempfile::tempdir().map_err(|error| error.to_string())?;
    let state = client.path().join("client");

    // Seed a named file before opening a workspace so its initial view has
    // one active document and no implicit scratchpad.
    let remote = Connection::connect(config.clone())?;
    remote.open(1, &remote.path("file")?)?;
    remote.disconnect()?;
    drop(remote);

    let (mut workspace, _) = Workspace::connect_remote(state.clone(), config.clone())?;
    let remote = workspace.remote.as_ref().unwrap().clone();
    for index in 0..50 {
        let path = remote.path(&format!("shelf-{index}.txt"))?;
        let mut document = remote.open(workspace.editor.id(), &path)?;
        let page = document.page(0)?;
        workspace.add(document, page)?;
        workspace.close(workspace.active)?;
    }
    workspace.checkpoint()?;
    remote.disconnect()?;
    drop(workspace);
    drop(remote);

    let mut restore = Vec::new();
    let mut after_hello = Vec::new();
    let mut durable = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let (mut workspace, _) = Workspace::connect_remote(state.clone(), config.clone())?;
        let editable = Instant::now();
        restore.push(editable - start);
        assert_eq!(workspace.closed.len(), 50);
        assert_eq!(workspace.open.len(), 1);
        for view in &workspace.closed {
            let shared = workspace.editor.get(view.id)?;
            let document = shared.lock().map_err(|error| error.to_string())?;
            assert!(
                document.text(1024 * 1024).is_err(),
                "shelved text was transferred"
            );
        }
        let active = workspace.active;
        assert_eq!(workspace.open[active].page.info.name, "file");
        let remote = workspace.remote.as_ref().unwrap().clone();
        after_hello.push(editable - remote.hello_at());
        let samples =
            |workspace: &mut Workspace, durable: &mut Vec<Duration>| -> Result<(), String> {
                for _ in 0..20 {
                    let old = workspace.open[active].page.text.clone();
                    workspace.open[active].page.text.push('🦀');
                    let start = Instant::now();
                    workspace.edit(active, &old)?;
                    remote.flush()?;
                    durable.push(start.elapsed());
                }
                Ok(())
            };
        if mixed {
            with_search_and_terminal(&remote, || samples(&mut workspace, &mut durable))?;
        } else {
            samples(&mut workspace, &mut durable)?;
        }
        workspace.reopen_at(0)?;
        let reopened = &workspace.open[workspace.active];
        assert_eq!(reopened.page.info.name, "shelf-0.txt");
        assert!(reopened
            .page
            .text
            .starts_with("line in a closed document\n"));
        workspace.close(workspace.active)?;
        remote.disconnect()?;
    }

    restore.sort_unstable();
    after_hello.sort_unstable();
    durable.sort_unstable();
    let milliseconds = |duration: Duration| duration.as_secs_f64() * 1_000.0;
    println!(
        "Warm SSH workspace ms: restore_median={:.2} restore_max={:.2} after_hello_p95={:.2} durable_p50={:.2} durable_p95={:.2}",
        milliseconds(restore[2]),
        milliseconds(restore[4]),
        milliseconds(after_hello[4]),
        milliseconds(durable[49]),
        milliseconds(durable[94]),
    );
    Ok(())
}

fn with_search_and_terminal(
    remote: &Connection,
    sample: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    remote.trust(true)?;
    let terminal = Backend::terminal(remote, &remote.root())?;
    terminal.input.send(b"i=0; while [ \"$i\" -lt 120 ]; do printf 'BENCH_%s\\n' LIVE; sleep 0.1; i=$((i+1)); done\r".to_vec())
        .map_err(|error| error.to_string())?;
    let root = remote.path("mixed")?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let terminal_output = terminal.output;
        let (ready, terminal_ready) = std::sync::mpsc::sync_channel(1);
        let terminal_stop = &stop;
        let output = scope.spawn(move || {
            let mut chunks = 0;
            let mut first = Vec::new();
            while !terminal_stop.load(Ordering::Acquire) {
                match terminal_output.recv_timeout(Duration::from_millis(100)) {
                    Ok(PtyEvent::Bytes(bytes)) => {
                        chunks += 1;
                        if first.len() < 4096 {
                            first.extend(bytes);
                            if first
                                .windows(b"BENCH_LIVE".len())
                                .any(|part| part == b"BENCH_LIVE")
                            {
                                let _ = ready.try_send(());
                            }
                        }
                    }
                    Ok(PtyEvent::Error(error)) => return Err(error),
                    Ok(PtyEvent::Exit) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        break
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
                }
            }
            Ok(chunks)
        });
        let ready = terminal_ready.recv_timeout(Duration::from_secs(15));
        if let Err(error) = ready {
            stop.store(true, Ordering::Release);
            (terminal.stop)();
            return Err(format!("SSH PTY did not produce live output: {error}"));
        }
        let search_stop = &stop;
        let (started, search_started) = std::sync::mpsc::sync_channel(1);
        let searches = scope.spawn(move || -> Result<usize, String> {
            let _ = started.send(());
            let mut total = 0;
            loop {
                let result = hedit::search::folders(
                    std::slice::from_ref(&root),
                    "",
                    "remote_benchmark_needle",
                    Some("replacement"),
                    &Default::default(),
                    &Default::default(),
                    &AtomicBool::new(false),
                )?;
                if result.plans.len() != 18 {
                    return Err(
                        "The mixed-load search did not return all 18 replacement previews.".into(),
                    );
                }
                total += 1;
                if search_stop.load(Ordering::Acquire) {
                    return Ok(total);
                }
            }
        });
        let sampled = search_started
            .recv()
            .map_err(|error| error.to_string())
            .and_then(|()| sample());
        stop.store(true, Ordering::Release);
        (terminal.stop)();
        let searches = searches
            .join()
            .map_err(|_| "SSH search benchmark worker panicked")??;
        let pty_chunks = output
            .join()
            .map_err(|_| "SSH terminal benchmark worker panicked")??;
        println!("SSH mixed workload: searches={searches} pty_chunks={pty_chunks}");
        sampled
    })
}

fn reopen_workspace(config: Config) -> Result<(), String> {
    use hedit::remote::{bootstrap::browse_directories, explorer::Catalog};
    use hedit::workspace::Workspace;

    let client = tempfile::tempdir().map_err(|error| error.to_string())?;
    let preview = browse_directories(&config, Some(&config.root), &AtomicBool::new(false))?;
    assert_eq!(preview.path, config.root);
    assert_eq!(preview.directories, ["subfolder"]);
    assert!(!Path::new(&config.target.state).exists());
    assert!(!client.path().join("first-window").exists());

    let first = client.path().join("first-window");
    let first_workspace = Workspace::connect_remote(first.clone(), config.clone())?;
    let mut workspace = first_workspace.0;
    let remote = workspace.remote.as_ref().unwrap().clone();
    for name in ["first.txt", "second.txt"] {
        let path = remote.path(name)?;
        let mut document = remote.open(workspace.editor.id(), &path)?;
        let page = document.page(0)?;
        workspace.add(document, page)?;
    }
    let first_file = workspace.open.len() - 2;
    let old = std::mem::replace(
        &mut workspace.open[first_file].page.text,
        "HOST_ONLY_REOPEN_DRAFT".into(),
    );
    workspace.edit(first_file, &old)?;
    workspace.active = first_file;
    workspace.open[first_file].view.anchor = 3;
    workspace.open[first_file].view.head = 3;
    remote.flush()?;
    workspace.checkpoint()?;
    remote.disconnect()?;
    drop(workspace);
    drop(remote);

    let mut catalog = Catalog::default();
    catalog.remember_opened(config.clone(), false)?;
    let path = client.path().join("ssh-workspaces.json");
    catalog.save(&path, &Catalog::default())?;
    let catalog_text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    assert!(!catalog_text.contains("HOST_ONLY_REOPEN_DRAFT"));
    let catalog = Catalog::load(&path)?;
    assert_eq!(catalog.open_order(&config), Some(0));
    let reopened = catalog.workspaces.into_iter().next().unwrap();
    assert_eq!(reopened, config);
    let second = client.path().join("second-window");
    let (workspace, _) = Workspace::connect_remote(second.clone(), reopened)?;
    let remote = workspace.remote.as_ref().unwrap();
    assert_eq!(remote.config.root, preview.path);
    assert_eq!(
        workspace
            .open
            .iter()
            .filter(|buffer| buffer.page.info.path.is_some())
            .map(|buffer| buffer.page.info.name.as_str())
            .collect::<Vec<_>>(),
        ["first.txt", "second.txt"]
    );
    let active = &workspace.open[workspace.active];
    assert_eq!(active.page.info.name, "first.txt");
    assert_eq!(active.page.text, "HOST_ONLY_REOPEN_DRAFT");
    assert_eq!(active.view.head, 3);
    assert!(!first.exists());
    assert!(!second.exists());
    remote.disconnect()?;
    println!("WORKSPACE_REOPEN_OK");
    Ok(())
}
