//! Test-only rendezvous for killing a real writer at a specific commit boundary.
use std::{
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const SESSION: &str = "HEDIT_TEST_INTERRUPTED_SESSION";
const POINT: &str = "HEDIT_TEST_INTERRUPTION_POINT";

pub(crate) fn child_session() -> Option<PathBuf> {
    std::env::var_os(SESSION).map(PathBuf::from)
}

pub(crate) fn pause(session: &Path, point: &str) {
    if child_session().as_deref() == Some(session) && std::env::var(POINT).as_deref() == Ok(point) {
        std::fs::File::create_new(session.join(point)).unwrap();
        loop {
            thread::park();
        }
    }
}

pub(crate) fn interrupt(session: &Path, point: &str) {
    let marker = session.join(point);
    assert!(!marker.exists());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(thread::current().name().unwrap())
        .env(SESSION, session)
        .env(POINT, point)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !marker.exists() && Instant::now() < deadline {
        assert!(
            child.try_wait().unwrap().is_none(),
            "writer exited before {point}"
        );
        thread::sleep(Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(marker.exists(), "writer did not reach {point}");
}
