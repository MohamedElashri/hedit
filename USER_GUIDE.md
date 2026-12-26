# hedit user guide

Open **Help → User guide** (**F1**) for this guide offline. **Contents** jumps to
a section; **Back** restores your place. **Esc** closes the guide. External links
open in your browser only when clicked.

Shortcuts below use Linux/Windows keys. On macOS, use **Cmd** for **Ctrl** and
**Option** for **Alt**, except where the [shortcut table](#keyboard-shortcuts)
says otherwise. Menus show your platform's keys; the command palette
(**Ctrl+Shift+P**) lists commands, and **Settings → Key Bindings** can rebind them.

- [Installation](#installation) · [Updates](#updates)
- [Files and folders](#files-and-folders) · [SSH workspaces](#ssh-remote-workspaces)
- [Editing](#editing) · [Finding and navigating](#finding-and-navigating)
- [Writing code](#writing-code) · [Terminal](#integrated-terminal) · [Git](#source-control)
- [Jupyter notebooks](#jupyter-notebooks) · [Markdown preview](#markdown-preview) · [Layout](#views-and-layout) · [Large files](#large-files-and-logs)
- [Settings](#settings) · [Appearance](#appearance) · [CUDA](#cuda-tools)
- [Command line](#command-line) · [Shortcuts](#keyboard-shortcuts)
- [Recovery](#recovery) · [Troubleshooting](#troubleshooting)

## Installation

Download packages and their `.sha256` checksums from
[Releases](https://github.com/MohamedElashri/hedit/releases).

| Platform | Requirements | Package |
| --- | --- | --- |
| Linux | X11 or Wayland desktop, OpenGL; releases built on Ubuntu 24.04 | x86-64 or ARM64 DEB, RPM, AppImage, or tarball |
| macOS | macOS 11+ on Apple Silicon | Apple Silicon app ZIP |
| Windows | Windows 10+, x86-64, OpenGL-capable graphics driver | Portable ZIP |

### Linux and macOS

```sh
curl -fsSL https://raw.githubusercontent.com/MohamedElashri/hedit/main/install.sh | sh
```

The installer authenticates the release checksum before unpacking. It pins the
final legacy release and uses `gh attestation verify` for signed releases. It installs
under `~/.local` on Linux or `~/Applications` on macOS. Add `~/.local/bin` to
`PATH` for the `hedit` command. To inspect the script, select a release, or
change the destination:

```sh
curl -fsSL https://raw.githubusercontent.com/MohamedElashri/hedit/main/install.sh -o hedit-install.sh
sh hedit-install.sh --version vX.Y.Z --prefix "$HOME/.local"
```

On macOS, `--app-dir /Applications` installs for all users. For manual installation,
verify with `sha256sum -c ARCHIVE.sha256` (Linux) or `shasum -a 256 -c ARCHIVE.sha256`
(macOS), then extract the archive. On Linux, run the included `install.sh` or
`./hedit`; on macOS, move **hedit.app** to Applications. The app is not notarized;
use **Open Anyway** in Privacy & Security only for a download you trust.

When upgrading from a universal build on Apple Silicon, use the installer or
replace `hedit.app` with the Apple Silicon release. Older in-app updaters look for
the universal archive name.

### Linux packages

Verify the matching `.sha256` file before installing. Choose one format and your
architecture; Linux builds require glibc 2.39+ and a working desktop OpenGL driver.

```sh
sudo apt install ./hedit-*-linux-*.deb       # Debian/Ubuntu
sudo dnf install ./hedit-*-linux-*.rpm       # Fedora
chmod +x hedit-*-linux-*.AppImage            # Portable; then double-click or run it
```

If FUSE is unavailable, run `./hedit-*-linux-*.AppImage --appimage-extract-and-run`.
DEB/RPM install `/usr/bin/hedit` and desktop resources; use your package manager
to upgrade/remove them. Replace an AppImage to upgrade it. Settings and recovery
stay in your user profile. Tarballs and the installer remain available.

### Windows installation

Verify the ZIP in PowerShell before extracting it:

```powershell
$archive = 'hedit-X.Y.Z-windows-x86_64.zip'
$expected = (Get-Content "$archive.sha256").Split(' ')[0]
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expected) { throw 'Checksum mismatch' }
Expand-Archive $archive -DestinationPath hedit
```

Run **hedit.exe** from the extracted folder; optionally add its folder to `PATH`.
Windows packages are unsigned. To upgrade, close all windows and extract the new
ZIP into a new folder. Settings and recovery stay in your Windows profile.

### Source and removal

For source builds, follow the [developer guide](DEVELOPER_GUIDE.md#build-and-install).
To uninstall, remove the portable folder or macOS app and its `~/.local/bin/hedit`
launcher. A default Linux installation also uses `~/.local/bin/hedit`,
`~/.local/share/applications/hedit.desktop`,
`~/.local/share/icons/hicolor/scalable/apps/hedit.svg`,
`~/.local/share/hedit/themes/`, and `~/.local/share/doc/hedit/`.
Settings and [recovery data](#recovery) are retained; back them up before deletion.

## Updates

| Installation | How to update |
| --- | --- |
| Writable Linux tarball install | **Help → Check for updates…**. Requires `curl`, GNU `tar`, and a GitHub CLI with `gh attestation verify`. |
| Writable macOS app | **Help → Check for updates…**. Requires `curl` and a GitHub CLI with `gh attestation verify`. Keep custom themes outside the signed bundle. |
| Linux DEB / RPM | Update through the package manager. |
| Linux AppImage | Replace the AppImage. |
| System-owned tarball or source build | Rerun the installer or rebuild the checkout. |
| Windows portable | Close hedit and [replace the ZIP](#windows-installation). |

The in-app updater runs on request. It checks the checksum and verifies signed
provenance from the release workflow for the exact tag before unpacking. It also
checks the candidate version and the macOS bundle signature. An installation failure restores the previous version.
Choose **Restart hedit** after installation or **Later** to keep working.

## Files and folders

| Task | How |
| --- | --- |
| Create or name a note | **Ctrl+N**; **File → Name unsaved file…** gives it a title |
| Open | **Ctrl+O**, drag files/folders into the window, or `hedit .` |
| Save the active file | Press **Ctrl+S** or use **Save** at the right of the menu bar when space allows. The button highlights unsaved changes. |
| Switch files | **Ctrl+P** searches; **Ctrl+Tab** visits recent tabs; **Ctrl+PageUp/PageDown** steps through tabs |
| Organize tabs | Drag to reorder; right-click to pin, copy a path, reveal, or close other tabs |
| Preview a file | Single-click in the sidebar; double-click, pin, or edit to keep it |
| Compare two files | Choose **Select for Compare** on a tab or Explorer file, then **Compare With Selected** on another. Local comparisons include unsaved edits in open tabs. |
| Reopen a closed tab | **Ctrl+Shift+T** or **File → Browse closed files…** |
| Add folders | **Ctrl+Shift+O**; right-click entries to create, rename, move, duplicate, trash, or reveal |
| Refresh or hide folders | **File → Refresh folders**; **Ctrl+K, Ctrl+B** toggles the sidebar |
| Create another window | **Ctrl+Shift+N**; each window has its own tabs and recovery |

| What you see | What it means |
| --- | --- |
| Dot on a tab | The file has unsaved changes. |
| **Cancel opening** | Cancels a background open. Esc also works after dismissing overlays. Typing or switching tabs while it loads keeps it from taking focus. |
| **Save**, **Discard**, **Cancel** | Closing the last view of a modified local file or a nonempty note asks what to do. **Save** writes the file. **Discard** drops the edits and closes the tab. **Cancel** keeps it open. |
| **Closed files** | Lists the last 10 distinct local file paths. Reopening reads the current file from disk. You cannot reopen a discarded untitled note. |

The close prompt starts on **Save**. Use **Tab** or **Shift+Tab** to move
between actions, **Enter** to choose the focused action, or **Esc** to keep
editing. In **Close all**, release the key before answering the next prompt.

Leave a draft open when you quit to keep it for the next session. A failed
checkpoint keeps the window open. Windows share settings, key bindings,
snippets, macros, and themes.

| Project or file setting | Where |
| --- | --- |
| Folder list and formatting | **Project → Save project as…** writes `.hedit-project`. Open it from Project or the CLI. |
| Personal tabs, unsaved text, layout | Hedit keeps project drafts in the local recovery session. Reopen the project in that session to restore its tabs and drafts. Separate windows keep separate copies. |
| Defaults and language overrides | **Project settings…** offers GUI and JSON views. **Save settings** applies a valid draft. `.editorconfig` can override project settings. |
| Encoding | UTF-8 and BOM-marked UTF-16 open directly. **File → File encoding…** reopens or saves other supported encodings. Unrepresentable text and binary files are refused. |
| Line endings | **Edit → Line endings** converts LF and CRLF. |

When you switch projects, hedit keeps the outgoing project's drafts in that
window's private session. If you open a project with no project active, your
unsaved files and named notes stay open alongside the project's tabs.

After an upgrade from an older session without a project path, the restored
tabs open outside the project. The same applies if hedit had to use a backup
or could only restore some drafts. Reopen the project in that window to see
its private drafts. If you see two versions, compare them before closing either.

Hedit can read older adjacent workspace files when the current session has no
snapshot for the project. The next checkpoint writes to the local recovery
session and keeps the original file. Keep any existing `*.hedit-workspace.json`
and `*.hedit-workspace` files out of version control.
When multiple project files could own the drafts, Hedit opens the project and
shows the preserved file's location in Notifications. Open that file as text
to recover the drafts you recognize.

A restored draft keeps the disk version it was based on. Save protects an
existing file if that version changed or is unknown. Use **Compare with disk…**
before replacing it, or use **Save As** to keep a separate copy.

### Explorer interaction

Choose **View → Side bar → Focus Explorer**. The VS Code preset uses
**Ctrl+Shift+E** (**Cmd+Shift+E** on macOS). Personal global bindings take priority.

| Key | In Explorer |
| --- | --- |
| Arrows | Navigate, expand, or collapse folders. |
| Home, End, Page Up, Page Down | Move the selection. |
| Type a name | Jump to a matching row. |
| Enter | Open the selected entry. |
| F2 | Rename inline. For a compact chain, rename the last folder. |
| Delete | Open the trash confirmation. |
| Tab / Escape | Leave tree selection / return to the editor. |

Right-click a folder for **New file…** or **New folder…**. Enter submits and
Escape cancels before the operation starts. Invalid names and conflicts keep
the draft editable. Renaming a modified file keeps its unsaved text.

Built-in file and folder icons work in both local and SSH projects.
**Settings → Folders & Search** controls exclusions, automatic reveal, compact
folders, Git badges, and diagnostic counts. Reveal runs while Files is visible.
Diagnostic badges use existing results. Local Git badges follow metadata events
and refreshes. SSH badges require execution trust and refresh on focus or
**Refresh folders**. Hover that control for coverage or indexing limits.
Filename indexing skips directory symlinks. Git badges describe disk state.

## SSH remote workspaces

SSH support is experimental. hedit opens a separate local window. The host
handles files, search, recovery, and any trusted Git, build, or shell commands.

### Connect

Open **Remote Explorer** to see aliases from your SSH configuration. Expand a
host to see its saved folders, with the most recently opened folder first.
Select a folder to reopen it in a new window. Use **Connect via SSH** from the
toolbar or Command Palette to enter a hostname, alias, or `user@host`.

<!-- docs-screenshot docs/images/ssh.png | Remote Explorer with saved folders under their SSH hosts -->

| In Remote Explorer | Use it to |
| --- | --- |
| **Open remote home in a new window** | Connect to a configured host from its row. Use a saved folder to restore that workspace's tabs and active file. |
| **Browse folders** | Preview directories on a host and choose a workspace. Reopening a saved folder uses its saved recovery directory. |
| **Refresh SSH hosts** | Read the active config again. hedit also checks included files for changes. |
| **SSH configuration...** | Open the local config or apply a different absolute config path. Use the default to read user and system config. |
| **Manage visible hosts...** | Show all aliases (the default) or select which ones appear. The Connect picker can still find every discovered alias. |
| **Connection settings...** | Right-click a host or folder to override its user, port, trusted config, or private recovery directory. Manual helpers need absolute helper and recovery paths. |

Alias discovery reads `Host` and `Include` directives without executing `Match
exec`. Wildcard and negated host selectors are skipped. OpenSSH resolves the
options when you connect. If aliases are missing, expand **SSH configuration
warnings** to see problems reading config files or reaching discovery limits.

Verify the host key with OpenSSH first. Automatic setup transfers the
matching helper to a non-root account with safe directory permissions. hedit
uses its bundled helper when possible. Downloading the exact editor version
for another platform requires `curl` and a GitHub CLI with `gh attestation verify`.
The client checks the checksum and signed release provenance before transfer.
Future connections reuse the versioned user-local helper. The host needs SSH
and compatible storage. Setup progress and cancellation appear in the sidebar.
Direct-argument SSH builds require the matching helper with protocol 16.
Managed connections update it automatically. If you installed the helper
manually, replace it with the one shipped with this editor before reconnecting.

| Connection option | Behavior |
| --- | --- |
| Default authentication | OpenSSH keys or an existing agent. Saved metadata contains host names, paths, and preferences. |
| **Allow interactive SSH authentication** | Linux and macOS clients can prompt for a password, key passphrase, or verification code. Separate SSH connections may prompt again. Use **Reconnect** to retry interactively. Scheduled retries use keys or an agent. |
| **Use SSH config jump hosts** | Linux and macOS clients can use `ProxyJump`. Pin every hop and destination key. CLI flag: `--ssh-use-config-jump`. |
| **Forward SSH config ports to localhost** | Linux and macOS clients can use TCP `LocalForward` for this connection. Use a numeric port or loopback bind, such as `localhost:8080`. Remote Explorer shows active ports and reports conflicts. CLI flag: `--ssh-forward-config-ports`. |

```sh
hedit --ssh devbox
hedit --ssh devbox --ssh-root /home/me/project src/main.rs
```

| CLI flags | Use |
| --- | --- |
| `--ssh-user USER`, `--ssh-port PORT`, `--ssh-config /absolute/config` | Override connection settings. |
| `--ssh-interactive` | Allow interactive authentication on Linux or macOS clients. |
| `--ssh-state` | Keep a private recovery path while managing the helper automatically. |
| `--ssh-helper`, `--ssh-state`, `--ssh-root` | Use all three for a manually installed helper. Set a new recovery path before opening a different workspace. |
| `--ssh-takeover` | Fence the previous writer. Each session retains its own edits. |

| In the remote window | What happens |
| --- | --- |
| **File → Open folder…** | Browse with arrows and **Enter**, or enter a relative path. **Up** stays inside the workspace. **Add Folder** adds it to Files using the same connection and recovery directory. **Tab** reaches the buttons. |
| New file or **Save As** | New files start as recoverable host scratchpads. **Save As** refuses existing targets. Keep at least one remote tab open. |
| **Trust for Git, builds and terminal…** | Allows scripts, hooks, and shells to execute as the SSH account. Revocation stops tracked jobs. Reconnect clears trust. Enable the terminal separately. |
| **Show SSH Output** | Inspect setup and connection events. Retry a launch, reconnect, or open local SSH config. **Copy SSH summary** copies up to 64 fixed event descriptions without host names, paths, raw SSH messages, or credentials. |

### Privacy and recovery

| Status or action | What it means |
| --- | --- |
| **Durable on SSH host** | The host journal has committed the edits. **Save** writes the source file. |
| Connection lost | Pending edits stay in memory. Editing pauses until reconnect reconciles receipts. Transport failures trigger up to five automatic retries with increasing delays. |
| Retries stop | Use **Reconnect**. A changed recovery session or reconciliation conflict stops retries. Automatic retries never take over a writer or repeat an uncertain save. |
| **Disconnect** | Stops retries and keeps pending edits. **Reconnect** resumes the same host recovery session. |
| Save or storage failure | Text stays in the editor. Outside changes, stale writers, lag, quota, and storage errors can pause edits. Try **Save As** if needed. |
| **Compare changes…** | Review the file on the SSH host against the editor buffer. **Take disk version** keeps the previous text in Undo. **Keep editor version and save** replaces the version shown in the comparison. If the file changes again, reopen the comparison. |
| Client crash | Edits without a durable receipt can be lost. Recovery lives on the host. |

Remote drafts, content, undo, searches, patches, and terminal output stay out
of local recovery. Local launch diagnostics may retain host names and paths.
Trust the host with recovery data. OS swap, crash collectors, clipboard
managers, screenshots, and exports are outside the application boundary.

Keep state and SQLite sidecars together. Leave the live state directory alone.
Closing ends tracked tools. Idle workers leave recovery in place and exit
after five minutes.

### Limits

| Area | Limit |
| --- | --- |
| Platforms | Linux and macOS hosts. Linux, macOS, and Windows clients. Jump hosts and localhost TCP forwarding require a Linux or macOS client and opt-in. |
| SSH routes | Supported jump routes use `ProxyJump`. Arbitrary `ProxyCommand`, reverse forwarding, and dynamic forwarding are unavailable. |
| Storage | Private host-local ext-family, XFS, btrfs, ZFS, or APFS. Ancestor permissions are checked. Network filesystems and tmpfs are unsupported. |
| Recovery | Up to 128 retained documents. Each can hold up to 8 MiB of decoded text. Recovery and undo capacity are bounded. |
| Files | Browsing skips symlinks. Non-UTF-8 filenames display replacement characters and retain their original file identity. Directory duplication and cross-filesystem trash moves are unavailable. |
| Editor tools | Trusted host language servers provide navigation in the workspace. Remote project persistence, Markdown preview, CUDA/debugging, compare-disk, and mini-diff are unavailable. |

See the [developer guide](DEVELOPER_GUIDE.md#ssh-architecture-and-testing) for helper details.

## Editing

Use **Edit** or right-click the text for editing commands. Each local tab
starts with an empty Undo and Redo history after a restart.

On macOS, **Cmd+Left/Right** moves to the start or end of the editor row.
**Cmd+Up/Down** moves to the start or end of the loaded text. Hold **Shift**
to extend the selection.

| Task | Shortcut or menu |
| --- | --- |
| Copy or cut a line | Use Copy or Cut with no selection. Pasting a whole line inserts it above the current line. |
| Paste with indentation | **Ctrl+Shift+V** |
| Reuse a clipboard entry | **Ctrl+K, Ctrl+V** shows the last 15 clips. |
| Edit lines | Use **Edit** to duplicate, delete, move, join, comment, indent, or insert lines. With no selection, the command acts on the current line. |
| Clean up text | **Edit** can sort, reverse, deduplicate, change case, trim, reindent, or convert tabs and spaces. Whole-file cleanup applies when there is no selection. |
| Set indentation | **Edit → Indentation** sets width and spaces or tabs. It can also detect the style. Enter follows the style and indents after brackets. |

| Selection task | Shortcut |
| --- | --- |
| Add or skip the next occurrence | **Ctrl+D** / **Ctrl+K, Ctrl+D** |
| Select all occurrences | **Alt+F3** |
| Add more cursors | **Alt+click** or **Alt+Shift+Up/Down** |
| Select a rectangle | **Alt+Shift+drag** |
| Split a selection by line | **Ctrl+Shift+L** |
| Extend or expand | **Shift+click** extends. **Ctrl+Shift+Space** expands through words, quotes, brackets, lines, and the file. |
| Select brackets or matching indentation | **Ctrl+Shift+M** / **Ctrl+Shift+J** |
| Grow an HTML/XML selection | **Ctrl+Shift+A** expands through content, tags, and parent elements. It uses explicit balanced tags, including void and self-closing tags. Inferred tags and JSX are unsupported. |
| Undo selection movement | **Ctrl+U** |
| Return to one cursor | **Esc** after closing panels and dialogs. |

An edit can use up to 1,000 cursors and takes one Undo step. Typing an opening
bracket wraps a selection or inserts its closer. Backspace removes an empty
pair. **Ctrl+M** jumps to the matching bracket.

| Tool | Controls |
| --- | --- |
| Macros | **Ctrl+Alt+Q** starts or stops recording. **Ctrl+Alt+Shift+Q** replays. **Tools → Save macro… / Run saved macro…** keeps named macros. Recording follows typing and keys. |
| Spell check | **F6** checks English prose and code comments or strings. Right-click for suggestions, dictionary additions, or Ignore. **Ctrl+F6** jumps to the next misspelling. Code-like words are skipped. |

The editor draws Arabic letters and their marks together and moves the caret
in visual order through Arabic and Hebrew. Saved and copied text keeps its
logical order. In plain text, Markdown source, and LaTeX, each line follows
its first strong character. Arabic-first lines align to the right when they
fit the text area. Code stays left-to-right with Arabic words in reading order.
Terminal RTL shaping is a separate setting for terminal output.

## Finding and navigating

| Task | Usage |
| --- | --- |
| Find/replace | **Ctrl+F / Ctrl+H**. Enter and Shift+Enter step through matches from either field and keep it focused. Options include regex, case, whole words, and selection only. Replacements support `${1}` groups. Replace all is one undo step |
| Select matches | **Alt+Enter**; Find highlights up to 20,000 matches but navigates beyond. Replacement/select-all requires at most 20,000; narrow larger queries |
| Find in folders | **Ctrl+Shift+F** searches open folders and unsaved buffers, honoring Git ignores. Filter with `*.rs, *.cu`; Context shows surrounding lines; **F4/Shift+F4** navigates |
| Saved searches | In the local Search sidebar, open **Search options → Saved Searches**. Name and save a query with its filters and scope, then select its name to run it again. |
| Search one folder | Right-click an Explorer folder and choose **Find in This Folder**. Use **Clear scope** in Search to return to all open folders |
| Replace in folders | Enable Replace, enter text, then **Preview**. Review/select files and **Apply**. Open files remain unsaved. Closed files are written only if unchanged since preview. **Undo replacements** reviews the last batch, including open files, and skips files that changed afterward |
| Go to anything | **Ctrl+P** finds by letters in order (`srcprj` → `src/project.rs`). Append `@symbol`, `:42:7`, or `#text`; alone these search the current file. Esc cancels previews |
| Workspace symbols | Open **Go to Symbol in Workspace…** or type `@@name` in **Ctrl+P** to search functions and types in local project folders. Results include the file and line. |
| Share a file location | **Copy File Location** in the Command Palette or tab menu copies `path:line:column` at the cursor. Paste it into Go to Anything to jump back |
| Commands/symbols/lines | **Ctrl+Shift+P / Ctrl+R / Ctrl+G**; **Alt+Left/Right** navigates history |
| Definitions/references | **F12 / Shift+F12** uses the configured language server. Local files fall back to source indexing when a server cannot answer; pointer hover also shows indexed definitions |
| Header/implementation | **Alt+O** switches matching C/C++/CUDA/Objective-C stems, checking siblings then the nearest project; multiple matches open a picker |
| Path under cursor | **Alt+D** opens a path/include/`file:line:column` in the line or selection. Quote spaces. Checks beside the file, then open folders and `include/`; existing files only, no URLs |
| Bookmarks | **Ctrl+F2** toggles; **F2/Shift+F2** navigates; **Goto → Bookmarks…** lists; **Alt+F2** adds cursors; **Ctrl+Shift+F2** clears |

<!-- docs-screenshot docs/images/search.png | Search results grouped by file in the sidebar -->

Searches run in the background. New input takes priority. Filename indexes
stay in memory. Notices report incomplete results and unreadable folders.

Enable **Settings → General → Automatically refresh workspace** to watch local
folders and open-file parents. The watcher covers up to 1,024 directories.
It skips exclusions and directory symlinks. Its scan stops after two seconds
or at the path-memory limit. Hover **Refresh folders** for coverage. Refocus
or refresh to update paths outside coverage.

In SSH workspaces, the host refreshes Explorer and Go to File when files are
added, moved, or removed. Linux uses native watches for up to 256 directories.
Other hosts and workspaces that exceed watch limits use bounded polling. Hover
**Refresh folders** for the current mode, or click it to rescan on demand.

External changes reload a clean active file. A conflict banner protects
unsaved text and guards the next save.

After a folder search, choose **Search options → Pin search results**. Each tab keeps
the matches from that run for the current session. Select a match to open its
source. To see two result sets side by side, split the editor and select a
different search tab in each group.

### Breadcrumbs and Outline

| **View → Editor** | What it does |
| --- | --- |
| **Show breadcrumbs** | Shows the path above each group. Click a segment to reveal it in Files. Hover for the full path. SSH shows the host and relative path. |
| **Show Outline** | Shows functions and types in the active file. Filter and click to jump. Escape returns to editing. |

Outline is off by default. It scans while visible and lists up to 500 symbols
in files up to 2 MiB. Use **Go to symbol** for larger files. Both switches also
appear in **Settings → General**.

## Writing code

| Task | Where to go |
| --- | --- |
| Complete text | **Ctrl+Space** or completions as you type. Choose with Up/Down, accept with Tab or Enter, and dismiss with Esc. |
| Insert a snippet | Type its trigger and press Tab, or use **Tools → Insert snippet…**. Change snippets in **Settings → Snippets**. |
| Inspect a change | Hover a gutter marker. Use **Ctrl+K, Ctrl+.** or **Ctrl+K, Ctrl+,** to move between changes. **Ctrl+K, Ctrl+Z** reverts a change with Undo. |
| Build | **Ctrl+B** saves and builds. **Ctrl+Shift+B** picks a system. Click a diagnostic or use **F4 / Shift+F4**. |

Completion uses language servers, matching snippets, and words from fully
loaded open files. Background indexing prioritizes the active file. Set
`auto_complete_commit_on_tab` to keep Enter for new lines.
Language-server snippets can insert argument placeholders. Use Tab and
Shift+Tab to move between them. Local servers that support signature help
show the active parameter while you edit a call.

| Snippet syntax | Effect |
| --- | --- |
| `$1`, `${1:default}`, `$2` | Fields. Repeated numbers mirror edits. Use Tab or Shift+Tab to move between fields. |
| `$0` | Final cursor |
| `${SELECTION}` | Selected text |
| `\$`, `\}` | Literal characters |

Change markers compare with Git HEAD or the saved file outside Git
(`mini_diff`). Use **Tools → Compare file with Git HEAD…** to compare editor
text. Stage changes in [Source Control](#source-control).

Built-in build systems cover CUDA, C/C++, Rust, Python, and Make. Install the
tools separately. Built-in builds pass arguments directly to the tool on local
and SSH workspaces. Custom builds use `sh` on local Linux/macOS and on the SSH
host, and `cmd.exe` on local Windows.
A custom `build_systems` entry accepts `name`, `shell_cmd`, `selector`, and
`file_regex` (file, line, optional column, and message groups).
Commands expand `$file`, `$file_path`, `$file_name`, `$file_base_name`,
`$file_extension`, and `$folder`. A matching name overrides a built-in.
For each build, review the command and working directory and choose **Run
build**. SSH build reviews also show the host. Hedit saves edits to the active
file before opening the review.

### Project tasks

Add a `tasks` array to a `.hedit-project` file. Reopen the project if it is local.

```json
"tasks": [
  {"name": "Build", "shell_cmd": "cargo build"},
  {"name": "Test", "shell_cmd": "cargo test", "working_dir": "."},
  {"name": "Lint", "shell_cmd": "cargo clippy"}
]
```

Choose **Tools → Run Project Task…**, pick a task, and review its command and
working directory before choosing **Run task**. Output and diagnostics use the
existing Output and Problems panels. **Ctrl+Alt+Shift+B**
(**Cmd+Option+Shift+B** on macOS) reviews the last task again before running it.
If the definition or working directory changes during review, start a fresh review.
The default working directory is the directory containing the project
file. A `working_dir` must stay inside it. Tasks use the files saved on disk and
accept the same variables and optional `file_regex` as custom build systems.

In an SSH workspace, open the project definition in the editor or enter its
host path when prompted. Pick a task and review its command and working directory.
Trust the SSH workspace for execution, then choose **Run task**. **Rerun Last
Project Task** reads the current definition and opens the review again. Use
**Cancel** in Output to stop a running task.

In a saved local Rust file, choose **Tools → Run Test at Cursor** or
**Run Tests in File**. Review the Cargo command and working directory each
time, then choose **Run tests**. Hedit runs matching tests from conventional
Cargo library, binary, or integration-test targets and streams results to Output.

### Language servers

Open **Settings → Language Servers**, **Preferences → Language servers: manage…**,
or **LSP** in the status bar. Use **Refresh** to update logs.

For local editing, choose **Trust Workspace for Language Servers** in the
manager before a server can start in a folder. Servers may run project code.
Trust applies to the displayed folder in the current window. Revoking trust,
closing the folder, or replacing it on disk stops its servers. To trust another
folder, select a file in that folder and return to Language Servers.

| Install choice | Servers and setup |
| --- | --- |
| Managed | rust-analyzer, clangd, ty, Ruff, LuaLS, Tombi. Install, repair, or remove in Settings. Upstream GitHub releases need a SHA-256 digest. Downloads need `curl`. Updates are manual. |
| External preset | gopls, TypeScript/JavaScript, HTML, CSS, JSON, YAML, shell, pylsp, Taplo. **Configure → Detect installed on PATH** finds an installed executable without running or installing it. |
| Other external server | **Add external server…**. Supply an ID, comma-separated syntax IDs, an absolute executable, arguments as a JSON array, and settings as a JSON object. Install its runtime separately. |

Managed servers installed before executable digests require a one-time check
before launch. Choose **Verify installed version** to compare the executable
with the exact recorded release. This can download the release archive and
keeps your installed version and settings. If the executable changed or the
recorded archive is unavailable, choose **Update / Repair** to install a
verified release.

Rust projects need a Rust toolchain and `rust-src` for standard-library sources.
C/C++ projects can use `compile_commands.json`. Use an external server if its
platform has no managed build. A pylsp registration can use
`/absolute/path/to/pylsp` and `[]`. For npm wrappers on Windows, point to
`node.exe` and put the script and `--stdio` in the arguments. Removing a
registration preserves external executables. Use **Configure** to override a
built-in.

| In the server manager | What it changes |
| --- | --- |
| **Use default**, **Enabled**, **Disabled** | Workspace override. Installation, enablement, and running state are separate. |
| **Configure** | Feature switches, priority, arguments, environment strings, root markers, and initialization options. Root discovery stays within the workspace. |
| Initialization options | `{}` sends no extra options. A blank field also sends runtime settings at initialization. Some presets supply a namespace, such as LuaLS `{"Lua":{"runtime":{"version":"LuaJIT"}}}`. |
| **Stop** / **Restart** | Stop for this window or start again. Repeated crashes need an explicit restart. Stop the server in other hedit windows before changing a shared install or registration. |

| Editor action | Where |
| --- | --- |
| Completion | **Ctrl+Space** or automatic suggestions. Supports plain text and additional text edits. |
| Definitions and references | **F12 / Shift+F12**. Local indexing can answer when a server cannot. |
| Hover, format, problems, restart | Tools menu or Command Palette. Choose a diagnostic from Problems to jump to it. |
| Formatting or completion edits | Apply to unsaved text and support Undo and recovery. The editor drops results after relevant context changes. |

Servers start for saved, fully loaded files up to 4 MiB. A workspace synchronizes
up to 32 documents totaling up to 32 MiB and runs up to eight server sessions. SSH uses a
4 MiB total snapshot budget. Paged logs, follow mode, and untitled notes skip
servers. Active files have priority. For each action, the highest-priority
eligible server wins. Server ID breaks ties. Diagnostics are combined and
labeled. Python defaults use ty for intelligence and Ruff for linting/formatting.
Local servers that support semantic tokens can color parameters, fields, types,
and functions with the active theme. Turn this off for a server under **Configure
→ Features → Semantic highlighting**. Server snippets, server commands, and
unsolicited workspace edits are unsupported.

In SSH workspaces, install the matching helper. The manager targets the host
and requires execution trust. Revocation or disconnect stops its workers.
The servers live under the helper state's `language-servers` directory.
Executables and runtimes run on the host. Client snapshots, logs, and diagnostics
stay in memory. Navigation stays inside the remote workspace.

```sh
hedit --lsp list
hedit --lsp install rust-analyzer
hedit --lsp verify rust-analyzer
hedit --lsp remove rust-analyzer
hedit --lsp-dir /absolute/private/server-store --lsp list
```

`list` returns the catalog and registrations as JSON. `install` resolves the
latest stable release and records its version, hash, and source. Temporary
directories and a bounded version check protect the active installation before
atomic activation. If a receipt is uncertain, hedit keeps the package files.
Refresh to inspect the active version. The previous managed package stays
until the next successful update or removal. `verify` checks the existing
managed executable against its recorded release. `remove` deletes only the
registration and hedit-owned packages.

#### Rename Symbol and Quick Fixes

| Command | What to do |
| --- | --- |
| **Tools → Language server → Rename symbol** | Enter a new name and review its edit preview. The VS Code preset uses **F2**. In Explorer, **F2** renames the file. |
| **Tools → Language server → Quick fixes** | Choose an offered text edit and review it. The VS Code preset uses **Primary+Period**. |

Compare **Before** and **After**, then choose **Apply all text changes**. The
preview shows up to 500 characters per line. Changes stay unsaved. Each file has
its own Undo and recovery. **Edit → Undo Workspace Edit…** reviews the last
folder replacement or refactor as a batch and skips files changed since the edit.
Enable language-server features per server in **Configure**.

Batches accept up to 64 complete files, 2 MiB per file, and 8 MiB of combined
source and proposed text. The editor rejects stale previews, overlapping edits,
paths outside the root, file operations, and server commands. Local batches
apply only after every file passes preflight. SSH also preflights all files.
If a later host edit fails, completed files and their Undo remain visible.

**View → Editor → Show inlay hints** shows inferred types and parameter labels
from supported local language servers. Hints follow the active file's edits in
fully loaded documents up to 512 KiB.

### Syntax highlighting

Click the status-bar language to choose a syntax or return to **Automatic**.
The 58 formats include common languages, CUDA, configuration files, Markdown,
LaTeX, CSV, and logs. Definitions support embedded languages and multiline
strings. Large files show quick colors before full highlighting. Installed language
packs appear in the same picker. If a pack declares a server, its preset appears
in **Settings → Language Servers**. Choose its executable and save to enable it.

## Bottom panel

| Bottom panel tab | What it shows |
| --- | --- |
| **Problems** | Build locations and language-server diagnostics. Click a row to jump. |
| **Output** | The latest build and its Cancel action. |
| **Terminal** | The running shell. Escape goes to the shell when focused. |

Drag the top edge to resize. Close the panel to hide it while work continues.
Escape also hides Problems or Output.

### Filtering Problems

| Control | Effect |
| --- | --- |
| Text filter | Matches message, filename, or source. |
| Severity and source | Narrows the list. Build messages without a severity prefix are informational. |
| **Current file** | Shows diagnostics for the file visible in the editor. |
| **Group by file** | Adds file headers. |
| **Next diagnostic / Previous diagnostic** | Follows active filters and wraps. The VS Code preset uses **F8 / Shift+F8**. Stale language positions are rejected. |

Counts show filtered results and overall severity totals. Click the error and
warning counts in the status bar to toggle Problems. Explorer badges include
build and language diagnostics. The catalogue holds up to 10,000 entries and
8 MiB.

### Panel and focus controls

| Action | Where |
| --- | --- |
| **Toggle last used panel** | **View → Panel**. The VS Code preset uses **Primary+J**. |
| **Maximize or restore panel** | **View → Panel**. Restore returns to the remembered height. |
| **Focus editor**, **Focus Sidebar**, **Focus Explorer**, **Focus Search**, **Focus terminal** | Command Palette or your own key bindings. **Focus Sidebar** opens the selected sidebar and focuses its controls. The VS Code preset uses **Primary+1–4** to focus editor groups. |

Hiding the panel preserves the selected tab, output, and shell. Sidebar focus
keeps the current document and panel. Explicit terminal focus can start a
session when enabled. Restoring a disabled terminal shows Problems.

### Notifications and progress

Open **Notifications** from the status bar, **View → Panel**, or the Command
Palette. **Needs attention** shows current errors and warnings. **History**
shows completed, resolved, replaced, and dismissed messages. The filter field
receives focus when you open Notifications. Filter by severity or search by
message, source, or path.

Expand **Details** to copy a message. **Open log** shows output captured for
that operation and focuses **Back to notifications**. Press Enter to return to
the filter. When the saved output ages out, the entry shows **Log expired**.
Clearing history keeps current issues. Dismissing the alert above the editor
keeps its save or recovery retry available in Notifications.

Use **Retry save** while the original document and path are open. Retrying
**Save As** asks for a destination. You can also cancel a running build,
folder search, or language-server operation from Notifications.

## Integrated terminal

Enable **Preferences → Settings → Terminal**, then **Tools → Toggle terminal**
or **Ctrl+`** (**Control+`** on macOS). It is disabled by default. Shells start in
the active project/file directory, or the launch directory; SSH shells run on the
trusted host. Drag the panel edge to resize it.
In Explorer, right-click a folder or file and choose **Open Terminal Here** to
start a new shell in that folder or the file's parent folder.

| Control | Action |
| --- | --- |
| **+** / Ctrl+Shift+T | New shell, up to 16 tabs |
| Tab | Select, drag to reorder, middle-click to close |
| **X** / Ctrl+Shift+W | Close that shell |
| Ctrl+PageUp/PageDown | Previous/next terminal tab |
| **…** / right-click | Rename, restart, stop, close, copy selection |
| Panel close button / toggle shortcut | Hide panel while shells keep running |

<!-- docs-screenshot docs/images/terminal.png | Integrated terminal below a Rust project -->

These keys apply while terminal-focused; macOS uses Cmd for new/close, Control
for tab switching. **Ctrl+C** interrupts; copy/paste uses **Ctrl+Shift+C/V**
(**Cmd+C/V** on macOS). Esc, Tab, arrows, and Control keys go to the shell; click
the editor to resume editing. The command palette remains available.

| Behavior | What to expect |
| --- | --- |
| Paste | Bracketed paste where supported. Limit 256 KiB. |
| Scrollback | Up to 10,000 lines. Hidden tabs still receive output. |
| Titles | Follow the shell by default. **Use shell title** clears a custom title. |
| Stop / Restart | Stop keeps output. Restart clears it. |
| Disable terminal or quit | Ends shells. Sessions and output are discarded. |
| RTL shaping | Changes display. Disable it if a terminal program already reorders text. |
| Graphics or mouse-event forwarding | Unsupported. |

**Settings → Terminal** can use the app font and colors or set them separately.
The app appearance is the default. Terminal font size ranges from 8–40 pt.
Change the terminal colors or a 16-color ANSI palette without restarting local
or SSH shells. A terminal program can still set its own colors.

| `settings.json` key | Example or fields |
| --- | --- |
| `terminal_font` | `{"face":"","size":18}`. An empty face uses the built-in font. A family or font-file path also works. |
| `terminal_colors` | Six-digit hex values for `foreground`, `background`, `cursor`, `selection`, and `selection_text`. Optional `ansi` array of 16 colors. |

Leave the keys out or use `null` to follow the app appearance.

## Source Control

**Ctrl+Shift+G** opens Source Control beside the editor. Select a changed file
to open a diff preview. Double-click the file or preview tab to keep the diff
open. Choose **Pin Diff** from its tab menu to move it to the front of the tab
strip and protect it from bulk close. Hedit restores kept and pinned diff tabs.
Hedit uses Git 2.30+ and honors your Git credential helpers, SSH agent, signing,
and hooks.

Choose **Trust Git Repository** in Source Control to allow status, diffs,
and Explorer Git badges for a local repository. Git can run programs configured
by the repository. Hedit remembers your approval across windows, restarts, and
folder reattachments. If the repository or its Git metadata directory is
replaced, approve it again. Choose **More Actions > Revoke Git Trust** to remove
the saved approval, or **Trust for This Window** to grant temporary access.
Mini Diff can read the stored HEAD version before trust is granted.

| Task | Usage |
| --- | --- |
| Review | **Staged Changes** shows what will be committed. **Changes** shows edits outside the index. Conflicts appear under **Merge Changes**. File rows show short status marks such as **M** for modified and **U** for untracked. Hover over the row to read the full status. |
| Stage | Use the plus and minus buttons to stage or unstage a file, folder, or group. Ctrl-click (Cmd-click on macOS) to select several files or Shift-click for a range. Drag the selection between **Changes** and **Staged Changes**, or run **Git: Stage selected files** or **Git: Unstage selected files**. In the diff, use the hunk buttons or right-click to stage or unstage selected lines. Bulk actions apply to matching files when the list is filtered. |
| Diff | Choose **Automatic**, **Inline**, or **Side by Side**. Use **Previous hunk** and **Next hunk** to navigate the diff. Open **Diff options** to hide unchanged lines or open the Accessible Diff Viewer (**F7**). Click changed lines to show their actions, or Shift-click for a range. Choose **Edit beside diff** to edit the working file in a neighboring editor group. |
| Commit | The commit controls stay visible while the change list scrolls. Enter a message and click **Commit** or press **Ctrl+Enter** (**Cmd+Enter** on macOS). An empty message opens the full commit editor. Use Up and Down in the sidebar message field to recall messages and return to your draft. If nothing is staged, Hedit asks you to review the matching files before staging them. After resolving conflicts, click **Continue**. |
| Commit options | Use the arrow beside **Commit** to amend, commit and push, or commit and sync. A rejected commit keeps the message and staging. |
| Branches | Select the branch name in the status bar to switch or create a branch. Use **More Actions > Branch** to create a branch from another reference or manage branches. Remove linked worktrees from **Worktrees**. Worktree management is available locally with Git 2.36 or later. |
| Remotes | Use the status bar to publish or sync. Sync pulls with fast-forward only, then pushes. **More Actions** includes Fetch, Fetch (Prune), Pull from, Pull (Rebase), Push, and Add Remote. Use the graph to see incoming and outgoing commits. Open **Reconcile with upstream** to review divergent branches and choose merge or rebase. |
| History | Select a commit in **Source Control Graph** to expand its changed files, then select a file to open its diff. Double-click the commit or choose **Open Commit Details** from its context menu for the full message and multi-file review. Hover over the commit to see its author, date, and references. Expand **Timeline** in Explorer for the active file's Git commits and local saved versions. Click an editor gutter change marker to preview a hunk. Right-click in the editor and select **Show Inline Git Blame** to see commit attribution on the current line. |
| Stashes | **Stash options** in the Stashes view and **More Actions > Stash** can save tracked changes, include untracked files, or save only staged changes (Git 2.35 or later). Preview a stash before applying, popping, or dropping it. **Apply** keeps the stash. **Pop** removes it after a successful apply. |
| Discard and undo | Click **Discard Changes** next to **Stage Changes** on a tracked working file, or select changed lines in its diff to discard only those lines. The confirmation starts on **Cancel**. Hedit backs up the file before applying a confirmed discard. **Undo Last Commit** leaves the changes staged, including when undoing the first commit on a branch. |
| Repositories | Use **More Actions** to open or clone a repository. Expand **Repositories** to see changes from open repositories and select a file to switch to its diff. Removing the last attached folder for a repository closes its repository view. Open files and commit drafts are kept. |

<!-- docs-screenshot docs/images/git.png | Source Control with a syntax-colored file diff -->

Conflicts show **Current · ours**, **Incoming · theirs**, and the ancestor.
**Resolve conflict blocks…** opens a local text conflict and lets you take either
side or both for each block. Edit the result, then choose **Complete Merge** to
save and stage a local resolution, or choose **Apply to Editor** to review the
result before saving and staging. Undo restores the original markers in the
editor.

**Use Current/Incoming…** confirms and backs up; **Open to resolve** combines in
the editor. Review and stage afterwards, including deletions. During rebase,
Current is the destination and Incoming the replayed commit. Binary, symlink,
submodule, non-UTF-8, or large conflicts may need a terminal. Refresh externally
changed sides before resolving.

Git jobs run in the background. Cancel stops work; refresh to check its outcome.
**Git output** in the repository menu keeps recent results for the selected
repository. If a repository moves, reopen it. Offline help and editing work
without Git installed.

## Jupyter notebooks

Open an `.ipynb` in a local or SSH workspace to edit its cells. Use **Notebook**
and **JSON Source** to switch views. In Notebook, select a cell from the list,
find text across cell sources, or add a code, Markdown, or raw cell. Save and
undo use the file's normal editor history. An empty `.ipynb` offers **Create
notebook**. Expand **Rendered Markdown** or **Saved outputs** to inspect stored
content and embedded images.

Select an `.ipynb` in Source Control for **Notebook diff**. It shows cell
source changes, additions, removals, moves, and changes to stored outputs and
metadata. Use **Raw diff** for the Git patch, including filtered working files
and files the notebook view cannot parse. Stage and unstage apply to the file.

The cell view supports UTF-8 nbformat 4 notebooks of up to 8 MiB and 10,000
cells. SSH workspace limits still apply. Opening, editing, and reviewing a
notebook require no Jupyter installation. The editor displays existing output.

## Markdown preview

Choose **Source**, **Split**, or **Preview** in **View → Markdown**. Split follows
unsaved source and scrolls with it. Narrow windows stack the panes. Drag the
divider, use its arrow keys, or double-click to restore equal sizes. Choose
Markdown syntax for an untitled note. The mode survives a restart.

<!-- docs-screenshot docs/images/markdown.png | Markdown source beside rendered tables, an equation, and a diagram -->

| Task | Use |
| --- | --- |
| Jump to a heading | **Contents** |
| Copy text or code | Select it or use **Copy** on a code block. |
| Follow a link | Section links stay in the document. Links to existing Markdown files open in Preview. Other existing files open in the editor. Confirm before opening a file outside the document's folder. Right-click to copy the address. |
| Show local images | PNG or JPEG in the document's folder or a subfolder. **Save As** changes the base path. Open external images explicitly through the file browser. |
| Add an equation | Use `$E = mc^2$` inline or `$$ … $$` and fenced `math` for display. Escape a dollar as `\$`. |
| Add a diagram | Use a fenced `mermaid` block. |
| Refresh media | Click **Refresh** or return from Source. |

Tables, lists, tasks, quotes, and GitHub alerts render natively. HTML comments
are hidden. `<br>` adds a line break. Other HTML stays text. Find, Replace,
Go to line, and search results show source.

| Limit | Maximum |
| --- | --- |
| Fully loaded Markdown file | 2 MiB |
| Equation | 16 KiB |
| Diagram | 64 KiB, 1,000 lines, 256 nodes, 1,024 edges |

Equations and diagrams render locally. Unsupported input stays as source with
a hover error and **Copy source**.

## CSV and TSV preview

Open a CSV or TSV file up to 2 MiB, then choose **Table Preview** above the
editor. Click a column header to sort its text. Click a row's line number to
jump to the source. Edits in the source update the table.

## Views and layout

| Feature | Usage |
| --- | --- |
| Panes | **Alt+Shift+1–4**: columns; **Alt+Shift+5**: four-pane grid; **Alt+Shift+8/9**: two/three rows. Drag the divider to resize a two-pane split. **Ctrl+1–4** focuses a group; **Ctrl+Alt+Shift+Right** moves a file. Shared files keep separate cursor/scroll positions |
| Folding | Gutter arrows or **Ctrl+Shift+[/]** fold/unfold. **View → Code folding** includes nesting levels and Fold all. **Ctrl+K, Ctrl+1/2/3** folds a level; **Ctrl+K, Ctrl+J** unfolds all |
| Wrap/rulers | **Ctrl+Shift+W** toggles wrapping; View sets wrap column/rulers (up to eight) |
| Focus | **F11** full screen; **Shift+F11** distraction-free. Distraction-free mode hides the bottom panel and restores its previous state on exit. Opening a panel exits distraction-free mode. |
| Font | **Preferences → Editor font…** filters installed fonts by family/script. **Ctrl++ / Ctrl+- / Ctrl+0** changes/resets size |
| Editor details | **View → Editor** toggles numbers, current-line highlight, whitespace, guides, minimap, tabs, and status bar |

<!-- docs-screenshot docs/images/split-panes.png | Two files open in independent editor groups -->

| Workspace control | Behavior |
| --- | --- |
| Search and Source Control | Keep search inputs, results, and commit drafts while switching sidebars. Search has its own query. **Search options → Open search window** detaches it. |
| Git diff tabs | Select a changed file to reuse the preview tab. Double-click to keep it open. Use the tab menu to pin or unpin it. |
| Activity bar | Open Files, Source Control, Find in files, Remote Explorer, or Settings. Click the active sidebar icon to hide that view. Turn off `show_activity_bar` for the text switcher. |

The status bar shows position, selected characters and lines, indentation, line
endings, encoding, syntax, and recovery. In narrow windows the menus and
status controls can wrap to a second row. Open **Status** to reach secondary
actions. Select the recovery indicator for recovery settings.

**View → Editor → Show sticky scope** keeps the enclosing declaration or
Markdown heading above the visible source while you scroll. Click it to jump
to its line. Code scopes use the file's indentation.

### Tabs in editor groups

Each group has its own tab strip. Open a file in the focused group. The same
document can have different cursor and scroll positions in another group. Text
edits and Undo are shared. Paged files also share the loaded page.

Tab navigation and **Close others**, **Close to the right**, and **Close all**
apply to the focused group. Drag a tab to another group or use **Move file to
other group**. Closing the final dirty view asks before discarding edits.
Empty groups close automatically. Reducing the layout merges the remaining
tabs. Recovery keeps the documents and view positions.

## Large files and logs

| Need | Use |
| --- | --- |
| Browse a file over 2 MiB | Scroll with the mouse wheel or use **Page Up** and **Page Down** to cross page boundaries. **Start**, **Previous**, **Next**, and **End** move between pages of about 256 KiB. |
| Find text or go to a line | Find and **Go to line** can use the whole file. Plain case-sensitive Find reads in blocks in either direction. Regex, case-insensitive, whole-word and selection-only Find use temporary disk space for a search snapshot. |
| Follow a log | **View → Follow log (read only)** follows the end of a saved file. |
| Handle an outside change | Clean files reload. For a modified file, **Compare changes…** keeps replaced editor text in Undo. |

Automatic paging works with the text editor focused, no text selected, and
the file open in only one editor group. Use the page buttons when viewing
the same file in multiple groups. Multiple cursors, code folding, and
Markdown preview require a fully loaded file.

If an edit takes a file over 2 MiB, it stays in paged mode even after
Undo. Undo and Redo return to the page containing the saved caret. Only
the part of a selection on that page can be shown.

After you save a paged file, hedit reopens it from disk on restart. Unsaved
paged edits still need a private recovery copy, which can require as much
disk space as the original file.

## Settings

Open **Preferences → Settings…** with **Ctrl+,**. Choose **User** or **Project**.

| Need | Use |
| --- | --- |
| Find an option | Search by setting name, description, or JSON key. A selected category narrows the search. Use Up/Down, Home, and End to switch categories. |
| Restore defaults | **Modified** shows changes from defaults. Use the individual **Reset** button where offered. |
| Save the visible scope | **Ctrl+S** saves. **Ctrl+W** closes Settings. Valid user changes also save after a short delay. Language servers use **Save configuration** in their detail view. |
| Edit project formatting | **Project** holds defaults and language overrides. Switching scopes keeps the draft. **Save settings** applies it. **Discard draft and reload** reloads saved values. |
| Check which value wins | Expand **Resolved settings for the active file** under Project or User → Formatting. Open an `.editorconfig` source or choose **Refresh sources**. File detection and tab-specific indentation can differ from these defaults. |
| Adjust formatting rules | Choose **Inherit**, **Enabled**, or **Disabled**. `.editorconfig` can override project rules, which can override user defaults. |
| Rebind a command | Open **Key Bindings**. Use one or two keys. `Primary` means Ctrl or macOS Cmd. Reset one binding or all bindings. |

<!-- docs-screenshot docs/images/settings.png | Settings window with the category list and editable preferences -->

Invalid settings keep the last valid value. Incomplete list entries stay
editable. Project saves refuse disk conflicts or an unsaved project-file tab.
The scope label shows whether a setting belongs to this computer or an SSH host.

### Interface appearance

| Setting in **Appearance → Interface** | Values |
| --- | --- |
| `ui_font_face` | Bundled Noto Sans by default. Choose an installed family or an absolute font-file path. |
| `ui_font_size` | 10–20 logical pixels |
| `ui_density` | `compact`, `default`, `comfortable` |

Use **Choose installed font…** to filter by family or script. Settings apply to
menus, tabs, and panels. Editor zoom and terminal overrides have separate
controls. Font files up to 64 MiB load in the background with a built-in fallback.

### The settings file

**Open settings.json** opens the current config. Saving applies changes.
External changes reload on focus. Comments and trailing commas are accepted.
hedit reports unknown keys and preserves invalid files for editing.

| Platform | Configuration folder |
| --- | --- |
| Linux | `~/.config/hedit/` |
| macOS | `~/Library/Application Support/hedit.hedit/` |
| Windows | `%APPDATA%\hedit\hedit\config\` |

Use `HEDIT_CONFIG_DIR` to override it. The folder also holds
`keybindings.json`, `snippets.json`, `macros.json`, and `themes/`. Use
`syntax_specific` for entries such as `{"python":{"tab_size":4}}` or
`build_systems` for custom builds. Unset formatting follows the file style.

### Extensions

**Settings > Extensions** lists first-party extensions with their installation
status. To add a third-party or personal extension, use **Custom extensions >
Install from file** and choose a JSON manifest or a `.hedit-plugin` bundle.

| Task | Where |
| --- | --- |
| Install, update, disable, or uninstall | **Settings → Extensions**. Disabling or updating revokes approvals. |
| Run a command | Command Palette or a personal key binding. |
| Create from a template | **New File from Template…** |
| Change plugin settings | Configure declared settings in **Extensions**. |
| See outcomes and timing | **Recent Lua activity** in **Extensions**. |

| Access | What to review |
| --- | --- |
| Lua document command | Review each command's permissions. **Allow once** covers one invocation where offered. Edit previews let you inspect changes. Undo restores text and selections. |
| **Lua on Save** | Bind a persistently approved command to a language. It can replace the entire eligible local file on Save. Rebind after update or reapproval. A failed hook saves the current editor text. |
| Provider | Persistent approval lists triggers and document access. Results appear in the editor. Stop or revoke to cancel its work. |
| Scoped command | Review each directory, public endpoint, or native tool image separately. Preview workspace edits file by file before **Apply**. An incomplete application retains a recovery record. |

Lua runs in eligible local buffers on supported macOS, Linux, and Windows builds.
Signature verification identifies the publisher. Command and resource approval
remain separate. See the [extension reference](docs/extensions.md) for examples,
manifest fields, fixture tests, and bundle signing.

### PDF Viewer

1. In **Settings > Extensions > First-party extensions**, find **PDF Viewer**
   and select **Install**.
2. Select **Approve and enable** to let the viewer render local PDFs you open.
3. Open a local, unencrypted PDF to view it in a read-only tab.

The worker is included in release packages for Linux, macOS, and Windows.
For a source build, use `make dev` on Linux or macOS, or follow the
[Windows build instructions](DEVELOPER_GUIDE.md#windows-builds).

Limits are 128 MiB and 10,000 pages per file. Use **Reload** if a regenerated PDF
stays stale. Hedit keeps the last preview if a reload fails. Reopen PDF tabs
after restarting. If an editor upgrade changes the bundled worker, select
**Update** for PDF Viewer in Extensions and approve the replacement. Revoke
approval there to clear cached previews. If Settings reports a damaged PDF
Viewer installation, use **Reset installation** to back up the record and
clear the approval, then install the viewer again.

## Appearance

**Preferences → Color theme…** previews built-in/custom themes; Enter keeps one,
Esc restores the previous choice. **Settings → Appearance** has a gallery and
system light/dark following with a separate theme for each. The defaults pair
amber accents with a dark espresso background in Hedit Ink and a light ivory
background in Hedit Paper. The [palette credits](assets/licenses/theme-palettes.md) cover
additional themes.

<!-- docs-screenshot docs/images/themes.png | Appearance settings with built-in theme previews -->

**Customize colors** previews interface/syntax/status colors and contrast.
**Save as new theme…** keeps a copy; Import accepts hedit JSON and TextMate
`.tmTheme`; Export saves current colors. Themes live in the configuration's
`themes/` folder (or `HEDIT_THEMES_DIR`) and can inherit a built-in theme:

```json
{"version": 2, "name": "Violet Ink", "base": "Hedit Ink", "accent": "#B4A0F5"}
```

## CUDA tools

CUDA highlighting works everywhere. Linux **Tools → CUDA panel** uses separately
installed `cuda-gdb`, `compute-sanitizer`, and `nvidia-smi`. Set the debugger path
in Settings. Build with debug symbols, e.g.
`nvcc -g -G examples/cuda/vector_add.cu -o /tmp/vector-add`.

Choose Executable and Args (a JSON list), Start CUDA-GDB, and set function or
`file.cu:line` breakpoints. Run/Continue/Pause/Step/Next/Finish control execution;
Stack/Locals/Devices/Kernels/Threads/Warps and the command console inspect state.
Run sanitizer selects memcheck/racecheck/initcheck/synccheck; GPU info reports
device status. See NVIDIA's [CUDA-GDB](https://docs.nvidia.com/cuda/cuda-gdb/index.html)
and [Compute Sanitizer](https://docs.nvidia.com/compute-sanitizer/ComputeSanitizer/index.html)
references.

## Command line

```text
hedit [--session-dir DIR] [--new] [-w] [FILE[:LINE[:COLUMN]] | FOLDER ...] [-]
```

| Argument | Effect |
| --- | --- |
| File/folder | Open, or create a file on first save; `:LINE[:COLUMN]` sets the location |
| `-` | Read up to 64 MiB from stdin into an unsaved file |
| `--new` | Add an empty note |
| `-w`, `--wait` | Wait until files close; use `git config --global core.editor "hedit -w"` |
| `--session-dir DIR` | Separate session/window in a directory you own, writable only by you. Defaults to `HEDIT_SESSION_DIR` when set. |
| `plugin check`, `plugin test`, `plugin pack`, `plugin keygen` | Validate, test, package, and sign [extensions](docs/extensions.md#develop-and-package) without a window |
| `--lsp list`, `--lsp install ID`, `--lsp verify ID`, `--lsp remove ID` | Manage local language servers without a window. Use `--lsp-dir DIR` to select another server store. |
| `--` | Remaining arguments are filenames |
| `-h`, `--version` | Help/version |

Launches return after window readiness; existing sessions receive files in their
first window. Wayland focus uses the launching terminal's activation token;
without one, the desktop decides whether to focus or show an attention notice.
For remote flags, see [SSH workspaces](#ssh-remote-workspaces).

## Keyboard shortcuts


Choose **Settings → Key Bindings → Shortcut preset** for Hedit or **VS Code ·
common commands** (`keybinding_preset`: `hedit` or `vscode`). Existing settings keep
Hedit. The optional preset maps sidebar visibility, build, symbols, Problems,
Output, splitting, group focus and document formatting to the corresponding
[VS Code shortcuts](https://code.visualstudio.com/docs/reference/default-keybindings),
including platform differences. Other commands retain Hedit bindings. Personal
bindings take priority; conflicting default shortcuts are suppressed and shown
as unbound. Menus, the palette and tooltips show effective shortcuts. Reset restores
the selected preset; switching presets preserves `keybindings.json`. Shell focus
keeps editor shortcuts with the terminal, and editor-only chords stay out of Settings.

Change any shortcut under **Settings → Key Bindings**. Two-key shortcuts such as
**Ctrl+K, Ctrl+D** mean: press the first, then the second.

| Action | Linux / Windows | macOS |
| --- | --- | --- |
| New file / open file / new window | Ctrl+N / Ctrl+O / Ctrl+Shift+N | Cmd+N / Cmd+O / Cmd+Shift+N |
| Save / save as | Ctrl+S / Ctrl+Shift+S | Cmd+S / Cmd+Shift+S |
| Close tab / reopen closed tab / close all tabs | Ctrl+W / Ctrl+Shift+T / Ctrl+K, Ctrl+W | Cmd+W / Cmd+Shift+T / Cmd+K, Cmd+W |
| Recent tab / next and previous tab | Ctrl+Tab / Ctrl+PageDown, Ctrl+PageUp | Control+Tab / Control+PageDown, Control+PageUp |
| Tabs 1–9 | Alt+1–9 | Cmd+1–9 |
| Add folder / sidebar / folder section | Ctrl+Shift+O / Ctrl+K, Ctrl+B / Ctrl+Alt+B | Cmd+Shift+O / Cmd+K, Cmd+B / Cmd+Option+B |
| Go to file / commands / line / symbol | Ctrl+P / Ctrl+Shift+P / Ctrl+G / Ctrl+R | Cmd+P / Cmd+Shift+P / Cmd+G / Cmd+R |
| Find / find in folders | Ctrl+F / Ctrl+Shift+F | Cmd+F / Cmd+Shift+F |
| Replace | Ctrl+H | Cmd+Option+F |
| Select all matches / use selection for Find / quick find | Alt+Enter / Ctrl+E / Ctrl+F3 | Option+Enter / Cmd+E / Cmd+F3 |
| Go to definition / references | F12 / Shift+F12 | F12 / Shift+F12 |
| Switch header/implementation | Alt+O | Option+O |
| Open file under cursor | Alt+D | Option+D |
| Back / forward | Alt+Left / Alt+Right | Control+- / Control+Shift+- |
| Next occurrence / split into lines | Ctrl+D / Ctrl+Shift+L | Cmd+D / Cmd+Shift+L |
| Select all occurrences | Alt+F3 | Control+Cmd+G |
| Add cursor above / below | Alt+Shift+Up / Down | Control+Shift+Up / Down |
| Expand selection / to brackets | Ctrl+Shift+Space / Ctrl+Shift+M | Cmd+Shift+Space / Cmd+Shift+M |
| Expand selection to HTML/XML tag | Ctrl+Shift+A | Cmd+Shift+A |
| Jump to bracket | Ctrl+M | Control+M |
| Copy / cut / paste | Ctrl+C / Ctrl+X / Ctrl+V | Cmd+C / Cmd+X / Cmd+V |
| Paste and indent / paste from history | Ctrl+Shift+V / Ctrl+K, Ctrl+V | Cmd+Shift+V / Cmd+K, Cmd+V |
| Undo / redo / undo selection change | Ctrl+Z / Ctrl+Shift+Z / Ctrl+U | Cmd+Z / Cmd+Shift+Z / Cmd+U |
| Select line / duplicate / delete | Ctrl+L / Ctrl+Shift+D / Ctrl+Shift+K | Cmd+L / Cmd+Shift+D / Cmd+Shift+K |
| Move lines up / down | Ctrl+Shift+Up / Down | Cmd+Shift+Up / Down |
| Insert line below / above | Ctrl+Enter / Ctrl+Shift+Enter | Cmd+Enter / Cmd+Shift+Enter |
| Join lines / indent / unindent | Ctrl+J / Ctrl+] / Ctrl+[ | Cmd+J / Cmd+] / Cmd+[ |
| Uppercase / lowercase | Ctrl+K, Ctrl+U / Ctrl+K, Ctrl+L | Cmd+K, Cmd+U / Cmd+K, Cmd+L |
| Sort lines / case-sensitive sort | F9 / Ctrl+F9 | F9 / Cmd+F9 |
| Line comment / block comment | Ctrl+/ / Ctrl+Shift+/ | Cmd+/ / Cmd+Option+/ |
| Wrap paragraph | Alt+Q | Cmd+Option+Q |
| Transpose | Ctrl+T | Control+T |
| Delete to the start of the line | Ctrl+Shift+Backspace | Cmd+Backspace |
| Complete word | Ctrl+Space | Control+Space |
| Record / play macro | Ctrl+Alt+Q / Ctrl+Alt+Shift+Q | Control+Q / Control+Shift+Q |
| Spell check / next misspelling | F6 / Ctrl+F6 | F6 / Cmd+F6 |
| Next change / revert change | Ctrl+K, Ctrl+. / Ctrl+K, Ctrl+Z | Cmd+K, Cmd+. / Cmd+K, Cmd+Z |
| Source Control | Ctrl+Shift+G | Cmd+Shift+G |
| Toggle integrated terminal (once enabled) | Ctrl+` | Control+` |
| Bookmark / next bookmark / select all bookmarks | Ctrl+F2 / F2 / Alt+F2 | Cmd+F2 / F2 / Option+F2 |
| Build / build with / next error or match | Ctrl+B / Ctrl+Shift+B / F4 | Cmd+B / Cmd+Shift+B / F4 |
| Column layouts and grid | Alt+Shift+1–5 | Cmd+Option+1–5 |
| Two / three rows | Alt+Shift+8 / 9 | Cmd+Option+Shift+2 / 3 |
| Focus a group | Ctrl+1–4 | Control+1–4 |
| Fold / unfold | Ctrl+Shift+[ / Ctrl+Shift+] | Cmd+Shift+[ / Cmd+Shift+] |
| Fold level 1 / 2 / 3 | Ctrl+K, Ctrl+1 / 2 / 3 | Cmd+K, Cmd+1 / 2 / 3 |
| Unfold all | Ctrl+K, Ctrl+J | Cmd+K, Cmd+J |
| Full screen / distraction-free | F11 / Shift+F11 | Control+Cmd+F / Control+Shift+Cmd+F |
| Wrap long lines | Ctrl+Shift+W | Cmd+Shift+W |
| Bigger / smaller / reset font | Ctrl++ / Ctrl+- / Ctrl+0 | Cmd++ / Cmd+- / Cmd+0 |
| Scroll a line | Ctrl+Up / Down | Control+Option+Up / Down |
| Offline user guide | F1 | F1 |
| Settings / quit | Ctrl+, / Ctrl+Q | Cmd+, / Cmd+Q |
| Close the newest window or panel, then extra cursors | Esc | Esc |

With the terminal focused, some keys have different actions:

| Terminal action | Linux / Windows | macOS |
| --- | --- | --- |
| New / close terminal tab | Ctrl+Shift+T / Ctrl+Shift+W | Cmd+Shift+T / Cmd+Shift+W |
| Previous / next terminal tab | Ctrl+PageUp / Ctrl+PageDown | Control+PageUp / Control+PageDown |
| Copy selection / paste | Ctrl+Shift+C / Ctrl+Shift+V | Cmd+C / Cmd+V |
| Interrupt the running command | Ctrl+C | Control+C |
| Send Escape to the shell | Esc | Esc |

## Recovery

Use **File → File History…** or the tab menu to compare a local saved version
with the editor. **Restore into Editor** replaces the buffer as one undoable
edit and leaves saving to you. History holds up to 20 versions per file, with a
64 MiB total budget and a 1 MiB limit per version. Snapshots stay on this computer.
If the history store stays busy, Hedit finishes saving the file and skips the
history snapshot.

Recovery checkpoints keep open tabs and unsaved edits. While you work, hedit
checks for changes every few seconds. Quitting waits for a completed
checkpoint. After a crash or power loss, edits since the last completed
checkpoint can be lost. Use **Save** to write changes to the source file.

When you return, hedit opens clean local files from disk. Split views of the
same document keep their own cursors, selections, folds and scroll positions.
Local Undo starts fresh. If you upgrade from
a version that kept unsaved notes in **Closed files**, those drafts open as
tabs so you can save or discard them. [SSH recovery](#privacy-and-recovery)
and remote Undo stay on the host.

Explorer protects the active local recovery directory, its contents, and folders
that contain it from rename, move, duplicate, trash, and delete actions.

| Situation | What to do |
| --- | --- |
| Check the last session write | Select **Recovery** in the status bar to see the last completed checkpoint. |
| Local checkpoint fails | Keep hedit open. Select each modified tab and use **Save as...** in the alert to save it somewhere writable. After fixing disk space or permissions, choose **Retry checkpoint**. Both actions are also in **Notifications**. |
| A tab is missing | Check open tabs, **Ctrl+P**, and the project and session you launched. For a saved file, try **File → Browse closed files…**. |
| The latest recovery is unreadable | hedit tries the previous copy and keeps `preserved-*` data for manual recovery. |

<!-- docs-screenshot docs/images/recovery.png | Open Markdown draft restored after restarting hedit -->

| Platform | Default local session |
| --- | --- |
| Linux | `~/.local/share/hedit/session/` (`$XDG_DATA_HOME/hedit/session`) |
| macOS | `~/Library/Application Support/hedit.hedit/session/` |
| Windows | `%LOCALAPPDATA%\hedit\hedit\data\session\` |

Close hedit and copy the whole folder before backup/manual rescue. Small buffers
are UTF-8 files under `buffers-*`, indexed by `session.json`. Recovery is not encrypted.

## Troubleshooting

| Problem | Action |
| --- | --- |
| No window | Check graphics support, terminal startup errors, and `hedit.log` in the session folder |
| Session locked | Switch to its open window or use another `--session-dir` |
| Recovery fails | Keep hedit open; check space/permissions and Retry checkpoint |
| Outside change on save | Compare changes or Save As to retain your version |
| Missing Linux file dialog | Run `xdg-desktop-portal` and your desktop's portal |
| Missing glyphs | Install fonts for the script, e.g. `fonts-noto` |
| File rejected | Binary/unsupported encoding; try File encoding |
| Update fails | Read the error; check network/write permissions, reinstall, or rebuild source |
| Terminal unavailable | Enable it in Settings; builds without the feature explain this there |
| Shell exits/won't start | Hover its tab/read the error, check starting directory, then Restart shell |
| Terminal RTL reordered twice | Disable terminal bidirectional shaping |
| SSH fails | Check pinned host key, unlocked agent, helper version, explicit port, and private durable state storage |
| CUDA tool unavailable | Install the tool, check PATH, and read its output |
