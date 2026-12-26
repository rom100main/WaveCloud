# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-26

### Added

- **Automatic updates**: Signed in-app updates via `cargo-packager-updater` using a GitHub Pages manifest (`latest.json`), with background checks, download progress and **Restart to update** controls in the title bar, and a GitHub Releases fallback for externally managed Linux installs.

### Changed

- **Desktop binary name**: Renamed the desktop executable to `wavecloud-app`.

## [0.1.0] - 2026-12-13

Initial release of WaveCloud, a minimal dark desktop SoundCloud client built with Rust and GPUI Kit.

### Added

- **Sign-in & session persistence**: Embedded incognito SoundCloud web sign-in (no manual API token setup required) with local private session storage, automatic session restore on startup, and sign-out.
- **Home, Feed & Search**: Browse Home and your SoundCloud Feed, search globally across Tracks, Artists, and Playlists, and step through views with back/forward navigation history.
- **Library**: Browse Favorites (with progressive loading), Playlists, Albums, Stations, Following, and listening History.
- **Artist, Playlist & Track views**: Dedicated playlist views, artist pages with All, Popular tracks, Tracks, Albums, Playlists, and Reposts tabs, and an expandable track detail view.
- **Audio playback**: Native desktop playback supporting progressive and HLS streams with automatic transcoding fallback, play/pause, previous/next, seeking, volume control, and SoundCloud play-history recording.
- **Waveform & timed comments**: Interactive SoundCloud-style waveform seek bar with live timed comment popups during playback and full comments in the track detail view.
- **Queue controls**: Current playlist queue sidebar with shuffle and repeat modes (off, queue, one).
- **Keyboard navigation**: Keyboard navigation and shortcuts across the sidebar, content list, tabs, search bar, queue, and playback controls.
- **Cross-platform releases**: Packaged builds for macOS (Apple Silicon `.dmg`), Windows (x86_64 and ARM64 NSIS installers), and Linux (x86_64 and ARM64 `.AppImage`) with SHA-256 checksums and bundled third-party license notices.
