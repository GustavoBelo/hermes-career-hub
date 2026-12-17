use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::json;

/// Length-specified HKDF output type required by `ring::hkdf::Okm::fill`.
struct HkdfLen(usize);

impl KeyType for HkdfLen {
    fn len(&self) -> usize {
        self.0
    }
}

#[derive(Debug)]
pub struct VapidKeyPair {
    pkcs8_der: Vec<u8>,
    key_pair: EcdsaKeyPair,
}

#[derive(Debug, Clone)]
pub struct GeneratedVapidKeys {
    pub private_key_b64: String,
    pub public_key_b64: String,
}

impl VapidKeyPair {
    pub fn generate() -> Result<Self> {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|e| anyhow!("failed to generate P-256 VAPID keypair: {e}"))?;
        let pkcs8_der = doc.as_ref().to_vec();
        let key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8_der, &rng)
            .map_err(|e| anyhow!("failed to parse generated VAPID PKCS#8: {e}"))?;
        Ok(Self {
            pkcs8_der,
            key_pair,
        })
    }

    pub fn from_pkcs8_b64(encoded: &str) -> Result<Self> {
        let clean = encoded.trim();
        let pkcs8_der = URL_SAFE_NO_PAD
            .decode(clean)
            .or_else(|_| base64::engine::general_purpose::STANDARD.decode(clean))
            .context("failed to base64-decode VAPID private key")?;
        let rng = SystemRandom::new();
        let key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8_der, &rng)
            .map_err(|e| anyhow!("invalid P-256 PKCS#8 VAPID key: {e}"))?;
        Ok(Self {
            pkcs8_der,
            key_pair,
        })
    }

    pub fn load_from_file(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read VAPID key file {}", path.display()))?;
        Self::from_pkcs8_b64(&raw)
    }

    pub fn private_key_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.pkcs8_der)
    }

    /// Uncompressed 65-byte P-256 public key (`0x04 || X || Y`) encoded as base64url
    /// for browser `PushManager.subscribe({ applicationServerKey })` and RFC 8292.
    pub fn public_key_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.key_pair.public_key().as_ref())
    }

    pub fn export(&self) -> GeneratedVapidKeys {
        GeneratedVapidKeys {
            private_key_b64: self.private_key_b64(),
            public_key_b64: self.public_key_b64(),
        }
    }

    pub fn write_to_dir(&self, dir: &Path) -> Result<(std::path::PathBuf, std::path::PathBuf)> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create directory {}", dir.display()))?;
        let priv_path = dir.join("vapid.key");
        let pub_path = dir.join("vapid.pub");
        std::fs::write(&priv_path, format!("{}\n", self.private_key_b64()))
            .with_context(|| format!("failed to write {}", priv_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&priv_path, std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("failed to chmod 0600 {}", priv_path.display()))?;
        }
        std::fs::write(&pub_path, format!("{}\n", self.public_key_b64()))
            .with_context(|| format!("failed to write {}", pub_path.display()))?;
        Ok((priv_path, pub_path))
    }

    /// Builds an RFC 8292 `Authorization` header (`vapid t=<jwt>, k=<pub>`).
    pub fn build_vapid_authorization(
        &self,
        endpoint: &str,
        subject: &str,
        ttl_secs: i64,
    ) -> Result<String> {
        let audience = endpoint_origin(endpoint)?;
        let exp = Utc::now().timestamp() + ttl_secs.clamp(60, 86_400);
        let header_b64 = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({ "typ": "JWT", "alg": "ES256" }))
                .context("serialize VAPID header")?,
        );
        let claims_b64 = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({
                "aud": audience,
                "exp": exp,
                "sub": subject,
            }))
            .context("serialize VAPID claims")?,
        );
        let signing_input = format!("{header_b64}.{claims_b64}");
        let rng = SystemRandom::new();
        let sig = self
            .key_pair
            .sign(&rng, signing_input.as_bytes())
            .map_err(|e| anyhow!("VAPID ES256 sign failed: {e}"))?;
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig.as_ref());
        Ok(format!(
            "vapid t={signing_input}.{sig_b64}, k={}",
            self.public_key_b64()
        ))
    }
}

/// Encrypts a Web Push payload using RFC 8291 (`aes128gcm` content encoding).
pub fn encrypt_aes128gcm(p256dh_b64: &str, auth_b64: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
    let ua_public = decode_b64_flexible(p256dh_b64).context("invalid subscriber p256dh key")?;
    if ua_public.len() != 65 || ua_public[0] != 0x04 {
        return Err(anyhow!(
            "subscriber p256dh must be a 65-byte uncompressed P-256 point"
        ));
    }
    let auth_secret = decode_b64_flexible(auth_b64).context("invalid subscriber auth secret")?;
    if auth_secret.len() != 16 {
        return Err(anyhow!("subscriber auth secret must be 16 bytes"));
    }

    let rng = SystemRandom::new();
    let as_private = EphemeralPrivateKey::generate(&ECDH_P256, &rng)
        .map_err(|e| anyhow!("failed to generate ephemeral ECDH key: {e}"))?;
    let as_public = as_private
        .compute_public_key()
        .map_err(|e| anyhow!("failed to compute ephemeral public key: {e}"))?;
    let as_public_bytes = as_public.as_ref().to_vec();

    let peer_pub = UnparsedPublicKey::new(&ECDH_P256, &ua_public);
    let ecdh_secret = agree_ephemeral(as_private, &peer_pub, |shared| shared.to_vec())
        .map_err(|_| anyhow!("ECDH key agreement failed"))?;

    let mut key_info = Vec::with_capacity(14 + ua_public.len() + as_public_bytes.len());
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(&ua_public);
    key_info.extend_from_slice(&as_public_bytes);

    let prk_key = Salt::new(HKDF_SHA256, &auth_secret).extract(&ecdh_secret);
    let mut ikm = [0u8; 32];
    prk_key
        .expand(&[&key_info], HkdfLen(32))
        .map_err(|_| anyhow!("HKDF IKM expand failed"))?
        .fill(&mut ikm)
        .map_err(|_| anyhow!("HKDF IKM fill failed"))?;

    let mut salt_bytes = [0u8; 16];
    rng.fill(&mut salt_bytes)
        .map_err(|_| anyhow!("failed to generate content encryption salt"))?;
    let prk = Salt::new(HKDF_SHA256, &salt_bytes).extract(&ikm);

    let mut cek = [0u8; 16];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], HkdfLen(16))
        .map_err(|_| anyhow!("HKDF CEK expand failed"))?
        .fill(&mut cek)
        .map_err(|_| anyhow!("HKDF CEK fill failed"))?;

    let mut nonce_bytes = [0u8; 12];
    prk.expand(&[b"Content-Encoding: nonce\0"], HkdfLen(12))
        .map_err(|_| anyhow!("HKDF nonce expand failed"))?
        .fill(&mut nonce_bytes)
        .map_err(|_| anyhow!("HKDF nonce fill failed"))?;

    // RFC 8188 delimiter `0x02` marks the final record.
    let mut buffer = Vec::with_capacity(plaintext.len() + 1 + 16);
    buffer.extend_from_slice(plaintext);
    buffer.push(0x02);

    let unbound =
        UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| anyhow!("AES-128-GCM key init failed"))?;
    let sealing_key = LessSafeKey::new(unbound);
    sealing_key
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut buffer,
        )
        .map_err(|_| anyhow!("AES-128-GCM encryption failed"))?;

    let rs: u32 = 4096;
    let mut body = Vec::with_capacity(16 + 4 + 1 + as_public_bytes.len() + buffer.len());
    body.extend_from_slice(&salt_bytes);
    body.extend_from_slice(&rs.to_be_bytes());
    body.push(as_public_bytes.len() as u8);
    body.extend_from_slice(&as_public_bytes);
    body.extend_from_slice(&buffer);
    Ok(body)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushSendOutcome {
    Delivered(u16),
    Expired(u16),
    RetryableFailure(String),
    PermanentFailure(String),
}

pub async fn send_web_push(
    client: &reqwest::Client,
    vapid: &VapidKeyPair,
    subject: &str,
    endpoint: &str,
    p256dh: &str,
    auth: &str,
    payload_bytes: &[u8],
) -> PushSendOutcome {
    let auth_header = match vapid.build_vapid_authorization(endpoint, subject, 12 * 3600) {
        Ok(h) => h,
        Err(err) => return PushSendOutcome::PermanentFailure(err.to_string()),
    };
    let encrypted = match encrypt_aes128gcm(p256dh, auth, payload_bytes) {
        Ok(b) => b,
        Err(err) => return PushSendOutcome::PermanentFailure(err.to_string()),
    };

    let resp = client
        .post(endpoint)
        .header("Authorization", auth_header)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("TTL", "86400")
        .header("Urgency", "high")
        .timeout(Duration::from_secs(5))
        .body(encrypted)
        .send()
        .await;

    match resp {
        Ok(r) => {
            let code = r.status().as_u16();
            if r.status().is_success() {
                PushSendOutcome::Delivered(code)
            } else if code == 404 || code == 410 {
                PushSendOutcome::Expired(code)
            } else if code == 429 || code >= 500 {
                PushSendOutcome::RetryableFailure(format!("push service returned HTTP {code}"))
            } else {
                PushSendOutcome::PermanentFailure(format!("push service returned HTTP {code}"))
            }
        }
        Err(err) => PushSendOutcome::RetryableFailure(err.without_url().to_string()),
    }
}

fn decode_b64_flexible(raw: &str) -> Result<Vec<u8>> {
    let trimmed = raw.trim();
    URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(trimmed))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(trimmed))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(trimmed))
        .map_err(|e| anyhow!("base64 decode failed: {e}"))
}

fn endpoint_origin(endpoint: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(endpoint).context("invalid push endpoint URL")?;
    let scheme = parsed.scheme();
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("push endpoint URL missing host"))?;
    match parsed.port() {
        Some(port) => Ok(format!("{scheme}://{host}:{port}")),
        None => Ok(format!("{scheme}://{host}")),
    }
}

fn is_blocked_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || o[0] == 0
                // carrier-grade NAT range (also used by Tailscale)
                || (o[0] == 100 && (o[1] & 0xc0) == 0x40)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(v4));
            }
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                // fc00::/7 unique local, fe80::/10 link-local
                || (seg0 & 0xfe00) == 0xfc00
                || (seg0 & 0xffc0) == 0xfe80
        }
    }
}

/// Validates a Web Push endpoint before it is stored. Push services are public HTTPS
/// hosts; accepting anything else would let a user make the hub POST to internal services.
pub fn validate_push_endpoint(endpoint: &str, allow_private: bool) -> Result<reqwest::Url, String> {
    use reqwest::Url;
    let url = Url::parse(endpoint.trim())
        .map_err(|_| "push subscription endpoint must be a valid URL".to_string())?;
    if url.scheme() != "https" && !(allow_private && url.scheme() == "http") {
        return Err("push subscription endpoint must use https://".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("push subscription endpoint must not contain credentials".to_string());
    }
    if allow_private {
        return Ok(url);
    }
    let host = url
        .host_str()
        .ok_or_else(|| "push subscription endpoint has no host".to_string())?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if is_blocked_ip(ip) {
            return Err("push subscription endpoint must not target a private address".to_string());
        }
    } else if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || !host.contains('.')
    {
        return Err("push subscription endpoint must be a public hostname".to_string());
    }
    Ok(url)
}

/// Like [`validate_push_endpoint`], but also resolves public hostnames so a DNS name that
/// points at a private address is rejected too.
pub async fn validate_push_endpoint_resolved(
    endpoint: &str,
    allow_private: bool,
) -> Result<(), String> {
    let url = validate_push_endpoint(endpoint, allow_private)?;
    if allow_private {
        return Ok(());
    }
    let host = url.host_str().unwrap_or_default().to_string();
    if host
        .trim_start_matches('[')
        .parse::<std::net::IpAddr>()
        .is_ok()
    {
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| "push subscription endpoint host could not be resolved".to_string())?;
    for addr in addrs {
        if is_blocked_ip(addr.ip()) {
            return Err("push subscription endpoint resolves to a private address".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn rejects_http_and_private_hosts_by_default() {
        for ep in [
            "http://push.example.com/x",
            "http://127.0.0.1:8787",
            "https://127.0.0.1/x",
            "https://localhost/x",
            "https://foo.localhost/x",
            "https://[::1]/x",
            "https://10.1.2.3/x",
            "https://172.16.0.5/x",
            "https://192.168.1.10/x",
            "https://169.254.169.254/latest/meta-data",
            "https://[fc00::1]/x",
            "https://[fd12:3456::1]/x",
            "https://[fe80::1]/x",
            "https://[::ffff:127.0.0.1]/x",
            "https://user:pw@push.example.com/x",
            "https://intranet/x",
            "ftp://push.example.com/x",
        ] {
            assert!(validate_push_endpoint(ep, false).is_err(), "{ep}");
        }
    }

    #[test]
    fn accepts_public_https_and_allows_overrides() {
        assert!(validate_push_endpoint("https://fcm.googleapis.com/fcm/send/abc", false).is_ok());
        assert!(validate_push_endpoint("https://8.8.8.8/x", false).is_ok());
        assert!(validate_push_endpoint("http://127.0.0.1:8787/x", true).is_ok());
    }
}
