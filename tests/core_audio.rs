use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures::executor::block_on;
use soundcumulus::audio::{
    FakeAudioOutput, Player, PlayerError, SeekOutcome, StreamConfig,
    prepare_track_stream_with_config,
};
use soundcumulus::soundcloud::{
    ApiError, FakeTransport, HttpResponse, OAuthToken, RetryPolicy, SoundCloudClient,
    StreamProtocol, StreamQuality, Track, TrackId, Transcoding, User, UserId,
};
use url::Url;

/// Builds `frames` valid silent MPEG-1 Layer III frames (128 kbps, 44.1 kHz,
/// 417 bytes/frame) so `rodio::Decoder` probes and decodes real audio cleanly.
fn silent_mp3(frames: usize) -> Bytes {
    const FRAME_LEN: usize = 417;
    let mut out = vec![0_u8; frames.saturating_mul(FRAME_LEN)];
    for frame in 0..frames {
        let offset = frame.saturating_mul(FRAME_LEN);
        if let Some(header) = out.get_mut(offset..offset.saturating_add(4)) {
            header.copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        }
    }
    Bytes::from(out)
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

fn sample_track(transcodings: Vec<Transcoding>) -> Track {
    Track {
        id: TrackId::from("10"),
        numeric_id: Some(10),
        urn: "soundcloud:tracks:10".into(),
        title: "Synth".into(),
        user: sample_user(),
        duration: Some(16_000),
        artwork_url: None,
        description: None,
        genre: None,
        playback_count: None,
        likes_count: None,
        reposts_count: None,
        comment_count: None,
        waveform_url: None,
        authorization: None,
        transcodings,
    }
}

fn client_for(transport: &Arc<FakeTransport>) -> SoundCloudClient {
    let cloned: Arc<FakeTransport> = Arc::clone(transport);
    SoundCloudClient::new(cloned).with_retry_policy(RetryPolicy::immediate(0))
}

fn sample_token() -> OAuthToken {
    OAuthToken::from("audio-token")
}

#[test]
fn candidate_fallback_on_404_and_fast_fail_on_401() {
    let mp3 = silent_mp3(12);
    let track = sample_track(vec![
        Transcoding {
            url: "https://api-v2.soundcloud.com/media/10/prog".into(),
            protocol: StreamProtocol::Progressive,
            mime_type: "audio/mpeg".into(),
            quality: StreamQuality::Standard,
        },
        Transcoding {
            url: "https://api-v2.soundcloud.com/media/10/hls".into(),
            protocol: StreamProtocol::Hls,
            mime_type: "audio/mpeg".into(),
            quality: StreamQuality::Standard,
        },
    ]);

    // 1. 404 on progressive falls back to HLS and succeeds
    let transport = Arc::new(FakeTransport::new());
    let prog_api = Url::parse("https://api-v2.soundcloud.com/media/10/prog")
        .unwrap_or_else(|_| std::process::abort());
    let m3u8_url = Url::parse("https://cf-hls-media.sndcdn.com/hls/track.m3u8")
        .unwrap_or_else(|_| std::process::abort());
    let seg_url = Url::parse("https://cf-hls-media.sndcdn.com/hls/seg0.mp3")
        .unwrap_or_else(|_| std::process::abort());

    transport.push(Ok(HttpResponse::buffered(404, prog_api, Bytes::new())));
    transport.push_json(
        "https://api-v2.soundcloud.com/media/10/hls",
        200,
        r#"{"url":"https://cf-hls-media.sndcdn.com/hls/track.m3u8"}"#,
    );
    transport.push(Ok(HttpResponse::buffered(
        200,
        m3u8_url,
        Bytes::from_static(b"#EXTM3U\n#EXTINF:4.0,\nseg0.mp3\n"),
    )));
    transport.push(Ok(HttpResponse::buffered(200, seg_url, mp3)));

    let client = client_for(&transport);
    let prepared = block_on(prepare_track_stream_with_config(
        &client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(prepared.is_ok());

    // 2. 401 short-circuits immediately without trying HLS
    let auth_transport = Arc::new(FakeTransport::new());
    let prog_api2 = Url::parse("https://api-v2.soundcloud.com/media/10/prog")
        .unwrap_or_else(|_| std::process::abort());
    auth_transport.push(Ok(HttpResponse::buffered(401, prog_api2, Bytes::new())));
    let auth_client = client_for(&auth_transport);
    let res = block_on(prepare_track_stream_with_config(
        &auth_client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(matches!(res, Err(PlayerError::Api(ApiError::Unauthorized))));
    assert_eq!(auth_transport.request_count(), 1);
}

#[test]
fn transient_hls_segment_503_retries_then_succeeds_and_exhaustion_reports_error() {
    let mp3 = silent_mp3(8);
    let track = sample_track(vec![Transcoding {
        url: "https://api-v2.soundcloud.com/media/10/hls".into(),
        protocol: StreamProtocol::Hls,
        mime_type: "audio/mpeg".into(),
        quality: StreamQuality::Standard,
    }]);

    // Case A: segment 0 returns 503 once, then 200 -> succeeds cleanly
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let transport = Arc::new(FakeTransport::with_handler(move |req| {
        if req.url.as_str().contains("api-v2.soundcloud.com") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(br#"{"url":"https://cf-hls-media.sndcdn.com/hls/index.m3u8"}"#),
            ));
        }
        if req.url.as_str().ends_with("index.m3u8") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(b"#EXTM3U\n#EXTINF:4.0,\nseg0.mp3\n"),
            ));
        }
        let n = attempts_clone.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            Ok(HttpResponse::buffered(503, req.url.clone(), Bytes::new()))
        } else {
            Ok(HttpResponse::buffered(200, req.url.clone(), mp3.clone()))
        }
    }));
    let client = client_for(&transport);
    let prepared = block_on(prepare_track_stream_with_config(
        &client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(prepared.is_ok());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);

    // Case B: segment 1 fails 4 consecutive times in background worker -> Player::take_error()
    let seg1_attempts = Arc::new(AtomicUsize::new(0));
    let seg1_clone = Arc::clone(&seg1_attempts);
    let big_mp3 = silent_mp3(180); // > 64KB prebuffer so seg0 finishes prebuffer and worker fetches seg1
    let transport_fail = Arc::new(FakeTransport::with_handler(move |req| {
        if req.url.as_str().contains("api-v2.soundcloud.com") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(br#"{"url":"https://cf-hls-media.sndcdn.com/hls/index.m3u8"}"#),
            ));
        }
        if req.url.as_str().ends_with("index.m3u8") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(b"#EXTM3U\n#EXTINF:4.0,\nseg0.mp3\n#EXTINF:4.0,\nseg1.mp3\n"),
            ));
        }
        if req.url.as_str().ends_with("seg0.mp3") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                big_mp3.clone(),
            ));
        }
        seg1_clone.fetch_add(1, Ordering::SeqCst);
        Ok(HttpResponse::buffered(503, req.url.clone(), Bytes::new()))
    }));
    let fail_client = client_for(&transport_fail);
    let prepared = block_on(prepare_track_stream_with_config(
        &fail_client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(prepared.is_ok());
    let Ok(prepared) = prepared else {
        return;
    };

    let (output, state) = FakeAudioOutput::new();
    let mut player = Player::with_output(Box::new(output));
    assert!(player.play_prepared(prepared).is_ok());

    // Wait briefly for the background worker to exhaust all 4 attempts on seg1.
    for _ in 0..50 {
        if seg1_attempts.load(Ordering::SeqCst) >= 4 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seg1_attempts.load(Ordering::SeqCst), 4);

    if let Ok(mut guard) = state.lock() {
        guard.empty = true;
    }
    assert!(!player.finished());
    assert_eq!(player.take_error(), Some(PlayerError::StreamInterrupted));
}

#[test]
fn hls_seek_repositions_by_extinf_updates_position_base_and_preserves_paused_state() {
    let seg_audio = silent_mp3(180); // > 64KB
    let track = sample_track(vec![Transcoding {
        url: "https://api-v2.soundcloud.com/media/10/hls".into(),
        protocol: StreamProtocol::Hls,
        mime_type: "audio/mpeg".into(),
        quality: StreamQuality::Standard,
    }]);

    let playlist_body = b"\
#EXTM3U
#EXTINF:4.0,
seg0.mp3
#EXTINF:4.0,
seg1.mp3
#EXTINF:4.0,
seg2.mp3
";
    let transport = Arc::new(FakeTransport::with_handler(move |req| {
        if req.url.as_str().contains("api-v2.soundcloud.com") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(br#"{"url":"https://cf-hls-media.sndcdn.com/hls/index.m3u8"}"#),
            ));
        }
        if req.url.as_str().ends_with("index.m3u8") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(playlist_body),
            ));
        }
        Ok(HttpResponse::buffered(
            200,
            req.url.clone(),
            seg_audio.clone(),
        ))
    }));

    let client = client_for(&transport);
    let prepared = block_on(prepare_track_stream_with_config(
        &client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(prepared.is_ok());
    let Ok(prepared) = prepared else {
        return;
    };

    let (output, state) = FakeAudioOutput::new();
    if let Ok(mut guard) = state.lock() {
        // Simulate non-seekable decoder inside a single HLS segment.
        guard.behavior.seek_succeeds = false;
    }
    let mut player = Player::with_output(Box::new(output));
    assert!(player.play_prepared(prepared).is_ok());
    player.pause();
    assert!(state.lock().is_ok_and(|s| s.paused));

    // Seek to 9.5s -> should jump to seg2 (starts at 8.0s) and stay paused!
    let outcome = player.seek(Duration::from_millis(9_500));
    assert_eq!(
        outcome,
        Ok(SeekOutcome::Repositioned(Duration::from_secs(8)))
    );
    assert!(state.lock().is_ok_and(|s| s.paused));
    assert!((player.position() - 8.0).abs() < 0.01);

    // Advance simulated output playback by 1.2s -> total position should be 9.2s.
    if let Ok(mut guard) = state.lock() {
        guard.position = Duration::from_millis(1_200);
    }
    assert!((player.position() - 9.2).abs() < 0.01);
}

#[test]
fn rejects_nested_master_playlist() {
    let track = sample_track(vec![Transcoding {
        url: "https://api-v2.soundcloud.com/media/10/hls".into(),
        protocol: StreamProtocol::Hls,
        mime_type: "audio/mpeg".into(),
        quality: StreamQuality::Standard,
    }]);

    let transport = Arc::new(FakeTransport::with_handler(move |req| {
        if req.url.as_str().contains("api-v2.soundcloud.com") {
            return Ok(HttpResponse::buffered(
                200,
                req.url.clone(),
                Bytes::from_static(br#"{"url":"https://cf-hls-media.sndcdn.com/hls/master.m3u8"}"#),
            ));
        }
        Ok(HttpResponse::buffered(
            200,
            req.url.clone(),
            Bytes::from_static(b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\nnested.m3u8\n"),
        ))
    }));
    let client = client_for(&transport);
    let res = block_on(prepare_track_stream_with_config(
        &client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(matches!(
        res,
        Err(PlayerError::PlaylistParse("nested master playlist"))
    ));
}

#[test]
fn finished_is_false_while_active_and_true_only_after_eof() {
    let mp3 = silent_mp3(12);
    let track = sample_track(vec![Transcoding {
        url: "https://api-v2.soundcloud.com/media/10/prog".into(),
        protocol: StreamProtocol::Progressive,
        mime_type: "audio/mpeg".into(),
        quality: StreamQuality::Standard,
    }]);

    let transport = Arc::new(FakeTransport::new());
    transport.push_json(
        "https://api-v2.soundcloud.com/media/10/prog",
        200,
        r#"{"url":"https://cf-media.sndcdn.com/track.mp3"}"#,
    );
    let media_url = Url::parse("https://cf-media.sndcdn.com/track.mp3")
        .unwrap_or_else(|_| std::process::abort());
    transport.push(Ok(HttpResponse::buffered(200, media_url, mp3)));

    let client = client_for(&transport);
    let prepared = block_on(prepare_track_stream_with_config(
        &client,
        &sample_token(),
        &track,
        StreamConfig::fast_for_tests(),
    ));
    assert!(prepared.is_ok());
    let Ok(prepared) = prepared else {
        return;
    };

    let (output, state) = FakeAudioOutput::new();
    let mut player = Player::with_output(Box::new(output));
    assert!(player.play_prepared(prepared).is_ok());

    // Stream reached EOF during prebuffer (small file), output not yet empty -> not finished.
    assert!(!player.finished());

    // Once output drains -> finished == true and no error.
    if let Ok(mut guard) = state.lock() {
        guard.empty = true;
    }
    assert!(player.finished());
    assert_eq!(player.take_error(), None);
}
