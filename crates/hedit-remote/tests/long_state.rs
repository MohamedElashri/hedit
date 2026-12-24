#![cfg(unix)]
use hedit_core::{
    backend::{Call, FsQuery, TaskReply},
    build::BuiltinBuild,
    wire_path,
};
use hedit_remote::{
    client::Client,
    protocol::{Error, Request, Response, MAX_DOCUMENT},
};
use std::{
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private_fixture() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn connect(state: &Path) -> (Worker, Client, String) {
    let executable = env!("CARGO_BIN_EXE_hedit-remote");
    let mut worker = Worker(
        Command::new(executable)
            .arg("worker")
            .arg("--state")
            .arg(state)
            .args(["--idle-seconds", "5"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let started = Instant::now();
    while !state.join("session.sock").exists() {
        assert!(
            worker.0.try_wait().unwrap().is_none(),
            "worker exited before binding its socket"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut bridge = Command::new(executable);
    bridge.arg("bridge").arg("--state").arg(state);
    let (client, session) = Client::spawn_with_session(bridge, Duration::from_secs(10)).unwrap();
    (worker, client, session)
}

#[test]
fn bridges_connect_with_state_paths_longer_than_a_unix_socket_address() {
    let directory = private_fixture();
    let state = directory
        .path()
        .canonicalize()
        .unwrap()
        .join("long-directory-".repeat(12));
    assert!(state.as_os_str().len() > 108);
    let (_worker, mut client, _) = connect(&state);
    assert!(
        matches!(client.call(Request::List{}).unwrap(),Response::Documents{items} if items.is_empty())
    );
}

#[test]
fn content_transfer_preserves_text_at_the_decoded_limit() {
    let directory = private_fixture();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("project");
    std::fs::create_dir(&root).unwrap();
    // Put a multibyte character across a transfer boundary in a buffer
    // whose JSON-escaped form exceeds the general value limit.
    let mut text = "\x01".repeat(40 * 1024 - 1);
    text.push('🦀');
    text.push_str(&"\x01".repeat(MAX_DOCUMENT - text.len()));
    std::fs::write(root.join("limit.txt"), &text).unwrap();
    text.push('x');
    std::fs::write(root.join("over.txt"), &text).unwrap();
    text.pop();

    let (_worker, mut client, _) = connect(&base.join("state"));
    client
        .call(Request::Workspace {
            path: root.as_os_str().as_bytes().to_vec(),
        })
        .unwrap();
    let Response::Owner { epoch, .. } = client.call(Request::Acquire { takeover: false }).unwrap()
    else {
        panic!("missing workspace writer");
    };
    let Response::Document { info } = client
        .call(Request::Open {
            epoch,
            path: b"limit.txt".to_vec(),
        })
        .unwrap()
    else {
        panic!("missing document");
    };
    let response = client
        .call(Request::Content {
            document: info.document,
        })
        .unwrap();
    let Response::Buffer {
        info: read_info,
        text: received,
    } = response
    else {
        panic!("missing content");
    };
    assert_eq!(read_info, info);
    assert!(received == text, "document bytes changed during transfer");
    assert!(matches!(
        client.call(Request::Open {
            epoch,
            path: b"over.txt".to_vec()
        }),
        Err(Error::Limit)
    ));
}

#[test]
fn workspace_tasks_preserve_distinct_file_bytes_across_the_wire() {
    let directory = private_fixture();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("project");
    std::fs::create_dir(&root).unwrap();
    // macOS requires valid UTF-8 filenames. Other hosts exercise the raw-byte
    // path whose display label collides with the existing replacement character.
    let raw = if cfg!(target_os = "macos") {
        wire_path::from_bytes("notes-✓.txt".as_bytes().to_vec())
    } else {
        wire_path::from_bytes(b"notes-\xff.txt".to_vec())
    };
    let similarly_named = Path::new("notes-�.txt");
    std::fs::write(root.join(&raw), "byte path").unwrap();
    std::fs::write(root.join(similarly_named), "UTF-8 path").unwrap();

    let (_worker, mut client, session) = connect(&base.join("state"));
    client
        .call(Request::Workspace {
            path: wire_path::bytes(&root),
        })
        .unwrap();
    let Response::Owner { epoch, .. } = client.call(Request::Acquire { takeover: false }).unwrap()
    else {
        panic!("missing workspace writer");
    };
    let mut run = |call| {
        let Response::Started { id } = client
            .call(Request::TaskStart {
                session: session.clone(),
                epoch,
                call,
            })
            .unwrap()
        else {
            panic!("missing workspace task");
        };
        let started = Instant::now();
        loop {
            match client.call(Request::TaskPoll { id }).unwrap() {
                Response::Pending {} => {
                    assert!(started.elapsed() < Duration::from_secs(10));
                    std::thread::sleep(Duration::from_millis(10));
                }
                Response::TaskResult { result } => break result.unwrap(),
                response => panic!("unexpected workspace response: {response:?}"),
            }
        }
    };

    let TaskReply::FolderListing(listing) = run(Call::File {
        path: Default::default(),
        query: FsQuery::List,
    }) else {
        panic!("missing folder listing");
    };
    assert_eq!(listing.entries.len(), 2);
    for path in [raw.as_path(), similarly_named] {
        let entry = listing
            .entries
            .iter()
            .find(|entry| entry.path.0 == root.join(path))
            .expect("missing listed path");
        assert_eq!(entry.name, path.to_string_lossy());
    }

    let TaskReply::Bytes(bytes) = run(Call::File {
        path: raw.clone(),
        query: FsQuery::Read { limit: 32 },
    }) else {
        panic!("missing file content");
    };
    assert_eq!(bytes, b"byte path");

    let TaskReply::Search(results) = run(Call::Search {
        roots: vec![Default::default()],
        filter: String::new(),
        query: "unsaved".into(),
        replacement: Some("reviewed".into()),
        options: Default::default(),
        open: [(raw.clone(), "unsaved text".into())].into(),
    }) else {
        panic!("missing search results");
    };
    assert_eq!(results.hits[0].path, root.join(&raw));
    assert_eq!(results.files[0].path, root.join(&raw));
    assert_eq!(results.plans[0].path, root.join(&raw));
}

#[test]
fn builtin_build_requires_trust_and_streams_literal_filename_and_status() {
    let directory = private_fixture();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("project");
    let working = Path::new("scripts");
    let filename = "literal & $name.py";
    let file = working.join(filename);
    std::fs::create_dir_all(root.join(working)).unwrap();
    std::fs::write(
        root.join(&file),
        r#"import os
import sys
import time

print(os.path.basename(sys.argv[0]), flush=True)
deadline = time.monotonic() + 10
while not os.path.exists("continue"):
    if time.monotonic() >= deadline:
        sys.exit("timed out waiting for the test to receive stdout")
    time.sleep(0.01)
print("from stderr", file=sys.stderr, flush=True)
sys.exit(7)
"#,
    )
    .unwrap();

    let (_worker, mut client, session) = connect(&base.join("state"));
    client
        .call(Request::Workspace {
            path: wire_path::bytes(&root),
        })
        .unwrap();
    let Response::Owner { epoch, .. } = client.call(Request::Acquire { takeover: false }).unwrap()
    else {
        panic!("missing workspace writer");
    };
    let start = Request::BuiltinBuildStart {
        session,
        epoch,
        directory: wire_path::bytes(working),
        build: BuiltinBuild::Python,
        file: wire_path::bytes(&file),
    };
    let wire = serde_json::to_value(&start).unwrap();
    assert_eq!(wire["op"], "builtin_build_start");
    assert_eq!(wire["build"], "python");
    assert!(matches!(client.call(start.clone()), Err(Error::Permission)));
    assert!(matches!(
        client.call(Request::Trust { epoch, allow: true }).unwrap(),
        Response::Pong {}
    ));
    let Response::Started { id } = client.call(start).expect("start an installed python3") else {
        panic!("missing build process");
    };

    let stdout = format!("{filename}\n");
    let resume = root.join(working).join("continue");
    let started = Instant::now();
    let mut output = Vec::new();
    let mut received_stdout = false;
    loop {
        let Response::Process { bytes, done, exit } =
            client.call(Request::ProcessPoll { id }).unwrap()
        else {
            panic!("missing process output");
        };
        output.extend(bytes);
        if done {
            assert_eq!(output, format!("{stdout}from stderr\n").into_bytes());
            assert!(received_stdout, "stdout must arrive before exit");
            assert_eq!(exit, Some(7));
            break;
        }
        assert_eq!(exit, None);
        if !received_stdout && output.len() >= stdout.len() {
            assert_eq!(output, stdout.as_bytes());
            std::fs::write(&resume, "").unwrap();
            received_stdout = true;
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
}
