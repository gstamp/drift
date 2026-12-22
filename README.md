# Drift

Drift is a file manager for Windows. It puts tabs and split panels in one window, so you can keep several folders open side by side and move files between them.

https://github.com/user-attachments/assets/66b9eab9-b446-4507-adac-80f004085ffb

## Features

### Fast

Speed is a design goal, and we measure it. Permanent delete (Shift+Delete) uses Drift's own parallel delete engine instead of the Windows shell. On a folder of about 50,000 items it finishes in under 2 seconds. The Windows shell took 24 to 36 seconds on the same folder. Deletes run in the background with a progress card that counts items, so you can keep working. Moving a file to the Recycle Bin takes about 45 ms.

### Tabs and split panels

Drag a tab to reorder it, drop it into another panel, or drop it near a panel edge to split the view. Each split panel has its own tab strip.

<img src="docs/media/split.webp" alt="Dragging a tab to the edge of the window splits the view into two panels" width="100%">

### Previews

Press Space to preview the selected file beside the list: photos, PDFs, source code, Markdown and plain text. Arrow keys move through the folder while the preview follows.

<img src="docs/media/preview.webp" alt="Previewing photos, a PDF, a Markdown file and a CSV file" width="100%">

### Git status and diffs

Folders inside a Git repository show which files changed, and the preview has a Git Diff tab.

<img src="docs/media/git.webp" alt="Opening a changed file and switching the preview to its Git diff" width="100%">

### Search

Search a folder and every subfolder under it as you type.

<img src="docs/media/search.webp" alt="Typing tsx finds TypeScript files across all subfolders" width="100%">

### Batch rename

Select several files and press F2 to edit all their names at once. Insert an incremental number from the command palette, and check every new name before you apply it.

<img src="docs/media/rename.webp" alt="Renaming 18 photos to Iceland-01 through Iceland-18 in one edit" width="100%">

### Archives

Browse zip files as read-only folders and preview what is inside without extracting them.

<img src="docs/media/zip.webp" alt="Opening a zip file and previewing an image inside it" width="100%">

### Colour schemes and the command palette

Every command is in the command palette (Ctrl+Shift+P), including the colour schemes.

<img src="docs/media/schemes.webp" alt="Switching between colour schemes from the command palette" width="100%">

### And also

- **Separate windows.** Drag a tab outside Drift to open it in a new window, or drop it onto another Drift window to dock it there. Hold Ctrl to copy instead of move. Press Esc before releasing to cancel.
- **Sessions and saved layouts.** By default, Drift reopens your last tabs and panels. You can also save named layouts, load them from a picker, and choose what Drift opens at startup: the last session, a folder, or a saved layout.
- **Phones and cameras.** Browse portable devices that use MTP.
- **Nextcloud and WebDAV servers.** Browse, upload and manage files on Nextcloud and plain WebDAV accounts. Replacements check the server's ETag so concurrent edits are not silently overwritten. See [docs/webdav.md](docs/webdav.md) for supported operations and limitations.
- **Bookmarks.** Keep a list of folders you return to.
- **Shell actions.** Right-click menus show the actions Windows offers for each file.

## Install

1. Download `drift-v<version>-windows-x64-setup.exe` from the Releases page.
2. Run the installer. It installs for your user account only, so it does not ask for administrator rights.
3. Optionally, tick any Windows integrations you want. They are all off by default, and you can change them later in Drift's Options screen. Choosing Win+E also makes the taskbar and Start menu File Explorer buttons open Drift. Uninstalling Drift restores the Windows defaults for these integrations.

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
