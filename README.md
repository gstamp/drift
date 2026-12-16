# Drift

Drift is a file manager for Windows. It puts tabs and split panels in one window, so you can keep several folders open side by side and move files between them.

## Features

- **Tabs and split panels.** Drag a tab to reorder it, drop it into another panel, or drop it near a panel edge to split the view. Each split panel has its own tab strip.
- **Separate windows.** Drag a tab outside Drift to open it in a new window, or drop it onto another Drift window to dock it there. Hold Ctrl to copy instead of move. Press Esc before releasing to cancel.
- **Sessions and saved layouts.** By default, Drift reopens your last tabs and panels. You can also save named layouts, load them from a picker, and choose what Drift opens at startup: the last session, a folder, or a saved layout.
- **Previews, search, and Git.** Preview files, search within a folder, and see Git status and diffs for repositories.
- **Batch rename.** Preview a rename across many files before it moves anything.
- **Archives.** Browse zip files as read-only folders.
- **Phones and cameras.** Browse portable devices that use MTP.
- **Bookmarks.** Keep a list of folders you return to.
- **Shell actions.** Right-click menus show the actions Windows offers for each file.

## Install

1. Download `drift-v<version>-windows-x64-setup.exe` from the Releases page.
2. Run the installer. It installs for your user account only, so it does not ask for administrator rights.
3. Optionally, tick any Windows integrations you want. They are all off by default, and you can change them later in Drift's Options screen. Choosing Win+E runs a small background listener while it is on. Uninstalling Drift restores the Windows defaults for these integrations.

Drift runs on 64-bit Windows 10 and Windows 11.

## Privacy

Drift's own code makes no network requests and sends no telemetry. Settings and recent locations stay on your computer.

## Where Drift stores files

| What | Where |
| --- | --- |
| Settings, saved layouts, bookmarks, recent locations | `%APPDATA%\Drift` |
| Crash reports | `%LOCALAPPDATA%\Drift\crash-logs` |

## Reporting a crash

If Drift closes unexpectedly, it writes a report to `%LOCALAPPDATA%\Drift\crash-logs`. The newest 20 reports are kept. Attach the most recent report to a GitHub issue. It contains the Drift version, the operating system, the time, the error message, the source location, and a stack trace.

## Contributing

Developer setup, build commands, and packaging steps are in [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Drift is licensed under the GNU General Public License, version 3 or later. See [LICENSE](LICENSE).
