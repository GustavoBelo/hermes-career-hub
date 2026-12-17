mod common;

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State as AxumState;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::agreement::{ECDH_P256, EphemeralPrivateKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, sha256_hex};
use career_hub::config::IntegrationsConfig;
use career_hub::models::CreatePushSubscriptionRequest;
use career_hub::models::PushSubscriptionKeys;
use career_hub::notify::{
    DeliveryChannel, NotificationMessage, dispatch_notification_at, dispatch_notification_now,
    send_deadman_ping,
};
use career_hub::push::VapidKeyPair;

use crate::common::{TestHarness, body_json, user_session_cookie};

fn generate_subscriber_keys() -> (String, String) {
    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
    let pub_key = priv_key.compute_public_key().unwrap();
    let mut auth = [0u8; 16];
    rng.fill(&mut auth).unwrap();
    (
        URL_SAFE_NO_PAD.encode(pub_key.as_ref()),
        URL_SAFE_NO_PAD.encode(auth),
    )
}

#[test]
fn cli_vapid_generate_writes_0600_key_and_public_key() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out_dir = tmp.path().join("vapid");
    let bin = env!("CARGO_BIN_EXE_career-hub");
    let output = Command::new(bin)
        .args(["vapid", "generate", "--out-dir"])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let key_path = out_dir.join("vapid.key");
    let pub_path = out_dir.join("vapid.pub");
    assert!(key_path.is_file());
    assert!(pub_path.is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let loaded = VapidKeyPair::load_from_file(&key_path).unwrap();
    let pub_raw = std::fs::read_to_string(&pub_path).unwrap();
    assert_eq!(loaded.public_key_b64(), pub_raw.trim());
    // Uncompressed P-256 public key is 65 bytes -> 87 chars in base64url no-pad.
    assert_eq!(loaded.public_key_b64().len(), 87);
}

#[tokio::test]
async fn web_push_201_suppresses_telegram_and_failures_fallback() {
    #[derive(Clone)]
    struct MockState {
        push_status: Arc<AtomicUsize>,
        push_hits: Arc<Mutex<Vec<(String, String, usize)>>>,
        tg_hits: Arc<Mutex<Vec<Value>>>,
    }

    let mock_state = MockState {
        push_status: Arc::new(AtomicUsize::new(201)),
        push_hits: Arc::new(Mutex::new(Vec::new())),
        tg_hits: Arc::new(Mutex::new(Vec::new())),
    };

    let mock_app = Router::new()
        .route(
            "/push/sub-1",
            post(
                |AxumState(st): AxumState<MockState>,
                 headers: HeaderMap,
                 body: axum::body::Bytes| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let enc = headers
                        .get("content-encoding")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    st.push_hits.lock().await.push((auth, enc, body.len()));
                    let code = st.push_status.load(Ordering::SeqCst) as u16;
                    StatusCode::from_u16(code).unwrap()
                },
            ),
        )
        .route(
            "/botmock-tg/sendMessage",
            post(
                |AxumState(st): AxumState<MockState>, Json(payload): Json<Value>| async move {
                    st.tg_hits.lock().await.push(payload);
                    (StatusCode::OK, Json(json!({ "ok": true })))
                },
            ),
        )
        .with_state(mock_state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let tmp = tempfile::TempDir::new().unwrap();
    let vapid = VapidKeyPair::generate().unwrap();
    let (vapid_key_path, _) = vapid.write_to_dir(tmp.path()).unwrap();
    let tg_token_path = tmp.path().join("tg.token");
    std::fs::write(&tg_token_path, "mock-tg\n").unwrap();

    let integrations = IntegrationsConfig {
        telegram_bot_token_file: Some(tg_token_path),
        telegram_api_base: Some(format!("http://{addr}")),
        vapid_private_key_file: Some(vapid_key_path),
        vapid_subject: Some("mailto:ops@example.com".to_string()),
        push_retry_delay_ms: Some(10),
        // The mock push service listens on plain-http loopback.
        push_allow_private_endpoints: true,
        ..Default::default()
    };

    let h = TestHarness::with_integrations(integrations.clone(), Some("100000001".to_string()));
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());
    let alice_cookie = user_session_cookie(&h, &app, "alice", "alice").await;

    // 1. Check VAPID public key endpoint.
    let resp_key = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/push/vapid-public-key")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_key.status(), StatusCode::OK);
    let key_json = body_json(resp_key).await;
    assert_eq!(key_json["enabled"], true);
    assert_eq!(key_json["public_key"], vapid.public_key_b64());

    let alice_db = h.state.account_db("alice").unwrap();
    let alice_acc = h.state.config.account("alice").unwrap();

    // 2. Scenario 1c: 0 active subscriptions -> falls back to Telegram immediately.
    let summary_zero = dispatch_notification_now(
        &integrations,
        h.state.config.server.public_url.as_deref(),
        alice_acc,
        alice_db.clone(),
        NotificationMessage {
            title: "Approval".to_string(),
            body: "Gate 1 ready".to_string(),
            deep_link_path: "/aprovacoes".to_string(),
            event_type: "approval.created".to_string(),
            entity_id: "app-0".to_string(),
            outbox_id: None,
        },
    )
    .await;
    assert_eq!(summary_zero.channel, DeliveryChannel::TelegramFallback);
    assert!(summary_zero.fallback_sent);
    assert_eq!(mock_state.tg_hits.lock().await.len(), 1);
    assert!(
        mock_state.tg_hits.lock().await[0]["text"]
            .as_str()
            .unwrap()
            .contains("https://hub.example.ts.net:8443/aprovacoes")
    );

    // 3. Register a subscription via API.
    let (p256dh, auth) = generate_subscriber_keys();
    let sub_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/push/subscriptions")
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_string(&CreatePushSubscriptionRequest {
                        endpoint: format!("http://{addr}/push/sub-1"),
                        keys: PushSubscriptionKeys { p256dh, auth },
                        device_label: Some("Phone PWA".to_string()),
                        preview_mode: Some("full".to_string()),
                        quiet_hours_start: None,
                        quiet_hours_end: None,
                        quiet_hours_utc_offset_minutes: None,
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sub_resp.status(), StatusCode::CREATED);

    // 4. Web Push returns 201 Created -> Telegram is NOT called.
    mock_state.push_status.store(201, Ordering::SeqCst);
    let summary_ok = dispatch_notification_now(
        &integrations,
        h.state.config.server.public_url.as_deref(),
        alice_acc,
        alice_db.clone(),
        NotificationMessage {
            title: "Agent reply".to_string(),
            body: "Draft ready".to_string(),
            deep_link_path: "/chat/geral".to_string(),
            event_type: "chat.agent_message".to_string(),
            entity_id: "msg-1".to_string(),
            outbox_id: None,
        },
    )
    .await;
    assert_eq!(summary_ok.channel, DeliveryChannel::WebPush);
    assert_eq!(summary_ok.push_succeeded, 1);
    assert!(!summary_ok.fallback_sent);
    // Still only 1 Telegram hit from earlier zero-sub test.
    assert_eq!(mock_state.tg_hits.lock().await.len(), 1);
    {
        let hits = mock_state.push_hits.lock().await;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].0.starts_with("vapid t="));
        assert_eq!(hits[0].1, "aes128gcm");
        assert!(hits[0].2 > 86); // RFC 8291 header (86B) + ciphertext
    }

    // 5. Scenario 1b: Push returns 503 -> retries once (2 total attempts) -> Telegram fallback fires.
    mock_state.push_hits.lock().await.clear();
    mock_state.push_status.store(503, Ordering::SeqCst);
    let summary_5xx = dispatch_notification_now(
        &integrations,
        h.state.config.server.public_url.as_deref(),
        alice_acc,
        alice_db.clone(),
        NotificationMessage {
            title: "Agent reply".to_string(),
            body: "Retry test".to_string(),
            deep_link_path: "/chat/geral".to_string(),
            event_type: "chat.agent_message".to_string(),
            entity_id: "msg-2".to_string(),
            outbox_id: None,
        },
    )
    .await;
    assert_eq!(summary_5xx.channel, DeliveryChannel::TelegramFallback);
    assert!(summary_5xx.fallback_sent);
    assert_eq!(mock_state.push_hits.lock().await.len(), 2); // initial + 1 retry
    assert_eq!(mock_state.tg_hits.lock().await.len(), 2);

    // 6. Scenario 1a: Push returns 410 Gone -> marks subscription expired -> Telegram fallback fires.
    mock_state.push_hits.lock().await.clear();
    mock_state.push_status.store(410, Ordering::SeqCst);
    let summary_410 = dispatch_notification_now(
        &integrations,
        h.state.config.server.public_url.as_deref(),
        alice_acc,
        alice_db.clone(),
        NotificationMessage {
            title: "Approval".to_string(),
            body: "Gone test".to_string(),
            deep_link_path: "/aprovacoes".to_string(),
            event_type: "approval.created".to_string(),
            entity_id: "app-2".to_string(),
            outbox_id: None,
        },
    )
    .await;
    assert_eq!(summary_410.channel, DeliveryChannel::TelegramFallback);
    assert_eq!(summary_410.push_expired, 1);
    assert_eq!(mock_state.push_hits.lock().await.len(), 1); // no retry on 410
    assert_eq!(mock_state.tg_hits.lock().await.len(), 3);

    // Verify subscription is now marked expired in DB and via notification status endpoint.
    let status_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/notifications/status")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status_resp.status(), StatusCode::OK);
    let status_json = body_json(status_resp).await;
    assert_eq!(status_json["active_subscriptions"], 0);
    assert_eq!(status_json["expired_subscriptions"], 1);
    assert_eq!(status_json["telegram_fallback_configured"], true);

    server.abort();
}

#[tokio::test]
async fn deadman_switch_ping_succeeds_against_local_monitor() {
    let pings = Arc::new(AtomicUsize::new(0));
    let pings_clone = Arc::clone(&pings);
    let monitor = Router::new().route(
        "/ping/career-hub",
        get(move || {
            let p = Arc::clone(&pings_clone);
            async move {
                p.fetch_add(1, Ordering::SeqCst);
                StatusCode::OK
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, monitor).await;
    });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let status = send_deadman_ping(&client, &format!("http://{addr}/ping/career-hub"))
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(pings.load(Ordering::SeqCst), 1);

    server.abort();
}

#[tokio::test]
async fn push_subscription_endpoint_rejects_http_and_private_hosts_by_default() {
    let h = TestHarness::new();
    let app = build_router(h.state.clone());
    let cookie = user_session_cookie(&h, &app, "alice", "alice").await;
    let (p256dh, auth) = generate_subscriber_keys();

    for endpoint in [
        "http://127.0.0.1:8787",
        "https://127.0.0.1:8787/push",
        "https://169.254.169.254/latest",
        "https://localhost/push",
        "https://[::1]/push",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/push/subscriptions")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "endpoint": endpoint,
                            "keys": {"p256dh": p256dh, "auth": auth}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{endpoint}");
    }
    assert!(
        h.state
            .account_db("alice")
            .unwrap()
            .list_push_subscriptions(false)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn telegram_bot_token_never_appears_in_stored_errors() {
    let tmp = tempfile::TempDir::new().unwrap();
    let token = "123456:SECRET-BOT-TOKEN-abcdef";
    let tg_token_path = tmp.path().join("tg.token");
    std::fs::write(&tg_token_path, format!("{token}\n")).unwrap();

    // Nothing listens on port 1, so the request fails at connect time with an
    // error whose Display would normally include the full `.../bot<token>/...` URL.
    let integrations = IntegrationsConfig {
        telegram_bot_token_file: Some(tg_token_path),
        telegram_api_base: Some("http://127.0.0.1:1".to_string()),
        ..Default::default()
    };
    let h = TestHarness::with_integrations(integrations.clone(), Some("100000001".to_string()));
    let db = h.state.account_db("alice").unwrap();
    let acc = h.state.config.account("alice").unwrap();
    let (_, outbox) = db
        .create_schedule(
            &serde_json::from_value(json!({
                "title": "Intro Call",
                "proposed_start": "2026-12-24T10:00:00Z",
                "proposed_end": "2026-12-24T10:30:00Z"
            }))
            .unwrap(),
            "tester",
        )
        .unwrap();

    let summary = dispatch_notification_now(
        &integrations,
        None,
        acc,
        db.clone(),
        NotificationMessage {
            title: "t".to_string(),
            body: "b".to_string(),
            deep_link_path: "/aprovacoes".to_string(),
            event_type: "approval.created".to_string(),
            entity_id: "e1".to_string(),
            outbox_id: Some(outbox.id.clone()),
        },
    )
    .await;
    assert_eq!(summary.channel, DeliveryChannel::Failed);
    let summary_err = summary.error.unwrap();
    assert!(!summary_err.contains("SECRET-BOT-TOKEN"), "{summary_err}");

    let stored = db
        .list_outbox(None, 10)
        .unwrap()
        .into_iter()
        .find(|e| e.id == outbox.id)
        .unwrap();
    let last_error = stored.last_error.expect("failure must be recorded");
    assert!(!last_error.contains("SECRET-BOT-TOKEN"), "{last_error}");
    assert!(!last_error.contains("/bot"), "{last_error}");
}

#[tokio::test]
async fn quiet_hours_suppress_non_critical_push_and_telegram() {
    use chrono::TimeZone;

    #[derive(Clone, Default)]
    struct Hits {
        push: Arc<AtomicUsize>,
        tg: Arc<AtomicUsize>,
    }
    let hits = Hits::default();
    let mock = Router::new()
        .route(
            "/push/sub-q",
            post(|AxumState(st): AxumState<Hits>| async move {
                st.push.fetch_add(1, Ordering::SeqCst);
                StatusCode::CREATED
            }),
        )
        .route(
            "/botq-token/sendMessage",
            post(|AxumState(st): AxumState<Hits>| async move {
                st.tg.fetch_add(1, Ordering::SeqCst);
                Json(json!({"ok": true}))
            }),
        )
        .with_state(hits.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock).await;
    });

    let tmp = tempfile::TempDir::new().unwrap();
    let (vapid_key_path, _) = VapidKeyPair::generate()
        .unwrap()
        .write_to_dir(tmp.path())
        .unwrap();
    let tg_token_path = tmp.path().join("tg.token");
    std::fs::write(&tg_token_path, "q-token\n").unwrap();
    let integrations = IntegrationsConfig {
        telegram_bot_token_file: Some(tg_token_path),
        telegram_api_base: Some(format!("http://{addr}")),
        vapid_private_key_file: Some(vapid_key_path),
        push_retry_delay_ms: Some(10),
        ..Default::default()
    };
    let h = TestHarness::with_integrations(integrations.clone(), Some("100000001".to_string()));
    let db = h.state.account_db("alice").unwrap();
    let acc = h.state.config.account("alice").unwrap();

    // Quiet 22:00-07:00 at UTC-3 => 01:00-10:00 UTC.
    let (p256dh, auth) = generate_subscriber_keys();
    db.upsert_push_subscription(&CreatePushSubscriptionRequest {
        endpoint: format!("http://{addr}/push/sub-q"),
        keys: PushSubscriptionKeys { p256dh, auth },
        device_label: None,
        preview_mode: None,
        quiet_hours_start: Some("22:00".to_string()),
        quiet_hours_end: Some("07:00".to_string()),
        quiet_hours_utc_offset_minutes: Some(-180),
    })
    .unwrap();

    let msg = |event_type: &str| NotificationMessage {
        title: "t".to_string(),
        body: "b".to_string(),
        deep_link_path: "/aprovacoes".to_string(),
        event_type: event_type.to_string(),
        entity_id: "e1".to_string(),
        outbox_id: None,
    };
    let night = chrono::Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
    let day = chrono::Utc
        .with_ymd_and_hms(2026, 12, 20, 15, 0, 0)
        .unwrap();

    let quiet = dispatch_notification_at(
        &integrations,
        None,
        acc,
        db.clone(),
        msg("approval.created"),
        night,
    )
    .await;
    assert_eq!(quiet.channel, DeliveryChannel::Skipped);
    assert_eq!(hits.push.load(Ordering::SeqCst), 0);
    assert_eq!(hits.tg.load(Ordering::SeqCst), 0);

    let critical = dispatch_notification_at(
        &integrations,
        None,
        acc,
        db.clone(),
        msg("alert.critical"),
        night,
    )
    .await;
    assert_eq!(critical.channel, DeliveryChannel::WebPush);
    assert_eq!(hits.push.load(Ordering::SeqCst), 1);

    let daytime = dispatch_notification_at(
        &integrations,
        None,
        acc,
        db.clone(),
        msg("approval.created"),
        day,
    )
    .await;
    assert_eq!(daytime.channel, DeliveryChannel::WebPush);
    assert_eq!(hits.push.load(Ordering::SeqCst), 2);
    assert_eq!(hits.tg.load(Ordering::SeqCst), 0);

    server.abort();
}
