//! Pure [`CatalogProjection`] (row projection + scroll-preserving diffing)
//! and async `SoundCloudClient` catalog loaders on [`WorkspaceView`].
use std::collections::HashSet;
use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;

use futures::StreamExt as _;
use gpui_kit::{Context, Pixels, rems};

use super::{ArtistSource, ArtistTab, Generation, LibraryTab, Page, SearchTab, WorkspaceView};
use crate::soundcloud::{
    ApiError, Comment, OAuthToken, PageLimit, Playlist, PlaylistKind, SoundCloudClient, Track,
    TrackId,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlaylistSource {
    Library,
    Search,
    Artist,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContentRow {
    Track(usize),
    Playlist(PlaylistSource, usize),
    Artist(ArtistSource, usize),
    Comment(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ContentCounts {
    pub(super) tracks: usize,
    pub(super) playlists: usize,
    pub(super) artist_playlists: usize,
    pub(super) following: usize,
    pub(super) search_users: usize,
    pub(super) search_playlists: usize,
    pub(super) viewed_comments: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ContentRevision {
    pub(super) page: Page,
    pub(super) library_tab: LibraryTab,
    pub(super) search_tab: SearchTab,
    pub(super) artist_tab: ArtistTab,
    pub(super) request_generation: Generation,
    pub(super) view_generation: Generation,
    pub(super) view_loading: bool,
    pub(super) loading: bool,
    pub(super) signed_in: bool,
    pub(super) status_hash: Option<u64>,
    pub(super) rem_size: Pixels,
    pub(super) counts: ContentCounts,
}

impl ContentRevision {
    fn same_view(&self, other: &Self) -> bool {
        self.page == other.page
            && self.library_tab == other.library_tab
            && self.search_tab == other.search_tab
            && self.artist_tab == other.artist_tab
            && self.request_generation == other.request_generation
            && self.rem_size == other.rem_size
    }
}

/// Diff command returned by [`CatalogProjection::sync`] for `ListState`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ListUpdate {
    Unchanged,
    Splice {
        header_changed: bool,
        old_count: usize,
        added: usize,
    },
    Reset {
        total_items: usize,
        row_height: Pixels,
    },
}

pub(super) struct ProjectionInputs<'a> {
    pub(super) page: &'a Page,
    pub(super) library_tab: LibraryTab,
    pub(super) search_tab: SearchTab,
    pub(super) artist_tab: ArtistTab,
    pub(super) request_generation: Generation,
    pub(super) view_generation: Generation,
    pub(super) view_loading: bool,
    pub(super) loading: bool,
    pub(super) signed_in: bool,
    pub(super) status: Option<&'a str>,
    pub(super) tracks_len: usize,
    pub(super) library_playlists: &'a [Playlist],
    pub(super) artist_playlists: &'a [Playlist],
    pub(super) following_len: usize,
    pub(super) search_users_len: usize,
    pub(super) search_playlists_len: usize,
    pub(super) viewed_comments_len: usize,
}

fn hash_optional_str(value: Option<&str>) -> Option<u64> {
    use std::hash::Hasher as _;
    value.map(|text| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    })
}

/// Pure projection engine converting browse + library state
/// into virtualized list rows and minimal `ListState` updates.
#[derive(Default)]
pub(super) struct CatalogProjection {
    rows: Vec<ContentRow>,
    revision: Option<ContentRevision>,
}

impl CatalogProjection {
    #[must_use]
    pub(super) fn rows(&self) -> &[ContentRow] {
        &self.rows
    }

    fn build_rows(inputs: &ProjectionInputs<'_>) -> Vec<ContentRow> {
        let mut rows = Vec::new();
        match inputs.page {
            Page::Home if !inputs.signed_in => {}
            Page::Home | Page::Feed | Page::Playlist(_) => {
                if !inputs.loading {
                    rows.extend((0..inputs.tracks_len).map(ContentRow::Track));
                }
            }
            Page::Search => match inputs.search_tab {
                SearchTab::Tracks if !inputs.loading => {
                    rows.extend((0..inputs.tracks_len).map(ContentRow::Track));
                }
                SearchTab::Tracks => {}
                SearchTab::Artists => rows.extend(
                    (0..inputs.search_users_len)
                        .map(|ix| ContentRow::Artist(ArtistSource::Search, ix)),
                ),
                SearchTab::Playlists => rows.extend(
                    (0..inputs.search_playlists_len)
                        .map(|ix| ContentRow::Playlist(PlaylistSource::Search, ix)),
                ),
            },
            Page::Library => match inputs.library_tab {
                LibraryTab::Favorites => {
                    rows.extend((0..inputs.tracks_len).map(ContentRow::Track));
                }
                LibraryTab::History if !inputs.loading => {
                    rows.extend((0..inputs.tracks_len).map(ContentRow::Track));
                }
                LibraryTab::History => {}
                LibraryTab::Following => rows.extend(
                    (0..inputs.following_len)
                        .map(|ix| ContentRow::Artist(ArtistSource::Following, ix)),
                ),
                LibraryTab::Playlists | LibraryTab::Albums | LibraryTab::Stations => {
                    let target_kind = match inputs.library_tab {
                        LibraryTab::Albums => PlaylistKind::Album,
                        LibraryTab::Stations => PlaylistKind::SystemPlaylist,
                        _ => PlaylistKind::Playlist,
                    };
                    rows.extend(
                        inputs
                            .library_playlists
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| item.kind == target_kind)
                            .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Library, ix)),
                    );
                }
            },
            Page::Artist(_) => {
                rows.extend(
                    inputs
                        .artist_playlists
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| match inputs.artist_tab {
                            ArtistTab::Albums => item.is_album(),
                            ArtistTab::Playlists => !item.is_album(),
                            ArtistTab::All | ArtistTab::Reposts => true,
                            ArtistTab::PopularTracks | ArtistTab::Tracks => false,
                        })
                        .map(|(ix, _)| ContentRow::Playlist(PlaylistSource::Artist, ix)),
                );
                if !matches!(inputs.artist_tab, ArtistTab::Albums | ArtistTab::Playlists)
                    && !inputs.loading
                {
                    rows.extend((0..inputs.tracks_len).map(ContentRow::Track));
                }
            }
            Page::Track(_) => {
                rows.extend((0..inputs.viewed_comments_len).map(ContentRow::Comment));
            }
        }
        rows
    }

    pub(super) fn sync(
        &mut self,
        inputs: &ProjectionInputs<'_>,
        rem_size: Pixels,
    ) -> (bool, ListUpdate) {
        let revision = ContentRevision {
            page: inputs.page.clone(),
            library_tab: inputs.library_tab,
            search_tab: inputs.search_tab,
            artist_tab: inputs.artist_tab,
            request_generation: inputs.request_generation,
            view_generation: inputs.view_generation,
            view_loading: inputs.view_loading,
            loading: inputs.loading,
            signed_in: inputs.signed_in,
            status_hash: hash_optional_str(inputs.status),
            rem_size,
            counts: ContentCounts {
                tracks: inputs.tracks_len,
                playlists: inputs.library_playlists.len(),
                artist_playlists: inputs.artist_playlists.len(),
                following: inputs.following_len,
                search_users: inputs.search_users_len,
                search_playlists: inputs.search_playlists_len,
                viewed_comments: inputs.viewed_comments_len,
            },
        };
        if self.revision.as_ref() == Some(&revision) {
            return (false, ListUpdate::Unchanged);
        }
        let view_changed = self
            .revision
            .as_ref()
            .is_some_and(|previous| !previous.same_view(&revision));
        let rows = Self::build_rows(inputs);
        let append = self.revision.as_ref().is_some_and(|previous| {
            previous.same_view(&revision)
                && previous.view_generation == revision.view_generation
                && previous.signed_in == revision.signed_in
                && rows.starts_with(&self.rows)
        });
        let update = if append {
            let old_count = self.rows.len();
            let header_changed = self.revision.as_ref().is_some_and(|old| {
                old.loading != revision.loading
                    || old.view_loading != revision.view_loading
                    || old.status_hash != revision.status_hash
            }) || (old_count == 0 && !rows.is_empty());
            ListUpdate::Splice {
                header_changed,
                old_count,
                added: rows.len().saturating_sub(old_count),
            }
        } else {
            ListUpdate::Reset {
                total_items: rows.len().saturating_add(1),
                row_height: rems(5.).to_pixels(rem_size),
            }
        };
        self.rows = rows;
        self.revision = Some(revision);
        (view_changed, update)
    }
}

pub(super) fn dedup_by_key<T, K: Eq + Hash>(items: &mut Vec<T>, key: impl Fn(&T) -> K) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(key(item)));
}

pub(super) async fn fetch_track_details(
    client: SoundCloudClient,
    token: OAuthToken,
    track: Track,
) -> (Vec<u32>, Vec<Comment>) {
    let (waveform, comments) =
        futures::join!(client.waveform(&track), client.comments(&token, &track.id),);
    #[cfg(debug_assertions)]
    if let Err(err) = &comments {
        eprintln!("[soundcumulus] comments error for {}: {err:?}", track.id);
    }
    (waveform.unwrap_or_default(), comments.unwrap_or_default())
}

impl WorkspaceView {
    pub(super) fn require_token(&mut self, cx: &mut Context<Self>) -> Option<OAuthToken> {
        let token = self.auth.token.as_ref().filter(|t| !t.is_empty()).cloned();
        if token.is_none() {
            self.browse.status = Some("Connect your SoundCloud account first.".into());
            cx.notify();
        }
        token
    }

    fn run_request<T, Fut>(
        &mut self,
        work: impl FnOnce(SoundCloudClient, OAuthToken) -> Fut + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: 'static,
        Fut: Future<Output = Result<T, ApiError>> + 'static,
    {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let generation = self.browse.request_generation.bump();
        self.browse.loading = true;
        self.browse.status = None;
        let client = self.client.clone();
        self.browse.browse_task = Some(cx.spawn(async move |this, cx| {
            let result = work(client, token).await;
            let _ = this.update(cx, |this, cx| {
                if this.browse.request_generation != generation {
                    return;
                }
                this.browse.loading = false;
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(error) => this.browse.status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn load_tracks<Fut>(
        &mut self,
        title: String,
        operation: impl FnOnce(SoundCloudClient, OAuthToken) -> Fut + 'static,
        cx: &mut Context<Self>,
    ) where
        Fut: Future<Output = Result<Vec<Track>, ApiError>> + 'static,
    {
        if self.auth.token.is_none() {
            let _ = self.require_token(cx);
            return;
        }
        self.browse.tracks = Arc::from([]);
        self.browse.title = title;
        self.run_request(
            operation,
            |this, mut tracks, cx| {
                if this.browse.page == Page::Library
                    && this.browse.library_tab == LibraryTab::History
                {
                    let mut recent = this.playback.read(cx).session_history().to_vec();
                    recent.append(&mut tracks);
                    tracks = recent;
                }
                dedup_by_key(&mut tracks, |t| t.id.clone());
                this.browse.tracks = Arc::from(tracks);
            },
            cx,
        );
    }

    fn apply_favorites_page(
        &mut self,
        generation: Generation,
        result: Result<Option<Vec<Track>>, ApiError>,
        seen: &mut HashSet<TrackId>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.browse.request_generation != generation {
            return false;
        }
        match result {
            Ok(Some(tracks)) => {
                let tracks: Vec<_> = tracks
                    .into_iter()
                    .filter(|track| seen.insert(track.id.clone()))
                    .collect();
                if !tracks.is_empty() {
                    self.playback.update(cx, |playback, cx| {
                        playback.append_favorites(generation, &tracks, cx);
                    });
                    let mut combined = self.browse.tracks.to_vec();
                    combined.extend(tracks);
                    self.browse.tracks = Arc::from(combined);
                }
            }
            Ok(None) => self.browse.loading = false,
            Err(error) => {
                self.browse.loading = false;
                self.browse.status = Some(error.to_string());
            }
        }
        cx.notify();
        self.browse.loading
    }

    pub(super) fn load_favorites(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.require_token(cx) else {
            return;
        };
        let Some(user_id) = self.auth.user.as_ref().map(|u| u.id.clone()) else {
            return;
        };
        let generation = self.browse.request_generation.bump();
        self.browse.loading = true;
        self.browse.status = None;
        self.browse.title = "Favorites".into();
        self.browse.tracks = Arc::from([]);
        let client = self.client.clone();
        self.browse.browse_task = Some(cx.spawn(async move |this, cx| {
            let mut seen = HashSet::new();
            let mut pages = client.favorites_stream(token, &user_id, PageLimit::default());
            while let Some(page) = pages.next().await {
                let event = page.map(Some);
                let keep_receiving = this
                    .update(cx, |this, cx| {
                        this.apply_favorites_page(generation, event, &mut seen, cx)
                    })
                    .unwrap_or(false);
                if !keep_receiving {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.apply_favorites_page(generation, Ok(None), &mut seen, cx);
            });
        }));
        cx.notify();
    }

    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.browse.status = Some("Enter a search term.".into());
            cx.notify();
            return;
        }
        if self.browse.page != Page::Search
            || (!self.browse.submitted_query.is_empty() && self.browse.submitted_query != query)
        {
            self.remember(cx);
        }
        self.browse.page = Page::Search;
        self.browse.submitted_query.clone_from(&query);
        let title = format!("Results for ‘{query}’");
        if self.browse.search_tab == SearchTab::Tracks {
            self.load_tracks(
                title,
                move |client, token| async move { client.search(&token, &query).await },
                cx,
            );
            return;
        }
        if self.auth.token.is_none() {
            let _ = self.require_token(cx);
            return;
        }
        self.browse.search_users = Arc::from([]);
        self.browse.search_playlists = Arc::from([]);
        self.browse.title = title;
        match self.browse.search_tab {
            SearchTab::Artists => self.run_request(
                move |client, token| async move { client.search_users(&token, &query).await },
                |this, mut users, _| {
                    dedup_by_key(&mut users, |u| u.id.clone());
                    this.browse.search_users = Arc::from(users);
                },
                cx,
            ),
            SearchTab::Playlists => self.run_request(
                move |client, token| async move { client.search_playlists(&token, &query).await },
                |this, mut playlists, _| {
                    dedup_by_key(&mut playlists, |p| p.id.clone());
                    this.browse.search_playlists = Arc::from(playlists);
                },
                cx,
            ),
            SearchTab::Tracks => {}
        }
    }

    pub(super) fn load_following(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.auth.user.as_ref().map(|u| u.id.clone()) else {
            let _ = self.require_token(cx);
            return;
        };
        self.run_request(
            move |client, token| async move { client.following(&token, &id).await },
            |this, mut users, _| {
                dedup_by_key(&mut users, |u| u.id.clone());
                this.browse.following = Arc::from(users);
            },
            cx,
        );
    }

    pub(super) fn select_artist_tab(&mut self, tab: ArtistTab, cx: &mut Context<Self>) {
        let Page::Artist(user) = self.browse.page.clone() else {
            return;
        };
        self.browse.artist_tab = tab;
        let id = user.id;
        match tab {
            ArtistTab::Albums | ArtistTab::Playlists => {
                self.browse.artist_playlists = Arc::from([]);
                self.run_request(
                    move |client, token| async move { client.artist_playlists(&token, &id).await },
                    |this, mut items, _| {
                        dedup_by_key(&mut items, |p| p.id.clone());
                        this.browse.artist_playlists = Arc::from(items);
                    },
                    cx,
                );
            }
            ArtistTab::Reposts | ArtistTab::All => {
                self.browse.artist_playlists = Arc::from([]);
                self.browse.tracks = Arc::from([]);
                let reposts_only = tab == ArtistTab::Reposts;
                self.run_request(
                    move |client, token| async move {
                        client.artist_stream(&token, &id, reposts_only).await
                    },
                    |this, (mut tracks, mut playlists), _| {
                        dedup_by_key(&mut tracks, |t| t.id.clone());
                        dedup_by_key(&mut playlists, |p| p.id.clone());
                        this.browse.tracks = Arc::from(tracks);
                        this.browse.artist_playlists = Arc::from(playlists);
                    },
                    cx,
                );
            }
            ArtistTab::PopularTracks | ArtistTab::Tracks => {
                let popular = tab == ArtistTab::PopularTracks;
                self.load_tracks(
                    user.username,
                    move |client, token| async move {
                        let mut tracks = client.artist_tracks(&token, &id).await?;
                        if popular {
                            tracks.sort_by_key(|track| {
                                std::cmp::Reverse(track.playback_count.unwrap_or(0))
                            });
                        }
                        Ok(tracks)
                    },
                    cx,
                );
            }
        }
    }

    pub(super) fn set_viewed_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.browse.page = Page::Track(Box::new(track.clone()));
        self.browse.viewed_comments = Arc::from([]);
        let generation = self.browse.view_generation.bump();
        self.browse.view_loading = true;
        self.detail_waveform
            .update(cx, |detail, cx| detail.set_track(Some(track.clone()), cx));
        let Some(token) = self.auth.token.clone() else {
            self.browse.details_task = None;
            self.browse.view_loading = false;
            cx.notify();
            return;
        };
        let client = self.client.clone();
        self.browse.details_task = Some(cx.spawn(async move |this, cx| {
            let (waveform, comments) = fetch_track_details(client, token, track).await;
            let _ = this.update(cx, |this, cx| {
                if this.browse.view_generation == generation {
                    this.detail_waveform.update(cx, |detail, cx| {
                        detail.set_details(&waveform, &comments, cx);
                    });
                    this.browse.viewed_comments = Arc::from(comments);
                    this.browse.view_loading = false;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::*;

    fn base_inputs(page: &Page) -> ProjectionInputs<'_> {
        ProjectionInputs {
            page,
            library_tab: LibraryTab::Favorites,
            search_tab: SearchTab::Tracks,
            artist_tab: ArtistTab::All,
            request_generation: Generation(1),
            view_generation: Generation(0),
            view_loading: false,
            loading: true,
            signed_in: true,
            status: None,
            tracks_len: 2,
            library_playlists: &[],
            artist_playlists: &[],
            following_len: 0,
            search_users_len: 0,
            search_playlists_len: 0,
            viewed_comments_len: 0,
        }
    }

    #[test]
    fn projection_splices_on_favorites_append_and_resets_on_rem_or_view_change() {
        let mut projection = CatalogProjection::default();
        let page = Page::Library;
        let mut inputs = base_inputs(&page);

        let (view_changed, first) = projection.sync(&inputs, px(16.));
        assert!(!view_changed);
        assert_eq!(
            first,
            ListUpdate::Reset {
                total_items: 3,
                row_height: px(80.)
            }
        );

        // Unchanged revision -> no-op
        assert_eq!(
            projection.sync(&inputs, px(16.)),
            (false, ListUpdate::Unchanged)
        );

        // Appending favorites -> Splice preserving scroll!
        inputs.tracks_len = 5;
        assert_eq!(
            projection.sync(&inputs, px(16.)),
            (
                false,
                ListUpdate::Splice {
                    header_changed: false,
                    old_count: 2,
                    added: 3
                }
            )
        );

        // Zoom / rem_size change -> Reset with updated row_height
        let (view_changed, zoom_update) = projection.sync(&inputs, px(20.));
        assert!(view_changed);
        assert_eq!(
            zoom_update,
            ListUpdate::Reset {
                total_items: 6,
                row_height: px(100.)
            }
        );
    }
}
