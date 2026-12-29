# Changelog

## [Unreleased]

## [0.9.7] - 2026-12-29

### Changed

- Distinguish primary, secondary, destructive, and cancel actions across themes, including file and Git menus.
- Give Commit a filled button and Publish Branch and Sync Changes an outline.
- Publish directly to a single remote, or choose or add a remote when needed.
- Sync with the configured upstream branch using Git's pull settings, including when its branch name differs from the local branch.
- Offer Discard Changes for untracked files and move confirmed removals to Trash or keep a backup.

### Fixed

- Shape Arabic consistently in Markdown Source, Split, Preview, and editor controls, keeping tashkeel attached and mixed-direction text readable.
- Preserve Arabic marks across formatting and order Arabic-Indic digit groups around punctuation. Keep Markdown footnote references in the paragraph and prevent Arabic text from overlapping inline media.
- Keep the caret moving in the pressed arrow's direction at Arabic and Latin text boundaries.
- Keep Find from scrolling the editor when the selected match is already visible.

## [0.9.6] - 2026-12-29

### Changed

- Reduce package size by omitting raw fonts and dictionary data already embedded in hedit. Their licenses still ship with the guides.
- Validate PDF tile pixels once before sending them to the editor.
- Speed up repeated advanced Find in paged files and bracket matching in the editor.
- Reduce copying during language-server sync and SSH editing.
- Refresh Git status and push targets with fewer subprocesses.
- Reuse language-server configuration and project lookups, and send changed documents when a remote helper supports incremental snapshots.
- Prepare CSV and TSV previews in the background so editing can continue while large tables are parsed and sorted.
- Reduce repeated SSH reply encoding and disk reads when searching unopened files on the remote host.
- Reduce repeated layout work while scrolling Markdown Preview and updating spelling, tabs, and Sticky Scope.
- Update latex-rust, notify, plist, rustix, and zip.

### Fixed

- Refresh cached paged Find results when an external rewrite preserves the file modification time.
- Skip unchanged files when building SSH folder replacement plans, even when the preview budget is nearly full.

## [0.9.5] - 2026-12-28

### Fixed

- Close open folders and their Git repositories when clicking the X in the Files sidebar.

## [0.9.4] - 2026-12-28

### Fixed

- Close a Git repository when its root folder is removed from Explorer, even if a subfolder stays open.
- Keep repository and folder removal actions visible in short windows and let the rest of each menu scroll.

## [0.9.3] - 2026-12-28

### Changed

- Add direct Source Control navigation for Changes, History, Branches, and Stashes, with a compact view menu at narrow widths.
- Label staging, branch, and remote actions, and keep file actions in the same toolbar for text and notebook reviews.
- Use an undo-arrow icon for Discard Changes in the sidebar and diff toolbar.
- Replace per-repository Git approvals with one opt-in setting for automatic local Git.
- Improve the layout of history, comparison, commit, tag, recovery, worktree, and Timeline controls at narrow widths and large UI font sizes.
- Use flat Git actions with hover and focus outlines. Show Git progress and results below the controls so common actions stay in place.

### Fixed

- Collapse the Source Control Graph when a short window needs more room for the Changes list.
- Close a diff preview when discarding the file's last change.
- Keep repositories closed across app restarts while leaving their folders in Explorer.
- Clear Explorer Git badges when their repository is closed.
- Reopen the containing Git repository when a child folder is opened again.
- Report unsaved editor changes before asking to confirm Discard.
- Keep diff rows in place when selecting lines, and fit hunk actions on one line.
- Offer to open a branch's linked worktree from the Branches list.
- Defer periodic Git refreshes while a menu is open.

## [0.9.2] - 2026-12-28

### Changed

- Remove the top-right Save button. Save from the File menu or with the keyboard shortcut.

### Fixed

- Keep removed Explorer repositories detached when Git discovery finishes late. Use Close Repository in Source Control to detach a repository while keeping its folder and files open.
- Keep the editor caret and Explorer file list steady during saves.
- Avoid rebuilding workspace watches after saves that leave the folder structure intact.
- Keep idle terminal sessions from repainting the editor when their panel is hidden.
- Skip history, stash, and worktree refreshes when only the status bar is showing local Git information.
- Reuse syntax colors and text layout when returning to an unchanged Rust tab.
- Reuse the text index after typing instead of updating it again on the next frame.

## [0.9.1] - 2026-12-27

### Changed

- Soften the contrast between the sidebar and editor backgrounds across themes.

### Fixed

- Removing a folder from Explorer closes its Git review tabs and detaches the repository when no other open folder uses it, including when a folder alias no longer resolves.
- Preserve custom project settings and JSON fields when saving a project.
- Restore the previously assigned theme for the selected light or dark appearance when reverting.
- Remove trailing line endings on save when EditorConfig sets insert_final_newline to false.
- Associate Settings controls with their setting names for screen readers.
- Make the visible system appearance label searchable in Settings.
- Reject duplicate IDs when adding an external language server.
- Preserve external keybinding edits when saving an unrelated shortcut change.
- Cancel shortcut recording when its control loses focus or leaves the active Settings view.
- Apply saved project indentation settings to open tabs while preserving per-tab overrides.
- Keep new snippets inactive until they have a trigger and a body.

## [0.9.0] - 2026-12-27

### Added

- Linux screen readers can read editor text and selections, identify the active tab and dialog controls, and announce the active terminal shell through AT-SPI.
- Scroll between pages of large files with the mouse wheel or Page Up and Page Down.
- Save the active file from the menu bar. If a local recovery checkpoint fails, save the active draft elsewhere or retry the checkpoint.

### Changed

- Quitting checkpoints open tabs, drafts, split groups, and cursor positions. Clean files reopen from disk and local Undo and Redo history starts fresh.
- Closing the last view of a modified file or an unsaved note offers Save, Discard, or Cancel. Closed Files lists the last ten distinct saved paths. Older unsaved notes reopen as tabs, and loose drafts stay open when you load a project.
- Redesigned tabs, menus, dialogs, and tool panels with more consistent controls and clearer keyboard focus. Narrow windows keep secondary actions accessible, and destructive confirmations start on Cancel.
- Hedit Paper and Hedit Ink use warmer colors and amber accents. Custom theme colors carry over.
- Large logs and long unwrapped ASCII lines use less memory and respond faster to typing. Plain-text search, jumps between distant lines, and draft checkpoints also take less time.
- Reorganized the user and developer guides around task tables and diagrams.

### Fixed

- Quit from the macOS app menu or with Cmd+Q now waits for session recovery to be written.
- Input-method composition stays out of saves, restored drafts, and Undo until committed. Cancelling preserves the selection.
- Undo and Redo keep the cursor on the edited line when an edit moves a file into paged mode. Copy and Cut use the current selection even when the selection shortcut and clipboard action arrive together.
- Two-key shortcuts work when you release and press the modifier between keys. On Linux, Alt+Shift+1 returns to a single pane without replacing the selected text.
- Preserve piped input if the editor window fails to open, and keep project drafts separate from tabs opened outside the project during recovery.
- On Windows, retry cleanup when a temporary native tool file stays open briefly after the tool exits.

## [0.8.7] - 2026-12-25

### Added

- Expand commits in the Source Control Graph and open individual file diffs without leaving the changes list.
- Render Arabic and mixed-direction text in Git commit messages and history.
- Show a Discard Changes button next to Stage Changes on tracked working files in Source Control.

### Changed

- Keep the commit controls visible while scrolling changes and group repository actions in the Source Control toolbar.
- Put file navigation in the diff header, group secondary display controls under Diff options, and show line actions when lines are selected.
- Use compact graph rows with reference badges and commit details on hover.
- Show SSH hosts in a collapsible tree with saved folders, separate browse and connect actions, and a fixed search and refresh toolbar.

### Fixed

- Right-align Arabic-first prose in the editor and keep tashkeel attached in file names and other compact labels.
- Support Arabic in notebook cells, file renaming, Git filters and tags, SSH workspace paths, settings JSON, and terminal tab names. Highlight Arabic workspace search matches in reading order.
- Render Arabic in Settings search, preference values, font previews, and workspace search fields.
- Draw Arabic vowel and pronunciation marks on their letters without duplicating the letters or adding space.
- Discover SSH aliases through nested includes and retargeted configuration symlinks. Report skipped aliases and keep host discovery available when saved SSH settings cannot be read.
- Reuse the saved recovery directory when browsing to an existing SSH workspace.

## [0.8.6] - 2026-12-25

### Added

- Manage Git worktrees and stashes from Source Control. Fetch and pull from a selected remote, create branches from a reference, and delete remote branches with confirmation.
- Review multi-file commits and per-file history in the Explorer Timeline. Inspect inline Git blame and navigate changes through editor gutter markers.
- Pin diff tabs, restore them across restarts, switch layouts, navigate hunks, and review changes in an accessible diff viewer. Discard selected ranges with a backup.
- Edit commit messages in a full editor with history, undo an initial commit, and save and stage reviewed conflict resolutions with Complete Merge.

### Changed

- Remember local Git repository approvals across windows and reattachments until revoked from Source Control.
- Align file status letters and keep stage and unstage controls visible. Stage changes by folder, drag and drop, multi-selection, or from the diff context menu. Separate the working tree from the branch graph and review multiple repositories from Source Control.
- Update eframe and egui_extras to 0.38.1 with hedit's renderer patches, and update zip and toml_edit.

### Fixed

- Underline matching brackets so the highlight stays distinct from the typing caret.
- Keep Explorer keyboard navigation working during folder refreshes.
- Fix Git worktree and index paths on Windows.

## [0.8.5] - 2026-12-24

### Changed

- **Intel macOS support has ended.** v0.8.4 is the last Intel release. On Apple Silicon, upgrade from a universal build with the installer or the new ZIP.
- Review local builds, Rust tests, and project tasks before running them. SSH helpers now use protocol 16. Replace manually installed helpers before reconnecting.
- Improve split tabs, keyboard focus, and narrow layouts across the workbench.

### Fixed

- Harden launch handoffs, recovery files, and extension storage.
- Preserve unsaved edits through workspace switches and keep saves working when File History is busy.
- Improve PDF worker reliability and verify older managed language-server installs before launching them.

## [0.8.4] - 2026-12-18

### Added

- Install and approve the bundled PDF Viewer from First-party extensions in Settings.
- Organize Lua commands, modules, and resources in nested source folders using manifest aliases. The offline examples include a modular project replacement command and LuaLS configuration.

### Changed

- Show installation status in the first-party catalog and keep manifest and bundle imports under Custom extensions.

### Fixed

- Retry open PDFs after approval, preserve previews when a failed operation leaves approval intact, and back up damaged viewer records during a reset.
- Revoke Lua approvals when disabling an extension whose manifest is hidden by a duplicate ID.
- Honor Cargo commands with arguments when building the bundled PDF worker.

## [0.8.3] - 2026-12-15

### Added

- Search and filter Notifications, revisit the output captured for each operation, and retry failed saves or recovery checkpoints after dismissing the alert.
- Open Problems from the status bar.

### Changed

- Keep build and Git output tied to the run or repository that produced it.
- Update the editor's GUI libraries, native file dialogs, and Markdown math and SVG renderers, along with the PDF worker's dependencies.
- Update the SSH helper alongside the editor. Keep the existing host recovery directory when upgrading.

### Fixed

- Clear stale language-server diagnostics after edits and show the correct columns in files with Unicode text.
- Retire messages when their operation is superseded.
- Fix command-line opens and `--wait` for renamed tabs, SSH paths, and PDF open failures. If switching projects fails, keep the current tabs and unsaved edits open.

## [0.8.2] - 2026-12-14

### Added

- Open local, unencrypted PDFs in a read-only viewer with the optional signed PDF extension and an approved worker for your platform.
- Edit Jupyter code, Markdown, and raw cells locally and over SSH. Saves preserve cell outputs and notebook metadata, and Source Control can compare changes by cell.

### Fixed

- Preserve the selected encoding and byte order mark on save. Reject edits that would silently lose characters in Shift JIS files.
- Keep Find results and selections accurate after edits, and fix cursor movement and rendering around Unicode text and line breaks.
- Keep unsaved documents recoverable across save failures, session restore, and SSH reconnects.

## [0.8.1] - 2026-12-09

### Changed

- Require workspace trust before running local Git or language servers. Revoking trust stops the language server and its child processes on Windows.
- Verify signed release provenance before installing an update or downloading an SSH helper.
- Use the SSH helper that matches the editor version. Close any running 0.8.0 worker for the workspace before opening it in 0.8.1, and retain the existing recovery directory.

### Fixed

- Use private executable storage for the pinned verifier when the temporary volume disallows execution.
- Bound Markdown preview image memory. On Windows, automatic image previews open local files without following redirected paths.
- Keep workspace replacements within undo limits. If reviewed-save recovery finds a newer write, preserve the staged copies and let the current file reopen.
- Bound local folder search reads. On SSH workspaces, apply filename filters before loading drafts or charging the search budget.
- Preserve SSH filenames and typed task results across the connection. Start a deferred build only after its own save is confirmed, including saves recovered after reconnect.

## [0.8.0] - 2026-12-06

### Added

- The SSH connection window shows setup progress and lets you cancel.
- Remote file watches refresh Explorer and Go to File, with polling as a fallback. Use **Compare with Host Disk** when a file changes outside the editor.
- Review project tasks before running them on a trusted host. The terminal indicates whether its shell runs on the SSH host or locally.

### Changed

- Explorer, Search, Source Control, builds, terminals, and language servers now share one authenticated SSH workspace session.
- Reopen the active SSH document from the workspace manifest and load shelved documents as needed. After an interrupted save, Hedit checks the host’s durable receipt to determine whether the save completed.
- Source Control shows labeled Added, Modified, Deleted, and Untracked badges in list and tree views.
- Use a helper that matches the editor version. Close any running 0.7.9 worker for the workspace before opening it in 0.8.0. Keep the existing host recovery directory to preserve workspace state and support rollback.

### Fixed

- Staged and unstaged rows show their own status for files with both kinds of changes.
- Workspace Symbols updates its results while the picker is open. The SSH folder picker requires a preview for the current path before adding it.
- Editing stays responsive during large SSH downloads. Cancelling an operation that is waiting for an edit receipt stops it before it is sent to the host.

## [0.7.9] - 2026-12-05

### Added

- Add branch reconciliation and stash previews.
- Undo workspace-wide edits.
- Navigate language-server snippet placeholders and see the active parameter in local calls.

### Changed

- Make staging and undo safer and speed up review of large change lists.
- Improve selection-only Find and regex search in large files.

### Fixed

- Remove repositories from Source Control when their last workspace folder closes, while keeping open tabs and commit drafts.

## [0.7.8] - 2026-11-27

### Added

- Resolve Git conflicts block by block.
- Compare files with unsaved edits and restore saved versions from local history.
- Find workspace symbols and save or pin folder searches.
- Add language packs, semantic highlighting, inlay hints, and sticky scope headers.
- Run project tasks and Rust tests from the editor. Preview CSV and TSV files as tables.

### Changed

- Rework the Source Control interface.

## [0.7.7] - 2026-11-27

### Added

- Add collapsible change groups, staged and unstaged diff switching, and keyboard branch selection.

### Changed

- Require a fresh confirmation to amend a commit.

### Fixed

- Fix committing from Source Control and keep the draft and index when Git rejects a commit.
- Fix rename staging, upstream status, repository discovery, and custom merge commits.

## [0.7.6] - 2026-11-26

### Changed

- Upgrade egui and AccessKit together, preserving keyboard navigation, text selection, and recovery.
- Speed up large-file navigation, rendering, terminal updates, and SSH workspace startup.

### Fixed

- Fix folder searches, file operations, editor navigation, formatting, and Git review.

## [0.7.5] - 2026-11-26

### Added

- Search an Explorer folder and open a terminal in a selected directory.
- Copy file locations and see selection counts in the status bar.

### Changed

- Shorten the docs and add lookup tables, screenshots, and plugin workflow diagrams.

### Fixed

- Fix folder search, replacement undo, file jumps, selections, and terminal state.

## [0.7.4] - 2026-11-26

### Added

- Add built-in file and folder icons to Explorer, Source Control, tabs, and Go to File.
- Add permanent Delete in Explorer and an option to skip the Move to Trash prompt.

### Changed

- Show plain Untitled when only one unnamed tab is open. Preserve draft names and recovery.

### Fixed

- Fix editing, clipboard, search, paged navigation, Git staging, and Windows build cancellation. Accept colons in CLI filenames.

## [0.7.3] - 2026-11-23

### Added

- Add a Ko-fi badge to the README.

### Changed

- Make the optional Ko-fi tip easy to find in About and keep it visible while browsing the app information.
- Use the `melashri.net/software` catalog for project links.

## [0.7.2] - 2026-11-23

### Changed

- Refresh About with project links and an optional Ko-fi tip link.

## [0.7.1] - 2026-11-22

### Changed

- Add the [documentation website](https://melashri.net/hedit/) for editor users and plugin developers.
- Reduce development build storage with compact debugging information, optional shared compiler intermediates, and scoped cleanup commands across worktrees.

### Fixed

- Remove redundant Remote Explorer and terminal controls. Keep compact navigation available when the activity bar is hidden, and apply consistent Source Control availability during background operations.
- Avoid repeated document scans and replacement allocations when restoring split-view cursors.
- Report panicked background operations and recovery checkpoints instead of leaving the editor busy or blocking shutdown. Keep drafts available and permit recovery retries.

## [0.7.0] - 2026-11-22

### Added

- Install local extensions for snippets, file templates and Lua editing commands on macOS, Linux and Windows x86-64/ARM64. Review command permissions, preview changes, and restore document edits with Undo.
- Author structured document edits and selections through the versioned SDK, with declared inputs/settings, reviewed modules/resources and bounded private command storage.
- Add approved diagnostics, completion, hover, symbols, quick fixes and decorations through isolated providers and native result UI; install syntax/theme packs.
- Grant scoped workspace discovery, read, search and watch access. Review existing-file edit plans with conflict checks and recoverable journals.
- Run reviewed native filters and persistent document-bound LSP services inside OS sandboxes, or request fixed public HTTPS endpoints. Packages include native JSON formatting/project-LSP and scoped identifier-replacement/Markdown reference plugins.
- Validate and test extensions from the CLI, distribute versioned signed bundles, bind approved language-specific Save hooks, and inspect recent command activity.
- Open a keyboard-first SSH connection picker with clearer setup diagnostics, recent workspaces and optional masked interactive authentication on Linux/macOS clients.
- Browse remote folders by keyboard and retain saved workspace recovery settings. Import selected SSH aliases or synchronize discovered hosts.
- Opt into verified SSH-config jump hosts and connection-scoped localhost TCP forwarding on Linux/macOS clients.

### Changed

- Stop local Git marker scheduling in remote windows and when change markers are off; release derived editor/Git caches for closed tabs and splits.
- Reuse validated SSH handshake replies and wake disconnected sessions only for scheduled retries or user actions.

### Fixed

- Validate bounded Lua replies before accepting edits, require output EOF, and prevent native child creation in the macOS Lua helper.
- Wake the editor when extension authorization and commands finish; preserve scoped work during transient document-lock contention.
- Avoid repeated document scans and offset tables for multi-selection commands, reuse idle provider metadata, and reject oversized snapshots before copying text.
- Preserve cached Markdown figures across text-color changes and defer system-font discovery until SVG text needs it.
- Detect competing writes and same-size file replacements during Save. Create new Save As targets atomically, preserve pending edits on conflicts, and reject unsafe or unreadable input files.
- Validate UTF-8 before advancing paged reads and report malformed-file positions without stalling the open worker.
- Match typed SSH addresses before partial aliases, restore remote folders and connection profiles, keep change checks scheduled during editing, and stop retry repaint timers while disconnected.
- Preserve Windows atomic-save identities and read consent revisions through the held policy-lock handle.
- Reject NUL characters and overflowing snippet fields in manifests; match exact command IDs before titles and preserve snippet caret markers.

## [0.6.2] - 2026-11-19

- Connect to SSH-config hosts with one sidebar click; move connection settings and configuration controls into right-click menus.
- Automatically install and reuse a matching, versioned helper under the non-root SSH account, with private recovery storage, verified downloads, atomic installation, progress, and cancellation.
- Preserve existing host recovery storage when switching saved connections to automatic helper installation.
- Bundle native SSH helpers and publish portable standalone Linux and macOS helpers for cross-platform connections.

## [0.6.1] - 2026-11-19

- Add a sidebar Remote Explorer with SSH-config host discovery, included files, filtering, and saved workspace management.
- Inherit SSH alias users and ports unless explicitly overridden, and show bounded OpenSSH connection diagnostics.
- Add disconnect and bounded automatic reconnect with pending-edit reconciliation, receipt validation, and execution-trust reset.
- Preserve the current workbench sidebars and activity-bar navigation when switching to remote connections.

## [0.6.0] - 2026-11-18

### Added

- Give editor groups independent tabs, ordering and cursor state while sharing documents, undo and recovery. Move tabs between groups and keep Git reviews in their group.
- Keep Search and Source Control in persistent sidebars. Share a resizable bottom panel across Problems, Output and Terminal, remember its last view, and add maximize/restore and explicit focus controls.
- Add Explorer keyboard navigation, inline create/rename, active-file reveal, optional compact folders, and cached Git and diagnostic badges.
- Refresh local workspace folders and filename indexes through bounded, debounced native filesystem watches while preserving unsaved file conflicts and the selected document.
- Add reviewed, version-checked language-server symbol rename and quick fixes with undoable cross-file text edits.
- Combine build and language diagnostics in Problems, with severity, source, text and current-file filters, grouping, counts and navigation.
- Add bounded notification history, guarded save retries, output/log actions, progress and cooperative cancellation for builds, searches and language-server work.
- Add file-location breadcrumbs and an optional, bounded Outline that does no scanning while hidden.
- Add an optional VS Code shortcut preset with personal-binding priority, shared command hints, conflict suppression and focus-aware chord routing.

### Changed

- Add independent workbench font, size and density controls, one embedded icon family, consistent toolbar actions, an optional activity bar, flatter tabs and restrained dark/light palettes. Preserve customized themes and editor, terminal and document typography.
- Bring User and Project settings into one window with preserved drafts, responsive search, aligned rows, keyboard category navigation, an installed UI-font chooser and an on-demand formatting-source inspector. Protect project saves against concurrent disk or editor changes.
- Update SVG rendering, file-encoding and workspace-ignore dependencies.

### Fixed

- Release SSH recovery and workspace locks when their journal closes, even while a child temporarily retains an inherited descriptor.
- Show Git action confirmations from the persistent sidebar when a document is active.
- Allow reviewed language-server text edits in named buffers before their first save while retaining project-root and symlink guards.
- Refresh Explorer Git badges after branch-reference changes and shared metadata changes in linked worktrees without requiring file edits or refocus.

## [0.5.3] - 2026-11-17

### Fixed

- Distinguish tabs with matching filenames using muted, shortest unique parent-folder paths. Update the hints when files are renamed, saved elsewhere, opened or closed.
- Include file locations in accessible tab and close-button labels, and show the SSH host and full remote path on hover.

## [0.5.2] - 2026-11-17

- Redesign Settings with global search, category filters, a Modified filter, per-setting resets, validation feedback and a resizable layout.
- Add verified managed ty, Ruff, LuaLS and Tombi installs in Settings and the CLI, plus external presets for Go and common web, shell, Python and TOML servers.
- Add per-feature language-server controls, priority, launch arguments, environment overrides, project root markers and separate initialization options and server settings.
- Simplify server configuration with dedicated detail views, explicit computer/SSH-host scope and workspace overrides.
- Run companion servers per document, combine their diagnostics and route actions by supported feature and priority. Favor focused documents at the session limit and preserve crash suppression until an explicit restart.
- Add optional terminal font, size, colors and ANSI palette independent of the app, applied to running local and SSH shells.
- Preserve incomplete and invalid settings drafts, support explicit disabled formatting overrides and keep invalid terminal font edits out of live preferences.
- Keep font loading single-flight, apply the latest selection and preserve document jobs when a font fails to load.
- Discard pending language-server results after server management or syntax changes, and discard formatting after indentation options change.
- Clear diagnostics when documents leave or restart a server session, preserve unaffected sources and handle extreme diagnostic line numbers safely.
- Retry failed preference writes, keep saved files within their reload limits and preserve unreadable key binding, snippet and macro files until repaired. Unrelated preference edits only replace their own files.
- Advance the SSH protocol to version 4 for the expanded server controls. SSH workspaces require the matching v0.5.2 helper; update the host helper alongside the editor.

## [0.5.1] - 2026-11-16

- Add language-server management in Settings and the CLI, with verified rust-analyzer/clangd installs and external server configuration.
- Add completion, diagnostics, definitions/references, hover information, and undoable formatting for local and trusted SSH workspaces.
- Fix server synchronization after reopening files, reject stale diagnostic versions, and preserve diagnostics from unaffected sessions.
- Fix Windows file-URI matching so diagnostics reach open documents and navigation uses their unsaved text.
- Show the selected language server's status for the active document.
- Update the SSH protocol for host-side language servers; SSH workspaces require the matching updated helper.

## [0.5.0] - 2026-11-15

- Add experimental SSH workspaces with remote files, search, Git, builds, terminals, and host-only recovery. Connections use pinned host keys, writer fencing, and explicit execution trust.
- Keep file opening, project browsing, Find, Go to Anything, and completions responsive with bounded background work and cancellation.
- Speed up large-file editing, long-line navigation, scrolling, selections, and workspaces with many tabs.
- Preserve caret position, Unicode/RTL selections, and split-pane focus across edits and Undo.
- Fix lost keyboard focus after saving and prevent layout shortcuts from inserting text into the document.
- Add opt-in, bounded numeric CPU/GPU frame diagnostics without recording document or input contents.
- Consolidate offline help and refresh the README with a native screenshot gallery.
- Update SVG rendering, glob matching, filesystem, and trash dependencies.
- Publish DEB, RPM, and AppImage packages for Linux x86-64 and ARM64, with checksums and installation checks.

## [0.4.0] - 2026-11-13

- Add Git comparisons, scoped history, line authorship, tags, and reflog recovery.
- Add branch renaming, upstream selection, rebasing, and commit undo that keeps changes staged.
- Streamline Git navigation, keyboard controls, branch selection, and operation feedback.
- Fix ambiguous branch switching and preserve reviews and drafts after failed or cancelled operations.

## [0.3.0] - 2026-11-12

- Redesign Markdown preview with VS Code-style typography, tables, quotes, alerts, and code blocks.
- Improve text selection, link controls, and split panes with mouse and keyboard resizing.

## [0.2.3] - 2026-11-11

- Fix Markdown inline code sizing, baseline alignment, and wrapped line spacing.
- Keep Markdown table text and images within their cells, preserving column alignment and empty cells.
- Preserve nested bold, italic, and strikethrough formatting and table-header weight.

## [0.2.2] - 2026-11-09

- Improve Markdown readability, equation layout, and navigation.
- Restore editor activation when opening files from a terminal.
- Add a sidebar toggle for Files and Source Control.

## [0.2.1] - 2026-11-06

- Restart after in-app updates, restoring open files and unsaved work.
- Preserve line endings when pasting, including with multiple cursors.
- Fix build output, cancellation, custom build settings, and Git change markers.
- Preserve file access rules and improve Markdown, project, and recovery file safety.

## [0.2.0] - 2026-11-06

### Added

- Stage and unstage individual changed lines in unified and side-by-side diffs.
- Browse changed files and commit files in collapsible folder trees, with
  filtering and a remembered Tree/List view.
- Review syntax-colored diffs with individual character changes highlighted.

### Changed

- Faster diff calculations with lower memory use.
- Improved equation parsing and rendering in Markdown.
- Building hedit from source now requires Rust 1.99 or newer.

### Fixed

- Git diffs and conflict previews match the editor's font, size, theme, line
  spacing, and tab settings, including unhighlighted text.
- Changing fonts, zoom, line numbers, the sidebar, or the status bar keeps Git
  review open.
- Line numbers stay fixed during horizontal scrolling. Narrow windows show the
  active diff layout correctly and restore side-by-side mode when widened.
- Selected lines stay highlighted and hunk buttons stay visible while Git refreshes.
- Both diff layouts offer the same copy actions; copied source lines omit diff markers.
- Arabic text joins and reads in the correct direction in both diff layouts.
- File-status badges appear when reviewing commits.

## [0.1.13] - 2026-11-01

### Added

- macOS in-app updates with checksum and signature verification and rollback.
- About hedit in the macOS Help menu.

### Fixed

- Shortcut conflicts, accessibility, and case-only renames on macOS.
- Partial duplicates and line endings in paste, snippets, and text commands.
- Paragraph wrapping, EditorConfig rules, Unicode matching, and UTF-16 navigation.
- Build paths, nested project directories, and macOS SDK/Rust compatibility.

## [0.1.12] - 2026-10-31

### Added

- Optional Ghostty-powered terminal, disabled by default, with onboarding,
  compact draggable tabs, keyboard shortcuts, and Arabic/RTL support.
- Header/implementation switching for C, C++, CUDA, and Objective-C with Alt+O
  (Option+O on macOS).
- Open local file paths under the cursor with Alt+D (Option+D on macOS), including
  quoted paths, includes, and line/column locations.
- Fold levels 1–3 from the menu, command palette, or Ctrl/Cmd+K, Ctrl/Cmd+1–3.
- Expand HTML/XML selections through element contents, tags, and parents with
  Ctrl/Cmd+Shift+A, including multiple cursors.

### Changed

- Source builds automatically prepare Ghostty's required Zig compiler.
  `--no-default-features` builds omit the terminal and Zig dependency.

## [0.1.11] - 2026-10-30

### Added

- Native Git sidebar with staging, diffs, commits, branches, history, conflict
  resolution, stashes, and remote operations. Requires Git 2.30+.
- Offline User Guide, available from Help or F1.
- 20 new themes: 10 dark and 10 light.

### Changed

- Refreshed editor design, Files/Source Control switch, and update dialog.
- Improved Markdown typography, code blocks, full-width preview, and synchronized
  scrolling in split mode.

### Fixed

- Fixed closing unsaved tabs; empty untitled tabs stay out of Closed Files.
- Fixed Markdown layout gaps and clipped completion lists.
- Fixed Git repository targeting, stale diffs, conflict handling, and cancellation.

## [0.1.10] - 2026-10-30

### Added

- Markdown files have Source, Split, and Preview modes, with live rendering of
  unsaved edits, headings, formatted text, lists, tables, and code blocks. Split
  stacks the views in narrow windows, and each tab's mode survives session recovery.
  Commands are available in View → Markdown and the command palette.
- Markdown previews render LaTeX equations using `$…$`, `$$…$$`, or fenced `math`
  blocks, and diagrams using fenced `mermaid` blocks. Rendering runs locally in
  the background and follows the preview's theme. Unsupported or malformed input
  remains readable as source with an error on hover.
- Fully loaded Markdown documents up to 2 MiB can be previewed. Local PNG/JPEG
  images resolve relative to the document, and Refresh reloads preview media.
  Section links navigate headings, including those inside quotes and lists;
  Markdown file links open in Preview and honor section fragments.
- Find, Replace, Go to line, and search-result navigation expose Markdown source
  when needed. Cancelling Go to Anything restores the original view mode, and
  external file reloads update Preview without switching views.

### Changed

- Removed the redundant Replace all in file entry from the Find menu. Replace
  all remains available in the bottom Find toolbar.

### Fixed

- The bottom Find toolbar keeps Replace selected and Replace all visible instead
  of clipping them past the window edge, including at compact window sizes.
- Quitting or closing the window now preserves all open tabs and unsaved changes
  for the next launch without a Save / Don't Save / Cancel prompt. Confirmation
  remains for closing individual tabs. Shutdown waits for session recovery to
  finish and keeps the window open if recovery fails.
- Cancelling a pending Save As dialog during shutdown no longer cancels quitting;
  the unsaved buffer is preserved in the session instead.
- A Save As formatting or encoding failure now cancels tab closure and leaves the
  note editable, rather than leaving the close dialog stuck.
- Missing, truncated, or invalid undo history no longer prevents intact notes
  from reopening, including notes in Closed Files. Recovery warns when undo
  history could not be restored.

## [0.1.9] - 2026-10-29

### Fixed

- Find now scrolls to off-screen matches while typing and navigating results,
  including matches beyond the horizontal edge, while keeping the search field focused.
- Find as you type now respects Selection only, refreshes immediately when it is
  toggled, and limits highlights and match counts to the selected text.
- Find as you type now recognizes zero-width regular expressions such as `^`
  and `\b`; Enter advances past the current empty match instead of selecting it again.

## [0.1.8] - 2026-10-25

### Added

- Windows x86-64 portable ZIP packages with SHA-256 checksums, native CI tests,
  and release builds. Windows uses native build commands, process-tree
  cancellation, system font directories, and compiler error links with drive letters.

## [0.1.7] - 2026-10-25

### Changed

- Removed the duplicate open-file list from the sidebar, leaving folders and
  closed-file recovery alongside the tab bar.

### Fixed

- Non-empty untitled tabs now offer Save, Don't Save, or Cancel before closing.
  Save opens Save As; cancelling it leaves the tab open. Notes closed without
  saving appear in Closed Files and retain their text across restarts.
- Sidebar preview requests now finish when reopening shelved files and clear
  after failed opens, so a later explicit open is not treated as a preview.
- Cancelling Go to Anything restores extra selections and horizontal scrolling.
- Go to Anything now honors the requested column in large, paged files.
- Closing the sole empty untitled tab no longer creates another numbered tab
  or adds blank entries to the closed-files shelf; its close action is disabled.

## [0.1.6] - 2026-10-25

### Added

- Project Settings offers synchronized GUI and JSON tabs for project defaults
  and per-language formatting overrides, with explicit inheritance and inline
  validation.

### Changed

- Modified files on disk now offer Save, Don't Save, or Cancel when closing
  tabs or quitting, including deleted and not-yet-created files. Untitled notes
  retain their recovery behavior.
- Find in folders now has fixed search controls and actions, collapsible file
  groups, highlighted matches, optional context, and a separate replacement
  review with a file list and diff.
- The About window has a compact layout with version information and a single
  row of links.
- The Update window uses concise status messages, clearer actions, and
  expandable release notes and installation details.

### Fixed

- Explicit UTF-8 formatting removes a byte-order mark; UTF-8 with BOM adds it.
- Folder-search navigation now reveals off-screen matches and follows clicked
  results. Changed or incomplete replacement previews cannot be applied, and
  search errors are shown inside the results window.
- Session restore and project reopening preserve selected encodings, including
  Windows-1252, Latin-1, and UTF-16 files without a byte-order mark.
- A failed reload no longer replaces the current buffer with an unreadable disk
  copy. Successful reloads invalidate stale revisions and cursor undo history.
- Recovery checkpoints no longer fail when a tab is discarded or evicted while
  a checkpoint is running.
- The syntax menu in the status bar showed a box instead of its arrow.
- File-open errors, such as trying to open a binary file, now disappear
  automatically after five seconds.
- A shelf full of unsaved notes no longer blocks closing unchanged disk files;
  the notes remain on the shelf.
- `hedit --wait` now keeps waiting for new files opened with relative paths
  until their tabs close.

## [0.1.5] - 2026-10-25

### Added

- Right-to-left text: Arabic and Hebrew follow the Unicode Bidirectional
  Algorithm, Arabic letters join (including lam-alef), and right-to-left text
  mixes with English and numbers on the same line. Clicks, the caret, Left and
  Right, selections, and Find highlights follow the text on screen, while the
  file keeps the typed order. Plain text, Markdown, and LaTeX lines take their
  direction from their first letter; code lines run left to right.
- Choose the editor font from the installed families (Preferences → Editor
  font… or Settings → Editor), listed monospace first with the scripts each
  covers and a preview. Font collections (`.ttc`) work, and characters a font
  lacks still come from the built-in and system fonts.
- Completions while typing: a list at the cursor offers words from the open files
  and matching snippets, with Tab or Enter to accept (`auto_complete`,
  `auto_complete_delay`, `auto_complete_commit_on_tab`). Words are collected in
  the background, so typing is never held up.
- Go to definition (F12) and Go to references (Shift+F12) for the name at the
  cursor, across open files and folders; one definition opens directly, several
  are listed. Resting the pointer on a name lists its definitions from the open
  files (`show_definitions`).
- Spell check (F6) with a built-in American English dictionary: misspelled words
  in prose, comments, and strings are underlined, the right-click menu offers
  suggestions, Add to dictionary (`added_words`), and Ignore, and Ctrl+F6 and
  Ctrl+Shift+F6 go to the next and previous misspelling. Words in other scripts,
  such as Arabic, are left alone.
- Macros: record typing and keys in the editor (Ctrl+Alt+Q; Control+Q on
  macOS), play them back (Ctrl+Alt+Shift+Q; Control+Shift+Q on macOS), and save
  them by name in `macros.json` to run later from the Tools menu.
- Snippet fields: `$1`, `${1:text}`, and repeated numbers that fill in together.
  Tab and Shift+Tab move between fields, ending at `$0`. Multi-line snippets
  follow the indentation of the line they are inserted on.
- Switch tabs from the keyboard: Ctrl+Tab and Ctrl+Shift+Tab go through recently
  used files (hold Ctrl to go further back), Ctrl+PageDown and Ctrl+PageUp go
  through the tab strip, and Alt+1–9 choose a tab by position (Control+Tab,
  Control+PageDown/PageUp, and Cmd+1–9 on macOS).
- Add a cursor on the line above or below with Alt+Shift+Up and Alt+Shift+Down
  (Control+Shift+Up/Down on macOS); repeated presses keep the starting column.
- Text commands: toggle a block comment (Ctrl+Shift+/), rewrap a paragraph at the
  ruler while keeping comment markers and list bullets (Alt+Q), transpose
  characters or selections (Ctrl+T), Title case and Swap case, delete to the
  start or end of a line (Ctrl+Shift+Backspace or Ctrl+K, Ctrl+Backspace, and
  Ctrl+K, Ctrl+K), reindent lines by their brackets, and sort lines ignoring case
  (F9; Ctrl+F9 sorts exactly). On macOS, block comments are Cmd+Option+/,
  wrapping is Cmd+Option+Q, and transpose is Control+T.
- Find shortcuts: Alt+Enter puts a cursor on every match of the Find text,
  Ctrl+E and Ctrl+Shift+E use the selection as the Find or Replace text, and
  Ctrl+F3 and Ctrl+Shift+F3 select the next or previous copy of the word at the
  cursor.
- Next and previous change (Ctrl+K, Ctrl+. and Ctrl+K, Ctrl+,) move between the
  blocks marked as changed in the gutter, and Revert change (Ctrl+K, Ctrl+Z) puts
  the block at the cursor back as one undoable edit.
- File → Open recent file lists the last 20 files used, and Close all tabs
  (Ctrl+K, Ctrl+W) and Close unmodified tabs close many tabs at once, keeping
  pinned tabs.
- Select all bookmarks (Alt+F2) puts a cursor on every bookmark, and Clear
  bookmarks (Ctrl+Shift+F2) removes them.
- Ctrl+Up and Ctrl+Down (Control+Option+Up/Down on macOS) scroll one line
  without moving the cursor.
- Indentation that Enter adds is removed again when the line stays empty and the
  cursor moves on (`trim_automatic_white_space`).
- Paste and indent (Ctrl+Shift+V) fits pasted lines to the indentation of the
  line they land on.
- Paste from history (Ctrl+K, Ctrl+V) lists the last 15 pieces of text copied or
  cut in hedit, with filtering, and pastes the chosen one at every cursor.
- Fold arrows in the gutter: ▾ beside foldable lines while the pointer is over
  the gutter, and ▸ beside folded ones; click to fold or unfold.
- A right-click menu in the editor with clipboard, selection, Go to definition,
  comment, and file path commands. Tabs add Copy file path and Reveal in sidebar,
  which opens the file's folders in the folder tree and scrolls to it.

### Changed

- Distraction-free mode also hides the minimap.
- With nothing selected, Copy and Cut take the whole line, and pasting a line
  copied that way puts it above the cursor's line (`copy_with_empty_selection`).
- Change markers in the gutter also work for files outside Git, comparing with
  the saved file, and `mini_diff` chooses what they compare with (`"auto"`,
  `"saved"`, or `"off"`). They now refresh as soon as a file is saved.
- The command palette, open files in Go to file, and lists such as Go to
  references match the letters you type in order (`tglc` finds Toggle line
  comment), rank matches at word starts first, and underline the matched
  letters.
- Updates and the release installer download over the public GitHub release
  links only; the GitHub CLI option for private releases (the
  `update_with_github_cli` setting and `install.sh --github-cli`) is gone, as the
  repository is public. An old `update_with_github_cli` key is ignored.
- Complete word (Ctrl+Space) opens the completion list at the cursor instead of
  a separate window.
- Find in folders searches the current text of files open in hedit, including
  unsaved changes. Its results are grouped by file with a line of context around
  each match, and F4 and Shift+F4 step through them, as they do build errors.
- Replace in folders changes files open in hedit in the editor, as an undoable
  edit left unsaved, instead of skipping those with unsaved changes or saving
  them right away. **Undo replacements** puts back the files it wrote to disk,
  except those changed since, on disk or in hedit.

### Fixed

- Distraction-free mode no longer switches the window to full screen, and full
  screen no longer depends on it: each turns on and off by itself. F11 also works
  on the first press after the window left full screen by other means.
- Arabic, Hebrew, Chinese, Japanese, Korean, Devanagari, Thai, and other scripts
  missing from the built-in fonts showed empty boxes; hedit now uses the system's
  fonts for them.
- With keyboard layouts that type through the input method without composing,
  such as Arabic on GNOME with Wayland, only the first letter appeared; every
  letter now reaches the editor and text fields.
- Pressing Escape in the editor took keyboard focus away from it, so typing did
  nothing until the text was clicked.
- Pressing a shortcut with an arrow key several times in a row, such as
  Ctrl+Shift+Down to move a line, could move keyboard focus out of the editor on
  the third press, so later presses did nothing.
- Hovering a Git change marker in the gutter did not show the change.

## [0.1.4] - 2026-10-24

### Added

- Eighteen built-in themes, including One Dark, One Light, Dracula, Monokai, Nord,
  Gruvbox, Solarized, Tokyo Night, Catppuccin, GitHub, and Rosé Pine, alongside
  Hedit Ink and Hedit Paper.
- A quick theme switcher (**Preferences → Color theme…**) that previews themes as
  you move through the list and restores the previous theme on Esc.
- A theme gallery with live miniature previews, grouped into dark, light, and
  saved themes, with filtering.
- Optional switching between a dark and a light theme with the system appearance.
- Saved themes in a theme folder: save customized colors as a new theme, update or
  remove saved themes, and keep imported themes available.
- Syntax colors for functions, types, constants, operators, properties and keys,
  and preprocessor directives, attributes, and decorators.
- Partial theme files can start from a built-in theme with `base`.
- Brackets and quotes close automatically, wrap a selection, and are stepped over
  when typed again; Backspace removes an empty pair (`auto_match_enabled`).
- The bracket matching the one beside the cursor is outlined (`match_brackets`).
- Files open with the indentation they already use (`detect_indentation`); new
  files and syntax changes apply the formatting settings.
- The status bar's indentation, line endings, and encoding are clickable.
- “Set syntax: …” entries in the command palette.
- Editor font family (`font_face`, an installed family name or a font file), extra
  line spacing (`line_padding`), cursor width and blinking (`caret_width`,
  `caret_blink`), and scrolling the last line up to the top (`scroll_past_end`,
  on by default).
- Syntax highlighting uses Sublime Text syntax definitions for most languages,
  recognizing embedded languages, multi-line strings and comments, escapes, and
  language constructs. Edits re-highlight only the affected lines, and large files
  are highlighted in the background.
- Import TextMate and Sublime `.tmTheme` color schemes as themes.
- Go to Anything in Go to file (Ctrl+P): `@symbol`, `:line[:column]`, and `#text`
  jump inside the current file with a live preview that Esc undoes, and a file
  name in front (`app.rs@save`, `main.cu:42`) opens that file at the target.
- Find as you type: the Find bar selects the first match after the cursor while
  you type, shows “n of m”, and highlights every match on the page.
- Selecting a word outlines its other occurrences (`match_selection`).
- Selection commands from Sublime: Expand selection (Ctrl+Shift+Space), Expand to
  brackets (Ctrl+Shift+M), Expand to indentation (Ctrl+Shift+J), Jump to matching
  bracket (Ctrl+M), Split into lines (Ctrl+Shift+L), Skip occurrence, and undo or
  redo of selection changes (Ctrl+U, Ctrl+Shift+U).
- Two-key shortcuts as in Sublime, such as Ctrl+K, Ctrl+D (skip occurrence),
  Ctrl+K, Ctrl+U / Ctrl+K, Ctrl+L (upper/lowercase), and Ctrl+K, Ctrl+1 /
  Ctrl+K, Ctrl+J (fold/unfold all). They can be recorded on the Key Bindings page
  and written in keybindings.json as `"Primary+K, Primary+D"`.
- Build systems: Ctrl+B saves and builds with nvcc, g++, gcc, cargo, Python, or
  make (or your own `build_systems`), streaming output to a results panel; F4 and
  Shift+F4 visit the errors, and Ctrl+Shift+B chooses a build system.
- Sublime's editor layouts: one to four columns, two or three rows, and a grid of
  four (Alt+Shift+1–5, 8, 9; Cmd+Option+1–5 on macOS), with Ctrl+1–4 (Control+1–4
  on macOS) to focus a group. Each group keeps its
  own highlighting.
- `hedit -w` (`--wait`) keeps the terminal waiting until the files are closed, so
  hedit can be the editor for `git commit` and other tools.
- File → New window (Ctrl+Shift+N) opens another window with its own tabs and
  recovery data. Windows that held work reopen with the first window.

### Changed

- The Appearance page separates the theme gallery from color customization,
  groups colors into interface, syntax, and status, and offers per-color resets.
- Editing a built-in theme names the result “*name* (modified)” instead of
  “My theme”.
- Theme files are now version 2. Version 1 files still load and look the same.
- The tab width menu items read “Tab width: 2/4/8” instead of “2/4/8 spaces”.
- The sidebar toggle moves from Ctrl+B to Ctrl+K, Ctrl+B, as in Sublime, so
  Ctrl+B can build.
- Select all occurrences moves from Ctrl+Shift+L to Alt+F3 (Control+Cmd+G on
  macOS), as in Sublime; Ctrl+Shift+L now splits a selection into lines.
- Settings live in one readable `settings.json` file, like Sublime Text, in the
  configuration folder (`~/.config/hedit/` on Linux, `~/Library/Application
  Support/hedit.hedit/` on macOS, or `HEDIT_CONFIG_DIR`). Comments and trailing
  commas are allowed, unknown keys are reported, and a broken file is never
  overwritten. Saving it in hedit, or returning to hedit after editing it
  elsewhere, applies it. Earlier preferences are imported on first launch.
- The Settings window has General, Editor, Formatting, Folders & Search,
  Appearance, Key Bindings, Snippets, CUDA Tools, and Recovery pages, each with its own Restore defaults, and an
  **Open settings.json** button.
- Formatting defaults (tab size, indentation, whitespace and newline on save,
  line endings, encoding) can be set in Settings instead of raw JSON.
- Rulers accept any columns, up to eight at once.
- Find options (case sensitivity, regex, whole words) are remembered.
- Key bindings and snippets move to `keybindings.json` and `snippets.json` in the
  configuration folder.
- Settings → Key Bindings lists every command; click a shortcut and press keys to
  change it, with Reset and Unbind. Keys taken from another command unbind it.
- Settings → Snippets edits snippets in place instead of as JSON.
- Formatting rules can be added per syntax from the Formatting page.
- Settings → Folders & Search sets which folders and files are hidden from the
  folder tree, Go to file, and Find in folders (`folder_exclude_patterns`,
  `file_exclude_patterns`). `*.pyc` and `.DS_Store` files are now hidden by default.
- The theme in use, and the dark and light themes when following the system, are
  named in `settings.json` (`color_theme`, `follow_system_appearance`,
  `dark_color_theme`, `light_color_theme`).
- Ctrl+Q quits on Linux, and Ctrl+0 / Cmd+0 resets the editor font size; these
  keys no longer zoom the whole interface.
- On macOS, Replace is Cmd+Option+F (Cmd+H hides the app), full screen is
  Control+Cmd+F, distraction-free mode is Control+Shift+Cmd+F, and Complete word
  is Control+Space (Cmd+Space opens Spotlight). About and Quit appear only in
  macOS's own app menu instead of twice.
- Panels, bars, and banners share one close button (×) on the right: the Find
  bar, build results, CUDA panel, folder sidebar, and error banner (which loses
  its Dismiss button). The Settings window closes from its title bar; the extra
  Done button is gone.
- Dialogs end with Cancel and a highlighted default action on the right, which
  Enter also triggers: Go to line, New file and New folder (which now also has a
  title-bar close button), Name unsaved file, and Rename, Move, Duplicate, and
  Move to trash.

### Fixed

- On Linux desktops that leave window decorations to the app, such as GNOME on
  Wayland, the window now has a GNOME-style title bar with standard close,
  maximize, and minimize buttons instead of a bare gray frame.
- Menu-bar titles, menu entries, and buttons now show a visible highlight under
  the pointer, and the title of the open menu stays highlighted.
- The command palette, theme switcher, Go to line, Bookmarks, and Closed files close
  when you click elsewhere; clicking a tab while the palette was open used to
  leave keyboard input nowhere.
- Escape closes one window at a time, starting with the most recent, keeps extra
  cursors unless nothing else is open, dismisses the error banner, and works while
  a background job runs.
- Opening a window closes the previous one instead of stacking them.
- Pressing Enter in the Find bar keeps focus in the search field instead of
  typing over the found match; Shift+Enter finds the previous match, and the
  match stays highlighted.
- Choosing Find or Go to line from the command palette focuses its field.
- Enter only triggers Find in folders, Go to symbol, Insert snippet, and the New
  file dialog when their field has focus, instead of overriding the editor.
- “No matches found.” and “Search cancelled.” appear as status-bar messages, not
  errors. The error banner appears once above split panes, and Retry checkpoint
  only appears for checkpoint failures.
- Status messages such as “File saved.” appear in the status bar for a few seconds.
- Clicking a window that floats over a split pane no longer switches panes.
- Git change markers and Tools → Git changes work for files reached through a
  symlinked folder, such as macOS's `/var` → `/private/var`.
- On macOS, navigate back/forward with Control+- and Control+Shift+-, so
  Option+arrows keep moving by word.

### Performance

- An idle window no longer redraws five times a second. hedit redraws on input or
  when work is pending, and a background thread wakes it when another `hedit`
  command sends files.
- Git change markers refresh when the text changes or the window regains focus,
  instead of running git every two seconds.
- Files changed on disk are noticed as soon as the window regains focus.
- The editor no longer copies and compares the whole page on every frame, and the
  folder tree no longer copies folder listings on every frame.
- The CUDA panel's Browse dialog no longer blocks the window.

### Removed

- The Ember theme. A saved Ember appearance keeps its colors.

## [0.1.3] - 2026-10-22

### Added

- Open files, folders, projects, and piped snippets in the running session from
  subsequent terminal commands, bringing its window forward after recovery completes.
- Regex, case-insensitive, whole-word, and selection-scoped search, match counts,
  previous-match navigation, capture-group replacement, and undoable replace all.
- Find in all workspace folders with filename filters, `.gitignore` support,
  cancellation, clickable locations, selectable replacement previews, and guarded writes.
- Named `.hedit-project` definitions, personal `.hedit-workspace` snapshots,
  recent projects, project formatting settings, and restoration of unsaved text,
  tabs, selections, pins, and split views. Switching preserves unrelated unsaved work.
- Clean-file auto-reload and disk/editor comparisons with guarded conflict resolution;
  taking the disk version retains the prior editor text in Undo.
- File/project symbol lists and back/forward navigation across files and positions.
- Reorder tabs by dragging, pin tabs, preview sidebar files, and close other/right tabs.
- Sidebar rename, move, duplicate, system trash, relative-path copy, and file-manager reveal.
- EditorConfig rules and user/project/per-language formatting preferences, including
  undoable save-time cleanup and first-save destination rules.
- Persistent undo/redo for fully loaded buffers, retaining up to 64 states and
  32 MiB in each direction per document in recovery checkpoints.
- Custom keyboard overrides, editable snippets with trigger/selection/cursor support,
  and word completion from open files.
- Git change markers and inline hunk previews, plus a full comparison with HEAD.
- Automatic UTF-16 BOM detection and explicit UTF-8, UTF-16LE/BE, Windows-1252,
  ISO-8859-1, Shift JIS, and GBK conversion; unrepresentable characters are rejected.
- Terminal launches return the prompt after window startup and keep running when
  the terminal closes. This behavior is automatic for every editor launch.
  Startup errors remain visible, stdin retains recovery protection, and background
  diagnostics are saved in the session directory's `hedit.log`.
- One universal macOS `.app` ZIP for Apple Silicon and Intel, including an ICNS
  icon, bundled guides/themes, checksum, and ad-hoc signing. Native CI builds
  both slices and checks the merged app; Developer ID notarization is pending.
- Edit submenus for selection, line operations, text transformations, and
  indentation. Duplicate, delete, move, join, sort, or reverse lines; change case,
  trim trailing whitespace, convert indentation, and toggle line comments.
- Insert an indented line before/after the cursor (**Ctrl+Shift+Enter** /
  **Ctrl+Enter**) and remove duplicate lines while preserving their order.
- Explicit whole-file LF/CRLF conversion with cursor mapping, undo/redo,
  recovery metadata, and CRLF-aware Enter input.
- Per-file spaces/tabs indentation policy and 2/4/8-space indentation steps.
- View submenus for sidebar, editor, and font controls, with persistent tabs/status
  visibility, current-line highlighting, whitespace markers, full screen (**F11**),
  and distraction-free mode (**Shift+F11**).
- Persistent 80/100/120-column rulers and word-wrap columns, plus window-width
  wrapping. Display wrapping leaves file bytes unchanged.
- Multiple cursors with next/all occurrence selection, Alt+click, rectangular
  selection, batch typing/clipboard/deletion, cursor undo/redo, and recovery.
- Two-column/two-row split panes with independent view positions, group focus,
  file selection, and a shared document/edit history.
- Automatic indentation detection, smart Enter, soft indentation Backspace,
  and per-file tab rendering at the selected indentation width.
- Indentation/selection folding with fold/unfold-all controls, original source
  line numbers, indentation guides, and a sampled clickable minimap.
- Centered distraction-free text with restoration of the previous full-screen state.

### Changed

- macOS menus display Command/Option shortcuts. Local CUDA debugging and NVIDIA
  tools are disabled on macOS while CUDA source editing remains available.
- Release automation includes the universal macOS archive alongside Linux packages.

### Fixed

- Keep open buffers, closed buffers, and workspace roots attached after sidebar
  renames or moves through symlinked parent paths, including macOS `/var` aliases.

## [0.1.2] - 2026-10-22

### Added

- Open project folders through **File → Open folder…** (**Ctrl+Shift+O**),
  the command line (`hedit .`), or drag and drop. Browse a lazy folder tree,
  create files and subfolders, add or remove roots, and close folders independently
  of open tabs. Restore roots, expanded directories, and collapsed states after restart.
- Hide or show the folder section independently with **Ctrl+Alt+B**, its header
  close button, or **View → Show folder sidebar**. Toggle the entire sidebar with
  **Ctrl+B**.
- Native vector icons distinguish open/closed folders and document files.
- **Ctrl+P** fuzzy path search across files in all open folders, with background
  scanning, relative-path results, and keyboard navigation.

### Fixed

- Keep the file tab strip above the editor region, with the sidebar extending
  directly below the menu bar. Tabs resize with the editor when the sidebar is
  shown, hidden, or resized.
- Opening an existing tab preserves its cursor and edits. Opening a file from
  the closed shelf restores its recovery text instead of making a duplicate.

## [0.1.1] - 2026-10-21

### Added

- Manual updates through **Help → Check for updates…**, with release notes,
  checksum verification, and installation for Linux x86-64 and ARM64. Checks,
  installations, and restarts happen only when requested.
- Authenticated update downloads through GitHub CLI for private repositories.
- Automatic filename detection for 57 syntax modes covering programming, web,
  scientific, configuration, build, and text files.
- A larger bottom-bar syntax selector with a searchable, scrollable menu. Filter
  by language, extension, or filename, and press Enter to choose a single match.
- Per-file syntax choices for saved files and unsaved snippets, including
  **Automatic** and **Plain text**. Choices survive recovery, page navigation,
  and reopening closed files, and use the active theme's syntax colors.

### Changed

- Split C and C++ into separate syntax modes. `.c` and `.h` default to C;
  uppercase `.C` and `.H` use C++.
- Renamed the **CUDA C++** syntax label to **CUDA**.
- Use **New file**, **Name unsaved file…**, and **Closed files** consistently in
  the interface and guides.
- Reduced highlighting overhead by combining adjacent tokens with the same color.

### Fixed

- Escape now dismisses open menus as well as editor dialogs.
- Selecting syntax with Enter no longer inserts a newline into the open file.
- Syntax-picker redraws reuse unchanged editor layouts and filtered results,
  draw only visible choices, and keep the popup's position and size stable.

To upgrade from **0.1.0**, run the release installer again or install the new
package. In-app updating becomes available after installing **0.1.1**. See the
[update instructions](USER_GUIDE.md#updates) and the
[supported syntax modes](USER_GUIDE.md#syntax-highlighting).

## [0.1.0] - 2026-10-21

Initial release of hedit.

### Added

- Native Linux text editor with its own SVG branding, without Node.js or npm.
- Named unsaved files, session recovery checkpoints, fallback recovery, and a
  searchable shelf for closed files, including unsaved text.
- Guarded atomic saves and UTF-8 editing, with preservation of existing BOM and
  LF/CRLF bytes when saving unchanged content.
- Paged large-file editing, read-only log following, literal search and individual
  replacements, bookmarks, and go-to-line navigation.
- Clipboard commands, indentation, process-local undo/redo, command-line file
  locations, and snippets piped through standard input.
- Menus, tabs, an open-files sidebar, line numbers, a command palette, and unified
  preferences for editing, appearance, CUDA tools, and recovery.
- Light and dark themes, custom colors, theme import/export, font sizing, and
  word wrap.
- C/C++ and CUDA highlighting, a CUDA-GDB control panel, Compute Sanitizer runs,
  and NVIDIA GPU information tools.
- Linux x86-64 and ARM64 release packages, checksum-verified installation scripts,
  desktop integration, and tagged GitHub Actions releases.
- User and developer guides, plus Makefile commands for formatting, linting,
  tests, packaging, and CI validation.

[0.2.1]: https://github.com/MohamedElashri/hedit/compare/v0.2.0...v0.2.1
[0.1.12]: https://github.com/MohamedElashri/hedit/compare/v0.1.11...v0.1.12
[0.1.11]: https://github.com/MohamedElashri/hedit/compare/v0.1.10...v0.1.11
[0.1.10]: https://github.com/MohamedElashri/hedit/compare/v0.1.9...v0.1.10
[0.1.9]: https://github.com/MohamedElashri/hedit/compare/v0.1.8...v0.1.9
[0.1.8]: https://github.com/MohamedElashri/hedit/compare/v0.1.7...v0.1.8
[0.1.7]: https://github.com/MohamedElashri/hedit/compare/v0.1.6...v0.1.7
[0.1.6]: https://github.com/MohamedElashri/hedit/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/MohamedElashri/hedit/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/MohamedElashri/hedit/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/MohamedElashri/hedit/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/MohamedElashri/hedit/releases/tag/v0.1.2
[0.1.1]: https://github.com/MohamedElashri/hedit/releases/tag/v0.1.1
[0.1.0]: https://github.com/MohamedElashri/hedit/releases/tag/v0.1.0
