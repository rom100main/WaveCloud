use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt as _;
use futures::executor::block_on;
use soundcumulus::soundcloud::{
    ApiError, FakeTransport, HttpResponse, OAuthToken, PageLimit, PlaylistId, RetryPolicy,
    SoundCloudClient, StreamProtocol, StreamQuality, Track, TrackId, Transcoding, User, UserId,
    is_safe_https_domain_url,
};
use url::Url;

fn client_with(transport: Arc<FakeTransport>) -> SoundCloudClient {
    SoundCloudClient::new(transport).with_retry_policy(RetryPolicy::immediate(2))
}

fn sample_user() -> User {
    User {
        id: UserId::from("1"),
        username: "artist".into(),
        avatar_url: None,
        followers_count: None,
        followings_count: None,
        track_count: None,
    }
}

fn sample_token() -> OAuthToken {
    OAuthToken::from("secret-oauth-token")
}

#[test]
fn authorization_uses_header_never_query_string() {
    let transport = Arc::new(FakeTransport::new());
    transport.push_json(
        "https://api-v2.soundcloud.com/me",
        200,
        r#"{"id":7,"urn":"soundcloud:users:7","username":"alice"}"#,
    );
    let client = client_with(Arc::clone(&transport));

    let user = block_on(client.current_user(&sample_token()));
    assert!(user.is_ok());
    let recorded = transport.recorded_requests();
    assert_eq!(recorded.len(), 1);
    let first = recorded.first();
    assert_eq!(
        first.and_then(|req| req.header("authorization")),
        Some("OAuth secret-oauth-token")
    );
    assert!(first.is_some_and(|req| !req.url.as_str().contains("oauth_token")));
}

#[test]
fn maps_status_codes_and_retries_429_and_503_on_get_only() {
    let transport = Arc::new(FakeTransport::new());
    let url = Url::parse("https://api-v2.soundcloud.com/me");
    assert!(url.is_ok());
    let Ok(me_url) = url else {
        return;
    };

    // 401 never retries
    transport.push(Ok(HttpResponse::buffered(
        401,
        me_url.clone(),
        Bytes::new(),
    )));
    let client = client_with(Arc::clone(&transport));
    assert_eq!(
        block_on(client.current_user(&sample_token())),
        Err(ApiError::Unauthorized)
    );
    assert_eq!(transport.request_count(), 1);

    // 404 never retries
    transport.push(Ok(HttpResponse::buffered(
        404,
        me_url.clone(),
        Bytes::new(),
    )));
    assert_eq!(
        block_on(client.current_user(&sample_token())),
        Err(ApiError::NotFound)
    );
    assert_eq!(transport.request_count(), 2);

    // 429 retries then succeeds
    transport.push(Ok(HttpResponse::buffered(
        429,
        me_url.clone(),
        Bytes::new(),
    )
    .with_retry_after(Duration::from_secs(1))));
    transport.push(Ok(HttpResponse::buffered(
        503,
        me_url.clone(),
        Bytes::new(),
    )));
    transport.push_json(
        "https://api-v2.soundcloud.com/me",
        200,
        r#"{"id":7,"username":"alice"}"#,
    );
    let ok = block_on(client.current_user(&sample_token()));
    assert!(ok.is_ok());
    assert_eq!(transport.request_count(), 5);

    // Exhausted 429 returns RateLimited with retry_after
    for _ in 0..3 {
        transport.push(Ok(HttpResponse::buffered(
            429,
            me_url.clone(),
            Bytes::new(),
        )
        .with_retry_after(Duration::from_secs(4))));
    }
    assert_eq!(
        block_on(client.current_user(&sample_token())),
        Err(ApiError::RateLimited {
            retry_after: Some(Duration::from_secs(4))
        })
    );

    // POST /me/play-history must never retry 503
    let history_url = Url::parse("https://api-v2.soundcloud.com/me/play-history");
    assert!(history_url.is_ok());
    let Ok(history_url) = history_url else {
        return;
    };
    transport.push(Ok(HttpResponse::buffered(503, history_url, Bytes::new())));
    let before = transport.request_count();
    let track = Track {
        id: TrackId::from("soundcloud:tracks:99"),
        numeric_id: Some(99),
        urn: "soundcloud:tracks:99".into(),
        title: "Track".into(),
        user: sample_user(),
        duration: None,
        artwork_url: None,
        description: None,
        genre: None,
        playback_count: None,
        likes_count: None,
        reposts_count: None,
        comment_count: None,
        waveform_url: None,
        authorization: None,
        transcodings: Vec::new(),
    };
    assert_eq!(
        block_on(client.record_play(&sample_token(), &track)),
        Err(ApiError::HttpStatus(503))
    );
    assert_eq!(transport.request_count(), before.saturating_add(1));
}

#[test]
fn pagination_detects_loops_enforces_limits_and_stops_on_stream_drop() {
    // 1. Loop detection
    let transport = Arc::new(FakeTransport::new());
    let page1_url =
        "https://api-v2.soundcloud.com/users/42/track_likes?limit=200&linked_partitioning=1";
    transport.push_json(
        page1_url,
        200,
        &format!(
            r#"{{"collection":[{{"track":{{"id":1,"title":"A","user":{{"username":"u"}}}}}}],"next_href":"{page1_url}"}}"#
        ),
    );
    let client = client_with(Arc::clone(&transport));
    let loop_res = block_on(client.favorites_pages(
        &sample_token(),
        &UserId::from("42"),
        PageLimit::default(),
        |_| true,
    ));
    assert_eq!(
        loop_res,
        Err(ApiError::ProtocolViolation("pagination loop detected"))
    );

    // 2. PageLimit enforcement & dropping stream stops fetching
    let transport2 = Arc::new(FakeTransport::new());
    transport2.push_json(
        page1_url,
        200,
        r#"{"collection":[{"track":{"id":1,"title":"A","user":{"username":"u"}}},{"track":{"id":2,"title":"B","user":{"username":"u"}}}],"next_href":"https://api-v2.soundcloud.com/users/42/track_likes?cursor=2"}"#,
    );
    transport2.push_json(
        "https://api-v2.soundcloud.com/users/42/track_likes?cursor=2",
        200,
        r#"{"collection":[{"track":{"id":3,"title":"C","user":{"username":"u"}}}],"next_href":"https://api-v2.soundcloud.com/users/42/track_likes?cursor=3"}"#,
    );
    let client2 = client_with(Arc::clone(&transport2));
    {
        let mut stream = client2.favorites_stream(
            sample_token(),
            &UserId::from("42"),
            PageLimit {
                max_pages: 10,
                max_items: 10,
            },
        );
        let first_page = block_on(stream.next());
        assert!(matches!(first_page, Some(Ok(ref tracks)) if tracks.len() == 2));
        // Drop stream before page 2 is pulled.
    }
    assert_eq!(transport2.request_count(), 1);

    // 3. max_items cap truncates cleanly
    let transport3 = Arc::new(FakeTransport::new());
    transport3.push_json(
        page1_url,
        200,
        r#"{"collection":[{"track":{"id":1,"title":"A","user":{"username":"u"}}},{"track":{"id":2,"title":"B","user":{"username":"u"}}}],"next_href":"https://api-v2.soundcloud.com/users/42/track_likes?cursor=2"}"#,
    );
    let client3 = client_with(Arc::clone(&transport3));
    let mut collected = Vec::new();
    let res = block_on(client3.favorites_pages(
        &sample_token(),
        &UserId::from("42"),
        PageLimit {
            max_pages: 5,
            max_items: 1,
        },
        |mut page| {
            collected.append(&mut page);
            true
        },
    ));
    assert!(res.is_ok());
    assert_eq!(collected.len(), 1);
    assert_eq!(transport3.request_count(), 1);
}

#[test]
fn playlist_hydrates_more_than_50_stubs_including_urn_only_tracks_in_order() {
    let transport = Arc::new(FakeTransport::new());
    let mut stub_entries = Vec::new();
    for id in 1_u64..=55 {
        stub_entries.push(format!(r#"{{"id":{id}}}"#));
    }
    let playlist_json = format!(
        r#"{{"id":100,"title":"Big Mix","tracks":[{}]}}"#,
        stub_entries.join(",")
    );
    transport.push_json(
        "https://api-v2.soundcloud.com/playlists/100?representation=full",
        200,
        &playlist_json,
    );

    // Batch 1: 1..=50 (mix numeric and URN-only)
    let mut batch1 = Vec::new();
    for id in 1_u64..=50 {
        if id == 1 {
            batch1.push(
                r#"{"urn":"soundcloud:tracks:1","title":"Track 1","user":{"username":"u"}}"#
                    .to_owned(),
            );
        } else {
            batch1.push(format!(
                r#"{{"id":{id},"title":"Track {id}","user":{{"username":"u"}}}}"#
            ));
        }
    }
    transport.push_json(
        "https://api-v2.soundcloud.com/tracks",
        200,
        &format!("[{}]", batch1.join(",")),
    );

    // Batch 2: 51..=55
    let mut batch2 = Vec::new();
    for id in 51_u64..=55 {
        batch2.push(format!(
            r#"{{"urn":"soundcloud:tracks:{id}","title":"Track {id}","user":{{"username":"u"}}}}"#
        ));
    }
    transport.push_json(
        "https://api-v2.soundcloud.com/tracks",
        200,
        &format!("[{}]", batch2.join(",")),
    );

    let client = client_with(Arc::clone(&transport));
    let playlist = block_on(client.playlist(&sample_token(), &PlaylistId::from("100")));
    assert!(playlist.is_ok());
    let Ok(playlist) = playlist else {
        return;
    };
    assert_eq!(playlist.tracks.len(), 55);
    assert_eq!(
        playlist.tracks.first().map(|t| t.title.as_str()),
        Some("Track 1")
    );
    assert_eq!(
        playlist.tracks.last().map(|t| t.title.as_str()),
        Some("Track 55")
    );
    assert_eq!(transport.request_count(), 3);
}

#[test]
fn resolve_transcoding_appends_auth_once_and_validates_hosts() {
    let transport = Arc::new(FakeTransport::new());
    transport.push_json(
        "https://api-v2.soundcloud.com/media/1/stream/hls",
        200,
        r#"{"url":"https://cf-hls-media.sndcdn.com/playlist.m3u8"}"#,
    );
    let client = client_with(Arc::clone(&transport));
    let track = Track {
        id: TrackId::from("1"),
        numeric_id: Some(1),
        urn: String::new(),
        title: "Test".into(),
        user: sample_user(),
        duration: None,
        artwork_url: None,
        description: None,
        genre: None,
        playback_count: None,
        likes_count: None,
        reposts_count: None,
        comment_count: None,
        waveform_url: None,
        authorization: Some("auth-xyz".into()),
        transcodings: Vec::new(),
    };
    let transcoding = Transcoding {
        url: "https://api-v2.soundcloud.com/media/1/stream/hls".into(),
        protocol: StreamProtocol::Hls,
        mime_type: "audio/mp4".into(),
        quality: StreamQuality::Standard,
    };
    let stream = block_on(client.resolve_transcoding(&sample_token(), &track, &transcoding));
    assert!(stream.is_ok());
    let recorded = transport.recorded_requests();
    assert_eq!(
        recorded.first().map(|req| req.url.as_str()),
        Some("https://api-v2.soundcloud.com/media/1/stream/hls?track_authorization=auth-xyz")
    );

    // Rejects untrusted transcoding API host
    let evil_transcoding = Transcoding {
        url: "https://evil.example/stream/hls".into(),
        protocol: StreamProtocol::Hls,
        mime_type: "audio/mp4".into(),
        quality: StreamQuality::Standard,
    };
    assert_eq!(
        block_on(client.resolve_transcoding(&sample_token(), &track, &evil_transcoding)),
        Err(ApiError::ProtocolViolation("untrusted API host"))
    );

    // Rejects http:// redirect/media target
    transport.push_json(
        "https://api-v2.soundcloud.com/media/1/stream/hls",
        200,
        r#"{"url":"http://cf-hls-media.sndcdn.com/playlist.m3u8"}"#,
    );
    assert_eq!(
        block_on(client.resolve_transcoding(&sample_token(), &track, &transcoding)),
        Err(ApiError::ProtocolViolation("unsafe media URL"))
    );
}

#[test]
fn redirect_url_guard_rejects_downgrades_and_ip_literals() {
    let check = |raw: &str| Url::parse(raw).is_ok_and(|u| is_safe_https_domain_url(&u));
    assert!(check("https://cf-hls-media.sndcdn.com/a.m4s"));
    assert!(!check("http://cf-hls-media.sndcdn.com/a.m4s"));
    assert!(!check("https://127.0.0.1/a.m4s"));
    assert!(!check("https://[::1]/a.m4s"));
    assert!(!check("https://user@cf-hls-media.sndcdn.com/a.m4s"));
    assert!(!check("https://cf-hls-media.sndcdn.com:8443/a.m4s"));
}

#[test]
fn comments_uses_oauth_header_first_and_optional_client_id_fallback() {
    let transport = Arc::new(FakeTransport::new());
    let url = Url::parse("https://api-v2.soundcloud.com/tracks/7/comments");
    assert!(url.is_ok());
    let Ok(url) = url else {
        return;
    };
    transport.push(Ok(HttpResponse::buffered(401, url, Bytes::new())));
    transport.push_json(
        "https://api-v2.soundcloud.com/tracks/7/comments",
        200,
        r#"{"collection":[{"id":1,"body":"Nice","timestamp":1200,"user":{"username":"bob"}}]}"#,
    );
    let client = client_with(Arc::clone(&transport));
    client.set_client_id(Some("session-cid".into()));

    let comments = block_on(client.comments(&sample_token(), &TrackId::from("7")));
    assert!(comments.is_ok());
    let recorded = transport.recorded_requests();
    assert_eq!(recorded.len(), 2);
    assert!(
        recorded
            .first()
            .is_some_and(|req| !req.url.as_str().contains("client_id"))
    );
    assert!(
        recorded
            .get(1)
            .is_some_and(|req| req.url.as_str().contains("client_id=session-cid"))
    );
}
