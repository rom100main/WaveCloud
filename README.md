# SoundCumulus

A dark desktop SoundCloud client built with Rust and GPUI Kit.

## Run

Install the Rust toolchain in `rust-toolchain.toml`, then run `scripts/build-app.sh` on macOS and open `target/SoundCumulus.app`. You can also use `cargo run` during development.
Sign in in the embedded SoundCloud window. SoundCumulus uses the resulting web
session to load your library and play tracks; you do not need to obtain an API
token. WebKit maintains its normal website data for this app, so a session can be
restored on subsequent launches.

Browse your feed, search tracks, artists and playlists, open library collections,
select a track to play it and see its comments, and use the queue and seek control
at the bottom. Artist pages include tracks, popular tracks, albums, playlists and
reposts. Search and feed currently show the first page of results; favorites, history, followed artists, playlists, and artist tracks load their available pages.

SoundCumulus uses SoundCloud's web endpoints in the manner of Nuage. These are not
its documented public API and can change without notice. Sign-in and audio playback
currently require macOS (WebKit and AVFoundation). Unavailable, restricted or
region-blocked tracks can fail to play.

## Packaging

Packaging follows Datalith's approach: `cargo-packager` produces a macOS app and
DMG, a Windows per-user NSIS installer, and a Linux AppImage. The **Build packages**
GitHub Actions workflow can be run manually to build x86-64 and ARM64 artifacts on native
runners; it uploads artifacts to the workflow run and does not publish releases.

To package locally, install [cargo-packager 0.11.8](https://github.com/crabnebula-dev/cargo-packager)
and build on the target operating system. Install it with
`cargo install cargo-packager --version 0.11.8 --locked`. Python 3.11 or later is
also required (`python` may be needed instead of `python3` on Windows).
Replace the target and
format below with the native Rust target and `app,dmg` (macOS), `nsis` (Windows),
or `appimage` (Linux):

```sh
cargo build --locked --release --target <target>
python3 scripts/prepare-package.py --target <target>
cargo packager --config target/<target>/release/packager.json --target <target> --formats <format>
```

On Linux, install the build dependencies in
`scripts/install-linux-build-dependencies.sh` first.

The macOS bundle keeps the existing `local.soundcumulus.preview` identifier so
that WebKit can reuse its sign-in data. macOS builds are ad-hoc signed by
default; public macOS distribution requires Developer ID signing and
notarization. Set `APPLE_SIGNING_IDENTITY` to a Developer ID identity and
provide cargo-packager's Apple notarization credentials to produce a notarized
bundle. Windows builds are unsigned; Windows
installers need a signing certificate to establish publisher identity. The
icons can be regenerated with `python3 scripts/generate-icons.py` and Pillow.
Sign-in and playback still require macOS, including in packaged builds.
