# Working on hedit

hedit is a native Rust editor built with eframe and egui. UI code lives in
`src/app/`, shared editor logic in `crates/hedit-core/`, and SSH workspace code in
`crates/hedit-remote/`. See the [Developer Guide](DEVELOPER_GUIDE.md) for the full
code map and platform commands.

## Code changes

- Keep shared editor logic independent of the GUI. Reuse existing command,
  worker, and persistence paths.
- Keep filesystem, network, and process work off the UI thread. Bound background
  queues and discard results when the relevant document or workspace changes.
- Preserve unsaved text, durable saves, and recovery behavior. Cover changes to
  these paths with focused failure or recovery tests.

## Build and validation

- Run one Cargo command at a time with `CARGO_BUILD_JOBS=4`, including commands
  launched by Make. Use `--locked` for direct Cargo builds, checks, and tests.
  For repeated builds across worktrees, use Make with `SHARED_BUILD=1`.
- Start with the affected package or test target. Use `--no-default-features`
  for focused checks that do not exercise the terminal. Use `make static`,
  `make clippy`, and the appropriate platform tests for final app validation.
- Use a temporary session and isolated config, data, cache, and state directories
  for manual GUI checks.
