# hedit user guide

Press **F1** for offline help. **Contents** jumps to a section, **Back** returns
to your place, and **Esc** closes the guide.

| Start here | Look up |
| --- | --- |
| Set up hedit | [Install](#installation), [update](#updates), [settings](#settings), [appearance](#appearance) |
| Work on files | [Files and folders](#files-and-folders), [editing](#editing), [search](#finding-and-navigating), [layout](#views-and-layout) |
| Work on a project | [Writing code](#writing-code), [Git](#source-control), [terminal](#integrated-terminal), [SSH](#ssh-remote-workspaces) |
| Open other formats | [Notebooks](#jupyter-notebooks), [Markdown preview](#markdown-preview), [large files](#large-files-and-logs), [CUDA](#cuda-tools) |
| Find a command or fix a problem | [CLI](#command-line), [shortcuts](#keyboard-shortcuts), [recovery](#recovery), [troubleshooting](#troubleshooting) |

Examples use Linux and Windows keys. On macOS, use **Cmd** for **Ctrl** and
**Option** for **Alt** unless the [shortcut reference](#keyboard-shortcuts)
shows a different binding. The Command Palette (**Ctrl+Shift+P**) lists commands.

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

The installer authenticates the checksum. For signed releases it uses
`gh attestation verify`. It pins the checksum for the final legacy release.

| Task | How |
| --- | --- |
| Default install | Linux uses `~/.local` and macOS uses `~/Applications`. Add `~/.local/bin` to `PATH` for `hedit`. |
| Choose a version or path | Download the script and run `sh hedit-install.sh --version vX.Y.Z --prefix "$HOME/.local"`. On macOS, `--app-dir /Applications` installs for all users. |
| Verify a manual download | Run `sha256sum -c ARCHIVE.sha256` on Linux or `shasum -a 256 -c ARCHIVE.sha256` on macOS. |
| Install a verified archive | On Linux use its `install.sh` or run `./hedit`. On macOS move **hedit.app** to Applications. Use **Open Anyway** only for a trusted download. |
| Upgrade an older universal app on Apple Silicon | Use the installer or replace the app with the Apple Silicon ZIP. |

To inspect the installer before running it, download it with
`curl -fsSL https://raw.githubusercontent.com/MohamedElashri/hedit/main/install.sh -o hedit-install.sh`.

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
Remove the portable folder or app bundle, and any launcher you installed.
For DEB and RPM, use the package manager. Settings and [recovery data](#recovery)
stay in your profile. Back them up before deleting them.

## Updates

| Installation | How to update |
| --- | --- |
| Writable Linux tarball install | **Help → Check for updates…**. Requires `curl`, GNU `tar`, and a GitHub CLI with `gh attestation verify`. |
| Writable macOS app | **Help → Check for updates…**. Requires `curl` and a GitHub CLI with `gh attestation verify`. Keep custom themes outside the signed bundle. |
| Linux DEB / RPM | Update through the package manager. |
| Linux AppImage | Replace the AppImage. |
| System-owned tarball or source build | Rerun the installer or rebuild the checkout. |
| Windows portable | Close hedit and [replace the ZIP](#windows-installation). |

The updater verifies the checksum, signed provenance, and version before
installation. On macOS it also checks the app signature. A failed install
restores the previous version. Choose **Restart hedit** or **Later**.

## Files and folders

| Task | How |
| --- | --- |
| Create or name a note | **Ctrl+N**; **File → Name unsaved file…** gives it a title |
| Open | **Ctrl+O**, drag files/folders into the window, or `hedit .` |
| Save the active file | Choose **Save** from the **File** menu or press **Ctrl+S** (**Cmd+S** on macOS). |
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

In the close prompt, **Tab** and **Shift+Tab** move between choices, **Enter**
chooses, and **Esc** cancels. Release the key between **Close all** prompts.
[Leave a draft open when quitting to restore it later.](#recovery)

| Project or file setting | Where |
| --- | --- |
| Folder list and formatting | **Project → Save project as…** writes `.hedit-project`. Open it from Project or the CLI. |
| Personal tabs, unsaved text, layout | Hedit keeps project drafts in the local recovery session. Reopen the project in that session to restore its tabs and drafts. Separate windows keep separate copies. |
| Defaults and language overrides | **Project settings…** offers GUI and JSON views. **Save settings** applies a valid draft. `.editorconfig` can override project settings. |
| Encoding | UTF-8 and BOM-marked UTF-16 open directly. **File → File encoding…** reopens or saves other supported encodings. Unrepresentable text and binary files are refused. |
| Line endings | **Edit → Line endings** converts LF and CRLF. |

| When opening a project | What happens |
| --- | --- |
| Switch from another project | The outgoing drafts stay in that window's private session. |
| Start with loose drafts | The drafts stay open alongside the project tabs. |
| Restore an older or incomplete session | Tabs stay outside the project. Reopen the project in that window for its private drafts. Compare duplicates before closing either. |
| Migrate an adjacent workspace file | Hedit keeps the original and writes future checkpoints to the session. Keep `*.hedit-workspace.json` and `*.hedit-workspace` out of Git. If ownership is ambiguous, Notifications shows the preserved file. |
| Save a draft based on missing or changed disk data | Use **Compare with disk…** or **Save As** to protect the existing file. |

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

**Settings → Folders & Search** controls exclusions, reveal, compact folders,
Git badges, and diagnostic counts. Git badges describe disk state. SSH badges
require execution trust and refresh on focus or **Refresh folders**. Hover
that control for indexing limits. Filename indexing skips directory symlinks.

## SSH remote workspaces

SSH support is experimental. hedit opens a separate local window. The host
handles files, search, recovery, and any trusted Git, build, or shell commands.

### Connect

Expand a host in **Remote Explorer** and select a saved folder, or choose
**Connect via SSH** to enter a host, alias, or `user@host`. Verify the host key
with OpenSSH first.

<!-- docs-screenshot docs/images/ssh.png | Remote Explorer with saved folders under their SSH hosts -->

| In Remote Explorer | Use it to |
| --- | --- |
| **Open remote home in a new window** | Connect to a configured host from its row. Use a saved folder to restore that workspace's tabs and active file. |
| **Browse folders** | Preview directories on a host and choose a workspace. Reopening a saved folder uses its saved recovery directory. |
| **Refresh SSH hosts** | Read the active config again. hedit also checks included files for changes. |
| **SSH configuration...** | Open the local config or apply a different absolute config path. Use the default to read user and system config. |
| **Manage visible hosts...** | Show all aliases (the default) or select which ones appear. The Connect picker can still find every discovered alias. |
| **Connection settings...** | Right-click a host or folder to override its user, port, trusted config, or private recovery directory. Manual helpers need absolute helper and recovery paths. |

| Setup question | Answer |
| --- | --- |
| Why is an alias missing? | Check **SSH configuration warnings**. Discovery reads `Host` and `Include`, skips wildcards and negation, and leaves option resolution to OpenSSH. |
| Where does the helper come from? | Hedit installs the matching helper under your non-root account. Cross-platform downloads require `curl` and `gh attestation verify`. |
| I installed a helper manually. | Replace it with the editor's matching protocol 16 helper. Managed connections handle upgrades. |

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

Drafts, Undo, and recovery live on the host. Local diagnostics can contain
host names and paths. OS swap, crash reports, and clipboard managers can still
retain text. Keep the host state and SQLite sidecars together. Closing the window
stops tracked tools. Idle workers exit after five minutes.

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

Arabic and Hebrew use visual caret movement. Save and Copy preserve logical
text order. Markdown source and Preview use the same text shaping, including
Arabic vowel marks. Prose follows the paragraph's first strong character.
Code uses a left-to-right base direction and keeps Arabic words in reading
order. Terminal RTL is configured separately.

## Finding and navigating

### Search and replace

| Scope | How |
| --- | --- |
| Current file | **Ctrl+F** or **Ctrl+H**. Enter and Shift+Enter move through matches. Use regex, case, whole words, or selection only. `${1}` inserts a capture group. |
| Open folders | **Ctrl+Shift+F** searches disk and open drafts, honoring Git ignores. Extend the context or filter with `*.rs, *.cu`. **F4 / Shift+F4** moves through results. |
| One folder | Right-click a folder → **Find in This Folder**. **Clear scope** widens the search. |
| Reuse a query or results | In **Search options**, use **Saved Searches** for queries or **Pin search results** for a result tab in this session. |

<!-- docs-screenshot docs/images/search.png | Search results grouped by file in the sidebar -->

Use **Alt+Enter** to select all matches. Narrow the query when selecting or
replacing more than 20,000 matches. In a file, Replace All is one Undo step.
Folder replacements have their own review and Undo.

```text
Enter replacement → Preview → Review files → Apply
```

Open files stay unsaved. Closed files are written only if they still match
what you reviewed. **Undo replacements** skips files changed since the batch.

### Jump to a location

| Need | Shortcut |
| --- | --- |
| Open a file | **Ctrl+P** matches letters in order. Append `@symbol`, `:42:7`, or `#text`. Without a path these target the current file. |
| Find a workspace symbol | Type `@@name` in **Ctrl+P** for local project functions and types. |
| Search commands, symbols, or lines | **Ctrl+Shift+P**, **Ctrl+R**, or **Ctrl+G**. |
| Go to a definition or reference | **F12** or **Shift+F12**. Local files can fall back to source indexing. |
| Open a related file | **Alt+O** switches between headers and implementations. **Alt+D** opens the local path under the cursor. Quote spaces. |
| Copy or revisit a location | **Copy File Location** copies `path:line:column` for **Ctrl+P**. Use **Alt+Left/Right** for navigation history. |
| Bookmark a line | **Ctrl+F2** toggles. **F2 / Shift+F2** navigates. **Goto → Bookmarks…** lists them. |

**Settings → General → Automatically refresh workspace** watches local folders
and open-file parents. Hover **Refresh folders** for coverage, or click it to
rescan local or SSH paths. A clean active file reloads after an outside change.
Unsaved edits stay in the editor behind a conflict banner.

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

Completion combines language servers, snippets, and words from fully loaded
files. Set `auto_complete_commit_on_tab` to reserve Enter for newlines.
Use **Tab** and **Shift+Tab** to move between snippet fields.

| Snippet syntax | Effect |
| --- | --- |
| `$1`, `${1:default}`, `$2` | Fields. Repeated numbers mirror edits. Use Tab or Shift+Tab to move between fields. |
| `$0` | Final cursor |
| `${SELECTION}` | Selected text |
| `\$`, `\}` | Literal characters |

Gutter markers compare with Git HEAD or the saved file (`mini_diff`).
Use **Tools → Compare file with Git HEAD…** or stage in [Source Control](#source-control).

| Build type | Configuration |
| --- | --- |
| Built-in | CUDA, C/C++, Rust, Python, and Make. Install the tool separately. |
| Custom | `build_systems` entries use `name`, `shell_cmd`, `selector`, and optional `file_regex` with file, line, optional column, and message groups. A matching name overrides a built-in. |
| Variables | `$file`, `$file_path`, `$file_name`, `$file_base_name`, `$file_extension`, `$folder`. |

Build saves the active file before review. Check the command, working directory,
and SSH host if shown, then choose **Run build**. Custom builds use `sh` on
Linux, macOS, and SSH hosts, and `cmd.exe` on Windows.

### Project tasks

Add a `tasks` array to a `.hedit-project` file. Reopen the project if it is local.

```json
"tasks": [
  {"name": "Build", "shell_cmd": "cargo build"},
  {"name": "Test", "shell_cmd": "cargo test", "working_dir": "."},
  {"name": "Lint", "shell_cmd": "cargo clippy"}
]
```

| To | Use |
| --- | --- |
| Run a task | **Tools → Run Project Task…**. Review the command and directory, then choose **Run task**. |
| Rerun a task | **Ctrl+Alt+Shift+B** (**Cmd+Option+Shift+B** on macOS). Review again if the definition or working directory changed. |
| Run remotely | Open the project file on the host or enter its path. Grant execution trust before running. |
| Run Rust tests | In a saved local Rust file, use **Tools → Run Test at Cursor** or **Run Tests in File**. Review the Cargo command. |

Tasks use saved files. `working_dir` defaults to the project file's directory
and must stay inside it. Tasks share build variables and `file_regex`. See
Output and Problems for results. Use **Cancel** in Output to stop a task.

### Language servers

Open **Settings → Language Servers** or **LSP** in the status bar. For a
local project, select a file and choose **Trust Workspace for Language Servers**.
Servers can run project code. Trust applies to that folder in this window and
ends on revocation, closing the folder, or replacing it on disk.

| Install choice | Servers and setup |
| --- | --- |
| Managed | rust-analyzer, clangd, ty, Ruff, LuaLS, Tombi. Install, repair, or remove in Settings. Upstream GitHub releases need a SHA-256 digest. Downloads need `curl`. Updates are manual. |
| External preset | gopls, TypeScript/JavaScript, HTML, CSS, JSON, YAML, shell, pylsp, Taplo. **Configure → Detect installed on PATH** finds an installed executable without running or installing it. |
| Other external server | **Add external server…**. Supply an ID, comma-separated syntax IDs, an absolute executable, arguments as a JSON array, and settings as a JSON object. Install its runtime separately. |

| Setup issue | What to do |
| --- | --- |
| Managed install needs verification | Choose **Verify installed version**. If the archive is unavailable or the executable changed, choose **Update / Repair**. |
| Rust or C/C++ needs project context | Install Rust and `rust-src` for Rust. Provide `compile_commands.json` for C/C++. |
| Windows npm wrapper | Select `node.exe` and pass the server script and `--stdio` in arguments. |
| SSH server setup | Use the matching helper and grant execution trust. Executables run on the host, navigation stays in the workspace, and revocation or disconnect stops workers. |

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

Servers use saved, fully loaded files up to 4 MiB. A workspace can run eight
servers and synchronize 32 documents totaling 32 MiB. SSH snapshots have a
4 MiB total budget. Active files and higher-priority eligible servers take
precedence. Diagnostics combine results. Python defaults to ty for intelligence
and Ruff for linting and formatting.

Use a server's **Configure → Features** to control semantic highlighting.
**View → Editor → Show inlay hints** displays supported local hints up to
512 KiB. Server snippets can contain placeholders. Server commands and
unsolicited workspace edits are unsupported.

```sh
hedit --lsp list
hedit --lsp install rust-analyzer
hedit --lsp verify rust-analyzer
hedit --lsp remove rust-analyzer
hedit --lsp-dir /absolute/private/server-store --lsp list
```

`list` prints JSON. `install` activates a verified stable release, `verify`
checks the managed executable against its recorded release, and `remove`
deletes the registration and hedit-owned packages. External executables
stay installed.

#### Rename Symbol and Quick Fixes

| Command | What to do |
| --- | --- |
| **Tools → Language server → Rename symbol** | Enter a new name and review its edit preview. The VS Code preset uses **F2**. In Explorer, **F2** renames the file. |
| **Tools → Language server → Quick fixes** | Choose an offered text edit and review it. The VS Code preset uses **Primary+Period**. |

Review **Before** and **After**, then choose **Apply all text changes**.
Changes stay unsaved. Use a file's Undo or **Edit → Undo Workspace Edit…**
to review a batch reversal. The latter skips files that changed since the edit.

A batch accepts up to 64 files, 2 MiB each, and 8 MiB combined. All files
must pass preflight. If a later SSH edit fails, completed edits and their
Undo stay available.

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

Open **Notifications** from the status bar or **View → Panel**. Filter by
severity, message, source, or path.

| View or action | Use |
| --- | --- |
| **Needs attention** | Current errors and warnings. Dismissed alerts keep their retry actions. |
| **History** | Completed and dismissed operations. Clearing it preserves current issues. |
| **Details** / **Open log** | Copy the message or inspect the operation's saved output. **Back to notifications** restores filter focus. |
| **Retry save** / **Cancel** | Retry while the original tab and path remain open, or cancel an active build, search, or language-server operation. |

## Integrated terminal

Enable **Settings → Terminal**, then press **Ctrl+`** (**Control+`** on macOS).
The shell starts in the project or file directory, or the launch directory.
Use **Open Terminal Here** from Explorer to choose a folder. On SSH, the shell
runs on the trusted host.

| Control | Action |
| --- | --- |
| **+** / Ctrl+Shift+T | New shell, up to 16 tabs |
| Tab | Select, drag to reorder, middle-click to close |
| **X** / Ctrl+Shift+W | Close that shell |
| Ctrl+PageUp/PageDown | Previous/next terminal tab |
| **…** / right-click | Rename, restart, stop, close, copy selection |
| Panel close button / toggle shortcut | Hide panel while shells keep running |

<!-- docs-screenshot docs/images/terminal.png | Integrated terminal below a Rust project -->

When the terminal has focus, **Ctrl+C** interrupts the shell. See the
[terminal shortcuts](#terminal-shortcuts) for Copy, Paste, and tab switching.

| Behavior | What to expect |
| --- | --- |
| Paste | Bracketed paste where supported. Limit 256 KiB. |
| Scrollback | Up to 10,000 lines. Hidden tabs still receive output. |
| Titles | Follow the shell by default. **Use shell title** clears a custom title. |
| Stop / Restart | Stop keeps output. Restart clears it. |
| Disable terminal or quit | Ends shells. Sessions and output are discarded. |
| RTL shaping | Changes display. Disable it if a terminal program already reorders text. |
| Graphics or mouse-event forwarding | Unsupported. |

Terminal font and color overrides are under **Settings → Terminal**. Font
size ranges from 8–40 pt. Changes apply to running shells.

| `settings.json` key | Example or fields |
| --- | --- |
| `terminal_font` | `{"face":"","size":18}`. An empty face uses the built-in font. A family or font-file path also works. |
| `terminal_colors` | Six-digit hex values for `foreground`, `background`, `cursor`, `selection`, and `selection_text`. Optional `ansi` array of 16 colors. |

Leave the keys out or use `null` to follow the app appearance.

## Source Control

Open **Source Control** with **Ctrl+Shift+G**. Enable **Automatic local Git** in
**User Settings** to use Git across local repositories. The setting is off by
default. With it on, Hedit uses Git 2.30+ and your configured credentials,
signing, and hooks. Even background status and badge refreshes can run programs
configured by a repository. SSH Git follows the SSH workspace's execution trust.
Switch between **Changes**, **History**, **Branches**, and **Stashes** from the
sidebar. On a narrow sidebar, use the **View** menu above the commit controls.
Git progress, errors, and output appear at the bottom of the active Source Control pane.

```text
Changes  ── stage ──▶  Staged Changes  ── commit ──▶  History
         ◀─ unstage ─
```

| Task | Where |
| --- | --- |
| Preview or keep a diff | Click a file to preview it. Double-click to keep it. **Pin Diff** protects the tab from bulk close. |
| Stage files, hunks, or lines | Use **Stage all** or **Unstage all** for a group, or the plus and minus on individual files. You can also drag files between groups or stage from a diff. Ctrl-click selects multiple files, Shift-click selects a range, and **Stage matches** stages the filtered files. |
| Read a diff | Choose **Inline** or **Side by Side**, step through hunks, or open the Accessible Diff Viewer with **F7**. Use **File tools > Edit beside diff** to open the working file next to the review. |
| Commit | Enter a message and choose **Commit** or **Ctrl+Enter**. Leave it empty for the full editor. The arrow shows amend, push, and sync options. |
| Branches or worktrees | Open **Branches** to switch, track, or manage branches. If a branch is checked out in another local worktree, use **Open** beside it to open that worktree. You can also switch branches from the status bar. Local worktrees require Git 2.36+. |
| Publish, fetch, or sync | On a clean branch, the Changes panel offers **Publish Branch** when there is no upstream, or **Sync Changes** when commits are incoming or outgoing. Publishing uses the only configured remote or lets you choose or add one. Sync pulls from the upstream using Git's pull settings and pushes outgoing commits to that branch. Use **Branches > Remotes** to fetch from one remote, or **Reconcile with upstream** to review and choose merge or rebase. |
| Review history | Expand a commit in **Source Control Graph** for file diffs. **Open Commit Details** opens the full commit. Explorer **Timeline** shows file history. |
| Stash | Use **Stash options**. **Apply** keeps the stash. **Pop** removes it after successful application. |
| Discard or undo | Choose the **Discard Changes** undo-arrow icon under **Unstaged Changes** or in a file review. The confirmation starts on Cancel. Discard backs up tracked files before restoring them from the index and moves regular untracked files to the system Trash where available. Over SSH or when Trash is unavailable, hedit backs up untracked files before removing them. **Git output** reports backup paths. **Undo Last Commit** leaves the changes staged. |
| Change repositories | Use **More Actions** to open or clone. Expand **Repositories** to switch between attached projects. |
| Close a repository | Choose **Close Repository** in Source Control's **More Actions** menu. The repository stays closed after restarting hedit. The folder and file tabs stay open. Reopen the repository from the same menu or open its folder again. |

<!-- docs-screenshot docs/images/git.png | Source Control with a syntax-colored file diff -->

For a local text conflict, open **Resolve conflict blocks…**, pick sides per
block, then review the result. **Complete Merge** saves and stages it. During
rebase, **Current** is the destination and **Incoming** is the replayed commit.
Unsupported conflicts may need a terminal. Check **Git output** for job results.

## Jupyter notebooks

Open an `.ipynb` locally or over SSH. Hedit supports UTF-8 nbformat 4 files
up to 8 MiB and 10,000 cells. SSH limits still apply.

| To | Use |
| --- | --- |
| Edit cells or raw JSON | Switch between **Notebook** and **JSON Source**. Save and Undo use the file's normal history. |
| Create a notebook | Choose **Create notebook** in an empty `.ipynb`. |
| Inspect existing content | Expand **Rendered Markdown** or **Saved outputs**. |
| Review changes in Git | Use **Notebook diff** for cell and output changes or **Raw diff** for the Git patch. Stage or unstage the file. |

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

Use **Status** for secondary controls in a narrow window. Select **Recovery**
for checkpoint status. **View → Editor → Show sticky scope** pins the enclosing
code declaration or Markdown heading above the source. Click it to jump.

### Tabs in editor groups

| Shared by every view of a file | Independent in each group |
| --- | --- |
| Text, Undo, and the loaded page of a large file | Tab order, cursor, selection, and scroll position |

Open or close tabs in the focused group. Drag a tab to another group or use
**Move file to other group**. Closing the last dirty view prompts before
closing. Reducing the layout merges the remaining tabs.

## Large files and logs

| Need | Use |
| --- | --- |
| Browse a file over 2 MiB | Scroll with the mouse wheel or use **Page Up** and **Page Down** to cross page boundaries. **Start**, **Previous**, **Next**, and **End** move between pages of about 256 KiB. |
| Find text or go to a line | Find and **Go to line** can use the whole file. Plain case-sensitive Find reads in blocks in either direction. Regex, case-insensitive, whole-word and selection-only Find use temporary disk space for a search snapshot. |
| Follow a log | **View → Follow log (read only)** follows the end of a saved file. |
| Handle an outside change | Clean files reload. For a modified file, **Compare changes…** keeps replaced editor text in Undo. |

Automatic paging needs editor focus, an empty selection, and a single view
of the file. Use page buttons in split views. Multiple cursors, folding, and
Markdown preview require a fully loaded file.

An edit that crosses 2 MiB keeps the file paged even after Undo. Undo and Redo
return to the saved caret's page. Unsaved recovery can use as much disk space
as the original file.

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

Install a JSON manifest or `.hedit-plugin` bundle under **Settings → Extensions
→ Custom extensions → Install from file**. Review the requested access before
running a command.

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

Release packages include the worker. Source builds use `make dev` on Linux
or macOS or the [Windows build instructions](DEVELOPER_GUIDE.md#windows-builds).

| Situation | What to do |
| --- | --- |
| Stale preview | Choose **Reload**. A failed reload keeps the last preview. |
| Updated worker | Choose **Update** and approve it in Extensions. |
| Damaged installation | Use **Reset installation**, then install again. |

PDFs reopen manually after restart. Each file can be up to 128 MiB and 10,000 pages.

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

| To | Use |
| --- | --- |
| Debug | Set **Executable** and **Args** (a JSON array). Start CUDA-GDB and set a function or `file.cu:line` breakpoint. [CUDA-GDB reference](https://docs.nvidia.com/cuda/cuda-gdb/index.html) |
| Check correctness | Choose **Run sanitizer** and select memcheck, racecheck, initcheck, or synccheck. [Compute Sanitizer reference](https://docs.nvidia.com/compute-sanitizer/ComputeSanitizer/index.html) |
| Inspect devices | Use **GPU info**. |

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

Under **Settings → Key Bindings**, choose **Hedit** or **VS Code · common
commands**. Personal bindings take priority and stay in `keybindings.json`
when you change presets. Menus show the active shortcuts. For two-key
shortcuts, press the first chord, then the second.

### Files and windows

| Action | Linux / Windows | macOS |
| --- | --- | --- |
| New file / open file / new window | Ctrl+N / Ctrl+O / Ctrl+Shift+N | Cmd+N / Cmd+O / Cmd+Shift+N |
| Save / save as | Ctrl+S / Ctrl+Shift+S | Cmd+S / Cmd+Shift+S |
| Close tab / reopen closed tab / close all tabs | Ctrl+W / Ctrl+Shift+T / Ctrl+K, Ctrl+W | Cmd+W / Cmd+Shift+T / Cmd+K, Cmd+W |
| Recent tab / next and previous tab | Ctrl+Tab / Ctrl+PageDown, Ctrl+PageUp | Control+Tab / Control+PageDown, Control+PageUp |
| Tabs 1–9 | Alt+1–9 | Cmd+1–9 |
| Add folder / sidebar / folder section | Ctrl+Shift+O / Ctrl+K, Ctrl+B / Ctrl+Alt+B | Cmd+Shift+O / Cmd+K, Cmd+B / Cmd+Option+B |

### Find and navigate

| Action | Linux / Windows | macOS |
| --- | --- | --- |
| Go to file / commands / line / symbol | Ctrl+P / Ctrl+Shift+P / Ctrl+G / Ctrl+R | Cmd+P / Cmd+Shift+P / Cmd+G / Cmd+R |
| Find / find in folders | Ctrl+F / Ctrl+Shift+F | Cmd+F / Cmd+Shift+F |
| Replace | Ctrl+H | Cmd+Option+F |
| Select all matches / use selection for Find / quick find | Alt+Enter / Ctrl+E / Ctrl+F3 | Option+Enter / Cmd+E / Cmd+F3 |
| Go to definition / references | F12 / Shift+F12 | F12 / Shift+F12 |
| Switch header/implementation | Alt+O | Option+O |
| Open file under cursor | Alt+D | Option+D |
| Back / forward | Alt+Left / Alt+Right | Control+- / Control+Shift+- |

### Edit and select

| Action | Linux / Windows | macOS |
| --- | --- | --- |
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

### Project tools

| Action | Linux / Windows | macOS |
| --- | --- | --- |
| Next change / revert change | Ctrl+K, Ctrl+. / Ctrl+K, Ctrl+Z | Cmd+K, Cmd+. / Cmd+K, Cmd+Z |
| Source Control | Ctrl+Shift+G | Cmd+Shift+G |
| Toggle integrated terminal (once enabled) | Ctrl+` | Control+` |
| Bookmark / next bookmark / select all bookmarks | Ctrl+F2 / F2 / Alt+F2 | Cmd+F2 / F2 / Option+F2 |
| Build / build with / next error or match | Ctrl+B / Ctrl+Shift+B / F4 | Cmd+B / Cmd+Shift+B / F4 |

### Layout and focus

| Action | Linux / Windows | macOS |
| --- | --- | --- |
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

### Terminal shortcuts

| Terminal action | Linux / Windows | macOS |
| --- | --- | --- |
| New / close terminal tab | Ctrl+Shift+T / Ctrl+Shift+W | Cmd+Shift+T / Cmd+Shift+W |
| Previous / next terminal tab | Ctrl+PageUp / Ctrl+PageDown | Control+PageUp / Control+PageDown |
| Copy selection / paste | Ctrl+Shift+C / Ctrl+Shift+V | Cmd+C / Cmd+V |
| Interrupt the running command | Ctrl+C | Control+C |
| Send Escape to the shell | Esc | Esc |

## Recovery

```text
Edit ── Save ──▶ Source file
  └── Checkpoint ──▶ Local session ── Restart ──▶ Open tabs and drafts
```

| To recover | Where to look |
| --- | --- |
| Open tabs, unsaved text, and view positions | Reopen the same session. Quitting waits for a checkpoint. A crash can lose edits since the last checkpoint. Clean tabs read from disk and local Undo starts fresh. |
| A previous saved version | Open **File → File History…**. **Restore into Editor** applies one undoable edit. History keeps 20 versions per file, up to 1 MiB each and 64 MiB total. |
| SSH work | Reconnect to the same [host recovery session](#privacy-and-recovery). |

Drafts in older closed-file lists reopen as tabs. Explorer protects the active
local recovery directory. If File History is busy, Save still writes the file.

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
