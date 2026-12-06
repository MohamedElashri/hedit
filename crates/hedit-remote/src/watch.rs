//! Watch the workspace namespace without reading source contents or sending paths.
use crate::{
    files::Files,
    protocol::{WatchMode, WatchStatus},
};
use rustix::fs::{self, AtFlags, FileType};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_DIRECTORIES: usize = 256;
const MAX_ENTRIES: usize = 32_768;
const SCAN_TIME: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_secs(5);

struct Signal {
    status: Mutex<WatchStatus>,
    stop: AtomicBool,
}

impl Signal {
    fn publish(&self, mode: WatchMode) {
        let mut status = self.status.lock().unwrap();
        status.generation = status.generation.wrapping_add(1);
        status.mode = mode;
    }
}

pub(crate) struct Watch {
    signal: Arc<Signal>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Watch {
    pub fn start(files: Files) -> Self {
        let signal = Arc::new(Signal {
            status: Mutex::new(WatchStatus {
                generation: 0,
                mode: WatchMode::Starting,
            }),
            stop: AtomicBool::new(false),
        });
        let worker = thread::Builder::new()
            .name("hedit-ssh-watch".into())
            .spawn({
                let signal = signal.clone();
                move || run(&files, &signal)
            })
            .ok();
        if worker.is_none() {
            signal.publish(WatchMode::Unavailable);
        }
        Self { signal, worker }
    }

    pub fn status(&self) -> WatchStatus {
        *self.signal.status.lock().unwrap()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.signal.stop.store(true, Ordering::Release);
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
}

type Stamp = (u64, u64, i64, i64);

fn scan(files: &Files, stop: &AtomicBool, mut visit: impl FnMut(&Path, &File)) -> bool {
    let start = Instant::now();
    let mut pending = VecDeque::from([PathBuf::new()]);
    let mut directories = 1;
    let mut entries = 0;
    let mut complete = true;
    while let Some(path) = pending.pop_front() {
        if stop.load(Ordering::Acquire) || start.elapsed() >= SCAN_TIME {
            return false;
        }
        let Ok(dir) = files.directory(&path) else {
            complete = false;
            continue;
        };
        visit(&path, &dir);
        let Ok(reader) = fs::Dir::read_from(&dir) else {
            complete = false;
            continue;
        };
        for entry in reader {
            entries += 1;
            if entries > MAX_ENTRIES || start.elapsed() >= SCAN_TIME || stop.load(Ordering::Acquire)
            {
                return false;
            }
            let Ok(entry) = entry else {
                complete = false;
                break;
            };
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if name == "." || name == ".." || hedit_core::folder::excluded(name, true) {
                continue;
            }
            let kind = match entry.file_type() {
                FileType::Unknown => fs::statat(&dir, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)
                    .map(|stat| FileType::from_raw_mode(stat.st_mode))
                    .unwrap_or(FileType::Unknown),
                kind => kind,
            };
            if kind != FileType::Directory {
                continue;
            }
            let child = path.join(name);
            if files.path.join(&child) == files.state {
                continue;
            }
            if directories >= MAX_DIRECTORIES || Files::relative(&child).is_err() {
                complete = false;
                continue;
            }
            directories += 1;
            pending.push_back(child);
        }
    }
    complete
}

fn run(files: &Files, signal: &Signal) {
    #[cfg(target_os = "linux")]
    native::run(files, signal);
    let mut previous: Option<BTreeMap<PathBuf, Stamp>> = None;
    let mut previous_mode = WatchMode::Starting;
    while !signal.stop.load(Ordering::Acquire) {
        let mut stamps = BTreeMap::new();
        let mut readable = true;
        let complete = scan(files, &signal.stop, |path, dir| match dir.metadata() {
            Ok(meta) => {
                stamps.insert(
                    path.to_owned(),
                    (meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec()),
                );
            }
            Err(_) => readable = false,
        });
        let mode = if complete && readable {
            WatchMode::Polling
        } else {
            WatchMode::Limited
        };
        if mode == WatchMode::Limited || previous_mode != mode || previous.as_ref() != Some(&stamps)
        {
            signal.publish(mode);
        }
        previous = Some(stamps);
        previous_mode = mode;
        thread::park_timeout(POLL_INTERVAL);
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use rustix::{
        fd::{AsRawFd, OwnedFd},
        fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags},
    };
    use std::mem::MaybeUninit;

    fn install(files: &Files, stop: &AtomicBool) -> Option<OwnedFd> {
        let fd = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).ok()?;
        let mask = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVE
            | WatchFlags::MOVE_SELF
            | WatchFlags::DELETE_SELF
            | WatchFlags::ONLYDIR;
        let mut installed = true;
        let complete = scan(files, stop, |_, dir| {
            // Resolve the already opened directory. Never ask inotify to walk a
            // mutable workspace path or a symlink supplied by a workspace.
            let path = format!("/proc/self/fd/{}", dir.as_raw_fd());
            installed &= inotify::add_watch(&fd, path.as_str(), mask).is_ok();
        });
        (installed && complete).then_some(fd)
    }

    fn drain(fd: &OwnedFd) -> Result<(bool, bool), rustix::io::Errno> {
        let mut bytes = [MaybeUninit::uninit(); 8192];
        let mut reader = inotify::Reader::new(fd, &mut bytes);
        let mut changed = false;
        let mut rebuild = false;
        for _ in 0..MAX_ENTRIES {
            let event = match reader.next() {
                Ok(event) => event,
                Err(rustix::io::Errno::AGAIN) => return Ok((changed, rebuild)),
                Err(error) => return Err(error),
            };
            let flags = event.events();
            let directory = flags.contains(ReadFlags::ISDIR);
            if event.file_name().is_some_and(|name| {
                name.to_str()
                    .map_or(true, |name| hedit_core::folder::excluded(name, directory))
            }) {
                continue;
            }
            changed = true;
            rebuild |= directory
                || flags.intersects(
                    ReadFlags::QUEUE_OVERFLOW
                        | ReadFlags::IGNORED
                        | ReadFlags::MOVE_SELF
                        | ReadFlags::DELETE_SELF
                        | ReadFlags::UNMOUNT,
                );
        }
        // A continuously full event queue requires a bounded rescan too.
        Ok((true, true))
    }

    pub(super) fn run(files: &Files, signal: &Signal) {
        let Some(mut fd) = install(files, &signal.stop) else {
            return;
        };
        signal.publish(WatchMode::Native);
        while !signal.stop.load(Ordering::Acquire) {
            // Coalesce bursts before publishing one generation to the editor.
            thread::park_timeout(Duration::from_millis(150));
            let Ok((changed, rebuild)) = drain(&fd) else {
                return;
            };
            if rebuild {
                let Some(next) = install(files, &signal.stop) else {
                    return;
                };
                fd = next;
            }
            if changed {
                signal.publish(WatchMode::Native);
            }
        }
    }
}
