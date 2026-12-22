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

## Releasing

Releases are driven by change files and cut by [Knope](https://knope.tech) Bot. Knope Bot watches pull requests, checks that each one is documented, and keeps one release pull request open from `knope/release`. It bumps the version in `Cargo.toml`, updates `Cargo.lock`, writes the next entry in `CHANGELOG.md`, and deletes the change files it consumed. Merging that PR creates a draft GitHub Release with the changelog as its notes. The merge starts `.github/workflows/release.yml`, which waits for the draft, checks its tag against `Cargo.toml`, runs the checks, builds and packages Windows x64, smoke-tests the installer, and attaches the artifacts to the draft. Publishing the draft is the final manual step; GitHub creates the `vX.Y.Z` tag at that point.

### Documenting a change

Add a change file for every pull request that changes something users will see. Knope Bot's failing check includes buttons that create one for a major, minor, or patch change. To make one locally, install Knope (`cargo install knope`) and run:

```powershell
knope document-change
```

Follow the prompts, or add `.changeset/<name>.md` by hand:

```markdown
---
default: patch
---

# stop idle redraws from portable device discovery
```

`default` is the Drift app package. The type is `major`, `minor`, or `patch`; the `#` heading becomes the changelog line. Add paragraphs below the heading for a longer entry with its own subheading.

Knope Bot's check also accepts a Conventional Commit title, so internal pull requests can use `chore:`, `docs:`, `ci:`, or `test:` titles with no change file. That passes the check but does not release: only change files bump the version or add to the changelog (`ignore_conventional_commits = true` in `knope.toml`). Apply the `no-changelog` label to skip the check on an internal PR that has no conventional title.

### One-time setup

Do this once before the first release.

1. **Install Knope Bot.** From the [GitHub Marketplace](https://github.com/marketplace/knope-bot), install Knope Bot for `gstamp/drift` only. It creates the change-file check, the release PR from `knope/release`, and the draft GitHub Release. No personal access token is needed; delete the old `RELEASE_PLZ_TOKEN` secret if it is still set.
2. **Create the skip label.** Add a `no-changelog` label to the repository (Issues → Labels). Its name must match `bot.checks.skip_labels` in `knope.toml`.
3. **Gate the release build.** Settings → Environments → `release` → add yourself as a required reviewer. Settings → Rules → Rulesets → keep the tag ruleset targeting `v*`, restricting creations, updates and deletions, with the repository admin role as bypass. Knope creates only a draft release; the tag is created when you publish the draft, which your admin role allows.

### Versioning

Knope reads the next version from the change files merged since the last release. While Drift is on `0.x`, `major` bumps the middle number and both `minor` and `patch` bump the last number.

| Change file type | Changelog section | Bump | Example |
| --- | --- | --- | --- |
| `major` | Breaking Changes | minor on `0.x` | `0.4.0` → `0.5.0` |
| `minor` | Added | patch on `0.x` | `0.4.0` → `0.4.1` |
| `patch` | Fixed | patch | `0.4.0` → `0.4.1` |

The release PR shows the resulting version before anything is released. With no `major` change file pending, new features and fixes share the next patch number. A release that changes the settings or session format still needs a migration; the version number alone does not protect saved layouts.

### Cutting a release

1. Check `main` is green.
2. Wait for the release PR titled `chore: release vX.Y.Z` from `knope/release` to appear after your last merge to `main`.
3. Review it: the version fits the change files, the changelog reads well, and `Cargo.lock` is in the diff. If a line or bump is wrong, fix the change file on `main` in a follow-up pull request and Knope Bot updates the release PR. Never push to the release PR branch.
4. Merge with **Create a merge commit**. Do not squash the release PR.
5. Knope Bot creates the draft release. The Release workflow runs for 10–30 minutes (the first run is slowest). Approve the `release` environment deployment if it asks.
6. Download the installer from the draft and test it (below).
7. Publish the draft. That creates the `vX.Y.Z` tag and makes it the latest public release.

### Testing a draft

- Install it **over the previous release**. It should upgrade in place, not sit alongside it.
- Tabs, layouts, bookmarks and recent locations are still there.
- If the release changed the settings format, run the old version and change some settings first, then upgrade.
- The draft asset filenames and the portable ZIP's `README.txt` show the new version. The app does not display its version yet.
- The portable ZIP runs, and uninstalling restores Windows shell hooks.

### Pre-releases

Not automated yet. Knope Bot cuts the next stable release from the pending change files. Do not set a pre-release version in `Cargo.toml` by hand: Knope derives the release version from the change files, so a manually added suffix would not match the release PR.

### Hotfixes and recovery

| Situation | Action |
| --- | --- |
| Release PR has the wrong version or changelog | Change the change files on `main` in a follow-up pull request (the type sets the bump, the text sets the entry) and let Knope Bot update the release PR. Never push to `knope/release`. |
| Draft release has the wrong notes | Edit the draft on GitHub before publishing. Fix `CHANGELOG.md` in the release PR if it has not merged yet. |
| Draft release was not created after the release PR merged | Check Knope Bot's installation and that `knope.toml` still sets `assets`; a non-empty `assets` entry is what makes Knope create a draft. If it never appears, create a draft release on GitHub for the version in `Cargo.toml` with the changelog entry as its notes, then run the Release workflow manually. |
| Build fails after the release PR merges | The release is still an unpublished draft and the tag does not exist yet. Fix the failure and re-run the Release workflow; if the app itself is broken, delete the draft, fix forward, and release the next patch. |
| Draft is broken, nothing published | Delete the draft. Fix and release the next patch. |
| Published and broken | Mark it as a pre-release, then ship a patch. Never edit a published release's assets. |
| No release PR appeared | Check Knope Bot is installed on the repository and that `knope.toml` enables `bot.releases`. Check there is at least one `.changeset/*.md` file on `main` besides `.gitkeep`. |
| Release PR merged but the Release workflow did not start | Start it from Actions → Release → Run workflow. It finds the single draft release and builds it. |

Never reuse or move a version number. A bad release is replaced by the next patch.

Releases are not code-signed yet, so Windows shows an unknown publisher warning.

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
- `knope.toml` configures Knope Bot and the release package; `.changeset/` holds pending change files. `.github/workflows/` holds CI and the Windows release build.
- `fixtures/settings_current.json` is a settings fixture that the tests load.
- `docs/features/` holds the feature trackers.
- `vendor/gpui-pre-windows/` is a local patch of the GPUI Windows backend. Read its `DRIFT_PATCHES.md` before changing it.

`Cargo.toml` declares dependencies and `Cargo.lock` records their resolved versions. Keep the lockfile and any relevant local backend patch changes with dependency updates.

For the architecture, see [architecture.md](architecture.md). For domain terms, see [CONTEXT.md](CONTEXT.md).
