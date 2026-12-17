use std::net::SocketAddr;

use anyhow::{Result, anyhow};
use argon2::Argon2;
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use cookie::{Cookie, SameSite};
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::error::AppError;

pub const SESSION_COOKIE_NAME: &str = "hub_session";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerKind {
    User,
    Agent,
}

impl CallerKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Caller {
    pub kind: CallerKind,
    pub actor: String,
    pub account_id: String,
    pub role: String,
    pub user_id: Option<String>,
    pub session_id: Option<String>,
}

impl Caller {
    /// Human-only actions (approval decisions, subscriptions, settings) must never be
    /// reachable with an agent bearer token.
    pub fn require_user(&self) -> Result<(), AppError> {
        if self.kind != CallerKind::User {
            return Err(AppError::Forbidden(
                "user session required for this action".to_string(),
            ));
        }
        Ok(())
    }

    pub fn require_agent(&self) -> Result<(), AppError> {
        if self.kind != CallerKind::Agent {
            return Err(AppError::Forbidden(
                "agent bearer token required".to_string(),
            ));
        }
        Ok(())
    }
}

pub fn hash_password(password: &str) -> Result<String> {
    if password.is_empty() {
        return Err(anyhow!("password must not be empty"));
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("argon2 hash failed: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_secret_token(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!("{prefix}{}", hex::encode(bytes))
}

pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> String {
    let mut builder = Cookie::build((SESSION_COOKIE_NAME, token.to_string()))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(max_age_secs));
    if secure {
        builder = builder.secure(true);
    }
    builder.build().to_string()
}

pub fn build_clear_session_cookie(secure: bool) -> String {
    let mut builder = Cookie::build((SESSION_COOKIE_NAME, String::new()))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(0));
    if secure {
        builder = builder.secure(true);
    }
    builder.build().to_string()
}

pub fn extract_session_cookie(headers: &axum::http::HeaderMap) -> Option<String> {
    for val in headers.get_all(COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            if let Ok(c) = Cookie::parse(pair.trim())
                && c.name() == SESSION_COOKIE_NAME
                && !c.value().is_empty()
            {
                return Some(c.value().to_string());
            }
        }
    }
    None
}

pub fn extract_bearer_token(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let stripped = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?;
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ClientIp(pub String);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let connect_info = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        Ok(Self(extract_client_ip(&parts.headers, connect_info)))
    }
}

pub fn extract_client_ip(
    headers: &axum::http::HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
) -> String {
    if let Some(ConnectInfo(addr)) = connect_info {
        return addr.ip().to_string();
    }
    if let Some(val) = headers
        .get("x-forwarded-for")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return val.to_string();
    }
    if let Some(val) = headers
        .get("x-real-ip")
        .and_then(|h| h.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return val.to_string();
    }
    "local".to_string()
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let caller = if let Some(bearer) = extract_bearer_token(&parts.headers) {
            let hash = sha256_hex(&bearer);
            if let Some(token) = state.hub_db.validate_agent_token(&hash)? {
                if state.config.account(&token.account_id).is_none() {
                    return Err(AppError::Forbidden("account is not configured".to_string()));
                }
                Caller {
                    kind: CallerKind::Agent,
                    actor: format!("agent:{}", token.label),
                    account_id: token.account_id,
                    role: "agent".to_string(),
                    user_id: None,
                    session_id: None,
                }
            } else if let Some(acc) = find_account_by_config_token_hash(&state.config, &hash) {
                Caller {
                    kind: CallerKind::Agent,
                    actor: format!("agent:{}", acc.agent_profile),
                    account_id: acc.id.clone(),
                    role: "agent".to_string(),
                    user_id: None,
                    session_id: None,
                }
            } else {
                return Err(AppError::Unauthorized("invalid agent token".to_string()));
            }
        } else if let Some(session_token) = extract_session_cookie(&parts.headers) {
            let hash = sha256_hex(&session_token);
            let session = state
                .hub_db
                .validate_session(&hash, state.config.server.session_ttl_days)?
                .ok_or_else(|| AppError::Unauthorized("invalid or expired session".to_string()))?;
            if state.config.account(&session.account_id).is_none() {
                return Err(AppError::Forbidden("account is not configured".to_string()));
            }
            Caller {
                kind: CallerKind::User,
                actor: session.username,
                account_id: session.account_id,
                role: session.role,
                user_id: Some(session.user_id),
                session_id: Some(session.id),
            }
        } else {
            return Err(AppError::Unauthorized(
                "authentication required".to_string(),
            ));
        };

        // Reject explicit cross-account targeting via header or query parameter.
        if let Some(hdr_acc) = parts
            .headers
            .get("x-account-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && hdr_acc != caller.account_id
        {
            return Err(AppError::Forbidden(
                "cross-account access denied".to_string(),
            ));
        }
        if let Some(query) = parts.uri.query() {
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=')
                    && k == "account_id"
                    && !v.is_empty()
                    && v != caller.account_id
                {
                    return Err(AppError::Forbidden(
                        "cross-account access denied".to_string(),
                    ));
                }
            }
        }

        Ok(caller)
    }
}

fn find_account_by_config_token_hash<'a>(
    config: &'a crate::config::Config,
    candidate_hex: &str,
) -> Option<&'a crate::config::AccountConfig> {
    let candidate = candidate_hex.to_ascii_lowercase();
    for acc in &config.accounts {
        if let Some(ref configured) = acc.agent_token_hash {
            let expected = configured.trim().to_ascii_lowercase();
            if constant_time_eq(candidate.as_bytes(), expected.as_bytes()) {
                return Some(acc);
            }
        }
    }
    None
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
