# SoundCumulus

A dark desktop SoundCloud client built with Rust and GPUI Kit.

## Run

Install the Rust toolchain in `rust-toolchain.toml`, then run `cargo run` on macOS.
Sign in in the embedded SoundCloud window. SoundCumulus uses the resulting web
session to load your library and play tracks; you do not need to obtain an API
token. WebKit maintains its normal website data for this app, so a session can be
restored on subsequent launches.

Browse your feed, search tracks, artists and playlists, open library collections,
select a track to play it and see its comments, and use the queue and seek control
at the bottom. Artist pages include tracks, popular tracks, albums, playlists and
reposts. Some lists currently show only the first page of results.

SoundCumulus uses SoundCloud's web endpoints in the manner of Nuage. These are not
its documented public API and can change without notice. Sign-in and audio playback
currently require macOS (WebKit and AVFoundation). Unavailable, restricted or
region-blocked tracks can fail to play.
