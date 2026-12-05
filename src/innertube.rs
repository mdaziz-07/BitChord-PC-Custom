//! Direct InnerTube `/player` call using the visionOS client.
//!
//! As of Oct 2026 this client returns plain (unciphered) stream URLs that need neither
//! signature deobfuscation nor a PO token, and googlevideo serves every byte range for
//! them; the web clients' streams need a PO token or get cut off after 1 MiB, so this
//! is the path for everyone except signed-in Premium accounts (see `webmusic.rs`).
//! Mirrors yt-dlp's `visionos` client definition; update together if YouTube changes it.

use serde_json::{Value, json};

pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

pub struct Stream {
    pub url: String,
    pub size: u64,
    pub duration_ms: u64,
    /// dB above YouTube's -14 LUFS loudness target (positive = louder).
    pub loudness_db: Option<f32>,
    /// Opus in WebM; otherwise AAC in MP4.
    pub opus: bool,
}

/// A format's loudness relative to YouTube's target, falling back to the track-level
/// figure in `playerConfig.audioConfig`.
pub fn loudness(resp: &Value, format: &Value) -> Option<f32> {
    format["loudnessDb"].as_f64().map(|v| v as f32).or_else(|| {
        let a = &resp["playerConfig"]["audioConfig"];
        let track = a["trackAbsoluteLoudnessLkfs"].as_f64().or_else(|| a["perceptualLoudnessDb"].as_f64())?;
        Some((track - a["loudnessTargetLkfs"].as_f64().unwrap_or(-14.0)) as f32)
    })
}

/// The Android VR client's queue for an album's playlist (`OLAK5uy_…`). Unlike the web
/// clients, which list a track's music video when it has one, it lists the album's songs.
/// Needs no sign-in or PO token. Mirrors Morphe's "Play albums songs" patch
/// (github.com/MorpheApp/morphe-patches, `PlaylistRequest.java`); update together.
pub async fn album_queue(http: &reqwest::Client, playlist_id: &str) -> anyhow::Result<Value> {
    const VERSION: &str = "1.73.21";
    let body = json!({
        "context": {"client": {
            "clientName": "ANDROID_VR",
            "clientVersion": VERSION,
            "deviceMake": "Pico",
            "deviceModel": "A8110",
            "osName": "Android",
            "osVersion": "10",
            "androidSdkVersion": 29,
            // English, so the playlist's title says "Album - …".
            "hl": "en",
            "gl": "US",
        }},
        "playlistId": playlist_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    Ok(http
        .post("https://youtubei.googleapis.com/youtubei/v1/next?prettyPrint=false")
        .header("User-Agent", format!("com.google.android.apps.youtube.vr.pico/{VERSION} (Linux; U; Android 10; A8110 Build/QKQ1) gzip"))
        .header("X-YouTube-Client-Name", "28")
        .header("X-YouTube-Client-Version", VERSION)
        .timeout(std::time::Duration::from_secs(8))
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// `opus`: Opus (itag 251, about 130-160 kbps) when the song has it, else AAC.
pub async fn audio_stream(http: &reqwest::Client, video_id: &str, visitor_data: &str, opus: bool) -> anyhow::Result<Stream> {
    let body = json!({
        "context": {"client": {
            "clientName": "VISIONOS",
            "clientVersion": "1.02",
            "deviceMake": "Apple",
            "deviceModel": "RealityDevice17,1",
            "userAgent": UA,
            "osName": "visionOS",
            "osVersion": "26.5.23O471",
            "hl": "en",
            "gl": "US",
            "visitorData": visitor_data,
        }},
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    let resp: Value = http
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("User-Agent", UA)
        .header("X-YouTube-Client-Name", "101")
        .header("X-YouTube-Client-Version", "1.02")
        .header("X-Goog-Visitor-Id", visitor_data)
        .header("Origin", "https://www.youtube.com")
        .timeout(std::time::Duration::from_secs(8))
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let status = &resp["playabilityStatus"];
    if status["status"] != "OK" {
        anyhow::bail!(
            "{}: {}",
            status["status"].as_str().unwrap_or("UNPLAYABLE"),
            status["reason"].as_str().unwrap_or("no reason given")
        );
    }
    // Opus in WebM (251) when asked for; AAC-LC in MP4 (140), HE-AAC (139) as fallbacks.
    let formats = resp["streamingData"]["adaptiveFormats"].as_array().map(Vec::as_slice).unwrap_or_default();
    let itags: &[u64] = if opus { &[251, 140, 139] } else { &[140, 139] };
    itags
        .iter()
        .find_map(|itag| {
            let f = formats.iter().find(|f| f["itag"] == *itag)?;
            log::info!("visionOS: {video_id} itag {itag} ({} kbps)", f["averageBitrate"].as_u64().or(f["bitrate"].as_u64()).unwrap_or(0) / 1000);
            Some(Stream {
                url: f["url"].as_str()?.to_owned(),
                size: f["contentLength"].as_str()?.parse().ok()?,
                duration_ms: f["approxDurationMs"].as_str().and_then(|d| d.parse().ok()).unwrap_or(0),
                loudness_db: loudness(&resp, f),
                opus: *itag == 251,
            })
        })
        .ok_or_else(|| anyhow::anyhow!("no audio stream in visionOS player response"))
}

/// The most-replayed ("best part") window of a track from YouTube's heatmap, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct BestPart {
    pub start: f64,
    pub end: f64,
    pub points: Vec<f32>,
}

/// Ask YouTube's WEB `/next` endpoint for the track's Most Replayed heatmap and pick its peak window.
pub async fn best_part(http: &reqwest::Client, video_id: &str) -> anyhow::Result<Option<BestPart>> {
    let body = json!({
        "context": {"client": {
            "clientName": "WEB",
            "clientVersion": "2.20250101.00.00",
            "hl": "en",
            "gl": "US",
        }},
        "videoId": video_id,
    });
    let resp: Value = http
        .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .header("Origin", "https://www.youtube.com")
        .timeout(std::time::Duration::from_secs(6))
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parse_best_part(&resp))
}

fn find_heatmap(v: &Value) -> Option<&[Value]> {
    match v {
        Value::Object(m) => {
            if let Some(ml) = m.get("markersList")
                && ml["markerType"] == "MARKER_TYPE_HEATMAP"
                && let Some(arr) = ml["markers"].as_array()
            {
                return Some(arr.as_slice());
            }
            m.values().find_map(find_heatmap)
        }
        Value::Array(a) => a.iter().find_map(find_heatmap),
        _ => None,
    }
}

fn millis(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn parse_best_part(resp: &Value) -> Option<BestPart> {
    let raw = find_heatmap(resp)?;
    let markers: Vec<(f64, f64, f64)> = raw
        .iter()
        .filter_map(|m| {
            let s = millis(&m["startMillis"])? / 1000.0;
            let d = millis(&m["durationMillis"])? / 1000.0;
            let score = m["intensityScoreNormalized"].as_f64()?;
            Some((s, s + d, score))
        })
        .collect();
    let n = markers.len();
    if n < 6 {
        return None;
    }
    // Opening ~5% of buckets is almost always normalized to 1.0 because every play starts at 0:00.
    let min_idx = (n / 20).max(2);
    let max_idx = n.saturating_sub((n / 30).max(1));
    if min_idx >= max_idx {
        return None;
    }
    let (peak_i, &(_, _, peak_score)) = markers[min_idx..max_idx]
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.2.total_cmp(&b.2))?;
    let peak_i = peak_i + min_idx;
    if peak_score <= 0.15 {
        return None;
    }
    // Expand around the peak while intensity stays >= 90% of the peak, without walking back into the intro.
    let threshold = peak_score * 0.90;
    let mut lo = peak_i;
    while lo > min_idx && markers[lo - 1].2 >= threshold {
        lo -= 1;
    }
    let mut hi = peak_i;
    while hi + 1 < max_idx && markers[hi + 1].2 >= threshold {
        hi += 1;
    }
    let start = markers[lo].0;
    let end = markers[hi].1.min(start + 35.0).max((start + 10.0).min(markers[max_idx - 1].1));
    let points = markers.iter().map(|m| m.2.clamp(0.0, 1.0) as f32).collect();
    (end > start + 1.0).then_some(BestPart { start, end, points })
}

#[cfg(test)]
mod heatmap_tests {
    use super::*;

    #[test]
    fn skips_intro_spike_and_finds_peak_window() {
        let mut markers = Vec::new();
        for i in 0..20 {
            let score = match i {
                0 => 1.0,
                11 => 0.95,
                10..=12 => 0.92,
                _ => 0.4,
            };
            markers.push(json!({
                "startMillis": (i * 5000).to_string(),
                "durationMillis": "5000",
                "intensityScoreNormalized": score,
            }));
        }
        let v = json!({"a": {"markersList": {"markerType": "MARKER_TYPE_HEATMAP", "markers": markers}}});
        let best = parse_best_part(&v).unwrap();
        assert_eq!(best.start, 50.0);
        assert_eq!(best.end, 65.0);
        assert_eq!(best.points.len(), 20);
    }
}
