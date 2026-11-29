# SoundCumulus

An early Rust and GPUI Kit desktop client for SoundCloud.

## Run

Install the Rust toolchain in `rust-toolchain.toml`, then run `cargo run`.
SoundCloud API requests require an OAuth access token from a registered SoundCloud
application. Paste an authorization-code access token into the masked field on the
Home page. Tokens are held in memory for this session and are not refreshed or
saved. See [SoundCloud's API guide](https://developers.soundcloud.com/docs/api/guide)
for registration and token details.

The current prototype can browse account playlists, favorites, feed, recent history,
track search, artist tracks, and track comments. Data comes from the public API;
requests require network access and an unexpired token. The initial page of tracks
and comments is shown, while account playlists are paginated.

This is not yet a complete music player. Audio playback, a waveform and queue,
browser-based OAuth sign-in and token refresh, album/station/following views, and
several artist tabs still need implementation. The interface identifies unavailable
sections rather than showing invented tracks or statistics. Live SoundCloud access
has not been verified without an account token.
