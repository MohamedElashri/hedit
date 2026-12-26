# macOS Phase 7 validation

Apple M1 MacBook Pro (`MacBookPro17,1`), 16 GiB RAM, macOS 27.3.1
(26C91), APFS SSD and Rust 1.100.1. All native launches used private
temporary profiles and session directories. The baseline was `c1cf203`.

## Fixes and regression coverage

- Route the Cocoa app menu's Quit item and its Cmd+Q key equivalent
  through a window close request. This lets the existing quit path wait
  for the final checkpoint and keep the window open if checkpointing fails.
- Keep composition tied to the editor view, revision, and selection that
  received the marked text. If focus or navigation invalidates the candidate,
  suppress the stale commit from the same input batch. Accept normal commits,
  including AppKit's empty-preedit-then-commit sequence and direct commits
  from keyboard layouts without preedit.
- Check that a native viewport close request checkpoints the Unicode-safe
  editor buffer without the pending candidate. Check coalesced navigation
  and focus transfer separately. Test that an open reader retains the
  original inode through save while a new reader sees the replacement with
  the original mode, owner and group.

The first full macOS run exposed two keyboard fixtures that sent Linux
Control+Home/End chords. They now send Cmd+Up/Down and Cmd+Shift+Right
on macOS and keep the original clipboard and paging assertions. The offline
help check also caught the new report link before it was added to the bundled
document list. The rerun passed `make static`, `make clippy`, and
`make test-macos`, with 2,405 Rust tests and 90 Python tests reported.

## Native recovery

Two simultaneously running test processes kept separate session locks and
separate Unicode drafts. One process opened a synthetic file at line 50,
then at line 80 through the running session's command-line handoff. After
forced termination, a fresh process restored the last checkpointed draft
and cursor. With the current manifest deliberately damaged, the editor
opened the previous checkpoint and kept a `preserved-*` copy. The other
window's session remained readable throughout.

## Measurements

The optimized baseline used `cargo build --locked --release --no-default-features
--bin hedit`. Each fixture was measured in three fresh processes.
The input was warm UTF-8 data with 128-byte records or 1 MiB ASCII lines.
The first readiness column ends when the launcher reports that the native
window and application exist. The checkpoint column ends when `session.json`
first records the opened file and includes the normal checkpoint interval.
RSS is the current resident set from `ps` sampled after the checkpoint and
400 ms of settling. Restart readiness was measured after terminating the isolated
window and reopening the same session. Medians include launcher and OS overhead.

| Fixture | Launch ready | Tab checkpointed | Current RSS | Restart ready |
| --- | ---: | ---: | ---: | ---: |
| 2 MiB log | 203 ms | 2,250 ms | 259 MiB | 157 ms |
| 100 MiB log | 175 ms | 2,203 ms | 141 MiB | 152 ms |
| 1 GiB log | 157 ms | 2,207 ms | 141 MiB | 151 ms |
| 100 MiB, 1 MiB lines | 208 ms | 2,227 ms | 158 MiB | 158 ms |

The 2 MiB fixture took the fully loaded path. The larger fixtures opened in
paged mode. Presentation and input latency remain unmeasured.
The [large-file engine example](../DEVELOPER_GUIDE.md#large-file-opening)
checks the recovered and saved text. These are medians of three trials per
size on APFS with builds idle. The session manifest and window are outside
the engine timing.

| Engine operation | 100 MiB | 1 GiB |
| --- | ---: | ---: |
| First jump to last record | 9.7 ms | 96.8 ms |
| First draft snapshot | 66.0 ms | 534.8 ms |
| Snapshot after 256 adjacent edits | 5.7 ms | 4.9 ms |
| Save | 55.0 ms | 574.0 ms |
| Peak RSS from `/usr/bin/time -l` | 6.3 MiB | 6.3 MiB |

## Desktop coverage still needed

The native GUI automation service failed to connect after the isolated
app launched. The measurements therefore cover native launch and restart,
with save and draft timings from the APFS engine. The configured input
sources were kept at the user's request. The regression tests cover
composition events at the editor boundary. A native session with an
already-enabled Chinese or Japanese input method is still needed.

Repeat the interaction pass with a temporary profile and synthetic files.

1. Check Cmd shortcuts, clipboard round trips, Find and Settings focus,
   the native open/save panels, and Save, Discard and Cancel. Open a second
   window and check that each one keeps its own tabs and drafts.
2. Check Retina rendering in light and dark appearance, resize, enter and
   leave native fullscreen, and scroll vertically and horizontally with a
   physical trackpad. Try both wrapped text and a very long unwrapped line.
3. Check accent input and native CJK commit and cancellation on a selection.
   Verify one Undo/Redo step, then repeat with Arabic, combining marks, and
   emoji. During each pending candidate, try moving focus, switching tabs,
   saving, and quitting. Check the saved file and the next session's draft.
4. Time the 2 MiB, 100 MiB and 1 GiB fixtures using native input and
   `HEDIT_NATIVE_TRACE_FILE`. Measure launch to confirmed visible content
   and save to confirmed disk content separately. Use the same input and
   workload in an isolated Sublime Text instance. Build 4215 was present
   on the test Mac. A comparison requires equivalent interaction evidence.
