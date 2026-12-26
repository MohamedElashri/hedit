# hedit developer guide

Build, test, and release hedit. Features and shortcuts live in the
[user guide](USER_GUIDE.md), which is also bundled as offline help.

## Build and install

Requirements: Rust 1.99+, C compiler, Git, GNU Make, Python 3.11+. CI pins
Rust 1.99.1 and Python 3.12. Linux needs X11/Wayland and OpenGL at runtime,
without their development headers. The UI is native Rust; no webview or Node.js.

```sh
make dev
make run ARGS='--session-dir /tmp/hedit-dev'
make build
make install                         # Linux: ~/.local; override PREFIX or DESTDIR
cargo build --locked --workspace --no-default-features  # omit terminal and Zig
cargo build --release --locked -p hedit-remote
```

`make dev` and `make build` include the PDF viewer worker. On macOS these
commands run on Apple Silicon and require Xcode tools.
Plain Cargo builds include the worker when `HEDIT_BUNDLED_PDF` points to a
[staged worker and manifest](docs/extensions.md#package-the-pdf-viewer).

Default builds include the opt-in terminal. Ghostty needs Zig 0.15.2; Cargo finds
it or installs an isolated copy under `target/ghostty-toolchain` (`RUNNER_TEMP` in
CI). Override with `ZIG` or select the setup interpreter with `PYTHON`. First setup
needs network access and pip. Offline builds can supply `GHOSTTY_SOURCE_DIR` and
`GHOSTTY_ZIG_SYSTEM_DIR`; see the [bindings build instructions](https://github.com/Uzaaft/libghostty-rs#building).

The launcher returns once the window is ready. It opens the session's
`hedit.log` as a regular file before reading stdin. The child writes diagnostics
there. Isolate GUI tests with a fresh session and temporary XDG config, data,
cache, and state roots.

## Build storage and cleanup

Development and test builds keep file/line backtraces and disable incremental
compilation to limit disk growth. Full variable/type debugging is opt-in:

```sh
make dev
make run PROFILE=debugging
make dev SHARED_BUILD=1
```

`SHARED_BUILD=1` shares Cargo intermediates in the primary checkout's
`target/cargo-build/` across worktrees. Final executables, signed helpers, test
fixtures and reports stay in each worktree. Cargo serializes builds that use the
same cache. Use the same toolchain, profile and feature set to maximize reuse.
For direct Cargo commands, set `CARGO_BUILD_BUILD_DIR` to the path printed by
`python3 scripts/build-storage.py shared-dir`; avoid sharing the entire target
directory, which also contains worktree-specific fixtures and reports.

```sh
make build-space                              # All registered worktrees
make clean-incremental                        # Keep compiled dependencies
make clean-dev                                # Discard dev/test compiler output
make clean-release                            # Discard release output
make clean                                    # Both, in the current worktree
make clean-worktrees                          # Preview all compiler output
make clean-worktrees CLEAN_KIND=incremental APPLY=1
make clean-worktrees APPLY=1                   # Discard all worktree compiler output
make clean-shared APPLY=1                      # Discard shared intermediates
```

Cleanup retains downloaded toolchains, diagnostics/fuzz/recovery evidence, release
validation downloads, source and installed files. It refuses busy Cargo profiles
and symlinked cleanup directories. Broad cleanup defaults to a preview. Explicit
external caches can be inspected/cleaned with `scripts/build-storage.py --target-dir`.
Plain `cargo clean` still removes the entire target tree, including those retained
tools and reports. Review retained validation directories separately when retiring
an investigation; they are not automatically deleted.

Disabling incremental compilation trades some edit/rebuild speed for disk space.
Use `CARGO_INCREMENTAL=1 make dev` when that cache is worthwhile, then clear it
afterwards. Routine editor builds use the host architecture. `make macos`
builds the Apple Silicon release. Prefer focused crate tests while iterating,
and run the full platform checks before submitting application changes.

## Checks

Run `make static`, `make clippy`, and the test target for your platform before
submitting changes. On Linux, `make ci` also verifies release packaging and
installation. Use `make test-macos` on macOS; the Windows workflow runs native
MSVC tests and portable-package checks.
CI runs for pull requests and pushes to `main`; use workflow dispatch to
validate another branch before opening a PR. Release workflows retain their
required platform checks.

| Command | Scope |
| --- | --- |
| `make static` / `make lint` | Formatting, docs, policy, script syntax; lint adds workspace Clippy |
| `make test` | Linux workspace, patched renderer, installer/package tests |
| `make test-scripts` | Offline toolchain and package tests on Linux/macOS |
| `make test-renderer` | Patched egui/epaint tests |
| `make test-remote` | Headless helper and recovery tests |
| `make test-remote-live` | Disposable SSH, crashes, reconnects; requires `sshd` |
| `(umask 077 && cargo test --locked --no-default-features)` | Without terminal support on Unix, with private session fixtures |
| `make test-macos` | macOS-applicable tests |
| `make workflow-lint` | Actions checks; requires `actionlint` |
| `make help` | Targets and overrides |

Ignored tests are profiles, native checks, or preview exports; read their ignore
reasons. Keep timing runs separate from builds/heavy I/O. Headless frame timings
are not display latency. To reproduce the CPU profiles for 1/100/1,000 tabs,
40,000-line documents, long lines, selections, and split panes:

```sh
cargo test --locked --release --bin hedit profile_workspace_interaction -- --ignored --nocapture --test-threads=1
```

Record the date, hardware, OS, toolchain, and build alongside results. Report these as warm
CPU frame measurements; use the native diagnostics below for CPU/GPU traces.

### Screenshots

On Linux/macOS, install OpenSSH server/client/keygen and FFmpeg, then run:

```sh
python3 scripts/export-readme.py --work-dir /path/to/private/hedit-images
```

Use a private fixture parent on a supported durable filesystem, as for the live
SSH tests below; `HEDIT_REMOTE_LIVE_DIR` also selects it. `CARGO` can select a
toolchain, and `--output-dir` previews outside `docs/images/`. The script builds
the helper and terminal-enabled editor tests, starts a loopback-only SSH server
with disposable keys, exports the gallery, and removes the SSH fixture.

Images render real app frames from an Atlas sample project. The recovery demo
checkpoints an open note, drops the app, and verifies its text and title after
restoring the session from disk. SSH uses
host durability receipts and ephemeral documents. Keep these assertions and
inspect all exported images, the animation, and the README layout. Keep personal
paths and workspace content out of fixtures.

### Native frame diagnostics

Set `HEDIT_NATIVE_TRACE_FILE` to an absolute private path in an isolated editor;
`scripts/summarize-native-trace.py FILE` groups the numeric samples by input type.
Tracing is opt-in, bounded, asynchronous, and excludes keys, text, paths,
clipboard, terminal output, and SSH diagnostics. GPU drawing excludes presentation
and display latency. Keep collection/file I/O off the UI thread.

### Desktop accessibility

The Linux and macOS builds use eframe's AccessKit bridge. Let the desktop
request the accessibility tree. Only headless tests call `enable_accesskit`
directly. The editor exposes the loaded page of a large file.

Run the focus and naming checks with the native tree consumer.

```sh
CARGO_BUILD_JOBS=4 cargo test --locked --no-default-features --bin hedit -- accessibility_tests:: regression_tests::
```

For a Linux desktop check, use a temporary profile, a synthetic document
and Orca on a private D-Bus session. Open Find, then Settings and Notifications.
Check the names of all three inputs. Escape should return to the opener.
Edit the file, press Ctrl+W and check that the dialog names the document.
Tab from Save to Discard to Cancel. Cancel must return to the edited text.
Repeat with accessibility enabled after launch. Keep screen reader logs
private because they can include document contents.

For speech checks, start Orca with speech enabled before launching hedit.
Use a private PulseAudio null sink and monitor that sink for playback.
Check both the words Orca sends to Speech Dispatcher and non-silent audio
on first focus. With the terminal enabled, switch between two shells.
Expect one title per switch. The Linux terminal exposes only the selected
tab title as readable text. Never include shell input or output.

### Linux input methods

The source editor paints the input method's pending text separately from
the document. Only the commit enters the regular editing path. A cancelled
composition must leave the selection, Undo and saved draft unchanged.
Run the headless checks with

```sh
CARGO_BUILD_JOBS=4 cargo test --locked --no-default-features --bin hedit -- rtl_tests accessibility_tests
```

In an isolated X11 session, start IBus with XIM enabled and launch the
editor with `XMODIFIERS=@im=ibus`. Use a file containing a literal tab
between `alpha` and `beta`. Repeat the editing check on a file over 2 MiB.

1. Select the first two characters. Press Ctrl+Shift+U, type `e9` and
   cancel with Escape. Check the original selection and text. Repeat with
   Enter, then Undo and Redo once each. Verify the clipboard, AT-SPI text
   and saved bytes. The tab occupies one accessible character.
2. With Wubi, cancel a candidate and then commit a phrase. One Undo should
   restore the original text. Check direct commits without preedit, Arabic,
   a combining mark and a supplementary character.
3. Type a normal character and start composing again. Use the pointer to
   move the caret, change tabs, open Find, save or quit in separate trials.
   Verify only committed edits survive a restart and Undo starts fresh.
4. Repeat cancellation, commit, Undo, focus transfer and a clipboard check
   on native Wayland. Verify the compositor uses text-input-v3 and that
   the window is a native Wayland client. Use temporary profiles for the
   compositor, input method and editor.

### Large-file opening

Keep egui as the desktop frontend and the paged document as the source
of truth. A widget only needs the active page. Opening a large file at
the start must not require decoding, indexing or copying the entire file.
Test a replacement frontend against the same engine and editing workload
before committing to a port.

The [Linux GUI comparison](docs/linux-gui-comparison.md) records the
editing checks, measurements and limits of the Slint experiment.

The editor splits large pages at paragraph boundaries. For runs of at
least 4096 printable ASCII bytes in bundled Hack, epaint shapes the 95
printable characters once per run and reuses their metrics. The renderer
test compares every pair against full shaping, including fractional
spacing and wrapping. Keep that test when updating the bundled fonts.
Other fonts and scripts still use full shaping.

Plain unwrapped ASCII blocks defer triangles for rows shorter than 512
glyphs or at least 16,384 glyphs. Intermediate rows keep their spatial
index. Materialize a deferred row before mutating its vertices. Keep
deferred and ordinary layouts separate in the paragraph cache.

The GUI passes a path and optional location to a bounded open worker.
`Document::page_at_location` returns the page and its character cursor.
Line and column are one-based, with UTF-16 columns. `Page::cursor_at`
converts absolute document byte offsets. Keep these conversions in
`hedit-core` so frontends can use the same paged engine. Apply widget
edits through `Workspace::commit_page_edit` to preserve the edited page
if a local disk source changes.

`src/app/page_turn.rs` loads adjacent pages for wheel and Page Up/Down
navigation at the edge of a focused editor. A selection or another group
showing the same document disables automatic paging. Ignore stale results
when the document, revision, page, cursor, scroll position, or group changes.
For repeated line jumps, a paged document keeps 64 recent line starts
and up to 1,024 evenly spaced checkpoints from blocks already read.
It checks the source before and after each lookup and drops old offsets
on a revision change. The first jump can still scan the whole prefix.

Plain case-sensitive Find on a paged document uses the same block reader
in both directions. Next stops at the requested match. Previous counts
all matches and wraps to the last one if needed. Both check cancellation
between blocks. Regex, whole-word, case-insensitive and selection-only
queries still use a temporary snapshot for matches across boundaries.

To time the engine separately from the desktop, run the following command
with a file size in MiB. The example uses temporary files, verifies each
jump and search, and times two draft snapshots. The first protects the
original file. The second follows 256 adjacent single-character edits.
It reports new recovery files and checks both drafts before saving and
reopening the file. Allow three times the file size in free space.
Snapshot timings exclude session manifest publication and the GUI.

```sh
CARGO_BUILD_JOBS=4 cargo run --locked --release -p hedit-core --example large_file -- 1024
```

To exercise Linux file cloning, set `TMPDIR` to a private directory on
a filesystem with reflink support. Check for a successful `FICLONE` and
`fsync` on the same recovery file in a separate traced run.

```sh
strace -y -e trace=ioctl,fsync target/release/examples/large_file 100
```

On Linux, use Xvfb, xauth, dbus-run-session, xdotool and xclip for a
repeatable comparison. Build without the optional terminal to avoid its
first-launch prompt. Allow space for two temporary files of the largest
size and for each editor's private data.

```sh
CARGO_BUILD_JOBS=4 cargo build --locked --release --no-default-features --bin hedit
python3 scripts/bench-large-open.py --editor target/release/hedit --sizes 100 1024
```

Add a second `--editor /path/to/binary` to alternate two editors that
accept a file path and use the same selection shortcuts. Each trial uses
a new profile and private display. The first file starts the process.
The second must open in the same process. `--launch-only` skips the second
file. `--verify-edit` also replaces the first line and verifies Undo.
`edit_copy_retries` counts how often the script had to repeat the selection
and copy shortcuts before it saw the new first line.

Use `--long-lines` for 1 MiB records after the marker. To measure typing
in hedit, use `--launch-only --trace-typing` in a separate run. It sends
24 characters, verifies the result via the clipboard and reports the median
and 95th percentile CPU time from each input batch to paint. Linux
`peak_mib` and `typing_peak_mib` are process high-water marks at first copy
and after typing respectively. Both include startup. Check the
frame count for batching. Display latency is outside this measurement.
If inputs share a frame, repeat with `--typing-interval-ms 450` on both
builds. Report the two workloads separately. A batch time cannot establish
the 95th percentile for individual keys.
Add `--inside-record` to type into the next line instead of the short marker.
For example, to test typing inside a line larger than one page, run

```sh
python3 scripts/bench-large-open.py --editor target/release/hedit --launch-only --trace-typing --long-lines --inside-record --sizes 100
```

Add `--atspi` to activate Linux accessibility in the private D-Bus session.
Use a Python interpreter with PyGObject and the Atspi 2.0 bindings, plus
`gdbus`. After timing the first copy, the script checks the focused editor
and compares its accessible text with the full fixture up to 2 MiB or the
first loaded page for larger files. This measures the accessibility bridge
without running a speech synthesizer.

```sh
/usr/bin/python3 scripts/bench-large-open.py --editor target/release/hedit --atspi --launch-only --trace-typing --sizes 2 100
```

Time runs from process launch through a successful keyboard copy of a
unique first line, including polling and clipboard overhead. Fixtures are
freshly written plain UTF-8 logs with a warm filesystem cache. Peak RSS
is the window process high-water mark at first copy, cumulative across
both opens. Measure full-file search, deep jumps and saving separately.

## Code map

| Area | Location |
| --- | --- |
| Shared document/filesystem/search/Git/build engine | `crates/hedit-core/` |
| SSH transport, worker, journal, path isolation | `crates/hedit-remote/` |
| Shared Lua runtime and native sandbox adapters | `crates/hedit-plugin/` |
| Scoped workspace/service broker and confined native LSP host | `crates/hedit-broker/` and [broker contract](docs/plugin-broker.md) |
| PDF viewer and worker | `src/app/pdf_viewer.rs`, `extensions/pdf/`, and `crates/hedit-protocol/src/viewer.rs` |
| Sessions, settings, syntax, editing, updates | `src/` |
| Native frame loop and feature panels | `src/app.rs`, `src/app/` |
| Integration tests and SSH workspace driver | `tests/`, `tests/support/` |
| Renderer patches and Ghostty build integration | `vendor/` |
| Packaging/installers/toolchain setup | `scripts/`, `packaging/` |

The editor re-exports engine modules; the helper does not link the GUI. Commands
share `Command` in `src/app/commands.rs`: add labels, availability, execution, and
input dispatch together. Register new dialogs in `opens_window` and `Overlay`
for consistent focus/Escape. Help resolves only explicitly bundled documents.

## Local session recovery

`src/session.rs` checkpoints open tabs and unsaved content. Clean local files
reopen from disk. Undo and redo live in the running document. Older closed
drafts migrate to open tabs, and a legacy clean copy becomes a draft if its
disk version changed or disappeared. Preserve the previous manifest and any
unrestored recovery sources on failure. Save the split layout with the
session and remap document IDs on restore. Single-group layouts use the
open tab order and cursor positions directly. Read older layouts from
GUI preferences only when a session has no layout.

Restore project ownership from the same manifest as the tabs. The project
path in window preferences only identifies which settings can be reused.
Leave the project detached after a fallback or incomplete restore so the
next checkpoint cannot overwrite a more complete private project snapshot.

In `src/app/close.rs`, keep the live draft until the private project snapshot
and session checkpoint have recorded an explicit discard. Local closed-file
history holds the last 10 distinct paths. Reopen reads the existing file into
a new document. Quitting checkpoints the open tabs. SSH workspaces use the
host journal and their own closed documents.

The piece table combines adjacent typing into runs of at most 4 KiB.
Each edit still gets its own undo step. Checkpoints share immutable sources
with the editor and can reuse private copies referenced by the previous
manifest for tabs that remain open. Check the stored file identity, size
and modification time before reusing those copies. Keep the original data
sync and directory sync steps when changing how many files are written.

## Rules to keep

- **Preserve text.** Test failed saves/checkpoints and recovery; keep corrupt or
  ambiguous data for inspection. Publish saved state only after durable file
  replacement and parent-directory sync.
- Keep storage/scans/process work off the UI thread. Bound queues/caches/snapshots
  and reject results after relevant document, revision, selection, pane, or
  project changes. Layout indexes stay in memory.
- Preserve Unicode, CRLF, RTL selection, wrap affinity, and pane focus. Compare
  optimized layout/cursor/mesh paths against reference behavior.
- Terminals stay opt-in; hidden tabs drain output, disabling/quitting ends shells.
  Shell input wins over editor shortcuts; RTL display preserves logical copying.
- Keep Markdown native/bounded, with guarded local media, no automatic network
  loads, source spans, accessible links, and shared selection/layout geometry.
- Document dependency patches/licenses. Ghostty's wrapper changes only a
  build-local SDK view, never installed Apple tools. Changes to compiler selection
  or wrappers require `scripts/test-zig-setup.py` and `scripts/test-run-zig.py`.

## Lua extension architecture and testing

The extension platform uses one Lua 5.4 engine and small native sandbox adapters.
The [author overview](docs/extensions.md) routes authors to the editing,
provider and scoped-service contracts. Host integration lives in
`src/app/extensions/`. The [threat model](docs/extension-security.md) defines
authority, platform enforcement, resource limits and residual risks.

| Component | Responsibility |
| --- | --- |
| `hedit-plugin/runtime` | Fresh Lua workers, restricted libraries, invocation limits, pipe delivery, cancellation and reaping |
| `hedit-plugin/sdk`, `service`, `broker` | Editing, provider and continuation contracts |
| `hedit-plugin/sandbox`, `tool` | Lua/native process confinement and resource supervision |
| `hedit-protocol` | Shared bounded codecs; parsing alone creates no authority |
| `hedit-broker` | Reviewed workspace/network/native effects, recoverable edits and persistent LSP ownership |
| Editor extension modules | Installation, consent, previews, save bindings, scheduling and native result UI |

The parent establishes isolation before delivering text, and workers verify
their confinement before reading a request. Each callback uses a fresh Lua VM.
Scoped callbacks request typed broker operations; Lua has no ambient filesystem,
network, process or editor-internal access. A native LSP process can persist
within its approved source/document lifetime and finite budgets.

Worker failures carry fixed status codes; arbitrary Lua errors and native
stderr do not reach the editor. Authorization and command workers publish their
results before waking the event loop. The UI never waits for plugin IPC,
filesystem/network work or process termination. Consent is bound to reviewed
source bytes and capabilities; publication and effects recheck current policy
and document identity.

On macOS, `make dev`, `make build` and `make run` prepare the signed Lua helper.
After a custom Cargo build, run:

```sh
python3 scripts/macos_plugin_helper.py --editor target/debug/hedit
```

Packaging signs the nested helper before the containing app. Windows workspace
builds include the adjacent headless worker. Native JSON reference tools and
offline author resources are included in every platform package; see
[distribution resources](#packaging-and-releases).

| Check | Command |
| --- | --- |
| Lua/native confinement and supervision | `cargo test --locked -p hedit-plugin` |
| Shared wire codecs | `cargo test --locked -p hedit-protocol` |
| Scoped authority, recovery and real native effects | `cargo test --locked -p hedit-broker` |
| Confined JSON formatter/project LSP | `cargo test --locked -p hedit-json-tools` |
| Editor consent, providers, previews and Save | `cargo test --locked --bin hedit app::extensions` |
| Author fixtures and signed distribution | `cargo test --locked --test lua_plugin_runtime --test plugin_sdk --test plugin_distribution` |
| Save conflicts and access restrictions | `cargo test --locked --test save_security` |

CI runs native tool probes on macOS, Linux x86-64/ARM64 and Windows x64/ARM64.
The Windows Lua workflow also executes the shipped example from an extracted
package. `HEDIT_LUA_TEST_WORKER` selects a worker only in tests; production ignores
it. Follow the [broker validation guide](docs/plugin-broker.md#external-tools-and-validation)
for isolated timing runs and extracted-package acceptance. Interactive desktop
smoke tests still cover presentation, clipboard, dialogs and accessibility.

## SSH architecture and testing

Managed SSH connections use a bounded bootstrap before opening the RPC transport.
The client probes UID, home, OS, and architecture with the same restricted OpenSSH
options as RPC; root accounts are rejected before setup writes anything. Native
packages include `hedit-remote`; cross-platform clients fetch an exact-version
standalone helper and verify its signed release checksum before uploading. The
client uses a compatible GitHub CLI when installed and can fetch a separately
pinned verifier for supported platforms.

For cross-platform development before a tag is published, build the remote
helper from the editor's checkout for the target host. Place it next to the
editor in `ssh-helpers/hedit-remote-<version>-linux-<arch>` or
`ssh-helpers/hedit-remote-<version>-macos-aarch64`. These local files have
the same trust as the editor installation. The host checks both the package
and setup protocol versions before installing a helper. Use a new version tag
when shipping a protocol change so its signed assets can be fetched by that build.

Published Linux helpers use static musl targets so remote hosts do not need
a matching glibc. Release publication requires all three standalone helpers
and their signed checksums in addition to the editor packages.

The helper's `setup` command installs atomically under
`~/.local/share/hedit/remote/<version>/<os>-<arch>/hedit-remote` with mode 0700.
Descriptor-relative, no-symlink checks validate ownership and mutable ancestors;
an install lock serializes concurrent setup. Recovery directories remain under
`~/.local/state/hedit/remote/<workspace-sha256>` across helper upgrades. Temporary
uploads use private directories under the same account's home and are removed
on completion. No sudo, package manager, or remote download command is used.

[User setup and limits](USER_GUIDE.md#ssh-remote-workspaces). Each connection owns
a native window. Remote documents are memory-backed/ephemeral; local recovery
rejects them and launch metadata excludes content/tool output. Recovery, undo,
and workspace metadata belong to the host.

Remote Explorer discovers concrete aliases with a bounded read-only parser in
`crates/hedit-remote/src/ssh_config.rs`; OpenSSH resolves the selected alias at
connection time. A zero internal port means inherit config; an explicit CLI port
must be nonzero. Local `ssh-workspaces.json` holds connection metadata only.

Keep pinned host keys at every hop, explicit execution trust and reconnect trust
reset. Linux/macOS clients can opt into verified config jump hosts and
connection-owned loopback TCP forwards. Ordinary helper/tool connections disable
multiplexing; forwarding uses its own private control socket and is torn down
with the connection. Arbitrary ProxyCommand, reverse/dynamic forwarding and
workspace-provided SSH configuration remain forbidden. Interactive credentials
travel through the GUI askpass pipe and are never persisted. Validate paths with
descriptor-relative, no-symlink operations; remote identities never grant local
filesystem access.

Writer epochs fence old clients; receipts bind session, sequence, and revision.
Replay deduplicates committed edits. Transport failures get at most five retries
with exponential delays; explicit disconnect cancels retries. Replayed edits must
be skipped when their original queued work is consumed. Validate durability
receipts before removing pending edits. Reconnect never repeats takeover.
Preserve pending edits across disconnects;
fail closed on conflicts/quotas. Never blindly retry uncertain saves/mutations.
UI metadata checkpoints must not wait on a document mutex held by an SSH job.

The live harness uses disposable keys, private state, pinned loopback hosts, and
`tests/support/remote_workspace_probe.rs`. Test drivers never ship. Fault helpers
use a separate target directory and refuse release builds.

```sh
make test-remote-live
HEDIT_REMOTE_LIVE_DIR=/private/disk/hedit-tests make test-remote-live
```

After building the live-test artifacts, run the candidate workload with a
loopback profile before testing a real SSH host.

```sh
python3 scripts/test-remote-live.py --fault-binary target/remote-fault-tests/debug/hedit-remote \
  --test test_candidate_mixed_load_timings --rtt-ms 100 --bandwidth-mbps 20 \
  --require-latency-budget
```

Omit the bandwidth limit for the unlimited profile. Use 0, 50, 100, or 150 ms
to compare delays. The proxy binds only to loopback and needs no traffic-control
privileges. The fixture measures warm restore through the first editable buffer,
the portion after the helper's authenticated Hello, and edit durability while
folder Search and a PTY use the workspace session. It also checks that five
restores use five SSH authentications after the two fixture setup connections.
Apply the budget switch at 100 ms RTT to check 1,500 ms for the restore after
Hello and 350 ms from edit enqueue to the durable receipt, both at p95.

Default fixtures use `target/rl`. Choose a short, durable filesystem path:
ext-family/XFS/btrfs/ZFS on Linux, APFS on macOS; `/tmp` only if disk-backed.
Mutable ancestors require safe ownership/permissions; writable shared ancestors
need the sticky bit. A private child cannot fix an unsafe checkout. Do not weaken
production checks or change shared permissions to make fixtures pass.

Real-host tests use selected non-root accounts, private temporary workspaces,
pinned keys, and agent authentication. Stop only test-owned jobs; remove their
state/locks afterwards. Agent approval must complete within startup's 15 seconds.
Durable-RPC timings include host commits and network trips, not display latency.

## Workbench navigation

Sidebar selection is independent of the editor surface. A Git review is a
reusable transient tab, not a document or recovery buffer. Folder search owns
its query/options separately from in-document Find. Search result grouping is
cached by result generation, context and collapsed files; only visible rows are
painted. Hidden sidebars retain state and accept pending results, but do not
schedule Git refreshes or render their contents.

The optional activity bar uses existing commands and workspace state. Hiding it
restores the text workspace switcher. Distraction-free mode hides both without
changing their saved preferences. Shared UI metrics scale status and terminal
headers independently of document and terminal content. Refresh stored built-in
palettes only when every color matches an old default; preserve custom colors.

### Shared bottom panel

`src/app/workbench_panel.rs` owns the shared bottom region; Problems, Output and
Terminal select one content renderer. Visibility flags never own worker lifetimes.
Build and PTY polling run independently of layout, so hidden tabs drain output
and report completion. Only the selected tab performs layout. Output line ranges
and formatted language diagnostics are cached until their source changes; rows
are virtualized. Switching away clears terminal composition and shortcut prefixes
without replacing the PTY or touching editor undo.

### Panel focus state

`workbench_panel::State` records the last visible tab and maximize flag.
The resizable panel and maximized panel have separate egui sizes. Both
use the same widget IDs so filters keep focus when resizing. Hiding a
panel releases shell input without destroying sessions. Only explicit workbench
focus/toggle bindings cross the terminal input boundary; editor editing commands
remain shell input. Focusing the already selected group still returns keyboard
focus from the terminal.

### Group-local tabs

`src/app/panes.rs` stores document IDs and per-tab cursor/revision snapshots for each
stable group ID. `Workspace::open` remains the sole owner of document buffers;
groups never clone text or undo journals. Shared-tab closure detaches a view,
while the last reference uses the existing save/discard/recovery flow. Layout
reduction merges unique references. Restored legacy layouts place existing tabs
in the first group. Pending reads capture stable group identity as part of their
focus guard, and background results attach without redirecting input. Tab strips
reuse derived global title/location geometry and paint only visible tabs.

### Document navigation

`src/app/document_navigation.rs` derives breadcrumbs from paths without filesystem
queries and retains at most four groups of metadata. The optional Outline reuses
the revision/path-checked native symbol cache. It requests no work while hidden,
skips paged and >2 MiB snapshots, uses a worker above 64 KiB and virtualizes up to
500 result rows. It starts no language server. Outline filter focus follows the
same Escape handoff as persistent Search.

### Explorer selection and decorations

`explorer` owns the roving tree focus, bounded type-ahead and tokened inline
entry drafts. Filesystem actions use existing folder helpers and checkpoint
before rename, then apply the existing path-retargeting event. Failures keep the
name/error in the inline field. Tree cache keys include compaction and draft
locations; incomplete, symlink and branching listings never compact. Rendering
registers only viewport rows; row selection does not clone document contents.

Git decorations use a single cancellable background status query at a time and
coalesce invalidations at a one-second minimum interval. Local status avoids
history/branch/remotes queries; host queries reuse the bounded existing snapshot
RPC. Root/file/path budgets bound the map. Known Git metadata directories join
the existing native watcher; their writes invalidate badges without discarding
working-tree filename caches. Diagnostic counts reuse an invalidated immutable
summary of current diagnostics, including source removal and malformed-range
checks. Hidden Files views do not start decoration work.

### Shortcut resolution

`shortcut_preset` resolves personal bindings before the optional common-command
preset, then suppresses defaults whose keys or chord prefixes are claimed. Its
cache rebuilds only when the preset or personal bindings change. Menus, palette,
settings, chords and terminal routing share that result. Context routing still
restricts shell and settings input; `editor_only` applies to chords as well as
single keys. Keep local-only availability in `Command::requires_local` so menus
and execution agree for SSH workspaces.

### Native workspace watching

`workspace_watch` owns one coalescing configuration mailbox and one worker. Native
non-recursive watches are capped at 1,024 directories; breadth-first discovery
also has time and path-memory limits and does not traverse symlinks. Root and
open-file parents retain atomic-save and root-recreation events. The worker
installs replacement watches before dropping the prior set, rejects old epochs
and rescans topology at most once a second. Data events increment an atomic
counter instead of queueing paths. UI invalidation settles for 180 ms with a
one-second maximum delay; a stopped or limited watcher retains explicit/focus
refresh. File contents use the existing conflict/reload/save guards.

### Notification history

`src/app/notifications.rs` keeps up to 128 entries and 256 KiB of messages per
window. The log archive holds up to eight snapshots and 8 MiB total.
`notifications/ui.rs` renders the alert strip, current issues, and history.

Publish worker results when they arrive, with the original operation or
workspace scope. Check action scope again on click. Successful saves and
checkpoints resolve their retries. Replaced work moves to history, where its
captured output stays available until eviction.

## Settings UI

`src/app/settings_browser.rs` contains searchable preference metadata and validated
controls. Keep every persisted user preference discoverable by its JSON key;
complex editors link to their category. Onboarding bookkeeping is excluded.
Search and Modified filters share the same catalog, and reset uses the serialized
default value so optional formatting rules retain their inherit/true/false states.
Validate edits before applying them and preserve text drafts while focused or
invalid; otherwise list separators disappear while users type. User settings and
host-side server configuration have distinct scope and save behavior.
Preference writes must fit each file's reload limit. Write only changed key
binding, snippet and macro files, and preserve unreadable files until repaired;
fallback defaults are not permission to replace corrupt data.

Keep both category navigation and content scrollable inside the viewport, with
search and the footer outside those scroll regions. Measure header controls and
category widths using the current UI font, and reserve space for a wrapped footer.
Category arrow keys belong to the focused navigation list, never a text field.
Font choices share the asynchronous installed-family inventory and validate via
the settings catalog. Keep invalid drafts and field focus when drawing flat rows.
The minimum-window and
pointer-reset tests cover geometry and interaction. The ignored
`export_settings_browser` test exports previews to `HEDIT_PREVIEW_DIR`.

### Scoped settings and formatting sources

`settings_scope` hosts the existing project GUI/JSON draft in Preferences. Scope
switches retain the draft, and Save checks the original settings fingerprint and
dirty project-file buffers before merging unknown JSON keys. Formatting provenance
uses the same resolver as open/save, with source allocation enabled only for the
inspector. A single background worker resolves the visible file; context keys reject
stale results and an explicit refresh rereads external EditorConfig changes.

## Language-server architecture and tests

`crates/hedit-core/src/language_server/` owns the server catalog, managed package
receipts and locks, bounded stdio JSON-RPC client, position conversion, and
workspace service. `src/app/language_servers.rs` connects the native manager,
Problems panel, and guarded editor results; `auto_complete.rs` merges LSP choices.
The manager is also used by the headless `--lsp` commands.

Every workspace has a bounded worker mailbox. Filesystem/process/network work
runs there; it does not use the editor's blocking job flag. Shared installation
leases prevent changes while another window owns a server. Installs verify
upstream digests, stage/extract with path and size limits, then atomically publish
an exact receipt. Keep external executable ownership separate from managed files.
Multiple servers may own the same document. Route each request by supported and
enabled feature, descending priority, then server ID. The eight-session cap first
favors focused documents, then server priority, and starts selected sessions in
that order. Keep diagnostics keyed by server/project as well as path, and clear only the affected source. Launch environment, arguments, root
markers, initialization options, and runtime settings are separate persisted
controls. Missing initialization options retain compatibility with older settings.
Catalog presets include external-only servers; an empty repository forbids a
managed install. PATH detection runs on the host worker and never executes a probe.

SSH language workers live in the helper runtime and are tied to a bound connection,
writer epoch, and execution trust. Commands/snapshots use the existing bounded
upload/download protocol. Revocation and disconnect drop workers. Validate host
paths before enqueueing, map navigation URIs explicitly, and never fall back to
client filesystem access for remote results. Update both helper/client protocol
versions and the live harness together when changing the wire contract.

Normal tests use `crates/hedit-core/tests/support/fake_language_server.py` and
synthetic archives, without network or installed language servers:

```sh
cargo test --locked --workspace language_server
cargo test --locked -p hedit-remote language_
cargo test --locked -p hedit-core live_managed_server -- --ignored --nocapture
```

The last command is an explicit network smoke test: it installs verified upstream
rust-analyzer and clangd into temporary storage, starts real stdio sessions,
requests hover information, and removes the packages. It requires curl and the
relevant toolchains. `live_cached_native_installs_start_and_serve_language_requests`
also exercises real ty, Ruff, LuaLS and Tombi archives when `HEDIT_LSP_ASSET_DIR`
contains the official archives and GitHub release JSON; it still verifies every
archive against its upstream digest. Offline release snapshots cover native
asset selection on Linux, macOS and Windows. The disposable SSH suite additionally checks language-server
execution, Unicode navigation, large snapshots, registration ownership, and trust
revocation through the production bridge. Use `HEDIT_PREVIEW_DIR` with the ignored
`export_language_server_settings` test to inspect the native manager layout.
Terminal appearance uses a separate egui font family and optional color overrides.
Load terminal fonts off the UI thread with generation checks; preserve that family
when editor/fallback fonts change. Live style changes resize the existing PTY and
preserve its VT state, including application OSC color overrides. Reapply the
configured palette when a session is restarted.

### Problems catalogue

`src/app/language_servers/problems.rs` shares a bounded catalogue between Problems
and Explorer. Language publications and build parse generations invalidate the
catalogue. Filtered indices, source options and group rows are cached until the
catalogue, filters or active-file scope change. Layout virtualizes that row map;
it performs no server startup or filesystem reads. Navigation validates the
original language revision and negotiated position encoding before selecting an
editor location. Build locations retain their existing line/column open path.

### Reviewed language edits

`language_server/workspace_edit.rs` prepares text-only workspace edits on the
service worker. It resolves file identities inside the project root, validates
versions, positions and budgets, and uses synchronized text for unsaved files.
The SSH bridge maps prepared file paths through the existing workspace boundary.
The client never executes code-action commands or accepts unsolicited applyEdit.

`src/app/language_servers/refactor.rs` captures the originating editor group and
revision for the review. Apply preflights all sources, edits document clones
through normal Document history and then publishes buffers. Local preparation
failure leaves all original documents unchanged. Remote edits use existing host
journal transactions per file; completed edits remain visible if a later file
fails. Recovery checkpoints surround application.

## Linux release packages

On Ubuntu 24.04, install `rpm`, `dpkg-dev`, `desktop-file-utils`, `cpio`, `file`, and the
X11/Wayland client libraries. Run `python3 scripts/setup-appimage.py`, then
`make linux-packages`. Tools and the AppImage runtime are checksum-pinned; no
FUSE is required to build. `make package smoke` still checks the tarball alone.

`make smoke-linux-packages` checks metadata, payloads, checksums, AppImage
extraction/launch, and container install/upgrade/removal on Ubuntu and Fedora
(requires Docker). Release CI runs this on both native Linux architectures before
uploading any packages. AppImages bundle display clients and their license notices;
glibc and GPU drivers come from the host. Managed packages disable in-app replacement.

## macOS builds

On Apple Silicon, install Xcode command-line tools. Run the tests and package the app:

```sh
rustup target add aarch64-apple-darwin
make test-macos
make macos
```

The Apple Silicon app targets macOS 11+. Packaging verifies the ARM64 binaries,
signs the bundle, and checksums the ZIP. Default signing is ad hoc.
`--identity` on `scripts/package-macos.py` selects a Developer ID. CI checks the
shipped executable and signature. See the [macOS Phase 7 report](docs/macos-phase-7.md)
for native checks, measurements and remaining desktop coverage.

For desktop checks, set `HEDIT_CONFIG_DIR` and `--session-dir` to private
paths with mode 0700. Give the app process a temporary `HOME` and
`CFFIXED_USER_HOME` as well. On macOS, the file history and managed language
servers resolve their data directory under `HOME/Library/Application Support`.
The temporary home redirects both of those paths. Run all input, save, and
recovery checks against synthetic documents and inspect the test window's
accessibility tree. The application menu's Quit action uses the same
window close request as the red close button so hedit can finish recovery
before the process exits.

## Windows builds

Use x86-64 MSVC Rust and Visual Studio C++ tools for Windows 10+ with OpenGL:

```powershell
python scripts/package-pdf-viewer.py --build --output target/bundled-pdf
$env:HEDIT_BUNDLED_PDF = "target/bundled-pdf"
cargo build --release --locked --workspace
python scripts/package-windows.py --smoke
```

CI tests the workspace/renderers and extracted PE executable. Packages are
unsigned portable folders. Windows is an SSH client, not a helper host. Validate
dialogs, clipboard, scaling, accessibility, and window recovery on a desktop.

## Themes and branding

Themes are JSON under `themes/`; preserve schema fields and
[palette credits](assets/licenses/theme-palettes.md). Regenerate brand SVGs with
`python3 scripts/generate-brand.py`; keep `src/brand.rs` consistent. Asset
dark/light names describe their intended background.

## Documentation website

The [documentation site](https://melashri.net/hedit/) uses Nida with a local minimal
theme. The build splits the user guide and plugin references into web
pages without maintaining duplicate prose. Edit the original Markdown for shared
content, or `website/content/` for web tutorials. **Edit this page** links to the
canonical source. Release versions come from `Cargo.toml`.

Run `make test-docs-site docs-site` with the pinned Nida release installed. For a
local preview, run `nida serve --site target/docs-site` and open
`http://127.0.0.1:1702/hedit/`. Reassemble after source-guide changes. The Pages
workflow checks relevant pull requests and publishes only from `main`.
See [website maintenance](https://github.com/MohamedElashri/hedit/tree/main/website) for a checksum-pinned local generator,
source locations, and deployment details. Browser JavaScript lives only under
`website/static/js/`; the native editor has no frontend or Node build dependency.

## Packaging and releases

`make package smoke` checks the Linux archive, checksum, extraction, installation,
and executable. Ship guides, notices, assets, themes, and CUDA examples; exclude
test drivers/development scripts. `scripts/package_resources.py` defines the
offline documentation and extension examples shared by all three packagers and
`make install`. Keep package installers and tests aligned with that list.

1. Keep the editor and workspace crate versions aligned and update the lockfile.
   Release checks reject a mismatched core, SSH helper, or plugin worker version.
   Match README feature availability to the release downloads.
2. Run `make ci`, no-default-features/live SSH tests, native platform validation,
   and `RELEASE_TAG=vX.Y.Z python3 scripts/check-release.py --version-only`.
3. Group release notes under `### Added`, `### Changed`, and `### Fixed`.
   Omit empty sections. Review and save the notes in a GitHub draft for the
   version tag. The publish job preserves text from that draft. To use a dated
   entry in `CHANGELOG.md`, preview it with
   `RELEASE_TAG=vX.Y.Z python3 scripts/check-release.py --notes-file /tmp/hedit-notes.md`.
4. After review, commit and push the code, then create and push the version tag.
   When using draft notes, add the dated changelog entry after publication.

Release validation and packaging run in parallel. Once both succeed, the tag
workflow publishes Linux x86-64/ARM64 tarballs, DEB/RPM/AppImage packages,
an Apple Silicon macOS ZIP, and a Windows x86-64 ZIP with checksums and changelog notes.
Hyphenated tags are prereleases. Manual workflows build without publishing.

The release workflow signs the asset digests with GitHub artifact attestations.
The updater pins verification to that workflow and the exact release tag before
unpacking. It also checks asset checksums, archive paths, candidate versions, and
the macOS bundle signature. macOS swaps the whole bundle. Keep rollback and
checkpoint behavior intact.
The installer is served from `main` and can still select older signed universal
macOS archives when running on Apple Silicon.

## Provenance and license

The engine derives from [rsedit](https://github.com/goodappsstore/rsedit), commit
`63a9ee4966d3fe1cfcd7d4af70e963e10aa297ff`. Preserve its [MIT notice](LICENSE) and
all bundled font/dictionary/renderer/palette notices under `assets/`, including
the math color table's LPPL license. Workbench icons derive from pinned Microsoft
Codicons SVGs; preserve their CC-BY-4.0 license and attribution in
`assets/licenses/codicons-NOTICE.txt`. Their source revision and hashes are in
`assets/icons/codicons/provenance.json`. Icons use bounded, cached native SVG
rasterization and never depend on the selected text font.

Local patches: [Markdown](vendor/egui_commonmark/PATCH.md),
[Ghostty build](vendor/libghostty-vt-sys/PATCH.md). Text-renderer patches share row
meshes, bound viewport submission, and index cursor/glyph lookups. The editor
uses `FontsView::layout_editor_block` for incremental layout. For long, plain
unwrapped ASCII rows it keeps all shaped glyphs, records bounds in groups
of 128 and builds triangles at paint time for groups intersecting the clip.
Call `Row::materialize_mesh` before changing vertices directly. Keep the
geometry and cursor comparisons in `src/app/render_tests.rs` with these patches.
