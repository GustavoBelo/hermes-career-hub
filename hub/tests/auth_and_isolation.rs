mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, hash_password, sha256_hex};

use common::{TestHarness, body_json, extract_cookie_pair, user_session_cookie};

#[tokio::test]
async fn healthz_is_unauthenticated() {
    let h = TestHarness::new();
    let app = build_router(h.state.clone());

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert_eq!(json["status"], "ok");
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn auth_login_cookie_logout_and_rate_limit() {
    let h = TestHarness::new();
    let pw_hash = hash_password("correct-horse-battery-staple").unwrap();
    h.state
        .hub_db
        .create_user("alice_user", &pw_hash, "alice", "member")
        .unwrap();

    let app = build_router(h.state.clone());

    // 1. Wrong password returns 401.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "192.0.2.10")
                .body(Body::from(
                    json!({"username": "alice_user", "password": "wrong"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Valid login sets HttpOnly SameSite=Lax Secure cookie.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "192.0.2.11")
                .body(Body::from(
                    json!({"username": "alice_user", "password": "correct-horse-battery-staple"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Secure"));
    let cookie_pair = extract_cookie_pair(&set_cookie);

    // 3. /api/v1/auth/me works with session cookie.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let me = body_json(resp).await;
    assert_eq!(me["account_id"], "alice");
    assert_eq!(me["actor"], "alice_user");
    assert_eq!(me["kind"], "user");

    // 4. Logout revokes session.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/logout")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 5. Reusing revoked cookie returns 401.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 6. Rate limiting triggers 429 after max attempts (configured as 5).
    for _ in 0..5 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-forwarded-for", "192.0.2.99")
                    .body(Body::from(
                        json!({"username": "alice_user", "password": "bad"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    let blocked = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "192.0.2.99")
                .body(Body::from(
                    json!({"username": "alice_user", "password": "correct-horse-battery-staple"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn strict_multi_user_isolation_between_alice_and_bob() {
    let h = TestHarness::new();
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

    // Write a dossier inside alice's repo_root.
    let dossier_dir = h.alice_repo.join("vagas/acme-rust");
    std::fs::create_dir_all(&dossier_dir).unwrap();
    std::fs::write(dossier_dir.join("_dossie.md"), "# Acme - Rust Engineer\n").unwrap();

    let app = build_router(h.state.clone());

    // Alice creates a job, an approval, and a schedule.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/jobs")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "company": "Acme Corp",
                        "title": "Staff Rust Engineer",
                        "dossier_path": "vagas/acme-rust/_dossie.md"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let job_id = body_json(resp).await["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/approvals")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "job_id": job_id,
                        "gate": "prepare",
                        "payload": {"summary": "Alice confidential summary"}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let app_body = body_json(resp).await;
    let approval_id = app_body["approval"]["id"].as_str().unwrap().to_string();
    let revision_id = app_body["approval"]["revision_id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/schedules")
                .header(header::AUTHORIZATION, format!("Bearer {alice_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "job_id": job_id,
                        "title": "Acme Tech Screen",
                        "proposed_start": "2026-12-22T15:00:00Z",
                        "proposed_end": "2026-12-22T16:00:00Z"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let schedule_id = body_json(resp).await["schedule"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Bob lists jobs, approvals, schedules, outbox: all must be empty.
    for path in [
        "/api/v1/jobs",
        "/api/v1/approvals",
        "/api/v1/schedules",
        "/api/v1/outbox",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "path {path}");
        let body: Value = body_json(resp).await;
        let arr = body
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .as_array()
            .unwrap();
        assert!(arr.is_empty(), "bob saw alice data at {path}: {body}");
    }

    // Bob targeting Alice's IDs must receive 404.
    let cross_requests = [
        (Method::GET, format!("/api/v1/jobs/{job_id}"), None),
        (
            Method::PUT,
            format!("/api/v1/jobs/{job_id}"),
            Some(json!({"title": "Tampered"})),
        ),
        (Method::DELETE, format!("/api/v1/jobs/{job_id}"), None),
        (
            Method::POST,
            format!("/api/v1/jobs/{job_id}/stage"),
            Some(json!({"stage": "rejected"})),
        ),
        (Method::GET, format!("/api/v1/jobs/{job_id}/dossier"), None),
        (
            Method::POST,
            format!("/api/v1/approvals/{approval_id}/decide"),
            Some(json!({"revision_id": revision_id, "decision": "rejected"})),
        ),
        (
            Method::POST,
            format!("/api/v1/schedules/{schedule_id}/status"),
            Some(json!({"status": "canceled", "calendar_agent_status": "canceled"})),
        ),
    ];

    // Human-only endpoints (delete, decide) need Bob's user session to reach the 404 path.
    let bob_cookie = user_session_cookie(&h, &app, "bob", "bob").await;
    for (method, uri, body_opt) in cross_requests {
        let human_only = method == Method::DELETE || uri.ends_with("/decide");
        let mut builder = Request::builder().method(method.clone()).uri(&uri);
        builder = if human_only {
            builder.header(header::COOKIE, &bob_cookie)
        } else {
            builder.header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
        };
        let body = if let Some(val) = body_opt {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(val.to_string())
        } else {
            Body::empty()
        };
        let resp = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "bob cross-account {method} {uri} should return 404"
        );
    }

    // Explicit cross-account header or query param must return 403 Forbidden.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/jobs")
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .header("x-account-id", "alice")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/jobs?account_id=alice")
                .header(header::AUTHORIZATION, format!("Bearer {bob_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn static_spa_fallback_does_not_shadow_api_404() {
    let h = TestHarness::new();
    std::fs::create_dir_all(&h.static_dir).unwrap();
    std::fs::write(h.static_dir.join("index.html"), "<html>SPA</html>").unwrap();
    std::fs::write(h.static_dir.join("app.js"), "console.log('ok');").unwrap();

    let app = build_router(h.state.clone());

    // Direct asset
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/app.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // SPA route falls back to index.html
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/approvals/123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Unknown API route stays JSON 404
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let body = body_json(resp).await;
    assert!(body["error"].as_str().unwrap().contains("not found"));
}

#[tokio::test]
async fn auth_me_exposes_account_features_per_account() {
    let h = TestHarness::new();
    let app = build_router(h.state.clone());
    let alice_cookie = user_session_cookie(&h, &app, "alice_user", "alice").await;
    let bob_cookie = user_session_cookie(&h, &app, "bob_user", "bob").await;

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let alice_me = body_json(resp).await;
    assert_eq!(alice_me["account_id"], "alice");
    assert_eq!(alice_me["features"]["radio"], true);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &bob_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bob_me = body_json(resp).await;
    assert_eq!(bob_me["account_id"], "bob");
    assert_eq!(bob_me["features"]["radio"], false);
}

#[tokio::test]
async fn auth_sessions_list_and_revoke_enforces_ownership_and_hides_tokens() {
    let h = TestHarness::new();
    let pw_hash = hash_password("session-test-secret").unwrap();
    h.state
        .hub_db
        .create_user("alice_user", &pw_hash, "alice", "member")
        .unwrap();
    h.state
        .hub_db
        .create_user("bob_user", &pw_hash, "bob", "member")
        .unwrap();
    let app = build_router(h.state.clone());

    let login = |username: &str, ua: &str| {
        let app = app.clone();
        let username = username.to_string();
        let ua = ua.to_string();
        async move {
            let resp = app
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/api/v1/auth/login")
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::USER_AGENT, ua)
                        .body(Body::from(
                            json!({"username": username, "password": "session-test-secret"})
                                .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let set_cookie = resp
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            extract_cookie_pair(&set_cookie)
        }
    };

    let alice_s1 = login("alice_user", "Browser-One").await;
    let alice_s2 = login("alice_user", "Browser-Two").await;
    let bob_s1 = login("bob_user", "Bob-Browser").await;

    // Listing sessions as alice_s2 returns both alice sessions, marks s2 current, and leaks no tokens.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/sessions")
                .header(header::COOKIE, &alice_s2)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let sessions = body["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let raw_serialized = body.to_string();
    assert!(!raw_serialized.contains("token_hash"));
    assert!(!raw_serialized.contains(alice_s1.split('=').nth(1).unwrap()));
    assert!(!raw_serialized.contains(alice_s2.split('=').nth(1).unwrap()));

    let current_sessions: Vec<&Value> = sessions
        .iter()
        .filter(|s| s["current"] == true && s["is_current"] == true)
        .collect();
    assert_eq!(current_sessions.len(), 1);
    assert_eq!(current_sessions[0]["user_agent"], "Browser-Two");

    let other_session = sessions
        .iter()
        .find(|s| s["user_agent"] == "Browser-One")
        .unwrap();
    assert_eq!(other_session["current"], false);
    assert_eq!(other_session["is_current"], false);
    let other_session_id = other_session["id"].as_str().unwrap().to_string();

    // Bob cannot revoke Alice's session (404).
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/auth/sessions/{other_session_id}"))
                .header(header::COOKIE, &bob_s1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Alice revokes her own other session (204).
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/auth/sessions/{other_session_id}"))
                .header(header::COOKIE, &alice_s2)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // Revoked session is rejected on subsequent calls.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &alice_s1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Only 1 active session remains for Alice.
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/sessions")
                .header(header::COOKIE, &alice_s2)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let remaining = body_json(resp).await;
    assert_eq!(remaining["sessions"].as_array().unwrap().len(), 1);
}
