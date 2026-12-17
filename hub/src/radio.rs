use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use http_range_header::parse_range_header;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::error::{AppError, AppResult};
use crate::models::RadioPlaybackState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioEpisode {
    pub id: String,
    pub filename: String,
    pub title: String,
    pub description: Option<String>,
    pub published_at: Option<String>,
    pub duration_secs: Option<f64>,
    pub size_bytes: u64,
    pub mime_type: String,
    pub chapters: Option<Value>,
    pub has_vtt: bool,
    pub summary: Option<String>,
    pub playback: Option<RadioPlaybackState>,
}

#[derive(Debug, Deserialize)]
struct SidecarMetadata {
    title: Option<String>,
    description: Option<String>,
    published_at: Option<String>,
    duration_secs: Option<f64>,
    chapters: Option<Value>,
    summary: Option<String>,
}

pub fn list_episodes(
    radio_dir: &Path,
    playback_map: &HashMap<String, RadioPlaybackState>,
) -> AppResult<Vec<RadioEpisode>> {
    if !radio_dir.exists() {
        return Ok(Vec::new());
    }
    let canonical_root = radio_dir
        .canonicalize()
        .map_err(|e| AppError::Internal(format!("failed to read radio_dir: {e}")))?;

    let mut episodes = Vec::new();
    let entries = std::fs::read_dir(&canonical_root)
        .map_err(|e| AppError::Internal(format!("failed to scan radio_dir: {e}")))?;

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(&canonical_root) || !canonical.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        let Some(mime_type) = audio_mime_for_path(&canonical) else {
            continue;
        };
        let Some(stem) = canonical.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_safe_episode_id(stem) {
            continue;
        }

        let meta = std::fs::metadata(&canonical)
            .map_err(|e| AppError::Internal(format!("stat episode failed: {e}")))?;
        let sidecar = load_sidecar_metadata(&canonical_root, stem);
        let has_vtt = canonical_root.join(format!("{stem}.vtt")).is_file();

        let published_at = sidecar
            .as_ref()
            .and_then(|s| s.published_at.clone())
            .or_else(|| {
                meta.modified().ok().map(|m| {
                    let dt: chrono::DateTime<chrono::Utc> = m.into();
                    dt.to_rfc3339()
                })
            });

        let title = sidecar
            .as_ref()
            .and_then(|s| s.title.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| stem.replace(['_', '-'], " "));

        episodes.push(RadioEpisode {
            id: stem.to_string(),
            filename: fname.to_string(),
            title,
            description: sidecar.as_ref().and_then(|s| s.description.clone()),
            published_at,
            duration_secs: sidecar.as_ref().and_then(|s| s.duration_secs),
            size_bytes: meta.len(),
            mime_type: mime_type.to_string(),
            chapters: sidecar.as_ref().and_then(|s| s.chapters.clone()),
            has_vtt,
            summary: sidecar.as_ref().and_then(|s| s.summary.clone()),
            playback: playback_map.get(stem).cloned(),
        });
    }

    episodes.sort_by(|a, b| b.published_at.cmp(&a.published_at).then(b.id.cmp(&a.id)));
    Ok(episodes)
}

pub fn resolve_episode_audio_path(
    radio_dir: &Path,
    episode_id: &str,
) -> AppResult<(PathBuf, &'static str)> {
    if !is_safe_episode_id(episode_id) {
        return Err(AppError::BadRequest("invalid episode id".to_string()));
    }
    let canonical_root = radio_dir
        .canonicalize()
        .map_err(|_| AppError::NotFound("radio directory not found".to_string()))?;

    for (ext, mime) in [("mp3", "audio/mpeg"), ("ogg", "audio/ogg")] {
        let candidate = canonical_root.join(format!("{episode_id}.{ext}"));
        if candidate.is_file() {
            let canonical = candidate
                .canonicalize()
                .map_err(|_| AppError::NotFound("episode not found".to_string()))?;
            if !canonical.starts_with(&canonical_root) {
                return Err(AppError::Forbidden(
                    "path escapes radio directory".to_string(),
                ));
            }
            return Ok((canonical, mime));
        }
    }

    Err(AppError::NotFound(format!(
        "episode '{episode_id}' not found"
    )))
}

/// Streams a local file with full RFC 7233 HTTP Range support (`200`, `206`, `416`)
/// without buffering the entire file into memory.
pub async fn stream_file_with_range(
    path: &Path,
    mime_type: &str,
    headers: &HeaderMap,
    inline_filename: Option<&str>,
) -> AppResult<Response> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|_| AppError::NotFound("media file not found".to_string()))?;
    let total_size = meta.len();

    let range_hdr = headers.get(RANGE).and_then(|v| v.to_str().ok());

    if let Some(raw_range) = range_hdr {
        if total_size == 0 {
            return Ok(range_not_satisfiable(0));
        }
        let parsed = match parse_range_header(raw_range) {
            Ok(p) => p,
            Err(_) => return Ok(range_not_satisfiable(total_size)),
        };
        let validated = match parsed.validate(total_size) {
            Ok(mut ranges) if ranges.len() == 1 => ranges.remove(0),
            _ => return Ok(range_not_satisfiable(total_size)),
        };

        let start = *validated.start();
        let end = *validated.end();
        let length = end - start + 1;

        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|e| AppError::Internal(format!("failed to open media file: {e}")))?;
        file.seek(SeekFrom::Start(start))
            .await
            .map_err(|e| AppError::Internal(format!("failed to seek media file: {e}")))?;
        let limited = file.take(length);
        let stream = ReaderStream::new(limited);

        let mut builder = Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(CONTENT_TYPE, mime_type)
            .header(ACCEPT_RANGES, "bytes")
            .header(CONTENT_LENGTH, length.to_string())
            .header(CONTENT_RANGE, format!("bytes {start}-{end}/{total_size}"));
        if let Some(fname) = inline_filename {
            builder = builder.header(
                CONTENT_DISPOSITION,
                format!("inline; filename=\"{}\"", fname.replace('"', "")),
            );
        }
        return builder
            .body(Body::from_stream(stream))
            .map_err(|e| AppError::Internal(format!("failed to build 206 response: {e}")));
    }

    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| AppError::Internal(format!("failed to open media file: {e}")))?;
    let stream = ReaderStream::new(file);

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime_type)
        .header(ACCEPT_RANGES, "bytes")
        .header(CONTENT_LENGTH, total_size.to_string());
    if let Some(fname) = inline_filename {
        builder = builder.header(
            CONTENT_DISPOSITION,
            format!("inline; filename=\"{}\"", fname.replace('"', "")),
        );
    }
    builder
        .body(Body::from_stream(stream))
        .map_err(|e| AppError::Internal(format!("failed to build 200 response: {e}")))
}

fn range_not_satisfiable(total_size: u64) -> Response {
    let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
        resp.headers_mut().insert(CONTENT_RANGE, val);
    }
    resp.headers_mut()
        .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp
}

fn audio_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp3" => Some("audio/mpeg"),
        "ogg" => Some("audio/ogg"),
        _ => None,
    }
}

fn load_sidecar_metadata(root: &Path, stem: &str) -> Option<SidecarMetadata> {
    let json_path = root.join(format!("{stem}.json"));
    let canonical = json_path.canonicalize().ok()?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(canonical).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn is_safe_episode_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}
