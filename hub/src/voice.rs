use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::{AccountConfig, IntegrationsConfig};
use crate::error::{AppError, AppResult};

pub const VALID_ENGINES: &[&str] = &[
    "auto",
    "gemini-live",
    "gpt-live-subscription",
    "local-cascade",
];

pub const VALID_STT_LOCATIONS: &[&str] = &["auto", "this-device", "omarchy", "mac"];

#[derive(Debug, Clone)]
pub struct LiveKitCredentials {
    pub api_key: String,
    pub api_secret: String,
    pub server_url: String,
    pub public_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveKitVideoGrant {
    #[serde(rename = "roomJoin")]
    pub room_join: bool,
    pub room: String,
    #[serde(rename = "canPublish")]
    pub can_publish: bool,
    #[serde(rename = "canSubscribe")]
    pub can_subscribe: bool,
    #[serde(rename = "canPublishData")]
    pub can_publish_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveKitTokenClaims {
    pub iss: String,
    pub sub: String,
    pub name: String,
    pub nbf: i64,
    pub exp: i64,
    pub jti: String,
    pub video: LiveKitVideoGrant,
}

pub fn load_livekit_credentials(
    integrations: &IntegrationsConfig,
) -> AppResult<LiveKitCredentials> {
    let api_key = integrations
        .livekit_api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::BadRequest("integrations.livekit_api_key is not configured".to_string())
        })?
        .to_string();

    let api_secret = if let Some(ref secret) = integrations.livekit_api_secret
        && !secret.trim().is_empty()
    {
        secret.trim().to_string()
    } else if let Some(ref secret_file) = integrations.livekit_api_secret_file {
        std::fs::read_to_string(secret_file)
            .map_err(|e| {
                AppError::Internal(format!("failed to read livekit_api_secret_file: {e}"))
            })?
            .trim()
            .to_string()
    } else {
        return Err(AppError::BadRequest(
            "integrations.livekit_api_secret_file is not configured".to_string(),
        ));
    };

    if api_secret.is_empty() {
        return Err(AppError::BadRequest(
            "livekit api secret must not be empty".to_string(),
        ));
    }

    let server_url = integrations
        .livekit_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ws://127.0.0.1:7880")
        .to_string();
    let public_url = integrations
        .livekit_public_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| server_url.clone());

    Ok(LiveKitCredentials {
        api_key,
        api_secret,
        server_url,
        public_url,
    })
}

pub fn load_account_agenttalk_token(account: &AccountConfig) -> Option<String> {
    if let Some(ref tok) = account.agenttalk_token
        && !tok.trim().is_empty()
    {
        return Some(tok.trim().to_string());
    }
    if let Some(ref path) = account.agenttalk_token_file
        && let Ok(raw) = std::fs::read_to_string(path)
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Generates an account-isolated LiveKit room name so sessions never collide across accounts.
pub fn scoped_room_name(account_id: &str) -> String {
    let short = Uuid::new_v4().simple().to_string();
    format!("call_{account_id}_{}", &short[..12])
}

/// Ensures a requested LiveKit room belongs to the authenticated account.
pub fn validate_room_ownership(account_id: &str, room_name: &str) -> AppResult<()> {
    let prefix = format!("call_{account_id}_");
    // The suffix is exactly what `scoped_room_name` generates. A looser prefix check
    // would let account `a` claim `call_a_b_...`, which belongs to account `a_b`.
    let suffix_ok = room_name.strip_prefix(&prefix).is_some_and(|suffix| {
        suffix.len() == 12
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    });
    if !suffix_ok {
        return Err(AppError::Forbidden(
            "room_name does not belong to the authenticated account".to_string(),
        ));
    }
    Ok(())
}

/// Mints a short-lived HS256 LiveKit AccessToken JWT (RFC 7519 + LiveKit grant schema).
pub fn mint_livekit_token(
    api_key: &str,
    api_secret: &str,
    room: &str,
    identity: &str,
    display_name: &str,
    ttl_secs: i64,
) -> Result<String> {
    let now = Utc::now().timestamp();
    let claims = LiveKitTokenClaims {
        iss: api_key.to_string(),
        sub: identity.to_string(),
        name: display_name.to_string(),
        nbf: now - 5,
        exp: now + ttl_secs.clamp(60, 3600),
        jti: Uuid::new_v4().to_string(),
        video: LiveKitVideoGrant {
            room_join: true,
            room: room.to_string(),
            can_publish: true,
            can_subscribe: true,
            can_publish_data: true,
        },
    };

    let header_b64 = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&json!({ "alg": "HS256", "typ": "JWT" }))
            .context("serialize JWT header")?,
    );
    let claims_b64 = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&claims).context("serialize LiveKit JWT claims")?);
    let signing_input = format!("{header_b64}.{claims_b64}");

    let key = hmac::Key::new(hmac::HMAC_SHA256, api_secret.as_bytes());
    let tag = hmac::sign(&key, signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(tag.as_ref());

    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Verifies an HS256 LiveKit AccessToken JWT and returns its parsed claims.
pub fn verify_livekit_token(token: &str, api_secret: &str) -> Result<LiveKitTokenClaims> {
    let mut parts = token.split('.');
    let header_b64 = parts.next().ok_or_else(|| anyhow!("missing JWT header"))?;
    let claims_b64 = parts.next().ok_or_else(|| anyhow!("missing JWT claims"))?;
    let sig_b64 = parts
        .next()
        .ok_or_else(|| anyhow!("missing JWT signature"))?;
    if parts.next().is_some() {
        return Err(anyhow!("malformed JWT: too many segments"));
    }

    let signing_input = format!("{header_b64}.{claims_b64}");
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .context("invalid JWT signature encoding")?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, api_secret.as_bytes());
    hmac::verify(&key, signing_input.as_bytes(), &sig_bytes)
        .map_err(|_| anyhow!("invalid JWT signature"))?;

    let claims_bytes = URL_SAFE_NO_PAD
        .decode(claims_b64)
        .context("invalid JWT claims encoding")?;
    let claims: LiveKitTokenClaims =
        serde_json::from_slice(&claims_bytes).context("invalid JWT claims JSON")?;
    if claims.exp <= Utc::now().timestamp() {
        return Err(anyhow!("JWT token expired"));
    }
    Ok(claims)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewaySession {
    pub session_id: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

/// Thin HTTP client speaking the `agenttalk-gateway` v1 contract.
/// Engine ordering, spend caps, and rate-limit guards remain enforced exclusively by
/// `agenttalk-gateway`; this client only forwards the user's preferences.
#[derive(Debug, Clone)]
pub struct AgentTalkClient {
    base_url: String,
    http: reqwest::Client,
}

impl AgentTalkClient {
    pub fn new(base_url: impl Into<String>) -> AppResult<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| AppError::Internal(format!("failed to build http client: {e}")))?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn voice_status(&self, bearer: Option<&str>) -> AppResult<Value> {
        let url = format!("{}/v1/voice/status", self.base_url);
        let mut req = self.http.get(&url);
        if let Some(tok) = bearer {
            req = req.bearer_auth(tok);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| AppError::Internal(format!("agenttalk-gateway unreachable: {e}")))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::Internal(format!(
                "agenttalk-gateway /v1/voice/status returned HTTP {status}: {text}"
            )));
        }
        resp.json::<Value>()
            .await
            .map_err(|e| AppError::Internal(format!("invalid voice status JSON: {e}")))
    }

    pub async fn create_session(
        &self,
        bearer: &str,
        title: Option<&str>,
        channel: Option<&str>,
    ) -> AppResult<GatewaySession> {
        let url = format!("{}/v1/sessions", self.base_url);
        let mut body = json!({ "resume": false });
        if let Some(t) = title {
            body["title"] = json!(t);
        }
        if let Some(ch) = channel {
            body["channel"] = json!(ch);
        }
        let resp = self
            .http
            .post(&url)
            .bearer_auth(bearer)
            .json(&body)
            .send()
            .await
            .map_err(|e| AppError::Internal(format!("agenttalk-gateway session error: {e}")))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::Internal(format!(
                "agenttalk-gateway POST /v1/sessions returned HTTP {status}: {text}"
            )));
        }
        resp.json::<GatewaySession>()
            .await
            .map_err(|e| AppError::Internal(format!("invalid gateway session JSON: {e}")))
    }

    pub async fn close_session(&self, bearer: &str, session_id: &str) -> AppResult<()> {
        let url = format!("{}/v1/sessions/{}", self.base_url, session_id);
        let resp = self
            .http
            .delete(&url)
            .bearer_auth(bearer)
            .send()
            .await
            .map_err(|e| AppError::Internal(format!("agenttalk-gateway close error: {e}")))?;
        if !resp.status().is_success() && resp.status().as_u16() != 404 {
            let status = resp.status();
            return Err(AppError::Internal(format!(
                "agenttalk-gateway DELETE /v1/sessions returned HTTP {status}"
            )));
        }
        Ok(())
    }

    pub fn live_ws_url(
        &self,
        session_id: &str,
        engine: &str,
        output_rate: u32,
        language: &str,
    ) -> String {
        let ws_base = if let Some(rest) = self.base_url.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = self.base_url.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            self.base_url.clone()
        };
        format!(
            "{ws_base}/v1/sessions/{session_id}/live?engine={engine}&output_rate={output_rate}&language={language}"
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BridgeStartParams {
    pub account_id: String,
    pub room_name: String,
    pub livekit_server_url: String,
    pub bot_livekit_token: String,
    pub gateway_live_ws_url: Option<String>,
    pub engine_preference: String,
    pub stt_location: String,
    pub language: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BridgeSessionInfo {
    pub room_name: String,
    pub transport_kind: String,
    pub gateway_live_ws_url: Option<String>,
    pub status: String,
    pub note: Option<String>,
}

/// Trait boundary isolating LiveKit <-> `agenttalk-gateway` media bridging from call orchestration.
/// Allows swapping the lightweight control-plane stub for a feature-gated native WebRTC transport
/// without changing HTTP handlers, token minting, or session lifecycle code.
pub trait LiveKitBridgeTransport: Send + Sync {
    fn transport_kind(&self) -> &'static str;

    fn start_bridge(
        &self,
        params: BridgeStartParams,
    ) -> Pin<Box<dyn Future<Output = AppResult<BridgeSessionInfo>> + Send + '_>>;

    fn stop_bridge(
        &self,
        room_name: &str,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>>;

    fn active_sessions(&self) -> usize;
}

/// Control-plane bridge stub that prepares LiveKit bot tokens and `agenttalk-gateway` live
/// WebSocket handshake parameters without bundling libwebrtc (~200 MB build / C++ runtime)
/// into the default binary, keeping Career Hub within the 8 GB host RAM budget.
#[derive(Debug, Default)]
pub struct StubWebRtcTransport {
    active: Mutex<HashMap<String, BridgeSessionInfo>>,
}

impl StubWebRtcTransport {
    pub fn new() -> Self {
        Self::default()
    }
}

impl LiveKitBridgeTransport for StubWebRtcTransport {
    fn transport_kind(&self) -> &'static str {
        "stub_webrtc"
    }

    fn start_bridge(
        &self,
        params: BridgeStartParams,
    ) -> Pin<Box<dyn Future<Output = AppResult<BridgeSessionInfo>> + Send + '_>> {
        Box::pin(async move {
            let info = BridgeSessionInfo {
                room_name: params.room_name.clone(),
                transport_kind: self.transport_kind().to_string(),
                gateway_live_ws_url: params.gateway_live_ws_url,
                status: "control_plane_ready".to_string(),
                note: Some(
                    "Stub WebRTC transport active: LiveKit bot token and agenttalk-gateway live WS handshake URL prepared; native Opus<->PCM WebRTC media pump requires a LiveKit SDK transport implementation."
                        .to_string(),
                ),
            };
            let mut guard = self
                .active
                .lock()
                .map_err(|_| AppError::Internal("bridge lock poisoned".to_string()))?;
            guard.insert(params.room_name, info.clone());
            Ok(info)
        })
    }

    fn stop_bridge(
        &self,
        room_name: &str,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        let room = room_name.to_string();
        Box::pin(async move {
            let mut guard = self
                .active
                .lock()
                .map_err(|_| AppError::Internal("bridge lock poisoned".to_string()))?;
            guard.remove(&room);
            Ok(())
        })
    }

    fn active_sessions(&self) -> usize {
        self.active.lock().map(|g| g.len()).unwrap_or(0)
    }
}

pub fn validate_engine_preference(value: &str) -> AppResult<String> {
    let clean = value.trim().to_ascii_lowercase();
    if VALID_ENGINES.contains(&clean.as_str()) {
        Ok(clean)
    } else {
        Err(AppError::BadRequest(format!(
            "invalid engine_preference '{value}' (expected one of: {})",
            VALID_ENGINES.join(", ")
        )))
    }
}

pub fn validate_stt_location(value: &str) -> AppResult<String> {
    let clean = value.trim().to_ascii_lowercase();
    if VALID_STT_LOCATIONS.contains(&clean.as_str()) {
        Ok(clean)
    } else {
        Err(AppError::BadRequest(format!(
            "invalid stt_location '{value}' (expected one of: {})",
            VALID_STT_LOCATIONS.join(", ")
        )))
    }
}

#[cfg(test)]
mod room_ownership_tests {
    use super::*;

    #[test]
    fn accepts_rooms_minted_for_the_account() {
        let room = scoped_room_name("alice");
        assert!(validate_room_ownership("alice", &room).is_ok());
        assert!(validate_room_ownership("a_b", "call_a_b_0123456789ab").is_ok());
    }

    #[test]
    fn rejects_prefix_collisions_between_accounts() {
        // `call_a_b_...` belongs to account `a_b`, never to account `a`.
        assert!(validate_room_ownership("a", "call_a_b_0123456789ab").is_err());
        assert!(validate_room_ownership("a", "call_a_0123456789ab").is_ok());
    }

    #[test]
    fn rejects_malformed_suffixes() {
        for room in [
            "call_a_",
            "call_a_0123456789a",
            "call_a_0123456789abc",
            "call_a_0123456789AB",
            "call_a_0123456789a_",
            "call_a_0123456789ag",
            "call_b_0123456789ab",
        ] {
            assert!(validate_room_ownership("a", room).is_err(), "{room}");
        }
    }
}
