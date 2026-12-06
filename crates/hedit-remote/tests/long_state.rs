#![cfg(unix)]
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

fn connect(state: &Path) -> (Worker, Client) {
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
    (worker, Client::spawn(bridge).unwrap())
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
    let (_worker, mut client) = connect(&state);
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

    let (_worker, mut client) = connect(&base.join("state"));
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
