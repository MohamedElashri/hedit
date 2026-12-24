use hedit::debugger::{decode_stream, quote, DebugSession};
#[cfg(target_os = "linux")]
use hedit::debugger::{State, OUTPUT_LIMIT};
use std::{ffi::OsString, path::Path};
#[cfg(target_os = "linux")]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

// Keep fixture writes out of another test's fork/exec window. A child can
// briefly inherit a writable script descriptor even when it is close-on-exec.
#[cfg(target_os = "linux")]
static FIXTURE_LAUNCH: Mutex<()> = Mutex::new(());

#[cfg(target_os = "linux")]
fn debugger_fixture(directory: &Path, script: &str) -> PathBuf {
    let _launch = FIXTURE_LAUNCH.lock().unwrap();
    let debugger = directory.join("fake-cuda-gdb");
    fs::write(&debugger, script).unwrap();
    fs::set_permissions(&debugger, fs::Permissions::from_mode(0o700)).unwrap();
    debugger
}

#[cfg(target_os = "linux")]
fn launch_debugger(
    debugger: &Path,
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
) -> Result<DebugSession, String> {
    let _launch = FIXTURE_LAUNCH.lock().unwrap();
    DebugSession::launch(debugger.to_str().unwrap(), program, args, cwd)
}

#[test]
fn mi_quotes_round_trip_control_characters_using_c_escapes() {
    let input = "π\u{7}\u{b}\u{1}line\n\t";
    assert_eq!(decode_stream(&quote(input)).as_deref(), Some(input));
}

#[test]
fn mi_console_decodes_c_escapes_and_octal_utf8() {
    assert_eq!(
        decode_stream(r#""line\n\t\"quoted\" \\ \316\273""#).unwrap(),
        "line\n\t\"quoted\" \\ λ"
    );
    assert!(decode_stream("unquoted").is_none());
    assert_eq!(quote("a\"b\\c\nλ"), "\"a\\\"b\\\\c\\nλ\"");
}

#[test]
fn cli_keeps_literal_paths_and_parses_locations() {
    let opts = hedit::cli::Options::parse(
        [
            "--session-dir",
            "/tmp/session",
            "--new",
            "-",
            "--",
            "-literal",
        ]
        .map(OsString::from),
    )
    .unwrap();
    assert!(opts.stdin && opts.new_buffer);
    assert_eq!(opts.files, [Path::new("-literal")]);
    let (path, line, col) = hedit::cli::location(Path::new("kernel.cu:42:9"));
    assert_eq!(path, Path::new("kernel.cu"));
    assert_eq!((line, col), (42, 9));
    assert!(hedit::cli::Options::parse([OsString::from("--typo")]).is_err());
}

#[test]
fn cuda_highlighting_preserves_every_byte() {
    let source = "__global__ void f(float* α) { // comment\n α[threadIdx.x] = 1; /* end */ }\n";
    let job = hedit::syntax::highlight(source, 14.0, 800.0, true);
    assert_eq!(job.text, source);
    assert!(job.sections.len() > 10);
}

#[cfg(target_os = "linux")]
#[test]
fn absent_tools_report_actionable_errors() {
    let result = launch_debugger(
        Path::new("/no/such/cuda-gdb"),
        Path::new("Cargo.toml"),
        &[],
        None,
    );
    assert!(result.err().unwrap().contains("Install the NVIDIA tool"));
    assert!(DebugSession::sanitizer(Path::new("Cargo.toml"), &[], "unknown").is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn real_process_transport_handles_commands_state_and_bounded_output() {
    let directory = tempfile::tempdir().unwrap();
    let fake = debugger_fixture(
        directory.path(),
        r##"#!/usr/bin/env python3
import json, sys
from pathlib import Path
Path('arguments.json').write_text(json.dumps(sys.argv[1:]))
print('(gdb)', flush=True)
for command in sys.stdin:
    if '-gdb-exit' in command:
        print('^exit', flush=True)
        break
    if '-exec-run' in command:
        print('*running,thread-id="all"', flush=True)
        print('*stopped,reason="breakpoint-hit"', flush=True)
    if 'flood' in command:
        for i in range(50):
            print('x'*20000, flush=True)
        print('FLOOD_COMPLETE', flush=True)
    print('^done', flush=True)
"##,
    );
    let program = directory.path().join("program");
    fs::write(&program, "fixture").unwrap();
    let arguments = ["argument with spaces".into(), "literal $(value) & |".into()];
    let mut session = launch_debugger(&fake, &program, &arguments, Some(directory.path())).unwrap();
    assert!(session.send("-exec-run\n-gdb-exit").is_err());
    session.breakpoint("file with spaces.cu:42").unwrap();
    session.send("-exec-run").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while session.state != State::Stopped && Instant::now() < deadline {
        session.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.state, State::Stopped);
    let received: Vec<String> =
        serde_json::from_slice(&fs::read(directory.path().join("arguments.json")).unwrap())
            .unwrap();
    assert_eq!(
        received,
        [
            "--nx",
            "--quiet",
            "--interpreter=mi2",
            "--args",
            program.to_str().unwrap(),
            &arguments[0],
            &arguments[1],
        ]
    );
    session.console("flood").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !session.transcript.contains("FLOOD_COMPLETE") && Instant::now() < deadline {
        session.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(session.transcript.contains("FLOOD_COMPLETE"));
    assert!(session.transcript.len() > OUTPUT_LIMIT / 2);
    assert!(session.transcript.len() <= OUTPUT_LIMIT);
    session.stop();
    let deadline = Instant::now() + Duration::from_secs(3);
    while session.state != State::Exited && Instant::now() < deadline {
        session.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.state, State::Exited);
}

#[cfg(target_os = "linux")]
#[test]
fn debugger_stop_and_drop_do_not_wait_for_blocked_input_and_clean_up_children() {
    let running = |pid: u32| {
        fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(") ")
                    .map(|(_, rest)| !rest.starts_with("Z "))
            })
            .unwrap_or(false)
    };
    let directory = tempfile::tempdir().unwrap();
    let fake = debugger_fixture(
        directory.path(),
        r#"#!/usr/bin/env python3
import os, subprocess, sys, time
from pathlib import Path
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(15)'])
Path('pids.tmp').write_text(f'{os.getpid()} {child.pid}')
Path('pids.tmp').rename('pids')
time.sleep(15)
"#,
    );
    let program = directory.path().join("program");
    fs::write(&program, "fixture").unwrap();

    for stop in [true, false] {
        let run = tempfile::tempdir_in(directory.path()).unwrap();
        let mut session = launch_debugger(&fake, &program, &[], Some(run.path())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let pids = loop {
            match fs::read_to_string(run.path().join("pids")) {
                Ok(pids) => break pids,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    assert!(Instant::now() < deadline, "debugger did not start");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("cannot read fixture process IDs: {error}"),
            }
        };
        let pids: Vec<u32> = pids
            .split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect();
        assert_eq!(pids.len(), 2);
        assert!(pids.iter().copied().all(running));
        let command = format!("-gdb-show {}", "x".repeat(8000));
        let started = Instant::now();
        let error = (0..256)
            .find_map(|_| session.send(&command).err())
            .expect("a debugger that never reads must fill its command queue");
        assert!(error.contains("queue is full"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "queueing blocked"
        );

        let started = Instant::now();
        if stop {
            session.stop();
            assert!(started.elapsed() < Duration::from_secs(1), "Stop blocked");
            let deadline = Instant::now() + Duration::from_secs(5);
            while session.state != State::Exited {
                assert!(Instant::now() < deadline, "debugger did not stop");
                session.poll();
                std::thread::sleep(Duration::from_millis(5));
            }
        } else {
            drop(session);
            assert!(started.elapsed() < Duration::from_secs(1), "Drop blocked");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while pids.iter().copied().any(running) {
            assert!(Instant::now() < deadline, "debugger process group survived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn unsupported_platforms_disable_tools_without_disabling_cuda_highlighting() {
    assert_eq!(
        hedit::debugger::LOCAL_TOOLS_SUPPORTED,
        cfg!(target_os = "linux")
    );
    #[cfg(not(target_os = "linux"))]
    {
        let executable = std::path::Path::new("Cargo.toml");
        assert!(DebugSession::launch("cuda-gdb", executable, &[], None)
            .err()
            .unwrap()
            .contains("supported on Linux only"));
        assert!(DebugSession::sanitizer(executable, &[], "memcheck").is_err());
        assert!(DebugSession::gpu_info().is_err());
    }
    assert_eq!(
        hedit::syntax::Language::detect("kernel.cu"),
        hedit::syntax::Language::Cuda
    );
}
#[test]
fn session_directory_option_does_not_consume_the_help_flag() {
    let parse = |value| {
        hedit::cli::Options::parse([
            std::ffi::OsString::from("--session-dir"),
            std::ffi::OsString::from(value),
        ])
    };
    assert!(parse("--help").is_err());
    assert_eq!(
        parse("./--help").unwrap().session_dir,
        Some("./--help".into())
    );
}
