# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.4.2 (2026-12-27)

### Added

- render markdown files with formatting in the preview pane

### Fixed

- let typed listing filters include spaces

## 0.4.1 (2026-12-23)

### Added

#### view your photos as a timeline, with other files kept alongside

Photos view lays image files out at their own shapes, grouped by month and day on their modified date, with folders and other files kept visible in a compact grid underneath. Pick it from the view selector, the View menu or "View as photos".

### Fixed

- Open in Terminal now opens Windows Terminal instead of doing nothing when another program named `wt.exe` is on PATH

#### keep Photos view rows steady while photos load

Photos view now reads image dimensions in the background and lays out only complete day groups, so rows no longer jump around as thumbnails arrive. The timeline layout is also cached between thumbnail redraws.

## 0.4.0 (2026-12-22)

### Added

- right-drag and spring-load server folders
- preview server documents and decode server grid thumbnails
- search server and WebDAV folders
- support remaining file commands on server folders
- move items between different server accounts and devices
- raise the window under a resting file drag

### Fixed

- track left-dragged portable items and filter same-folder moves
- redo and retry within-server copies
- scope case folding to case-insensitive WebDAV servers
- handle case variants and document WebDAV replacement limits
- use WebDAV ETags to detect conflicts on replacement
- surface all Explorer shell hooks in Drift Setup
- harden server folder copy edge cases
- copy files between server and WebDAV folders

### Other

- Merge pull request #26 from gstamp/fix/issue-14-server-previews-thumbnails
- Merge pull request #25 from gstamp/fix/issue-16-portable-copy-redo-retry
- clarify WebDAV upload preconditions

## 0.3.0 (2026-12-18)

### Added

- drag folders onto Bookmarks, reorder bookmarks by dragging, and rename them
- add a bookmark context menu with undo and an empty-state hint
- move the bookmark toggle to the end of the address bar and animate it
- rename pins to bookmarks and add Ctrl+D to bookmark the current folder
- show Drift Setup as one checkbox dialog
- close tabs on middle-click
- fast native permanent delete with in-app confirm and results dialogs

### Fixed

- handle bookmarks whose folders were deleted
- show the bookmark rename row as an outlined field
- tighten bookmark edge cases found in review
- force-close a running Drift during install
- stop idle redraws from portable device discovery
- count the files inside folders in delete results

### Other

- drop the stale src/setup.rs unsafe allowlist entry
- rustfmt the portable discovery redraw check

## 0.2.0 (2026-12-18)

### Added

- add Nextcloud and WebDAV server accounts
- highlight find matches and redesign the preview header

### Fixed

- make the Win+E and open-folders shell hooks take effect
- open drive roots passed by shell verbs
- link the C runtime statically so Drift starts without the VC++ redistributable
- open the system drive's contents on first launch

### Other

- Merge pull request #5 from gstamp/nextcloud
- add feature screenshots and a tour to the README
- allow up to 30 minutes for the first release build
- add the 0.1.0 changelog
- describe the tag ruleset bypass as the admin role
- *(release)* only release on feat, fix and breaking commits
- *(release)* update the release PR after tagging

## 0.1.0 (2026-12-16)

### Fixed

- make CI checks pass on a clean Windows runner

### Other

- *(release)* add release-plz release pipeline
- *(ci)* update checkout action
- Add GitHub Actions CI workflow
- Initial commit
