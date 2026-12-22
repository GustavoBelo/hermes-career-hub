mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::json;
use tokio::net::TcpListener;
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, hash_password, sha256_hex};

use crate::common::{TestHarness, body_json, extract_cookie_pair, user_session_cookie};

async fn login_cookie(app: &axum::Router, username: &str, password: &str) -> String {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "username": username, "password": password }).to_string(),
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
        .unwrap();
    extract_cookie_pair(set_cookie)
}

#[tokio::test]
async fn chat_threads_fts5_isolation_and_config_hashed_agent_token() {
    let alice_cfg_token = generate_secret_token("cht_cfg_");
    let alice_cfg_hash = sha256_hex(&alice_cfg_token);

    let h = TestHarness::with_customizer(|cfg| {
        cfg.accounts[0].agent_token_hash = Some(alice_cfg_hash.clone());
    });

    h.state
        .hub_db
        .create_user(
            "alice",
            &hash_password("pass-alice").unwrap(),
            "alice",
            "member",
        )
        .unwrap();
    h.state
        .hub_db
        .create_user("bob", &hash_password("pass-bob").unwrap(), "bob", "member")
        .unwrap();

    let app = build_router(h.state.clone());
    let alice_cookie = login_cookie(&app, "alice", "pass-alice").await;
    let bob_cookie = login_cookie(&app, "bob", "pass-bob").await;

    // 1. Default `geral` thread exists automatically per account.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/threads")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let threads = body["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0]["slug"], "geral");

    // 2. Create a job and 1:1 job thread; calling twice returns the same thread.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/jobs")
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "company": "Acme Corp", "title": "Staff Rust Engineer" }).to_string(),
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
                .uri("/api/v1/chat/threads")
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "job_id": job_id }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let thread_id = body_json(resp).await["thread"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp_dup = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/chat/threads")
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "job_id": job_id }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_dup.status(), StatusCode::OK);
    assert_eq!(body_json(resp_dup).await["thread"]["id"], thread_id);

    // 3. User posts a message; it lands in platform inbox for the agent.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/chat/threads/{thread_id}/messages"))
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "content": "Please prepare a tailored Kubernetes and Rust summary.",
                        "client_message_id": "msg-client-1"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // Regular user session cannot call platform outbound or inbox endpoints.
    let resp_forbid = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/platform/outbound")
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "thread_id": thread_id, "content": "spoof" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_forbid.status(), StatusCode::FORBIDDEN);

    // 4. Platform plugin authenticates via config-hashed per-agent token.
    let resp_inbox = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/platform/inbox")
                .header(header::AUTHORIZATION, format!("Bearer {alice_cfg_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_inbox.status(), StatusCode::OK);
    let inbox_events = body_json(resp_inbox).await["events"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(inbox_events.len(), 1);
    assert_eq!(inbox_events[0]["event_type"], "chat.user_message");
    let event_id = inbox_events[0]["id"].as_str().unwrap().to_string();

    // Agent posts reply back via /api/v1/platform/outbound.
    let resp_reply = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/platform/outbound")
                .header(header::AUTHORIZATION, format!("Bearer {alice_cfg_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "thread_id": thread_id,
                        "content": "Drafted your Kubernetes + Rust executive summary.",
                        "client_message_id": "reply-1"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_reply.status(), StatusCode::CREATED);

    // Ack inbox event.
    let resp_ack = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/platform/inbox/{event_id}/ack"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_cfg_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ack.status(), StatusCode::OK);

    // 5. FTS5 search finds Alice's messages, and Bob sees 0 hits.
    let resp_search_alice = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/search?q=Kubernetes")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_search_alice.status(), StatusCode::OK);
    let alice_hits = body_json(resp_search_alice).await["hits"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(alice_hits.len(), 2);

    let resp_search_bob = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/search?q=Kubernetes")
                .header(header::COOKIE, &bob_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_search_bob.status(), StatusCode::OK);
    assert_eq!(
        body_json(resp_search_bob).await["hits"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // 6. Read state clears unread count on thread.
    let resp_read = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/chat/threads/{thread_id}/read"))
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_read.status(), StatusCode::OK);

    let resp_thread = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/chat/threads/{thread_id}"))
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(resp_thread).await["thread"]["unread_count"], 0);
}

#[tokio::test]
async fn chat_sse_streams_live_agent_replies() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    h.state
        .hub_db
        .create_user(
            "alice",
            &hash_password("pass-alice").unwrap(),
            "alice",
            "member",
        )
        .unwrap();

    let app = build_router(h.state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let base = format!("http://{addr}");

    // Login to get session cookie.
    let login_resp = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "alice", "password": "pass-alice" }))
        .send()
        .await
        .unwrap();
    let cookie = extract_cookie_pair(
        login_resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );

    // Open SSE stream for `geral`.
    let mut sse_resp = client
        .get(format!("{base}/api/v1/chat/stream?thread_id=geral"))
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);

    // Read initial ready frame.
    let first_chunk = tokio::time::timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_text = String::from_utf8_lossy(&first_chunk);
    assert!(first_text.contains("event: ready"), "got: {first_text}");

    // Agent posts a live reply into `geral`.
    let reply_resp = client
        .post(format!("{base}/api/v1/platform/outbound"))
        .header(header::AUTHORIZATION, format!("Bearer {tok}"))
        .json(&json!({
            "channel": "geral",
            "content": "Live SSE greeting from agent"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reply_resp.status(), StatusCode::CREATED);

    // SSE client receives `event: chat.message` with the reply.
    let second_chunk = tokio::time::timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let second_text = String::from_utf8_lossy(&second_chunk);
    assert!(
        second_text.contains("event: chat.message")
            && second_text.contains("Live SSE greeting from agent"),
        "got: {second_text}"
    );

    server.abort();
}

#[tokio::test]
async fn a_message_in_a_job_chat_tells_the_agent_which_job() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());
    let cookie = user_session_cookie(&h, &app, "alice", "alice").await;
    let call = |method: Method, uri: String, body: serde_json::Value, as_user: bool| {
        let auth = if as_user {
            (header::COOKIE, cookie.clone())
        } else {
            (header::AUTHORIZATION, format!("Bearer {tok}"))
        };
        app.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(auth.0, auth.1)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };

    let job =
        json!({"company": "Northwind", "title": "Engineer", "external_key": "jobs/northwind.md"});
    let resp = call(Method::POST, "/api/v1/jobs".into(), job.clone(), false).await;
    let job_id = body_json(resp.unwrap()).await["job"]["id"].clone();
    let question = json!({"job_id": job_id, "content": "Expected salary?"});
    let resp = call(
        Method::POST,
        "/api/v1/platform/outbound".into(),
        question,
        false,
    )
    .await;
    assert!(resp.unwrap().status().is_success());

    let resp = call(Method::GET, "/api/v1/chat/threads".into(), json!({}), true).await;
    let threads = body_json(resp.unwrap()).await["threads"].clone();
    let threads = threads.as_array().unwrap();
    let thread = threads.iter().find(|t| t["job_id"] == job_id).unwrap();
    let uri = format!(
        "/api/v1/chat/threads/{}/messages",
        thread["id"].as_str().unwrap()
    );
    let resp = call(Method::POST, uri, json!({"content": "70k"}), true).await;
    assert!(resp.unwrap().status().is_success());

    let resp = call(
        Method::GET,
        "/api/v1/platform/inbox".into(),
        json!({}),
        false,
    )
    .await;
    let inbox = body_json(resp.unwrap()).await;
    assert_eq!(inbox["events"][0]["payload_json"]["content"], "70k");
    assert_eq!(inbox["events"][0]["payload_json"]["job"], job);
}
