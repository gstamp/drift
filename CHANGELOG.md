# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/gstamp/drift/compare/v0.1.0...v0.2.0) - 2026-12-18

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

## [0.1.0](https://github.com/gstamp/drift/releases/tag/v0.1.0) - 2026-12-16

### Fixed

- make CI checks pass on a clean Windows runner

### Other

- *(release)* add release-plz release pipeline
- *(ci)* update checkout action
- Add GitHub Actions CI workflow
- Initial commit
