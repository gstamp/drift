# Contributing to Drift

This file covers building, checking, and packaging Drift. For what Drift does, see the [README](README.md).

## Setup

Install a stable Rust toolchain with Cargo, plus the formatting and lint tools:

```powershell
rustup component add rustfmt clippy
```

Enable the formatting hook in your checkout:

```powershell
git config --local core.hooksPath .githooks
```

## Run and check

From the repository root:

```powershell
cargo run
```

Cargo fetches dependencies and builds the app on the first run. Build output goes to `target/`.

Run all checks before sending a change:

```powershell
pwsh -NoProfile -File scripts/check.ps1
```

This runs `cargo fmt --check`, the architecture rules in `scripts/check-architecture.ps1`, Clippy with `--all-targets`, and the test suite. Add `-Quick` to skip Clippy and the tests. Run `cargo fmt` to apply formatting.

The project keeps no warnings. Fix any compiler or Clippy warning before committing.

Production code must not panic on unexpected state. Clippy's `unwrap_used` and `expect_used` lints enforce this, and test code is exempt. Recover from a poisoned lock with `unwrap_or_else(|error| error.into_inner())`, and handle a missing UI entry with `let ... else { return; }`. An `expect` needs an `#[allow]` with a reason.

## Running a build while another copy is open

A running `drift.exe` locks its own build output, so the next build fails with "Access is denied". Stop any running instance first:

```powershell
Get-Process drift* -ErrorAction SilentlyContinue
taskkill /PID <pid> /F
```

If the instance belongs to someone else, build into a separate target folder instead:

```powershell
$env:CARGO_TARGET_DIR = "target/<name>"; cargo run
```

## Crash reports

Release builds use the Windows subsystem, so stderr is not visible. Panics are written to `%LOCALAPPDATA%\Drift\crash-logs` by `src/crash_log.rs`. The release profile strips symbols, so the stack trace shows addresses rather than function names. Symbolicating it needs a build with symbols.

Set `DRIFT_TRACE_STARTUP=1` to write startup timings to `%TEMP%\drift-startup-trace.log`.

## Packaging

The packaging scripts build in release mode and write artifacts to `dist/`:

```powershell
.\scripts\package-portable-windows.ps1
.\scripts\package-installer-windows.ps1
```

The first script creates a ZIP with the standalone executable. The installer script needs Inno Setup 6 (`ISCC.exe`). Both use locked, offline Cargo builds, so fetch dependencies first if they are not cached. Pass `-OutputPath` to choose another output path. The scripts refuse to overwrite an existing output.

The installer's optional tasks each pass one `--installer-enable-*` flag to `drift.exe`. Uninstalling runs `--installer-cleanup-shell`, which restores the Windows defaults for every shell hook.

## Project layout

**App shell and UI**

- `src/main.rs` defines the `Drift` window state and `main()`. `src/render.rs` and `src/render/` draw the window: panels, sidebar, previews, options, and dialogs.
- `src/state/` splits `Drift`'s fields into sub-states that are read and written together.
- `src/services.rs` builds the background services once and hands them to `Drift`. `src/app_startup.rs` runs the startup sequence.
- `src/worker.rs` provides keyed, latest-wins background work. Many modules use it to keep slow work off the UI thread.

**Panels, tabs, and layouts**

- `src/panels.rs` and `src/panels/` hold the split-panel tree and per-panel state: tabs, history, selection, sort, and view.
- `src/tabs.rs` holds tab identity and saved state. `src/tab_workspace.rs` holds pure tab placement and preview geometry. `src/tab_ui.rs` is the GPUI adapter for the tab workspace and native window handoff.
- `src/windows_tab_drag.rs` handles Windows pointer and ghost behavior for tab drags. `src/tab_transfer.rs` moves tabs between windows over a bounded named pipe.
- `src/navigation.rs` handles navigation, history, and deferred listing.
- `src/layout_plan.rs`, `src/layout_save.rs`, `src/layout_chrome.rs`, and `src/layout_persistence.rs` cover saved layouts: rebuild planning, the save and load popup, window and sidebar state, and persistence.

**Filesystem and operations**

- `src/fs.rs` defines the `FsBackend` trait and the real backend, which caches listings. `src/fs/` holds the submodules, including directory, transfer, delete, drives, recycle bin, shell operations, shortcuts, and volumes.
- `src/archives.rs` browses zip archives as read-only folders.
- `src/file_operations.rs`, `src/operation_jobs.rs`, and `src/operation_recovery.rs` handle operation outcomes, background jobs with progress and cancellation, and recovery and retries.
- `src/rename.rs` and `src/rename/` hold batch rename: the dry run and the commit that moves items.
- `src/listing_refresh.rs` reconciles listings after changes on disk. `src/directory_watch.rs` watches folders for changes on one worker.
- `src/cloud_sync.rs` reads Cloud Files metadata for cloud-file providers.
- `src/portable_devices.rs` and `src/portable_devices/` access MTP devices through WPD. `src/portable_transfer.rs` holds the transfer results and the Windows-safe and conflict-free naming used for device transfers.
- `src/content_index.rs`, `src/goto.rs`, and `src/goto_index.rs` cover content search and go-to search. `src/shell_worker.rs` runs third-party shell extension enumeration in a separate process.

**Previews, Git, and Windows integration**

- `src/preview.rs` produces bounded file previews on one worker. `src/thumbnail_cache.rs` is the bounded image cache.
- `src/git.rs` (status) and `src/git_diff.rs` (repository-wide diffs for the Inspector) are read-only.
- `src/shell_integration.rs` manages Drift's per-user Windows shell registrations. `src/shell_icons.rs` loads file-type icons off the UI thread.
- `src/launch.rs` parses launch arguments and hands tab state to a running instance. `src/instance.rs` checks for a running instance and starts or forwards.
- `src/config.rs` holds settings, color schemes, and the settings file.
- `src/crash_log.rs` writes crash reports. `src/startup_trace.rs` holds the opt-in timing traces.
- `src/app_assets.rs` provides the bundled icons and default assets.

**Pure core and platform layers**

- `crates/core/` is the `drift-core` crate: pure model and rules, with no window, disk writes, or platform APIs. `crates/core/src/search.rs` is part of it.
- `src/model/` holds value types shared across modules. It doesn't depend on the UI toolkit.
- `src/platform/` is the only place `unsafe` is allowed. `src/platform/win32/` holds safe wrappers over Win32, one module per concern.

**Build, resources, and packaging**

- `build.rs` compiles `assets/drift.rc` into the executable and checks icon coverage. `assets/` holds the app icons and cloud-provider icons.
- `installer/drift.iss` is the Inno Setup script. `scripts/` holds the check, build, and packaging scripts.
- `fixtures/settings_current.json` is a settings fixture that the tests load.
- `docs/features/` holds the feature trackers.
- `vendor/gpui-pre-windows/` is a local patch of the GPUI Windows backend. Read its `DRIFT_PATCHES.md` before changing it.

`Cargo.toml` declares dependencies and `Cargo.lock` records their resolved versions. Keep the lockfile and any relevant local backend patch changes with dependency updates.

For the architecture, see [architecture.md](architecture.md). For domain terms, see [CONTEXT.md](CONTEXT.md).
