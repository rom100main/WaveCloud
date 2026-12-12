//! Pure M3U8 master & media playlist parser supporting
//! `#EXTINF`,
//! `#EXT-X-STREAM-INF` (`BANDWIDTH`, `CODECS`),
//! `#EXT-X-MAP`, and
//! `#EXT-X-BYTERANGE`.
use std::time::Duration;

use url::Url;

use super::PlayerError;
use crate::soundcloud::validate_media_url;

/// Variant entry in an HLS master playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MasterVariant {
    pub url: Url,
    pub bandwidth: Option<u64>,
    pub codecs: Option<String>,
}

/// Inclusive byte range for HTTP `Range` requests (`bytes=start-end_inclusive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end_inclusive: u64,
}

impl ByteRange {
    #[must_use]
    pub fn to_range_header(self) -> String {
        format!("bytes={}-{}", self.start, self.end_inclusive)
    }
}

/// Single media segment inside an HLS media playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaSegment {
    pub url: Url,
    pub duration: Duration,
    pub byte_range: Option<ByteRange>,
}

/// Parsed HLS media playlist with precomputed cumulative segment start offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaPlaylist {
    pub init_map: Option<(Url, Option<ByteRange>)>,
    pub segments: Vec<MediaSegment>,
    pub cumulative_starts: Vec<Duration>,
    pub total_duration: Duration,
}

impl MediaPlaylist {
    /// Finds the segment containing `target` via binary search over `#EXTINF`
    /// cumulative timestamps, returning `(segment_index, segment_start_offset)`.
    #[must_use]
    pub fn segment_at(&self, target: Duration) -> Option<(usize, Duration)> {
        if self.segments.is_empty() {
            return None;
        }
        let after = self
            .cumulative_starts
            .partition_point(|&start| start <= target);
        let index = after.saturating_sub(1);
        let start = self
            .cumulative_starts
            .get(index)
            .copied()
            .unwrap_or(Duration::ZERO);
        Some((index, start))
    }
}

/// Parsed HLS document (either master or media playlist).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistDoc {
    Master(Vec<MasterVariant>),
    Media(MediaPlaylist),
}

fn parse_quoted_attribute<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let (_, rest) = attrs.split_once(&needle)?;
    rest.split('"').next()
}

fn parse_unquoted_u64_attribute(attrs: &str, key: &str) -> Option<u64> {
    let needle = format!("{key}=");
    let (_, rest) = attrs.split_once(&needle)?;
    let value = rest.split(',').next()?.trim();
    value.parse::<u64>().ok()
}

fn parse_byte_range(spec: &str, implicit_offset: Option<u64>) -> Result<ByteRange, PlayerError> {
    let spec = spec.trim().trim_matches('"');
    let (len_str, offset_opt) = match spec.split_once('@') {
        Some((len, off)) => (len, Some(off)),
        None => (spec, None),
    };
    let length = len_str
        .trim()
        .parse::<u64>()
        .map_err(|_| PlayerError::PlaylistParse("invalid BYTERANGE length"))?;
    if length == 0 {
        return Err(PlayerError::PlaylistParse("empty BYTERANGE"));
    }
    let start = match offset_opt {
        Some(off) => off
            .trim()
            .parse::<u64>()
            .map_err(|_| PlayerError::PlaylistParse("invalid BYTERANGE offset"))?,
        None => implicit_offset.ok_or(PlayerError::PlaylistParse("missing BYTERANGE offset"))?,
    };
    let end_inclusive = start
        .checked_add(length)
        .and_then(|end| end.checked_sub(1))
        .ok_or(PlayerError::PlaylistParse("BYTERANGE overflow"))?;
    Ok(ByteRange {
        start,
        end_inclusive,
    })
}

fn parse_extinf_duration(rest: &str) -> Duration {
    let raw = rest.split(',').next().map_or("", str::trim);
    raw.parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.)
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or(Duration::ZERO)
}

fn resolve_and_validate_url(base: &Url, target: &str) -> Result<Url, PlayerError> {
    let resolved = base
        .join(target)
        .map_err(|_| PlayerError::PlaylistParse("invalid segment URL"))?;
    validate_media_url(resolved.as_str())
        .map_err(|_| PlayerError::PlaylistParse("untrusted segment URL"))
}

/// Parses an HLS master or media playlist and validates every referenced URL.
///
/// # Errors
/// Returns [`PlayerError::PlaylistParse`] if any URL is malformed or untrusted,
/// or if a byte range specification is invalid.
pub fn parse_m3u8(base_url: &Url, body: &str) -> Result<PlaylistDoc, PlayerError> {
    let mut variants = Vec::new();
    let mut pending_stream_inf: Option<(Option<u64>, Option<String>)> = None;

    let mut init_map: Option<(Url, Option<ByteRange>)> = None;
    let mut segments = Vec::new();
    let mut cumulative_starts = Vec::new();
    let mut total_duration = Duration::ZERO;
    let mut pending_duration = Duration::ZERO;
    let mut pending_range: Option<ByteRange> = None;
    let mut last_segment_end: Option<u64> = None;

    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let bandwidth = parse_unquoted_u64_attribute(rest, "BANDWIDTH");
            let codecs = parse_quoted_attribute(rest, "CODECS").map(ToOwned::to_owned);
            pending_stream_inf = Some((bandwidth, codecs));
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = parse_quoted_attribute(rest, "URI") {
                let url = resolve_and_validate_url(base_url, uri)?;
                let range = match parse_quoted_attribute(rest, "BYTERANGE") {
                    Some(spec) => Some(parse_byte_range(spec, Some(0))?),
                    None => None,
                };
                init_map = Some((url, range));
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            pending_duration = parse_extinf_duration(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            let implicit = last_segment_end.and_then(|end| end.checked_add(1));
            let range = parse_byte_range(rest, implicit)?;
            last_segment_end = Some(range.end_inclusive);
            pending_range = Some(range);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }

        let url = resolve_and_validate_url(base_url, line)?;
        if let Some((bandwidth, codecs)) = pending_stream_inf.take() {
            variants.push(MasterVariant {
                url,
                bandwidth,
                codecs,
            });
        } else {
            cumulative_starts.push(total_duration);
            total_duration = total_duration.saturating_add(pending_duration);
            segments.push(MediaSegment {
                url,
                duration: pending_duration,
                byte_range: pending_range.take(),
            });
            pending_duration = Duration::ZERO;
        }
    }

    if !variants.is_empty() {
        return Ok(PlaylistDoc::Master(variants));
    }
    Ok(PlaylistDoc::Media(MediaPlaylist {
        init_map,
        segments,
        cumulative_starts,
        total_duration,
    }))
}

/// Selects the highest-bandwidth supported variant from a master playlist,
/// skipping unsupported codecs such as Opus.
#[must_use]
pub fn select_best_variant(variants: &[MasterVariant]) -> Option<&MasterVariant> {
    variants
        .iter()
        .filter(|variant| {
            !variant
                .codecs
                .as_deref()
                .is_some_and(|c| c.to_ascii_lowercase().contains("opus"))
        })
        .max_by_key(|variant| {
            let codec_rank = variant.codecs.as_deref().map_or(0_u8, |c| {
                let lower = c.to_ascii_lowercase();
                if lower.contains("mp4a") || lower.contains("aac") {
                    2
                } else {
                    u8::from(lower.contains("mp3") || lower.contains("mpeg"))
                }
            });
            (variant.bandwidth.unwrap_or(0), codec_rank)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_url() -> Url {
        Url::parse("https://cf-hls-media.sndcdn.com/hls/index.m3u8")
            .unwrap_or_else(|_| std::process::abort())
    }

    #[test]
    fn selects_highest_bandwidth_non_opus_master_variant() {
        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.2\"
audio/64.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=256000,CODECS=\"opus\"
audio/256-opus.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\"
audio/160.m3u8
";
        let parsed = parse_m3u8(&base_url(), master);
        assert!(parsed.is_ok());
        let Ok(PlaylistDoc::Master(variants)) = parsed else {
            return;
        };
        let best = select_best_variant(&variants);
        assert_eq!(
            best.map(|v| v.url.as_str()),
            Some("https://cf-hls-media.sndcdn.com/hls/audio/160.m3u8")
        );
    }

    #[test]
    fn parses_extinf_cumulative_starts_init_map_and_byteranges() {
        let media = "\
#EXTM3U
#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"720@0\"
#EXTINF:4.0,
#EXT-X-BYTERANGE:1000@720
media.mp4
#EXTINF:5.5,
#EXT-X-BYTERANGE:2000
media.mp4
#EXTINF:2.5,
seg2.m4s
";
        let parsed = parse_m3u8(&base_url(), media);
        assert!(parsed.is_ok());
        let Ok(PlaylistDoc::Media(playlist)) = parsed else {
            return;
        };
        assert_eq!(
            playlist.init_map,
            Some((
                Url::parse("https://cf-hls-media.sndcdn.com/hls/init.mp4")
                    .unwrap_or_else(|_| std::process::abort()),
                Some(ByteRange {
                    start: 0,
                    end_inclusive: 719
                })
            ))
        );
        assert_eq!(playlist.segments.len(), 3);
        assert_eq!(
            playlist.segments.first().and_then(|s| s.byte_range),
            Some(ByteRange {
                start: 720,
                end_inclusive: 1719
            })
        );
        assert_eq!(
            playlist.segments.get(1).and_then(|s| s.byte_range),
            Some(ByteRange {
                start: 1720,
                end_inclusive: 3719
            })
        );
        assert_eq!(playlist.total_duration, Duration::from_secs(12));
        assert_eq!(
            playlist.segment_at(Duration::from_secs(0)),
            Some((0, Duration::ZERO))
        );
        assert_eq!(
            playlist.segment_at(Duration::from_millis(3999)),
            Some((0, Duration::ZERO))
        );
        assert_eq!(
            playlist.segment_at(Duration::from_secs(4)),
            Some((1, Duration::from_secs(4)))
        );
        assert_eq!(
            playlist.segment_at(Duration::from_secs(10)),
            Some((2, Duration::from_millis(9500)))
        );
    }

    #[test]
    fn rejects_non_https_and_untrusted_segment_hosts() {
        assert!(
            parse_m3u8(
                &base_url(),
                "#EXTM3U\nhttp://cf-hls-media.sndcdn.com/a.m4s\n"
            )
            .is_err()
        );
        assert!(parse_m3u8(&base_url(), "#EXTM3U\nhttps://evil.example/a.m4s\n").is_err());
    }
}
