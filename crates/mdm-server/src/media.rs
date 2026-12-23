//! What is behind a URL: formats of a video, entries of a playlist.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use mdm_engine_ytdlp::probe;

use crate::{AppState, err_reply};

const PROBE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(serde::Deserialize)]
pub(crate) struct MediaInfoReq {
    url: String,
}

#[derive(serde::Serialize)]
pub(crate) struct MediaFormat {
    format_id: String,
    ext: String,
    resolution: String,
    filesize_approx: Option<u64>,
    note: String,
    height: Option<i64>,
    vcodec: String,
    acodec: String,
    abr: Option<f64>,
    tbr: Option<f64>,
    fps: Option<f64>,
}

#[derive(serde::Serialize)]
pub(crate) struct MediaInfoResp {
    title: String,
    thumbnail: Option<String>,
    duration: Option<f64>,
    uploader: Option<String>,
    extractor: Option<String>,
    formats: Vec<MediaFormat>,
}

pub(crate) async fn media_info(
    State(st): State<AppState>,
    Json(req): Json<MediaInfoReq>,
) -> Result<Json<MediaInfoResp>, (StatusCode, String)> {
    let url = mdm_core::normalize_url(&req.url).map_err(err_reply)?;
    let cfg = st.queue.config();
    let val = match probe(&url, &cfg, &["--no-playlist", "--flat-playlist"], PROBE_TIMEOUT).await {
        Ok(val) => val,
        // Not a media page (or yt-dlp missing): offer the plain file.
        Err(e) => {
            tracing::debug!("media-info: {e}");
            let name = url.split(['?', '#']).next().unwrap_or(&url).trim_end_matches('/');
            return Ok(Json(MediaInfoResp {
                title: name.rsplit('/').next().unwrap_or(name).to_string(),
                thumbnail: None,
                duration: None,
                uploader: None,
                extractor: None,
                formats: vec![],
            }));
        }
    };

    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or(&url).to_string();
    let thumbnail = val.get("thumbnail").and_then(|v| v.as_str()).map(|s| s.to_string());
    let duration = val.get("duration").and_then(|v| v.as_f64());
    let uploader = val.get("uploader").and_then(|v| v.as_str()).map(|s| s.to_string());
    let extractor = val.get("extractor").and_then(|v| v.as_str()).map(|s| s.to_string());

    let mut formats = Vec::new();
    if let Some(fmts) = val.get("formats").and_then(|v| v.as_array()) {
        for f in fmts {
            let fid = f.get("format_id").and_then(|v| v.as_str()).unwrap_or("");
            if fid.is_empty() { continue; }
            let ext = f.get("ext").and_then(|v| v.as_str()).unwrap_or("mp4").to_string();
            let height = f.get("height").and_then(|v| v.as_i64());
            let vcodec = f.get("vcodec").and_then(|v| v.as_str()).unwrap_or("");
            let acodec = f.get("acodec").and_then(|v| v.as_str()).unwrap_or("");
            let abr = f.get("abr").and_then(|v| v.as_f64());
            let tbr = f.get("tbr").and_then(|v| v.as_f64());
            let fps = f.get("fps").and_then(|v| v.as_f64());

            let resolution = if let Some(h) = height {
                format!("{h}p")
            } else if vcodec == "none" || (vcodec.is_empty() && acodec != "none") {
                "Audio only".to_string()
            } else {
                f.get("resolution").and_then(|v| v.as_str()).unwrap_or("unknown").to_string()
            };

            let note = f.get("format_note").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let size = f.get("filesize").and_then(|v| v.as_u64())
                .or_else(|| f.get("filesize_approx").and_then(|v| v.as_u64()));

            formats.push(MediaFormat {
                format_id: fid.to_string(),
                ext,
                resolution,
                filesize_approx: size,
                note,
                height,
                vcodec: vcodec.to_string(),
                acodec: acodec.to_string(),
                abr,
                tbr,
                fps,
            });
        }
    }

    Ok(Json(MediaInfoResp {
        title,
        thumbnail,
        duration,
        uploader,
        extractor,
        formats,
    }))
}

// --- playlist info & batch download -----------------------------------------

#[derive(serde::Deserialize)]
pub(crate) struct PlaylistInfoReq {
    url: String,
}

#[derive(serde::Serialize)]
pub(crate) struct PlaylistItem {
    index: usize,
    id: String,
    title: String,
    url: String,
    duration: Option<f64>,
    duration_string: Option<String>,
    uploader: Option<String>,
    thumbnail: Option<String>,
}

#[derive(serde::Serialize)]
pub(crate) struct PlaylistInfoResp {
    is_playlist: bool,
    title: String,
    uploader: Option<String>,
    count: usize,
    single_video_url: Option<String>,
    single_video_title: Option<String>,
    entries: Vec<PlaylistItem>,
}

fn fmt_sec_to_time(sec: f64) -> String {
    let total = sec.round() as u64;
    let s = total % 60;
    let m = (total / 60) % 60;
    let h = total / 3600;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub(crate) async fn playlist_info(
    State(st): State<AppState>,
    Json(req): Json<PlaylistInfoReq>,
) -> Result<Json<PlaylistInfoResp>, (StatusCode, String)> {
    let url = mdm_core::normalize_url(&req.url).map_err(err_reply)?;
    let cfg = st.queue.config();
    let val = probe(&url, &cfg, &["--flat-playlist"], PROBE_TIMEOUT).await.map_err(err_reply)?;

    let is_pl = val.get("_type").and_then(|v| v.as_str()) == Some("playlist")
        || val.get("entries").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty());

    if !is_pl {
        return Ok(Json(PlaylistInfoResp {
            is_playlist: false,
            title: val.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            uploader: val.get("uploader").and_then(|v| v.as_str()).map(|s| s.to_string()),
            count: 0,
            single_video_url: None,
            single_video_title: None,
            entries: vec![],
        }));
    }

    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("Playlist").to_string();
    let uploader = val.get("uploader")
        .or_else(|| val.get("channel"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // Check if the original URL had a specific video ID (e.g. watch?v=XYZ)
    let single_video_id = if let Some(q) = url.split('?').nth(1) {
        q.split('&')
            .find(|pair| pair.starts_with("v="))
            .map(|pair| pair[2..].to_string())
    } else {
        None
    };

    let mut single_video_url = None;
    let mut single_video_title = None;
    let mut entries = Vec::new();

    if let Some(arr) = val.get("entries").and_then(|v| v.as_array()) {
        for (i, item) in arr.iter().enumerate() {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let item_title = item.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled").to_string();
            let mut item_url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !item_url.starts_with("http") && !id.is_empty() {
                item_url = format!("https://www.youtube.com/watch?v={id}");
            }

            if let Some(ref target_id) = single_video_id
                && target_id == &id {
                    single_video_url = Some(item_url.clone());
                    single_video_title = Some(item_title.clone());
                }

            let dur = item.get("duration").and_then(|v| v.as_f64());
            let dur_str = dur.map(fmt_sec_to_time);
            let item_uploader = item.get("uploader")
                .or_else(|| item.get("channel"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let thumb = item.get("thumbnails").and_then(|v| v.as_array()).and_then(|thumbs| {
                thumbs.last().and_then(|t| t.get("url")).and_then(|u| u.as_str())
            }).or_else(|| item.get("thumbnail").and_then(|v| v.as_str()))
            .map(|s| s.to_string())
            .or_else(|| {
                if !id.is_empty() {
                    Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))
                } else {
                    None
                }
            });

            entries.push(PlaylistItem {
                index: i + 1,
                id,
                title: item_title,
                url: item_url,
                duration: dur,
                duration_string: dur_str,
                uploader: item_uploader,
                thumbnail: thumb,
            });
        }
    }

    let count = entries.len();
    Ok(Json(PlaylistInfoResp {
        is_playlist: true,
        title,
        uploader,
        count,
        single_video_url,
        single_video_title,
        entries,
    }))
}
