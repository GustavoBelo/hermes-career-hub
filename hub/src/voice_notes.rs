use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use uuid::Uuid;

use crate::config::IntegrationsConfig;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone)]
pub struct MultipartPart {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

/// Lightweight RFC 7578 `multipart/form-data` parser avoiding extra runtime crates.
pub fn parse_multipart_form(content_type: &str, body: &[u8]) -> AppResult<Vec<MultipartPart>> {
    let boundary = extract_boundary(content_type)
        .ok_or_else(|| AppError::BadRequest("missing multipart boundary".to_string()))?;
    let delim = format!("--{boundary}").into_bytes();
    let mut parts = Vec::new();

    let mut pos = match find_subslice(body, &delim) {
        Some(idx) => idx + delim.len(),
        None => {
            return Err(AppError::BadRequest(
                "invalid multipart payload".to_string(),
            ));
        }
    };

    loop {
        if pos + 2 <= body.len() && &body[pos..pos + 2] == b"--" {
            break;
        }
        if pos + 2 <= body.len() && &body[pos..pos + 2] == b"\r\n" {
            pos += 2;
        } else if pos < body.len() && body[pos] == b'\n' {
            pos += 1;
        }

        let header_end_rel = find_subslice(&body[pos..], b"\r\n\r\n")
            .map(|i| (i, 4))
            .or_else(|| find_subslice(&body[pos..], b"\n\n").map(|i| (i, 2)))
            .ok_or_else(|| AppError::BadRequest("malformed multipart headers".to_string()))?;

        let header_bytes = &body[pos..pos + header_end_rel.0];
        let data_start = pos + header_end_rel.0 + header_end_rel.1;

        let next_delim_rel = find_subslice(&body[data_start..], &delim)
            .ok_or_else(|| AppError::BadRequest("unterminated multipart part".to_string()))?;
        let mut data_end = data_start + next_delim_rel;
        if data_end >= 2 && &body[data_end - 2..data_end] == b"\r\n" {
            data_end -= 2;
        } else if data_end >= 1 && body[data_end - 1] == b'\n' {
            data_end -= 1;
        }

        let headers_str = String::from_utf8_lossy(header_bytes);
        let mut name = None;
        let mut filename = None;
        let mut part_ct = None;

        for line in headers_str.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let k_low = k.trim().to_ascii_lowercase();
                let v_trim = v.trim();
                if k_low == "content-disposition" {
                    for seg in v_trim.split(';') {
                        let seg = seg.trim();
                        if let Some(val) = seg.strip_prefix("name=") {
                            name = Some(val.trim_matches('"').to_string());
                        } else if let Some(val) = seg.strip_prefix("filename=") {
                            filename = Some(val.trim_matches('"').to_string());
                        }
                    }
                } else if k_low == "content-type" {
                    part_ct = Some(v_trim.to_string());
                }
            }
        }

        if let Some(field_name) = name {
            parts.push(MultipartPart {
                name: field_name,
                filename,
                content_type: part_ct,
                data: body[data_start..data_end].to_vec(),
            });
        }

        pos = data_start + next_delim_rel + delim.len();
        if pos >= body.len() {
            break;
        }
    }

    Ok(parts)
}

fn extract_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed
            .strip_prefix("boundary=")
            .or_else(|| trimmed.strip_prefix("BOUNDARY="))
        {
            let clean = val.trim().trim_matches('"');
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[derive(Debug, Clone, Copy)]
pub struct AudioFormat {
    pub extension: &'static str,
    pub mime_type: &'static str,
}

/// Validates and normalizes supported voice note audio formats (opus/ogg, webm, m4a/mp4, wav).
pub fn detect_audio_format(
    filename: Option<&str>,
    content_type: Option<&str>,
) -> AppResult<AudioFormat> {
    if let Some(fname) = filename
        && let Some(ext) = Path::new(fname).extension().and_then(|s| s.to_str())
    {
        match ext.to_ascii_lowercase().as_str() {
            "opus" => {
                return Ok(AudioFormat {
                    extension: "opus",
                    mime_type: "audio/ogg",
                });
            }
            "ogg" => {
                return Ok(AudioFormat {
                    extension: "ogg",
                    mime_type: "audio/ogg",
                });
            }
            "webm" => {
                return Ok(AudioFormat {
                    extension: "webm",
                    mime_type: "audio/webm",
                });
            }
            "m4a" | "mp4" => {
                return Ok(AudioFormat {
                    extension: "m4a",
                    mime_type: "audio/mp4",
                });
            }
            "wav" => {
                return Ok(AudioFormat {
                    extension: "wav",
                    mime_type: "audio/wav",
                });
            }
            _ => {}
        }
    }

    if let Some(ct) = content_type {
        let base = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            "audio/opus" => {
                return Ok(AudioFormat {
                    extension: "opus",
                    mime_type: "audio/ogg",
                });
            }
            "audio/ogg" => {
                return Ok(AudioFormat {
                    extension: "ogg",
                    mime_type: "audio/ogg",
                });
            }
            "audio/webm" => {
                return Ok(AudioFormat {
                    extension: "webm",
                    mime_type: "audio/webm",
                });
            }
            "audio/mp4" | "audio/m4a" | "audio/x-m4a" => {
                return Ok(AudioFormat {
                    extension: "m4a",
                    mime_type: "audio/mp4",
                });
            }
            "audio/wav" | "audio/x-wav" => {
                return Ok(AudioFormat {
                    extension: "wav",
                    mime_type: "audio/wav",
                });
            }
            _ => {}
        }
    }

    Err(AppError::BadRequest(
        "unsupported audio format; expected opus, ogg, webm, m4a, or wav".to_string(),
    ))
}

/// Persists raw voice note audio strictly inside the account's media directory.
pub async fn save_voice_note_file(
    account_media_dir: &Path,
    note_id: &str,
    extension: &str,
    bytes: &[u8],
) -> AppResult<(String, PathBuf)> {
    let dir = account_media_dir.join("voice-notes");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| AppError::Internal(format!("failed to create voice-notes dir: {e}")))?;
    let filename = format!("{note_id}.{extension}");
    let rel_path = format!("voice-notes/{filename}");
    let full_path = dir.join(&filename);
    tokio::fs::write(&full_path, bytes)
        .await
        .map_err(|e| AppError::Internal(format!("failed to write voice note file: {e}")))?;
    Ok((rel_path, full_path))
}

/// Resolves an existing voice note path safely inside the account's media directory.
pub fn resolve_voice_note_path(account_media_dir: &Path, rel_path: &str) -> AppResult<PathBuf> {
    let root = account_media_dir
        .canonicalize()
        .map_err(|_| AppError::NotFound("voice note media directory not found".to_string()))?;
    let candidate = root.join(rel_path);
    let canonical = candidate
        .canonicalize()
        .map_err(|_| AppError::NotFound("voice note audio file not found".to_string()))?;
    if !canonical.starts_with(&root) || !canonical.is_file() {
        return Err(AppError::Forbidden(
            "voice note path escapes account media directory".to_string(),
        ));
    }
    Ok(canonical)
}

/// Picks the Whisper STT URL based on the device's `stt_location` preference and host config.
pub fn resolve_stt_url(
    integrations: &IntegrationsConfig,
    stt_location: Option<&str>,
) -> Option<String> {
    if let Some(loc) = stt_location
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "auto")
        && let Some(ep) = integrations
            .stt_endpoints
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(loc))
    {
        return Some(ep.url.clone());
    }
    if let Some(ref url) = integrations.whisper_stt_url
        && !url.trim().is_empty()
    {
        return Some(url.trim().to_string());
    }
    integrations.stt_endpoints.first().map(|e| e.url.clone())
}

#[derive(Debug, Clone)]
pub struct TranscriptionResult {
    pub transcript: Option<String>,
    pub endpoint: Option<String>,
    pub status: String,
    pub error: Option<String>,
}

/// Transcribes an audio blob via a whisper.cpp-compatible HTTP `/inference` endpoint.
pub async fn transcribe_audio(
    stt_url: Option<&str>,
    filename: &str,
    mime_type: &str,
    audio_bytes: &[u8],
    language: Option<&str>,
) -> TranscriptionResult {
    let Some(url) = stt_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return TranscriptionResult {
            transcript: None,
            endpoint: None,
            status: "skipped".to_string(),
            error: None,
        };
    };

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return TranscriptionResult {
                transcript: None,
                endpoint: Some(url.to_string()),
                status: "failed".to_string(),
                error: Some(err.to_string()),
            };
        }
    };

    let boundary = format!("----CareerHubSTT{}", Uuid::new_v4().simple());
    let mut fields: HashMap<&str, String> = HashMap::new();
    fields.insert("response_format", "json".to_string());
    if let Some(lang) = language.map(str::trim).filter(|s| !s.is_empty()) {
        fields.insert("language", lang.to_string());
    }

    let body = build_multipart_body(&boundary, &fields, "file", filename, mime_type, audio_bytes);
    let content_type = format!("multipart/form-data; boundary={boundary}");

    match client
        .post(url)
        .header("Content-Type", content_type)
        .body(body)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let text_raw = resp.text().await.unwrap_or_default();
            let transcript = serde_json::from_str::<Value>(&text_raw)
                .ok()
                .and_then(|v| {
                    v.get("text")
                        .and_then(|t| t.as_str())
                        .map(ToString::to_string)
                })
                .unwrap_or(text_raw)
                .trim()
                .to_string();
            TranscriptionResult {
                transcript: Some(transcript),
                endpoint: Some(url.to_string()),
                status: "completed".to_string(),
                error: None,
            }
        }
        Ok(resp) => TranscriptionResult {
            transcript: None,
            endpoint: Some(url.to_string()),
            status: "failed".to_string(),
            error: Some(format!(
                "STT server returned HTTP {}",
                resp.status().as_u16()
            )),
        },
        Err(err) => TranscriptionResult {
            transcript: None,
            endpoint: Some(url.to_string()),
            status: "failed".to_string(),
            error: Some(err.to_string()),
        },
    }
}

fn build_multipart_body(
    boundary: &str,
    fields: &HashMap<&str, String>,
    file_field: &str,
    filename: &str,
    mime_type: &str,
    file_bytes: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(file_bytes.len() + 512);
    for (k, v) in fields {
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        out.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes(),
        );
    }
    let safe_filename = filename.replace('"', "");
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{file_field}\"; filename=\"{safe_filename}\"\r\nContent-Type: {mime_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(file_bytes);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}
