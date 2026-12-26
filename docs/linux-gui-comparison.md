# Linux GUI comparison

## Decision

Keep egui and the Rust document engine. The Slint 1.19.1 experiment
handled basic editing, focus and split views. Its standard TextEdit took
longer to update a loaded page, and the experiment could not reproduce
multi-cursor editing. Porting the editor would still require custom input
and rendering work. Keep Slint outside the shipping build.

## Workload

The Linux runs used Xvfb, isolated D-Bus sessions, temporary profiles and
synthetic files. Both builds used the same hedit-core Document and a
bounded worker for page reads. The comparison used the release hedit build
without the optional terminal and an isolated Winit/FemtoVG probe with
accessibility enabled and optimization level 2. The probe opened a second
file on a delayed worker. Its second tab was read-only. The two editable
views shared one page and one document.

The probe received a new page string from TextEdit after each edit. It
compared the string with the worker's previous page, passed the changed
byte range and revision to Document and kept the new page for the next
comparison. It routed keyboard Undo to the document history. Stock widget
history, syntax spans and multiple selections would still need integration.
The experiment did not implement recovery, plugins or a terminal.

## Observed interaction

| Check | hedit | Slint prototype |
| --- | --- | --- |
| Select and copy a line containing a tab, replace it and undo | Passed | Passed |
| IBus composition of U+4E60 | Passed | Passed |
| Arabic input on an Arabic keyboard layout after composition | Four letters reached the document | Copied line lacked the four letters |
| Paste mixed Arabic, Latin and a tab, then copy | Logical text preserved | Logical text preserved |
| AT-SPI caret after two ASCII characters | Offset 2 | Offset 2 |
| Alt+Shift+Down followed by typing | Two lines edited | One selection replaced |
| Edit the second view and undo in the first | Passed | Passed |
| Switch focus during delayed loading | Covered by open-worker tests | Switching to the loading tab and back preserved the edit |
| Save by button, shortcut and palette | Verified file contents after each save | Verified file contents after each save |
| Drag off Save before releasing | Disk unchanged | Disk unchanged |
| Escape from Settings to Find to the editor | Passed with named fields | Passed with simplified fields, unnamed in AT-SPI |
| Tab, Shift+Tab and Escape in the dirty close prompt | Save, Discard, Save, back to text | Save, Cancel, Save, back to text |
| Edit and undo on page two of a 4 MiB log | Passed using Page Down | Passed using Next |
| Maximize and restore output | Automated panel test checks filter focus and size | Read-only status panel only |

The live comparison caught two hedit problems. On X11 the shifted number
key could arrive as an exclamation mark and replace selected text.
Ctrl+End followed by Page Down could stop at the blank area below the
last line. Both cases passed in a rebuilt Linux window after fixes.
Checks at 150% scaling used 20-point UI text and included resizing to
440 by 360 logical pixels. The stock Slint buttons were spacious and
legible. The probe needed explicit sizing for hidden views to avoid
leaving large empty regions in the editor.

## Measurements

Three fresh processes per build and file size alternated launch order on
the same machine. The UTF-8 logs had 128-byte records and a short marker.
The files were recently written, so these are warm filesystem reads. Time
ran from process launch to the first correct keyboard copy. RSS is the
process high-water mark at that copy. Values are medians.

| Build | File | Launch to copy | Peak RSS |
| --- | ---: | ---: | ---: |
| hedit | 100 MiB | 447 ms | 218.7 MiB |
| Slint probe | 100 MiB | 1,527 ms | 217.8 MiB |
| hedit | 1 GiB | 428 ms | 217.9 MiB |
| Slint probe | 1 GiB | 1,489 ms | 217.9 MiB |

At 100 ms between keys, hedit submitted 24 frames for 24 text events.
The probe submitted one measured frame for the batch. All 24 characters
were verified in both builds. A second experiment with 450 ms between
keys yielded 24 measured frames in each of three trials per build on the
100 MiB file.

| Input to paint | Median of trial medians | Median of trial p95s | Range of trial p95s |
| --- | ---: | ---: | ---: |
| hedit | 6.51 ms | 8.03 ms | 7.31-8.24 ms |
| Slint probe | 149.03 ms | 198.87 ms | 159.40-200.09 ms |

The hedit trace starts at input batch processing. The probe starts in
TextEdit's key callback and ends at AfterRendering. Both exclude display
latency. The hooks, renderer and application scope differ. Results apply
to these builds on this Linux host. The timings predate the final fixes
to the split shortcut and Page Down.

The stripped executables were 57.3 MiB for hedit and 21.5 MiB for the
probe. Cargo reported 462 and 379 distinct package/version pairs,
respectively, counting each root and its Linux build and normal dependencies.
The smaller probe lacks most of the application. Neither size predicts
the installed size of a full port.

See [Large-file opening](../DEVELOPER_GUIDE.md#large-file-opening) for
the harness. Pass both executable paths with separate `--editor` options
and use `--launch-only --trace-typing --sizes 100 1024`. For the second
run use `--launch-only --trace-typing --sizes 100 --typing-interval-ms 450`.
Keep timing runs separate from builds. A future candidate should pass
the editing checks and demonstrate a measurable improvement before a port.
