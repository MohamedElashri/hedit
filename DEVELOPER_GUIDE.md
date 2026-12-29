# hedit developer guide

[Build](#build-and-install) · [Test](#checks) · [Find code](#code-map) ·
[Package and release](#packaging-and-releases) · [User guide](USER_GUIDE.md)

## Build and install

Use Rust 1.99+, a C compiler, Git, GNU Make, and Python 3.11+. CI pins
Rust 1.99.1 and Python 3.12. Linux needs X11 or Wayland and OpenGL at runtime.
Apple Silicon builds require Xcode tools.

| Task | Command |
| --- | --- |
| Build and run locally | `make dev` or `make run ARGS='--session-dir /tmp/hedit-dev'` |
| Optimized build | `make build` |
| Install on Linux | `make install` to `~/.local` by default. Override `PREFIX` or `DESTDIR`. |
| Omit the terminal and Zig | `cargo build --locked --workspace --no-default-features` |
| Build only the SSH helper | `cargo build --locked --release -p hedit-remote` |

| Build dependency | Setup |
| --- | --- |
| PDF worker | Included by `make dev` and `make build`. For plain Cargo set `HEDIT_BUNDLED_PDF` to the [staged worker and manifest](docs/extensions.md#package-the-pdf-viewer). |
| Terminal | Default builds use Ghostty with Zig 0.15.2. Setup uses pip and `target/ghostty-toolchain` (`RUNNER_TEMP` in CI). Override `ZIG` or `PYTHON`. For offline builds use `GHOSTTY_SOURCE_DIR` and `GHOSTTY_ZIG_SYSTEM_DIR`. [Ghostty build options](https://github.com/Uzaaft/libghostty-rs#building) |

Use a fresh session and temporary XDG config, data, cache, and state roots
for GUI tests. Launch failures go to `hedit.log` in the session directory.
See [macOS builds](#macos-builds) for the temporary home variables.

## Build storage and cleanup

| Need | Use |
| --- | --- |
| Full debugger symbols | `make run PROFILE=debugging` |
| Incremental builds | `CARGO_INCREMENTAL=1 make dev`. The default keeps file/line backtraces and limits disk use. |
| Reuse intermediates across worktrees | `make dev SHARED_BUILD=1`. Keep the toolchain, profile, and features consistent. |
| Reuse intermediates with direct Cargo | Set `CARGO_BUILD_BUILD_DIR` from `python3 scripts/build-storage.py shared-dir`. Leave final outputs and fixtures in each worktree. |
| Inspect usage | `make build-space` |
| Clean this worktree | `make clean-incremental`, `make clean-dev`, `make clean-release`, or `make clean`. |
| Preview or clean multiple worktrees | `make clean-worktrees`. Add `CLEAN_KIND=incremental` to narrow the scope and `APPLY=1` to remove files. |
| Clean shared intermediates | `make clean-shared APPLY=1` |

Make cleanup keeps toolchains and validation reports. `cargo clean` removes
all of `target/`, including those files.

## Checks

Run `make static`, `make clippy`, and the platform test target. Linux `make ci`
also checks packaging and installation.

GitHub CI validates code pull requests and can be started manually. It checks
the current tip of `main` each Tuesday, including direct pushes. Pull requests
limited to Markdown, the guides, or the website skip app and platform CI.
The Documentation workflow checks and publishes the site.
Use **Windows build** in Actions to build and smoke-test a portable ZIP on demand.
The native probes, PDF worker, and Windows plugin workflows run on PRs that
change their code or build inputs. Dispatch them manually for workflow-only changes.
Linux app checks and live SSH tests share a dependency cache. On pull requests,
Linux compiles every app target without the terminal feature and tests terminal
and workbench behavior in that build. Scheduled, manual, and release CI run the
full suite without the terminal feature. A package preview on `main` can warm
package dependencies for future release tags.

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

Ignored tests state their requirements. Run CPU profiles with builds idle and
record the hardware, OS, toolchain, and build. These warm frame measurements
exclude display latency.

```sh
CARGO_BUILD_JOBS=4 cargo test --locked --release --bin hedit profile_workspace_interaction -- --ignored --nocapture --test-threads=1
```

### Screenshots

On Linux/macOS, install OpenSSH server/client/keygen and FFmpeg, then run:

```sh
python3 scripts/export-readme.py --work-dir /path/to/private/hedit-images
```

Use private durable storage as for the [live SSH tests](#ssh-architecture-and-testing).
`HEDIT_REMOTE_LIVE_DIR` also selects it. `CARGO` selects a toolchain and
`--output-dir` previews outside `docs/images/`. The script starts a disposable
loopback SSH server, renders sample app frames, and verifies that the recovery
demo restores its draft. Inspect the exported images and animation.

### Native frame diagnostics

Set `HEDIT_NATIVE_TRACE_FILE` to an absolute private path in an isolated editor;
`scripts/summarize-native-trace.py FILE` groups the numeric samples by input type.
Tracing is opt-in, bounded, asynchronous, and excludes keys, text, paths,
clipboard, terminal output, and SSH diagnostics. GPU drawing excludes presentation
and display latency. Keep collection/file I/O off the UI thread.

### Desktop accessibility

Linux and macOS use eframe's AccessKit bridge. A desktop consumer requests
the tree. Headless tests call `enable_accesskit`. Paged files expose the loaded page.

```sh
CARGO_BUILD_JOBS=4 cargo test --locked --no-default-features --bin hedit -- accessibility_tests:: regression_tests::
```

Use a temporary profile, synthetic text, and Orca on a private D-Bus session
for Linux desktop checks. Keep screen-reader logs private.

| Check | Expected |
| --- | --- |
| Find → Settings → Notifications | Distinct names and focus returns to each opener on Escape. |
| Close a modified file | The dialog names the file. Tab reaches Save, Discard, and Cancel. Cancel returns to the editor. |
| Start Orca after hedit | The accessibility tree initializes on demand. |
| First focus and shell tab switches | Orca announces the selected terminal title once. Use a private PulseAudio null sink and Speech Dispatcher logs to verify speech. |

### Linux input methods

Only confirmed composition text enters the buffer. With IBus on isolated X11,
set `XMODIFIERS=@im=ibus`. On native Wayland, use a compositor with
text-input-v3. Test a file containing a literal tab and repeat on a paged file.

| Exercise | Verify |
| --- | --- |
| Select text, press Ctrl+Shift+U, type `e9`, then Escape | Text and selection survive. |
| Repeat with Enter, or commit a Wubi phrase | One Undo restores the original. Check Redo, clipboard, accessibility, and disk bytes. |
| Type Arabic, a combining mark, and a supplementary character | Direct commits reach the buffer. The tab occupies one accessible character. |
| Change focus, switch tabs, save, or quit during composition | Only committed edits survive restart. Local Undo starts fresh. |

```sh
CARGO_BUILD_JOBS=4 cargo test --locked --no-default-features --bin hedit -- rtl_tests accessibility_tests
```

### Large-file opening

| Path | Contract |
| --- | --- |
| Opening | `Document::page_at_location` maps one-based lines and UTF-16 columns to a page and caret. `Page::cursor_at` converts absolute byte offsets. Source changes invalidate cached line offsets. |
| Editing | Use `Workspace::commit_page_edit` so edits survive a changed local source. |
| Paging | `src/app/page_turn.rs` reads neighbors on a worker. Discard results after changes to the document, revision, page, caret, scroll position, or group. |
| Layout | Split blocks at paragraphs. The shared text layout shapes directional runs with HarfRust, wraps them, and arranges each row before painting. Glyph slots retain logical character order for selection and copying. Keep the bundled Hack ASCII fast path covered by shaping parity tests. Call `Row::materialize_mesh` before changing deferred vertices. |
| Find | Plain case-sensitive Find uses block reads. Regex, case-insensitive, whole-word, and selection-only queries can need a temporary snapshot. |

The engine example measures jumps, search, draft snapshots, and save in a
temporary directory. The size is in MiB. Allow three times that size in free
space. On Linux, use a reflink-capable `TMPDIR` and trace `FICLONE` and `fsync`
in a separate run.

```sh
CARGO_BUILD_JOBS=4 cargo run --locked --release -p hedit-core --example large_file -- 1024
strace -y -e trace=ioctl,fsync target/release/examples/large_file 100
```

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

```text
 open tabs and views ──▶ session manifest ──▶ restore tabs and remap view IDs
 unsaved content ─────▶ private draft files ─▶ recover text
 clean file path ───────────────────────────▶ reopen from disk
```

| Condition | Invariant |
| --- | --- |
| Checkpoint or restore fails | Keep the prior manifest and any unread recovery sources. Move older closed drafts into open tabs. |
| Recover project tabs | The same manifest owns tabs and project identity. Detach after a fallback or incomplete restore to protect the private project snapshot. |
| Discard a draft | Keep it live until both the private project snapshot and session checkpoint record the discard. |
| Reuse a draft source | Verify file identity, size, and modification time. Keep data and directory syncs even when sharing immutable sources. |
| Reopen a closed local file | Read current disk text. The last 10 distinct paths are navigation history. Undo and Redo live in the running document. |

`src/session.rs` checkpoints local tabs. `src/app/close.rs` handles close and
discard. SSH recovery uses the host journal.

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

```text
editor consent → isolated worker → typed broker request → reviewed effect
```

Establish and verify confinement before sending input. Lua callbacks use fresh
VMs, with no ambient filesystem, network, process, or editor access. Native LSP
services can persist for an approved source and document lifetime. Keep IPC off
the UI thread and recheck source identity and permissions before publishing.
Workers return fixed failure codes.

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

The macOS, Linux x86-64, and Windows x64 workspace suites run the native tool
probes. The focused workflow adds Linux and Windows ARM64 when its crates,
build inputs, or fixtures change. Dispatch **Native tool probes** on its own
to run the focused checks on all five runners. Release CI also runs the Linux
ARM64 workspace suite.
The Windows Lua workflow also executes the shipped example from an extracted
package. `HEDIT_LUA_TEST_WORKER` selects a worker only in tests; production ignores
it. Follow the [broker validation guide](docs/plugin-broker.md#external-tools-and-validation)
for isolated timing runs and extracted-package acceptance. Interactive desktop
smoke tests still cover presentation, clipboard, dialogs and accessibility.

## SSH architecture and testing

| Path | Invariant |
| --- | --- |
| Bootstrap | Probe a non-root account via restricted OpenSSH. Upload the bundled or exact-version verified helper. Calls stay bounded. |
| Install | Use private, descriptor-relative, no-symlink paths. Serialize installs and atomically publish the helper with mode 0700. Recovery stays under `~/.local/state/hedit/remote/<workspace-sha256>` across upgrades. |
| User metadata | `ssh-workspaces.json` stores connection metadata. SSH text, Undo, and recovery belong to the host. See [user setup and limits](USER_GUIDE.md#ssh-remote-workspaces). |
| Connection | Pin every host key. Reset execution trust on reconnect. Keep verified jump hosts and loopback forwarding opt-in on Linux and macOS. Interactive credentials travel through askpass and stay out of storage. |
| Edit and reconnect | Writer epochs fence stale clients. Durable receipts bind session, sequence, and revision. Deduplicate replay before consuming queued edits. Keep edits on disconnect and never repeat an uncertain save or takeover. |
| UI | Keep remote paths separate from local paths. Metadata checkpoints must stay responsive while SSH jobs hold document locks. |

For an unreleased cross-platform build, place a matching helper next to the
editor under `ssh-helpers/` as `hedit-remote-<version>-linux-<arch>` or
`hedit-remote-<version>-macos-aarch64`. Ship protocol changes with a new version
and all standalone helper assets. Linux release helpers use static musl builds.

```sh
make test-remote-live
HEDIT_REMOTE_LIVE_DIR=/private/disk/hedit-tests make test-remote-live
```

The harness uses disposable keys and loopback SSH. Use a short path on private
APFS or Linux durable storage. Keep ownership and permission checks enabled.
Fault helpers use a separate target and refuse release builds. On a real host,
use a non-root test account, pinned keys, a temporary workspace, and an agent.

For the 100 ms RTT recovery and edit durability budget on loopback, build the
live-test artifacts first, then run:

```sh
python3 scripts/test-remote-live.py --fault-binary target/remote-fault-tests/debug/hedit-remote \
  --test test_candidate_mixed_load_timings --rtt-ms 100 --bandwidth-mbps 20 \
  --require-latency-budget
```

At that profile the p95 limits are 1,500 ms to restore after the helper's Hello
and 350 ms from edit enqueue to durable receipt. Those timings include host
commits and network trips.

## Workbench navigation

| Surface | Owns |
| --- | --- |
| Sidebar | Explorer, folder search, or Git view state. Hidden views keep state and skip new scans and layout. |
| Editor group | Tabs and caret positions. The workspace owns document text. |
| Bottom panel | Problems, Output, or Terminal view selection. Workers run independently of visibility. |

The activity bar and text switcher share commands. Distraction-free mode hides
them without changing their preferences.

### Shared bottom panel

`workbench_panel.rs` selects one renderer. Poll builds and PTYs even when
hidden, cache formatted output, and lay out visible rows. Switching away
clears terminal composition and shortcut prefixes while keeping the PTY.
Load terminal fonts off the UI thread and preserve VT state on style changes.

### Panel focus state

Normal and maximized sizes are separate. Shared widget IDs retain focus.
Explicit workbench focus commands can leave the terminal. Editing shortcuts
stay with the focused shell.

### Group-local tabs

`panes.rs` stores document IDs and per-tab views by stable group ID.
`Workspace::open` owns text and Undo. Shared-tab closure detaches a view.
Background reads attach to their original group without taking focus.

### Document navigation

`document_navigation.rs` derives breadcrumbs from paths. Outline uses the
revision-checked symbol cache and lays out visible rows. Hidden Outline
starts no work. Escape returns focus from its filter.

### Explorer selection and decorations

Explorer owns keyboard focus, type-ahead, and inline drafts. Checkpoint before
renaming and route the result through path retargeting. Keep invalid drafts
editable. Register visible rows only.

Git decoration workers coalesce status queries. Metadata changes invalidate
badges separately from filename caches. Diagnostic badges reuse a cached
summary of existing results.

### Shortcut resolution

Personal bindings take priority over presets and defaults, including chord
prefixes. Menus, palette, and input share the result. Apply `editor_only` to
chords and single keys. `Command::requires_local` gates SSH availability.

### Native workspace watching

`workspace_watch` coalesces updates with one worker and at most 1,024 watches.
Keep root and open-file parents watched for atomic saves and root recreation.
Reject results from older configurations and keep manual refresh available.

### Notification history

`notifications.rs` owns bounded window history and log snapshots. Publish
worker results with their operation or workspace scope. Revalidate it on click.
Success resolves retries and older work keeps its output until evicted.

## Settings UI

| Area | Rule |
| --- | --- |
| Catalog | Expose preference JSON keys. Search, Modified, and Reset use the same validated catalog. |
| Drafts | Keep focused and invalid input editable. Preserve unreadable files. Write only changed auxiliary files. |
| Layout | Keep navigation and content scrollable with search and actions visible. Arrow keys belong to the focused control. |
| Fonts | Share the asynchronous installed-family inventory. Use `export_settings_browser` with `HEDIT_PREVIEW_DIR` for previews. |

### Scoped settings and formatting sources

Keep drafts across scope switches. Guard project writes against disk changes
and unsaved project buffers. Format provenance shares the open/save resolver.
Run it on a worker and drop stale results.

## Language-server architecture and tests

| Entry point | Responsibility |
| --- | --- |
| `hedit-core/src/language_server/` | Catalog, installation receipts and leases, position conversion, bounded stdio, workspace worker. Shared by `--lsp`. |
| `src/app/language_servers.rs` | Manager, diagnostics, and guarded result application. Route by eligible feature, priority, then server ID. |
| SSH helper | Bind workers to connection, writer epoch, and execution trust. Scope paths to the host workspace. Stop workers on revocation or disconnect. |

Test with the fake server and synthetic archives by default. Use real packages
only in the explicit live smoke test.

```sh
cargo test --locked --workspace language_server
cargo test --locked -p hedit-remote language_
cargo test --locked -p hedit-core live_managed_server -- --ignored --nocapture
```

The live test installs verified rust-analyzer and clangd in temporary storage.
`HEDIT_LSP_ASSET_DIR` supplies official archives and release JSON for the cached
native-install suite. Use `export_language_server_settings` with
`HEDIT_PREVIEW_DIR` for manager previews.

### Problems catalogue

Problems and Explorer share a bounded diagnostic catalogue. Cache filtered
rows by publication, filter, and file scope. Check the original revision and
position encoding before jumping to a language-server diagnostic.

### Reviewed language edits

Prepare bounded, versioned text edits on the worker. Validate identities,
versions, offsets, and project paths. Exclude native commands and unsolicited
workspace edits. Apply local edits to document clones after preflight. SSH uses
per-file host transactions. Checkpoint around Apply and preserve completed
remote edits if a later file fails.

## Linux release packages

On Ubuntu 24.04, install `rpm`, `dpkg-dev`, `desktop-file-utils`, `cpio`, `file`, and the
X11/Wayland client libraries. Run `python3 scripts/setup-appimage.py`, then
`make linux-packages`. Tools and the AppImage runtime are checksum-pinned; no
FUSE is required to build. `make package smoke` still checks the tarball alone.

`make smoke-linux-packages` checks metadata, payloads, checksums, AppImage
extraction/launch, and container install/upgrade/removal on Ubuntu and Fedora
(requires Docker). Release CI smoke-tests the exact release tarball and runs the
other format checks on both native Linux architectures before uploading packages.
The ARM64 workspace checks run on the native probe runner alongside packaging.
AppImages bundle display clients and their license notices;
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
shipped executable and signature.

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

CI tests the workspace and renderers. The Windows package workflow also tests
the extracted PE executable. Packages are unsigned portable folders.
Windows is an SSH client, not a helper host. Validate
dialogs, clipboard, scaling, accessibility, and window recovery on a desktop.

## Themes and branding

Themes are JSON under `themes/`; preserve schema fields and
[palette credits](assets/licenses/theme-palettes.md). Regenerate brand SVGs with
`python3 scripts/generate-brand.py`; keep `src/brand.rs` consistent. Asset
dark/light names describe their intended background.

## Documentation website

| Edit | Where |
| --- | --- |
| Shared guides and plugin reference | Canonical Markdown in the repository. `website/imports.toml` maps sections to routes. |
| Web-only tutorials | `website/content/` |
| Build and check | `make test-docs-site docs-site` with the pinned Nida release. |
| Preview | `nida serve --site target/docs-site` after assembling the site. |

The Pages workflow publishes from `main`. See
[website maintenance](https://github.com/MohamedElashri/hedit/tree/main/website)
for the pinned generator and deployment details.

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

The tag workflow runs validation and packaging in parallel from the tagged
snapshot after checking the version and whether the release is already published.
Once both succeed, it publishes Linux x86-64/ARM64 tarballs,
DEB/RPM/AppImage packages, an Apple Silicon macOS ZIP, and a Windows x86-64 ZIP
with checksums and changelog notes. Hyphenated tags are prereleases. Run
**Release packages** manually on a branch to preview packages without publishing.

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
