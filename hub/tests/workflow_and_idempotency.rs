mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use tower::ServiceExt;

use career_hub::api::build_router;
use career_hub::auth::{generate_secret_token, sha256_hex};
use career_hub::config::IntegrationsConfig;

use common::{TestHarness, body_json, user_session_cookie};

#[tokio::test]
async fn approval_idempotency_and_anti_double_trigger() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());
    let cookie = user_session_cookie(&h, &app, "alice", "alice").await;

    // Create a job.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/jobs")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"company": "Northwind", "title": "Principal Engineer"}).to_string(),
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

    // Create Gate 2 approval with 4-tab payload.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/approvals")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "job_id": job_id,
                        "gate": "submit",
                        "payload": {
                            "summary": "Final submission package",
                            "cv": "cv-tailored.pdf",
                            "letter": "Dear hiring team...",
                            "form_answers": {"relocation": "remote"}
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = body_json(resp).await;
    let approval_id = created["approval"]["id"].as_str().unwrap().to_string();
    let revision_id = created["approval"]["revision_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(created["approval"]["status"], "pending");
    assert_eq!(created["approval"]["payload_json"]["cv"], "cv-tailored.pdf");

    // 0. Gate 2 is human-only: the agent bearer token that created it gets 403.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/approvals/{approval_id}/decide"))
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"revision_id": revision_id, "decision": "approved"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 1. Mismatched revision_id -> 409 Conflict.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/approvals/{approval_id}/decide"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revision_id": "rev_stale_mismatch",
                        "decision": "approved"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // 2. First valid decide -> 200 OK.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/approvals/{approval_id}/decide"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revision_id": revision_id,
                        "decision": "approved",
                        "decision_note": "Looks great"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let decided = body_json(resp).await;
    assert_eq!(decided["approval"]["status"], "approved");
    assert_eq!(decided["approval"]["decision_note"], "Looks great");
    assert!(decided["approval"]["decided_at"].as_str().is_some());

    // 3. Second decide on the same approval -> 409 Conflict (double-submit impossible).
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/approvals/{approval_id}/decide"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "revision_id": revision_id,
                        "decision": "approved"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // 4. Verify outbox has exactly ONE `approval.decided` entry.
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/outbox?status=pending")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let outbox = body_json(resp).await;
    let decided_events: Vec<&Value> = outbox["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event_type"] == "approval.decided")
        .collect();
    assert_eq!(decided_events.len(), 1);
    assert_eq!(decided_events[0]["entity_id"], approval_id);
}

#[tokio::test]
async fn schedule_handoff_outbox_ack_and_dashboard_summary() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());

    // Create a job and advance its stage.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/jobs")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"company": "Contoso", "title": "Systems Engineer", "stage": "applied"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let job_id = body_json(resp).await["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/jobs/{job_id}/stage"))
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"stage": "interview", "reason": "passed screening"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Propose interview schedule for calendar-agent handoff.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/schedules")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "job_id": job_id,
                        "title": "System Design Round",
                        "proposed_start": "2026-12-23T14:00:00Z",
                        "proposed_end": "2026-12-23T15:00:00Z",
                        "timezone": "UTC"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let schedule = body_json(resp).await["schedule"].clone();
    let schedule_id = schedule["id"].as_str().unwrap().to_string();
    assert_eq!(schedule["status"], "proposed");
    assert_eq!(schedule["calendar_agent_status"], "pending_handoff");

    // Calendar-agent reports conflict with alternatives, then confirms booking.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/schedules/{schedule_id}/status"))
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "status": "rescheduled",
                        "calendar_agent_status": "conflict",
                        "conflict_alternatives_json": [
                            {"start": "2026-12-23T16:00:00Z", "end": "2026-12-23T17:00:00Z"}
                        ]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/schedules/{schedule_id}/status"))
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "status": "confirmed",
                        "calendar_agent_status": "booked",
                        "proposed_start": "2026-12-23T16:00:00Z",
                        "proposed_end": "2026-12-23T17:00:00Z",
                        "external_event_id": "cal_evt_999"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let confirmed = body_json(resp).await["schedule"].clone();
    assert_eq!(confirmed["status"], "confirmed");
    assert_eq!(confirmed["external_event_id"], "cal_evt_999");

    // Poll outbox and ack every event.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/outbox?status=pending")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let events = body_json(resp).await["events"].as_array().unwrap().clone();
    assert!(events.len() >= 3);
    for evt in &events {
        let eid = evt["id"].as_str().unwrap();
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/v1/outbox/{eid}/ack"))
                    .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    // Dashboard summary reflects stage, schedules, and zero pending outbox.
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/dashboard/summary")
                .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let summary = body_json(resp).await;
    assert_eq!(summary["total_jobs"], 1);
    assert_eq!(summary["jobs_by_stage"]["interview"], 1);
    assert_eq!(summary["upcoming_schedules"], 1);
    assert_eq!(summary["pending_outbox"], 0);
}

#[tokio::test]
async fn optional_telegram_fallback_webhook_delivers_when_configured() {
    let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let received_clone = received.clone();

    let mock_tg = Router::new().route(
        "/botmock-token-123/sendMessage",
        post(move |Json(payload): Json<Value>| {
            let store = received_clone.clone();
            async move {
                store.lock().unwrap().push(payload);
                (StatusCode::OK, Json(json!({"ok": true})))
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_tg).await;
    });

    let tmp_secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp_secret.path(), "mock-token-123\n").unwrap();

    let integrations = IntegrationsConfig {
        telegram_bot_token_file: Some(tmp_secret.path().to_path_buf()),
        telegram_api_base: Some(format!("http://{addr}")),
        ..Default::default()
    };
    let h = TestHarness::with_integrations(integrations, Some("100000001".to_string()));
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());

    let post = |uri: &str, body: Value| {
        Request::builder()
            .method(Method::POST)
            .uri(uri.to_string())
            .header(header::AUTHORIZATION, format!("Bearer {tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };

    let resp = app
        .clone()
        .oneshot(post(
            "/api/v1/jobs",
            json!({"company": "Contoso", "title": "Engineer"}),
        ))
        .await
        .unwrap();
    let job_id = body_json(resp).await["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Routine events (stage move, schedule proposal) must not notify.
    let resp = app
        .clone()
        .oneshot(post(
            &format!("/api/v1/jobs/{job_id}/stage"),
            json!({"stage": "applied"}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = app
        .clone()
        .oneshot(post(
            "/api/v1/schedules",
            json!({
                "title": "Intro Call",
                "proposed_start": "2026-12-24T10:00:00Z",
                "proposed_end": "2026-12-24T10:30:00Z"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(received.lock().unwrap().is_empty());

    // Neither must a card the agent marks as already announced elsewhere.
    let resp = app
        .clone()
        .oneshot(post(
            "/api/v1/approvals",
            json!({"job_id": job_id, "gate": "prepare", "silent": true}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(received.lock().unwrap().is_empty());

    // A new approval is a priority event: Telegram fires with a working deep link.
    let resp = app
        .oneshot(post(
            "/api/v1/approvals",
            json!({"job_id": job_id, "gate": "submit"}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // Wait briefly for the async fallback webhook task.
    for _ in 0..30 {
        if !received.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let msgs = received.lock().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["chat_id"], "100000001");
    let text = msgs[0]["text"].as_str().unwrap();
    assert!(text.starts_with("Enviar a candidatura?\nContoso · Engineer\n"));
    assert!(text.contains("approval.created"));
    assert!(text.contains("https://hub.example.ts.net:8443/aprovacoes"));

    server_handle.abort();
}

#[tokio::test]
async fn new_revision_supersedes_pending_and_creation_is_idempotent() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());
    let cookie = user_session_cookie(&h, &app, "alice", "alice").await;

    let post = |uri: &str, body: Value, auth: Option<&str>| {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri(uri.to_string())
            .header(header::CONTENT_TYPE, "application/json");
        b = match auth {
            Some(c) => b.header(header::COOKIE, c.to_string()),
            None => b.header(header::AUTHORIZATION, format!("Bearer {tok}")),
        };
        b.body(Body::from(body.to_string())).unwrap()
    };

    let resp = app
        .clone()
        .oneshot(post(
            "/api/v1/jobs",
            json!({"company": "Northwind", "title": "Staff Engineer"}),
            None,
        ))
        .await
        .unwrap();
    let job_id = body_json(resp).await["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Rev. 1, created by the agent; a spoofed authored_by in the payload is overwritten.
    let rev1_req = json!({
        "job_id": job_id, "gate": "submit", "revision_id": "rev-client-1",
        "payload": {"summary": "v1", "authored_by": "human"}
    });
    let resp = app
        .clone()
        .oneshot(post("/api/v1/approvals", rev1_req.clone(), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let rev1 = body_json(resp).await["approval"].clone();
    assert_eq!(rev1["revision_number"], 1);
    assert_eq!(rev1["payload_json"]["authored_by"], "agent");

    // Retrying the same revision_id returns the same row without a new outbox event.
    let resp = app
        .clone()
        .oneshot(post("/api/v1/approvals", rev1_req, None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let again = body_json(resp).await["approval"].clone();
    assert_eq!(again["id"], rev1["id"]);
    let created_events = h
        .state
        .account_db("alice")
        .unwrap()
        .list_outbox(None, 100)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "approval.created")
        .count();
    assert_eq!(created_events, 1);

    // The human edit creates Rev. 2 and supersedes Rev. 1.
    let resp = app
        .clone()
        .oneshot(post(
            "/api/v1/approvals",
            json!({"job_id": job_id, "gate": "submit", "payload": {"summary": "v2"}}),
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let rev2 = body_json(resp).await["approval"].clone();
    assert_eq!(rev2["revision_number"], 2);
    assert_eq!(rev2["payload_json"]["authored_by"], "human");

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/approvals?job_id={job_id}&status=superseded"
                ))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let superseded = body_json(resp).await;
    assert_eq!(superseded["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(superseded["approvals"][0]["id"], rev1["id"]);

    // Deciding the superseded Rev. 1 is a conflict; Rev. 2 is still decidable.
    let rev1_id = rev1["id"].as_str().unwrap();
    let resp = app
        .clone()
        .oneshot(post(
            &format!("/api/v1/approvals/{rev1_id}/decide"),
            json!({"revision_id": rev1["revision_id"], "decision": "approved"}),
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    let rev2_id = rev2["id"].as_str().unwrap();
    let resp = app
        .clone()
        .oneshot(post(
            &format!("/api/v1/approvals/{rev2_id}/decide"),
            json!({"revision_id": rev2["revision_id"], "decision": "approved"}),
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn approval_decisions_cannot_starve_platform_inbox_and_outbox_hides_chat() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());
    let cookie = user_session_cookie(&h, &app, "alice", "alice").await;

    let send = |method: Method, uri: String, body: Option<Value>, user: bool| {
        let mut b = Request::builder().method(method).uri(uri);
        b = if user {
            b.header(header::COOKIE, cookie.clone())
        } else {
            b.header(header::AUTHORIZATION, format!("Bearer {tok}"))
        };
        match body {
            Some(v) => b
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        }
    };

    // 60 decided approvals, all older than the chat message below.
    for i in 0..60 {
        let resp = app
            .clone()
            .oneshot(send(
                Method::POST,
                "/api/v1/jobs".to_string(),
                Some(json!({"company": format!("Co{i}"), "title": "Engineer"})),
                false,
            ))
            .await
            .unwrap();
        let job_id = body_json(resp).await["job"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let resp = app
            .clone()
            .oneshot(send(
                Method::POST,
                "/api/v1/approvals".to_string(),
                Some(json!({"job_id": job_id, "gate": "prepare"})),
                false,
            ))
            .await
            .unwrap();
        let approval = body_json(resp).await["approval"].clone();
        let resp = app
            .clone()
            .oneshot(send(
                Method::POST,
                format!(
                    "/api/v1/approvals/{}/decide",
                    approval["id"].as_str().unwrap()
                ),
                Some(json!({"revision_id": approval["revision_id"], "decision": "approved"})),
                true,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    let resp = app
        .clone()
        .oneshot(send(
            Method::POST,
            "/api/v1/chat/threads/geral/messages".to_string(),
            Some(json!({"content": "hello agent", "client_message_id": "starve-1"})),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // The chat message is the first (and only) platform inbox event, even with limit=50.
    let resp = app
        .clone()
        .oneshot(send(
            Method::GET,
            "/api/v1/platform/inbox?limit=50".to_string(),
            None,
            false,
        ))
        .await
        .unwrap();
    let inbox = body_json(resp).await;
    let events = inbox["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event_type"], "chat.user_message");

    // /outbox serves the tools consumer: decisions yes, chat.* never.
    let resp = app
        .clone()
        .oneshot(send(
            Method::GET,
            "/api/v1/outbox?limit=500".to_string(),
            None,
            false,
        ))
        .await
        .unwrap();
    let outbox = body_json(resp).await;
    let types: Vec<&str> = outbox["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert!(types.contains(&"approval.decided"));
    assert!(types.iter().all(|t| !t.starts_with("chat.")));
}

#[tokio::test]
async fn weekly_scoreboard_aggregates_recent_funnel_and_approvals() {
    let h = TestHarness::new();
    let app = build_router(h.state.clone());
    let alice_cookie = user_session_cookie(&h, &app, "alice_user", "alice").await;
    let agent_tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&agent_tok), "alice", "career-agent")
        .unwrap();

    // Empty account returns zeroes and null turnaround.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/scoreboard/weekly")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let empty = body_json(resp).await;
    assert!(empty["week_label"].as_str().unwrap().contains("-W"));
    assert_eq!(empty["jobs_evaluated"], 0);
    assert_eq!(empty["applications_submitted"], 0);
    assert_eq!(empty["interviews_scheduled"], 0);
    assert_eq!(empty["responses_received"], 0);
    assert!(empty["approval_turnaround_hours"].is_null());

    // Create 2 jobs, move one to applied -> screening, create + decide an approval, schedule an interview.
    let create_job = |company: &str, title: &str| {
        let app = app.clone();
        let tok = agent_tok.clone();
        let company = company.to_string();
        let title = title.to_string();
        async move {
            let resp = app
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/api/v1/jobs")
                        .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({"company": company, "title": title, "score": 88.0}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED);
            body_json(resp).await["job"]["id"]
                .as_str()
                .unwrap()
                .to_string()
        }
    };

    let job1 = create_job("Acme", "Staff Engineer").await;
    let _job2 = create_job("Globex", "Principal Engineer").await;

    for stage in ["applied", "screening"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/v1/jobs/{job1}/stage"))
                    .header(header::AUTHORIZATION, format!("Bearer {agent_tok}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({"stage": stage}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/schedules")
                .header(header::AUTHORIZATION, format!("Bearer {agent_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "job_id": job1,
                        "title": "Tech Screen",
                        "proposed_start": "2026-12-22T14:00:00Z",
                        "proposed_end": "2026-12-22T15:00:00Z"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/approvals")
                .header(header::AUTHORIZATION, format!("Bearer {agent_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"job_id": job1, "gate": "prepare"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let approval = body_json(resp).await["approval"].clone();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/approvals/{}/decide",
                    approval["id"].as_str().unwrap()
                ))
                .header(header::COOKIE, &alice_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"revision_id": approval["revision_id"], "decision": "approved"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/scoreboard/weekly")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let board = body_json(resp).await;
    assert_eq!(board["jobs_evaluated"], 2);
    assert_eq!(board["applications_submitted"], 1);
    assert_eq!(board["interviews_scheduled"], 1);
    assert_eq!(board["responses_received"], 1);
    assert!(board["approval_turnaround_hours"].is_number());
}

#[tokio::test]
async fn agent_can_withdraw_a_pending_approval_but_never_answer_it() {
    let h = TestHarness::new();
    let tok = generate_secret_token("cht_");
    h.state
        .hub_db
        .create_agent_token(&sha256_hex(&tok), "alice", "career-agent")
        .unwrap();
    let app = build_router(h.state.clone());
    let cookie = user_session_cookie(&h, &app, "alice", "alice").await;

    let post = |uri: String, body: Value, auth: Option<&str>| {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        b = match auth {
            Some(c) => b.header(header::COOKIE, c.to_string()),
            None => b.header(header::AUTHORIZATION, format!("Bearer {tok}")),
        };
        app.clone()
            .oneshot(b.body(Body::from(body.to_string())).unwrap())
    };

    let resp = post(
        "/api/v1/jobs".into(),
        json!({"company": "Northwind", "title": "Staff Engineer"}),
        None,
    )
    .await
    .unwrap();
    let job_id = body_json(resp).await["job"]["id"].clone();
    let create = |revision: &str| {
        post(
            "/api/v1/approvals".into(),
            json!({"job_id": job_id, "gate": "prepare", "revision_id": revision}),
            None,
        )
    };
    let first = body_json(create("post-1").await.unwrap()).await["approval"].clone();
    let withdraw = format!(
        "/api/v1/approvals/{}/withdraw",
        first["id"].as_str().unwrap()
    );

    let resp = post(withdraw.clone(), json!({"revision_id": "other"}), None)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    let body = json!({"revision_id": "post-1", "reason": "Decided on the forum"});
    // The second call is a retry after a lost response.
    for _ in 0..2 {
        let resp = post(withdraw.clone(), body.clone(), None).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let approval = body_json(resp).await["approval"].clone();
        assert_eq!(approval["status"], "superseded");
        assert_eq!(approval["decision_note"], "Decided on the forum");
        assert!(approval["decided_at"].is_null());
    }

    let decide = |approval: &Value| {
        post(
            format!(
                "/api/v1/approvals/{}/decide",
                approval["id"].as_str().unwrap()
            ),
            json!({"revision_id": approval["revision_id"], "decision": "approved"}),
            Some(&cookie),
        )
    };
    assert_eq!(decide(&first).await.unwrap().status(), StatusCode::CONFLICT);

    // Once the user has answered, the agent cannot take the question back.
    let second = body_json(create("post-2").await.unwrap()).await["approval"].clone();
    assert_eq!(decide(&second).await.unwrap().status(), StatusCode::OK);
    let resp = post(
        format!(
            "/api/v1/approvals/{}/withdraw",
            second["id"].as_str().unwrap()
        ),
        json!({"revision_id": "post-2"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn mirrored_jobs_keep_the_real_stage_date() {
    let h = TestHarness::new();
    let db = h.state.account_db("alice").unwrap();
    let upsert = |stage: &str, since: Option<&str>| {
        let req = serde_json::from_value(json!({
            "external_key": "forum:1", "company": "Northwind", "title": "Staff Engineer",
            "stage": stage, "stage_since": since,
        }))
        .unwrap();
        db.upsert_job(&req, "agent:career-agent", false)
    };

    let (job, _) = upsert("triaged", Some("2026-10-12T14:21:25-03:00")).unwrap();
    assert_eq!(job.stage_since, "2026-10-12T17:21:25+00:00");
    let (job, _) = upsert("applied", Some("2026-10-15T20:53:36-03:00")).unwrap();
    assert_eq!(job.stage_since, "2026-10-15T23:53:36+00:00");
    let history = db.get_job_history(&job.id).unwrap();
    assert_eq!(history[0].changed_at, job.stage_since);

    // An application sent in October is not one of this week's, even if synced today.
    assert_eq!(db.weekly_scoreboard().unwrap().applications_submitted, 0);

    // Without the date nothing changes: same stage, same clock.
    let (again, _) = upsert("applied", None).unwrap();
    assert_eq!(again.stage_since, job.stage_since);

    assert!(upsert("applied", Some("last week")).is_err());
}
