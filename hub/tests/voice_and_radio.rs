mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::extract::Path as AxumPath;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::json;
use tokio::net::TcpListener;
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, sha256_hex};
use career_hub::voice::verify_livekit_token;

use crate::common::{TestHarness, body_json, user_session_cookie};

#[tokio::test]
async fn voice_livekit_token_settings_and_gateway_bridge_lifecycle() {
    let sessions_created = Arc::new(AtomicUsize::new(0));
    let sessions_closed = Arc::new(AtomicUsize::new(0));
    let sc = Arc::clone(&sessions_created);
    let sd = Arc::clone(&sessions_closed);

    let mock_gateway = Router::new()
        .route(
            "/v1/voice/status",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer gw_alice_secret" {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "unauthorized" })),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "active_engine": "gemini-live",
                        "tiers": ["vertex", "ai-studio", "codex", "local-cascade"],
                        "gemini_credit_status": "ok"
                    })),
                )
            }),
        )
        .route(
            "/v1/sessions",
            post(move |headers: HeaderMap| {
                let sc = Arc::clone(&sc);
                async move {
                    let auth = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert_eq!(auth, "Bearer gw_alice_secret");
                    sc.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::CREATED,
                        Json(json!({
                            "session_id": "sess_mock_001",
                            "channel": "voice-hub",
                            "agent": "career-agent",
                            "status": "active"
                        })),
                    )
                }
            }),
        )
        .route(
            "/v1/sessions/{id}",
            delete(move |AxumPath(id): AxumPath<String>| {
                let sd = Arc::clone(&sd);
                async move {
                    assert_eq!(id, "sess_mock_001");
                    sd.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        Json(json!({ "session_id": id, "status": "closed" })),
                    )
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_addr = listener.local_addr().unwrap();
    let gw_server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_gateway).await;
    });

    let h = TestHarness::with_customizer(|cfg| {
        cfg.integrations.agenttalk_gateway_url = Some(format!("http://{gw_addr}"));
        cfg.integrations.livekit_url = Some("ws://127.0.0.1:7880".to_string());
        cfg.integrations.livekit_public_url =
            Some("wss://hub.example.ts.net:8443/livekit".to_string());
        cfg.integrations.livekit_api_key = Some("lk_dev_key".to_string());
        cfg.integrations.livekit_api_secret = Some("lk_super_secret_key_for_tests".to_string());
        cfg.accounts[0].agenttalk_token = Some("gw_alice_secret".to_string());
    });

    let alice_tok = generate_secret_token("cht_");
    let bob_tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&alice_tok), "alice", "career-agent")
        .unwrap();
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&bob_tok), "bob", "career-agent-partner")
        .unwrap();
    let app = build_router(h.state.clone());
    let alice_cookie = user_session_cookie(&h, &app, "alice", "alice").await;

    // 1. Update per-user and per-device voice settings (human-only).
    let resp_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/voice/settings")
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "engine_preference": "local-cascade",
                        "default_language": "en-us",
                        "auto_tts": true,
                        "device_id": "iphone-pwa",
                        "stt_location": "omarchy"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_put.status(), StatusCode::OK);
    let settings_body = body_json(resp_put).await;
    assert_eq!(
        settings_body["user_settings"]["engine_preference"],
        "local-cascade"
    );
    assert_eq!(settings_body["device_settings"]["stt_location"], "omarchy");

    // 2. Voice status proxies agenttalk-gateway status and includes settings & bridge kind.
    let resp_status = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/voice/status?device_id=iphone-pwa")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_status.status(), StatusCode::OK);
    let st_json = body_json(resp_status).await;
    assert_eq!(st_json["gateway_online"], true);
    assert_eq!(st_json["gateway_status"]["active_engine"], "gemini-live");
    assert_eq!(st_json["bridge_transport"], "stub_webrtc");
    assert_eq!(st_json["device_settings"]["stt_location"], "omarchy");

    // 3. Mint LiveKit JWT and verify signature & room scoping; Bob is blocked from Alice's room.
    let resp_tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/voice/token")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_tok.status(), StatusCode::OK);
    let tok_json = body_json(resp_tok).await;
    let room_name = tok_json["room_name"].as_str().unwrap().to_string();
    assert!(room_name.starts_with("call_alice_"));
    let jwt = tok_json["token"].as_str().unwrap();
    let claims = verify_livekit_token(jwt, "lk_super_secret_key_for_tests").unwrap();
    assert_eq!(claims.iss, "lk_dev_key");
    assert_eq!(claims.video.room, room_name);
    assert!(claims.video.room_join);

    let resp_cross = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/voice/token")
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "room_name": room_name }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_cross.status(), StatusCode::FORBIDDEN);

    // 4. Start a voice call -> creates gateway session, starts stub bridge, returns LiveKit JWT + live WS URL.
    let resp_call = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/voice/calls")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "thread_id": "geral",
                        "device_id": "iphone-pwa"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_call.status(), StatusCode::CREATED);
    let call_json = body_json(resp_call).await;
    let call_id = call_json["call"]["id"].as_str().unwrap().to_string();
    assert_eq!(call_json["call"]["engine_preference"], "local-cascade");
    assert_eq!(call_json["call"]["stt_location"], "omarchy");
    assert_eq!(call_json["call"]["gateway_session_id"], "sess_mock_001");
    assert!(call_json["gateway_live_ws_url"].as_str().unwrap().contains(
        "/v1/sessions/sess_mock_001/live?engine=local-cascade&output_rate=24000&language=en-us"
    ));
    assert_eq!(call_json["bridge"]["transport_kind"], "stub_webrtc");
    assert_eq!(h.state.voice_bridge.active_sessions(), 1);
    assert_eq!(sessions_created.load(Ordering::SeqCst), 1);

    // 5. End voice call -> closes gateway session and stops bridge.
    let resp_end = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/voice/calls/{call_id}/end"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_end.status(), StatusCode::OK);
    assert_eq!(body_json(resp_end).await["call"]["status"], "ended");
    assert_eq!(h.state.voice_bridge.active_sessions(), 0);
    assert_eq!(sessions_closed.load(Ordering::SeqCst), 1);

    gw_server.abort();
}

#[tokio::test]
async fn voice_notes_upload_transcribe_link_message_and_isolate() {
    let mock_whisper = Router::new().route(
        "/inference",
        post(|body: axum::body::Bytes| async move {
            let text = String::from_utf8_lossy(&body);
            assert!(text.contains("OggS-fake-opus-audio"));
            (
                StatusCode::OK,
                Json(json!({ "text": "Prepare my interview questions for Acme." })),
            )
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stt_addr = listener.local_addr().unwrap();
    let stt_server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_whisper).await;
    });

    let h = TestHarness::with_customizer(|cfg| {
        cfg.integrations.whisper_stt_url = Some(format!("http://{stt_addr}/inference"));
    });
    let alice_tok = generate_secret_token("cht_");
    let bob_tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&alice_tok), "alice", "career-agent")
        .unwrap();
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&bob_tok), "bob", "career-agent-partner")
        .unwrap();
    let app = build_router(h.state.clone());

    let boundary = "----TestBoundary123";
    let multipart_body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"thread_id\"\r\n\r\n\
         geral\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"language\"\r\n\r\n\
         en\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"note.opus\"\r\n\
         Content-Type: audio/ogg\r\n\r\n\
         OggS-fake-opus-audio\r\n\
         --{boundary}--\r\n"
    );

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/voice-notes")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    let note_id = body["voice_note"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["voice_note"]["stt_status"], "completed");
    assert_eq!(
        body["voice_note"]["transcript"],
        "Prepare my interview questions for Acme."
    );
    assert_eq!(body["message"]["content_type"], "voice_note");
    assert_eq!(body["message"]["voice_note_id"], note_id);
    assert_eq!(
        body["message"]["content"],
        "Prepare my interview questions for Acme."
    );

    // Stored under Alice's isolated media directory.
    let stored = h
        .config
        .account_media_dir("alice")
        .join(body["voice_note"]["storage_rel_path"].as_str().unwrap());
    assert!(stored.is_file());

    // Transcript is searchable via FTS5.
    let search_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/search?q=interview")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(search_resp).await["hits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Audio playback succeeds for Alice and returns 404 for Bob.
    let audio_alice = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/voice-notes/{note_id}/audio"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(audio_alice.status(), StatusCode::OK);
    let audio_bytes = audio_alice.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&audio_bytes[..], b"OggS-fake-opus-audio");

    let audio_bob = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/voice-notes/{note_id}/audio"))
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(audio_bob.status(), StatusCode::NOT_FOUND);

    stt_server.abort();
}

#[tokio::test]
async fn radio_lists_episodes_and_streams_http_range_206_and_416() {
    let radio_tmp = tempfile::TempDir::new().unwrap();
    let payload: Vec<u8> = (0u8..100u8).collect();
    std::fs::write(radio_tmp.path().join("ep-2026-12-17.mp3"), &payload).unwrap();
    std::fs::write(
        radio_tmp.path().join("ep-2026-12-17.json"),
        serde_json::to_string(&json!({
            "title": "Morning Tech Brief",
            "description": "Daily digest",
            "published_at": "2026-12-17T07:00:00Z",
            "duration_secs": 420.5,
            "chapters": [{"start": 0, "title": "Intro"}]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(radio_tmp.path().join("ep-2026-12-17.vtt"), "WEBVTT\n\n").unwrap();

    let radio_path = radio_tmp.path().to_path_buf();
    let h = TestHarness::with_customizer(|cfg| {
        cfg.integrations.radio_dir = Some(radio_path.clone());
    });
    let alice_tok = generate_secret_token("cht_");
    let bob_tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&alice_tok), "alice", "career-agent")
        .unwrap();
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&bob_tok), "bob", "career-agent-partner")
        .unwrap();
    let app = build_router(h.state.clone());

    // 1. Alice (features.radio = true) sees the episode with sidecar metadata.
    let resp_list = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/radio/episodes")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_list.status(), StatusCode::OK);
    let list_json = body_json(resp_list).await;
    let eps = list_json["episodes"].as_array().unwrap();
    assert_eq!(eps.len(), 1);
    assert_eq!(eps[0]["id"], "ep-2026-12-17");
    assert_eq!(eps[0]["title"], "Morning Tech Brief");
    assert_eq!(eps[0]["has_vtt"], true);
    assert_eq!(eps[0]["size_bytes"], 100);

    // 2. Bob (features.radio = false) receives 403 Forbidden.
    let resp_bob = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/radio/episodes")
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_bob.status(), StatusCode::FORBIDDEN);

    // 3. HTTP Range valid request -> 206 Partial Content with exact bytes.
    let resp_206 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/radio/episodes/ep-2026-12-17/stream")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::RANGE, "bytes=10-19")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_206.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp_206.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 10-19/100"
    );
    assert_eq!(
        resp_206.headers().get(header::CONTENT_LENGTH).unwrap(),
        "10"
    );
    let slice = resp_206.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&slice[..], &payload[10..20]);

    // 4. Out-of-bounds Range -> 416 Range Not Satisfiable.
    let resp_416 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/radio/episodes/ep-2026-12-17/stream")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::RANGE, "bytes=500-600")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_416.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        resp_416.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes */100"
    );

    // 5. Malformed Range -> 416 Range Not Satisfiable.
    let resp_416_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/radio/episodes/ep-2026-12-17/stream")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::RANGE, "bytes=50-10")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_416_bad.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // 6. Save and read playback position.
    let resp_pb = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/radio/episodes/ep-2026-12-17/playback")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "position_secs": 123.5, "completed": false }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_pb.status(), StatusCode::OK);
    assert_eq!(body_json(resp_pb).await["playback"]["position_secs"], 123.5);
}
