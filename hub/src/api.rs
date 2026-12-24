use std::convert::Infallible;
use std::str::FromStr;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use base64::Engine;
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::AppState;
use crate::ats::{
    DEFAULT_MAX_PDF_BYTES, DEFAULT_PDFTOTEXT_TIMEOUT, analyze_resume, build_extraction_metrics,
    extract_pdf_text, render_pdf_page, validate_rewrite_guardrail,
};
use crate::auth::{
    Caller, CallerKind, ClientIp, build_clear_session_cookie, build_session_cookie,
    extract_session_cookie, generate_secret_token, sha256_hex, verify_password,
};
use crate::db::UpsertOutcome;
use crate::dossier::{read_artifact, read_dossier_confined};
use crate::error::{AppError, AppResult};
use crate::models::{
    ApprovalGate, ApprovalStatus, AtsAnalyzeJsonRequest, AtsGuardrailRequest,
    CreateApprovalRequest, CreateJobRequest, CreateMessageRequest, CreatePushSubscriptionRequest,
    CreateScheduleRequest, CreateThreadRequest, CreateVoiceTokenRequest, DashboardSummary,
    DecideApprovalRequest, DossierResponse, JobDetailResponse, JobStage, MarkReadRequest,
    MeResponse, MoveStageRequest, NotificationStatusResponse, PlatformOutboundRequest,
    ScheduleStatus, StartVoiceCallRequest, ThreadKind, UpdateJobRequest,
    UpdateRadioPlaybackRequest, UpdateScheduleStatusRequest, UpdateVoiceSettingsRequest,
    WeeklyScoreboard, WithdrawApprovalRequest,
};
use crate::notify::{
    NotificationMessage, approval_prompt, dispatch_notification, maybe_dispatch_telegram_fallback,
};
use crate::push::VapidKeyPair;
use crate::radio::{
    is_safe_episode_id, list_episodes, resolve_episode_audio_path, stream_file_with_range,
};
use crate::voice::{
    AgentTalkClient, BridgeStartParams, load_account_agenttalk_token, load_livekit_credentials,
    mint_livekit_token, scoped_room_name, validate_engine_preference, validate_room_ownership,
    validate_stt_location,
};
use crate::voice_notes::{
    detect_audio_format, parse_multipart_form, resolve_stt_url, resolve_voice_note_path,
    save_voice_note_file, transcribe_audio,
};

pub fn build_router(state: AppState) -> Router {
    let api_routes = Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/sessions", get(list_auth_sessions))
        .route("/auth/sessions/{id}", delete(revoke_auth_session))
        .route("/jobs", get(list_jobs).post(create_job))
        .route(
            "/jobs/{id}",
            get(get_job).put(update_job).delete(delete_job),
        )
        .route("/jobs/{id}/stage", post(move_job_stage))
        .route("/jobs/{id}/dossier", get(get_job_dossier))
        .route("/approvals", get(list_approvals).post(create_approval))
        .route("/approvals/{id}/files/{index}", get(get_approval_file))
        .route("/approvals/{id}/decide", post(decide_approval))
        .route("/approvals/{id}/withdraw", post(withdraw_approval))
        .route("/schedules", get(list_schedules).post(create_schedule))
        .route("/schedules/{id}/status", post(update_schedule_status))
        .route("/outbox", get(list_outbox))
        .route("/outbox/{id}/ack", post(ack_outbox))
        .route("/dashboard/summary", get(dashboard_summary))
        .route("/scoreboard/weekly", get(weekly_scoreboard))
        // Chat & platform messaging routes
        .route("/chat/threads", get(list_threads).post(create_thread))
        .route("/chat/threads/{id}", get(get_thread))
        .route(
            "/chat/threads/{id}/messages",
            get(list_messages).post(post_message),
        )
        .route("/chat/threads/{id}/read", post(mark_thread_read))
        .route("/chat/search", get(search_chat))
        .route("/chat/stream", get(chat_stream))
        .route("/chat/agent-reply", post(platform_outbound))
        .route("/platform/outbound", post(platform_outbound))
        .route("/platform/inbox", get(platform_inbox))
        .route("/platform/inbox/{id}/ack", post(ack_outbox))
        .route("/platform/stream", get(platform_stream))
        // Web Push VAPID & notification status routes
        .route("/push/vapid-public-key", get(get_vapid_public_key))
        .route(
            "/push/subscriptions",
            get(list_push_subscriptions).post(create_push_subscription),
        )
        .route("/push/subscriptions/{id}", delete(delete_push_subscription))
        .route("/notifications/status", get(notification_status))
        // Live voice, settings, and LiveKit token/bridge routes
        .route("/voice/status", get(voice_status))
        .route(
            "/voice/settings",
            get(get_voice_settings).put(update_voice_settings),
        )
        .route("/voice/token", post(create_voice_token))
        .route("/voice/calls", post(start_voice_call))
        .route("/voice/calls/{id}/end", post(end_voice_call))
        // Voice notes upload & playback
        .route(
            "/voice-notes",
            post(upload_voice_note).layer(DefaultBodyLimit::max(
                state.config.effective_max_upload_bytes(),
            )),
        )
        .route("/voice-notes/{id}", get(get_voice_note))
        .route("/voice-notes/{id}/audio", get(stream_voice_note_audio))
        // Radio episodes & HTTP Range streaming
        .route("/radio/episodes", get(list_radio_episodes))
        .route("/radio/episodes/{id}", get(get_radio_episode))
        .route("/radio/episodes/{id}/stream", get(stream_radio_episode))
        .route("/radio/episodes/{id}/playback", put(update_radio_playback))
        // Clean-room deterministic ATS engine
        .route(
            "/ats/analyze",
            post(analyze_ats).layer(DefaultBodyLimit::max(
                state.config.effective_max_upload_bytes(),
            )),
        )
        .route("/ats/analyses", get(list_ats_analyses))
        .route("/ats/analyses/{id}", get(get_ats_analysis))
        .route("/ats/guardrail", post(check_ats_guardrail))
        .fallback(api_not_found);

    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api_routes)
        .route("/api/{*rest}", axum::routing::any(api_not_found));

    if let Some(ref static_dir) = state.config.server.static_dir
        && static_dir.is_dir()
    {
        let index_file = static_dir.join("index.html");
        if index_file.is_file() {
            let serve = ServeDir::new(static_dir).fallback(ServeFile::new(index_file));
            router = router.fallback_service(serve);
        } else {
            router = router.fallback_service(ServeDir::new(static_dir));
        }
    }

    router.with_state(state)
}

async fn api_not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "endpoint not found" })),
    )
}

async fn healthz() -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    Json(req): Json<LoginRequest>,
) -> AppResult<Response> {
    let username = req.username.trim();
    if username.is_empty() || req.password.is_empty() {
        return Err(AppError::BadRequest(
            "username and password are required".to_string(),
        ));
    }

    let rate_keys = vec![format!("ip:{ip}"), format!("user:{username}")];
    let limited = state.hub_db.check_rate_limit(
        &rate_keys,
        state.config.server.rate_limit_max_attempts,
        state.config.server.rate_limit_window_secs,
    )?;
    if limited {
        return Err(AppError::TooManyRequests(
            "too many login attempts, try again later".to_string(),
        ));
    }

    let Some(user) = state.hub_db.find_user_by_username(username)? else {
        state
            .hub_db
            .record_failed_login(&rate_keys, state.config.server.rate_limit_window_secs)?;
        return Err(AppError::Unauthorized("invalid credentials".to_string()));
    };

    if !verify_password(&req.password, &user.password_hash) {
        state
            .hub_db
            .record_failed_login(&rate_keys, state.config.server.rate_limit_window_secs)?;
        return Err(AppError::Unauthorized("invalid credentials".to_string()));
    }

    if state.config.account(&user.info.account_id).is_none() {
        return Err(AppError::Forbidden(
            "user account is not configured".to_string(),
        ));
    }

    let _ = state.hub_db.clear_rate_limit(&format!("user:{username}"));

    let raw_token = generate_secret_token("chs_");
    let token_hash = sha256_hex(&raw_token);
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    state.hub_db.create_session(
        &token_hash,
        &user.info,
        user_agent,
        state.config.server.session_ttl_days,
    )?;

    let max_age_secs = state.config.server.session_ttl_days * 86_400;
    let cookie_str =
        build_session_cookie(&raw_token, max_age_secs, state.config.server.cookie_secure);
    let cookie_val = HeaderValue::from_str(&cookie_str)
        .map_err(|e| AppError::Internal(format!("invalid cookie header: {e}")))?;

    let mut resp = (StatusCode::OK, Json(json!({ "user": user.info }))).into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie_val);
    Ok(resp)
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Response> {
    if let Some(token) = extract_session_cookie(&headers) {
        let hash = sha256_hex(&token);
        let _ = state.hub_db.revoke_session(&hash)?;
    }

    let cookie_str = build_clear_session_cookie(state.config.server.cookie_secure);
    let cookie_val = HeaderValue::from_str(&cookie_str)
        .map_err(|e| AppError::Internal(format!("invalid cookie header: {e}")))?;

    let mut resp = (StatusCode::OK, Json(json!({ "status": "logged_out" }))).into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie_val);
    Ok(resp)
}

async fn me(State(state): State<AppState>, caller: Caller) -> AppResult<Json<MeResponse>> {
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    Ok(Json(MeResponse {
        kind: caller.kind.as_str().to_string(),
        actor: caller.actor,
        account_id: caller.account_id,
        role: caller.role,
        agent_profile: account.agent_profile.clone(),
        approval_mode: account.approval_mode,
        features: account.features.clone(),
    }))
}

async fn list_auth_sessions(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<serde_json::Value>> {
    caller.require_user()?;
    let user_id = caller
        .user_id
        .as_deref()
        .ok_or_else(|| AppError::Unauthorized("user session required".to_string()))?;
    let sessions = state
        .hub_db
        .list_active_sessions(user_id, caller.session_id.as_deref())?;
    Ok(Json(json!({ "sessions": sessions })))
}

async fn revoke_auth_session(
    State(state): State<AppState>,
    caller: Caller,
    Path(session_id): Path<String>,
) -> AppResult<StatusCode> {
    caller.require_user()?;
    let user_id = caller
        .user_id
        .as_deref()
        .ok_or_else(|| AppError::Unauthorized("user session required".to_string()))?;
    let revoked = state
        .hub_db
        .revoke_session_by_id_for_user(user_id, &session_id)?;
    if !revoked {
        return Err(AppError::NotFound("session not found".to_string()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct ListJobsQuery {
    stage: Option<String>,
    q: Option<String>,
}

async fn list_jobs(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ListJobsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let stage = match query.stage.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(JobStage::from_str(raw).map_err(AppError::BadRequest)?)
        }
        _ => None,
    };
    let db = state.account_db(&caller.account_id)?;
    let jobs = db.list_jobs(stage, query.q.as_deref())?;
    Ok(Json(json!({ "jobs": jobs })))
}

async fn create_job(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<CreateJobRequest>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let (job, outcome) = db.upsert_job(&req, &caller.actor, false)?;
    let status = match outcome {
        UpsertOutcome::Created => StatusCode::CREATED,
        UpsertOutcome::Updated | UpsertOutcome::Unchanged => StatusCode::OK,
    };
    Ok((status, Json(json!({ "job": job }))).into_response())
}

async fn get_job(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<JobDetailResponse>> {
    let db = state.account_db(&caller.account_id)?;
    let job = db
        .get_job(&id)?
        .ok_or_else(|| AppError::NotFound(format!("job '{id}' not found")))?;
    let history = db.get_job_history(&id)?;
    Ok(Json(JobDetailResponse { job, history }))
}

async fn update_job(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<UpdateJobRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let job = db.update_job(&id, &req, &caller.actor)?;
    Ok(Json(json!({ "job": job })))
}

async fn delete_job(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    caller.require_user()?;
    let db = state.account_db(&caller.account_id)?;
    db.delete_job(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn move_job_stage(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<MoveStageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let (job, outbox) = db.move_job_stage(&id, req.stage, req.reason.as_deref(), &caller.actor)?;
    if let Some(account) = state.config.account(&caller.account_id) {
        maybe_dispatch_telegram_fallback(&state.config, account, db, outbox);
    }
    Ok(Json(json!({ "job": job })))
}

#[derive(Debug, Deserialize)]
struct DossierQuery {
    file: Option<String>,
}

async fn get_job_dossier(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Query(query): Query<DossierQuery>,
) -> AppResult<Json<DossierResponse>> {
    let db = state.account_db(&caller.account_id)?;
    let job = db
        .get_job(&id)?
        .ok_or_else(|| AppError::NotFound(format!("job '{id}' not found")))?;
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;

    let requested = query.file.as_deref().filter(|s| !s.trim().is_empty());
    let dossier_path = job.dossier_path.as_deref();
    let rel_path = requested
        .or(dossier_path)
        .ok_or_else(|| AppError::NotFound("no dossier_path configured for this job".to_string()))?;
    // `?file=` may only reach siblings of the job's own dossier, never the wider repo.
    let anchor = if requested.is_some() {
        Some(dossier_path.ok_or_else(|| {
            AppError::NotFound("no dossier_path configured for this job".to_string())
        })?)
    } else {
        None
    };

    let file = read_dossier_confined(account, rel_path, anchor)?;
    Ok(Json(DossierResponse {
        job_id: job.id,
        path: file.canonical_rel_path,
        content: file.content,
        sha256: file.sha256,
        bytes: file.bytes,
    }))
}

#[derive(Debug, Deserialize)]
struct ApprovalFileQuery {
    page: Option<u32>,
}

/// One file of the package under approval, so nobody has to approve it blind. `?page=N` returns that
/// page of a PDF as an image.
async fn get_approval_file(
    State(state): State<AppState>,
    caller: Caller,
    Path((id, index)): Path<(String, usize)>,
    Query(query): Query<ApprovalFileQuery>,
) -> AppResult<Response> {
    let approval = state
        .account_db(&caller.account_id)?
        .get_approval(&id)?
        .ok_or_else(|| AppError::NotFound(format!("approval '{id}' not found")))?;
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    let file = &approval.payload_json["files"][index];
    let path = file["path"]
        .as_str()
        .ok_or_else(|| AppError::NotFound("file not listed in this approval".to_string()))?;

    let bytes = read_artifact(account, path, file["sha256"].as_str())?;
    let extension = path.rsplit('.').next().unwrap_or_default();
    let (content_type, body) = match (extension.to_ascii_lowercase().as_str(), query.page) {
        ("pdf", Some(page)) => {
            let image = render_pdf_page(&bytes, page).await?;
            let image =
                image.ok_or_else(|| AppError::NotFound(format!("the file has no page {page}")))?;
            ("image/png", image)
        }
        ("pdf", None) => ("application/pdf", bytes),
        ("png", _) => ("image/png", bytes),
        ("jpg" | "jpeg", _) => ("image/jpeg", bytes),
        ("webp", _) => ("image/webp", bytes),
        ("md" | "txt", _) => ("text/plain; charset=utf-8", bytes),
        // Never a type a browser would run as a page of the hub.
        _ => ("application/octet-stream", bytes),
    };
    let headers = [
        (CONTENT_TYPE, content_type),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, body).into_response())
}

#[derive(Debug, Deserialize)]
struct ListApprovalsQuery {
    status: Option<String>,
    job_id: Option<String>,
    gate: Option<String>,
}

async fn list_approvals(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ListApprovalsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let status = match query.status.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(ApprovalStatus::from_str(raw).map_err(AppError::BadRequest)?)
        }
        _ => None,
    };
    let gate = match query.gate.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(ApprovalGate::from_str(raw).map_err(AppError::BadRequest)?)
        }
        _ => None,
    };
    let db = state.account_db(&caller.account_id)?;
    let approvals = db.list_approvals(status, query.job_id.as_deref(), gate)?;
    Ok(Json(json!({ "approvals": approvals })))
}

async fn create_approval(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<CreateApprovalRequest>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let authored_by = match caller.kind {
        CallerKind::User => "human",
        CallerKind::Agent => "agent",
    };
    let (approval, outbox, created) = db.create_approval(&req, &caller.actor, authored_by)?;
    if !created {
        // Idempotent retry: no new event, notification or SSE fan-out.
        return Ok((StatusCode::OK, Json(json!({ "approval": approval }))).into_response());
    }
    state.publish_event(
        &caller.account_id,
        "approval.created",
        None,
        json!({ "approval": approval }),
    );
    // Whoever edits a revision in the app is already looking at it.
    let notify = !req.silent && caller.kind == CallerKind::Agent;
    if notify && let Some(account) = state.config.account(&caller.account_id) {
        let job = db.get_job(&approval.job_id).unwrap_or_default();
        let (title, body) = approval_prompt(&approval, job.as_ref(), account.approval_mode);
        let notif = NotificationMessage {
            title,
            body,
            deep_link_path: "/aprovacoes".to_string(),
            event_type: outbox.event_type.clone(),
            entity_id: outbox.entity_id.clone(),
            outbox_id: Some(outbox.id.clone()),
        };
        dispatch_notification(&state.config, account, db, notif);
    }
    Ok((StatusCode::CREATED, Json(json!({ "approval": approval }))).into_response())
}

async fn decide_approval(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<DecideApprovalRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // Gate 2 is human-only: an agent token must never approve its own work.
    caller.require_user()?;
    let db = state.account_db(&caller.account_id)?;
    let (approval, outbox) = db.decide_approval(&id, &req, &caller.actor)?;
    state.publish_event(
        &caller.account_id,
        "approval.decided",
        None,
        json!({ "approval": approval, "outbox_event": outbox }),
    );
    if let Some(account) = state.config.account(&caller.account_id) {
        maybe_dispatch_telegram_fallback(&state.config, account, db, outbox);
    }
    Ok(Json(json!({ "approval": approval })))
}

/// Open to agents, unlike `decide`: withdrawing can only close a question, never approve it.
async fn withdraw_approval(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<WithdrawApprovalRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let (approval, changed) = db.withdraw_approval(&id, &req)?;
    if changed {
        state.publish_event(
            &caller.account_id,
            "approval.withdrawn",
            None,
            json!({ "approval": approval }),
        );
    }
    Ok(Json(json!({ "approval": approval })))
}

#[derive(Debug, Deserialize)]
struct ListSchedulesQuery {
    status: Option<String>,
    job_id: Option<String>,
}

async fn list_schedules(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ListSchedulesQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let status = match query.status.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(ScheduleStatus::from_str(raw).map_err(AppError::BadRequest)?)
        }
        _ => None,
    };
    let db = state.account_db(&caller.account_id)?;
    let schedules = db.list_schedules(status, query.job_id.as_deref())?;
    Ok(Json(json!({ "schedules": schedules })))
}

async fn create_schedule(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<CreateScheduleRequest>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let (schedule, outbox) = db.create_schedule(&req, &caller.actor)?;
    if let Some(account) = state.config.account(&caller.account_id) {
        maybe_dispatch_telegram_fallback(&state.config, account, db, outbox);
    }
    Ok((StatusCode::CREATED, Json(json!({ "schedule": schedule }))).into_response())
}

async fn update_schedule_status(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<UpdateScheduleStatusRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let (schedule, outbox) = db.update_schedule_status(&id, &req, &caller.actor)?;
    if let Some(account) = state.config.account(&caller.account_id) {
        maybe_dispatch_telegram_fallback(&state.config, account, db, outbox);
    }
    Ok(Json(json!({ "schedule": schedule })))
}

#[derive(Debug, Deserialize)]
struct ListOutboxQuery {
    status: Option<String>,
    limit: Option<i64>,
}

async fn list_outbox(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ListOutboxQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let events = db.list_outbox(query.status.as_deref(), query.limit.unwrap_or(50))?;
    Ok(Json(json!({ "events": events })))
}

async fn ack_outbox(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let event = db.ack_outbox(&id)?;
    Ok(Json(json!({ "event": event })))
}

async fn dashboard_summary(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<DashboardSummary>> {
    let db = state.account_db(&caller.account_id)?;
    let summary = db.dashboard_summary()?;
    Ok(Json(summary))
}

async fn weekly_scoreboard(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<WeeklyScoreboard>> {
    let db = state.account_db(&caller.account_id)?;
    let scoreboard = db.weekly_scoreboard()?;
    Ok(Json(scoreboard))
}

#[derive(Debug, Deserialize)]
struct ListThreadsQuery {
    kind: Option<String>,
    job_id: Option<String>,
}

async fn list_threads(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ListThreadsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let kind = match query.kind.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(ThreadKind::from_str(raw).map_err(AppError::BadRequest)?)
        }
        _ => None,
    };
    let db = state.account_db(&caller.account_id)?;
    let threads = db.list_threads(kind, query.job_id.as_deref())?;
    Ok(Json(json!({ "threads": threads })))
}

async fn create_thread(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<CreateThreadRequest>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let (thread, outcome) = db.create_or_get_thread(&req)?;
    let status = match outcome {
        UpsertOutcome::Created => StatusCode::CREATED,
        UpsertOutcome::Updated | UpsertOutcome::Unchanged => StatusCode::OK,
    };
    Ok((status, Json(json!({ "thread": thread }))).into_response())
}

async fn get_thread(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let thread = db
        .get_thread(&id)?
        .ok_or_else(|| AppError::NotFound(format!("thread '{id}' not found")))?;
    Ok(Json(json!({ "thread": thread })))
}

#[derive(Debug, Deserialize)]
struct ListMessagesQuery {
    limit: Option<i64>,
    before: Option<String>,
}

async fn list_messages(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Query(query): Query<ListMessagesQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let messages = db.list_messages(&id, query.limit.unwrap_or(50), query.before.as_deref())?;
    Ok(Json(json!({ "messages": messages })))
}

async fn post_message(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<CreateMessageRequest>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let content_type = req
        .content_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("text");
    let (role, emit_user_outbox) = match caller.kind {
        CallerKind::User => ("user", true),
        CallerKind::Agent => ("assistant", false),
    };
    let (thread, message, outbox, created) = db.append_message(
        &id,
        caller.kind.as_str(),
        &caller.actor,
        role,
        &req.content,
        content_type,
        req.metadata_json.as_ref(),
        None,
        req.client_message_id.as_deref(),
        emit_user_outbox,
    )?;

    if created {
        state.publish_event(
            &caller.account_id,
            "chat.message",
            Some(thread.id.clone()),
            json!({ "thread_id": thread.id, "message": message }),
        );
        if let Some(ev) = outbox {
            state.publish_event(
                &caller.account_id,
                "platform.inbox",
                Some(thread.id.clone()),
                json!({ "event": ev }),
            );
        }
    }

    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(json!({ "thread": thread, "message": message })),
    )
        .into_response())
}

async fn mark_thread_read(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<MarkReadRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let read_state = db.mark_thread_read(&id, req.last_read_message_id.as_deref())?;
    state.publish_event(
        &caller.account_id,
        "chat.read_state",
        Some(read_state.thread_id.clone()),
        json!({ "read_state": read_state }),
    );
    Ok(Json(json!({ "read_state": read_state })))
}

#[derive(Debug, Deserialize)]
struct SearchChatQuery {
    q: String,
    thread_id: Option<String>,
    limit: Option<i64>,
}

async fn search_chat(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<SearchChatQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let hits = db.search_messages(
        &query.q,
        query.thread_id.as_deref(),
        query.limit.unwrap_or(25),
    )?;
    Ok(Json(json!({ "hits": hits })))
}

#[derive(Debug, Deserialize)]
struct ChatStreamQuery {
    thread_id: Option<String>,
}

async fn chat_stream(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ChatStreamQuery>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let filter_thread = if let Some(ref tid) = query.thread_id {
        let db = state.account_db(&caller.account_id)?;
        db.get_thread(tid)?
            .map(|t| t.id)
            .or_else(|| Some(tid.clone()))
    } else {
        None
    };

    let (rx, guard) =
        state.subscribe_events(&caller.account_id, caller.kind == CallerKind::User)?;
    let ready_payload = json!({
        "account_id": caller.account_id,
        "thread_id": filter_thread,
    })
    .to_string();
    let initial = stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("ready").data(ready_payload))
    });

    let live = stream::unfold(
        (rx, guard, filter_thread),
        |(mut rx, guard, filter_thread)| async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => {
                        if ev.event == "platform.inbox" {
                            continue;
                        }
                        if let Some(ref target) = filter_thread
                            && ev.thread_id.as_deref() != Some(target.as_str())
                        {
                            continue;
                        }
                        let sse_ev = Event::default()
                            .event(ev.event)
                            .data(ev.payload.to_string());
                        return Some((Ok(sse_ev), (rx, guard, filter_thread)));
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        let sse_ev = Event::default()
                            .event("lagged")
                            .data(json!({ "skipped": skipped }).to_string());
                        return Some((Ok(sse_ev), (rx, guard, filter_thread)));
                    }
                    Err(RecvError::Closed) => return None,
                }
            }
        },
    );

    let combined = futures_util::StreamExt::chain(initial, live);
    Ok(Sse::new(combined).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

async fn platform_outbound(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<PlatformOutboundRequest>,
) -> AppResult<Response> {
    caller.require_agent()?;
    let db = state.account_db(&caller.account_id)?;

    let target_thread_id = if let Some(ref tid) = req.thread_id
        && !tid.trim().is_empty()
    {
        tid.trim().to_string()
    } else if let Some(ref jid) = req.job_id
        && !jid.trim().is_empty()
    {
        let (thread, _) = db.create_or_get_thread(&CreateThreadRequest {
            kind: Some(ThreadKind::Job),
            slug: None,
            job_id: Some(jid.trim().to_string()),
            title: None,
            language: None,
            auto_tts: None,
            pinned: None,
        })?;
        thread.id
    } else if let Some(ref channel) = req.channel
        && !channel.trim().is_empty()
    {
        let slug = channel.trim();
        if let Some(existing) = db.get_thread(slug)? {
            existing.id
        } else {
            let (thread, _) = db.create_or_get_thread(&CreateThreadRequest {
                kind: Some(ThreadKind::Topic),
                slug: Some(slug.to_string()),
                job_id: None,
                title: Some(slug.to_string()),
                language: None,
                auto_tts: None,
                pinned: None,
            })?;
            thread.id
        }
    } else {
        "geral".to_string()
    };

    let mut metadata = req.metadata_json.unwrap_or_else(|| json!({}));
    if let Some(card) = req.card {
        if let Some(obj) = metadata.as_object_mut() {
            obj.insert("card".to_string(), card);
        } else {
            metadata = json!({ "card": card });
        }
    }
    if let Some(reply_to) = req.reply_to_message_id
        && let Some(obj) = metadata.as_object_mut()
    {
        obj.insert("reply_to_message_id".to_string(), json!(reply_to));
    }

    let content_type = req
        .content_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("text");

    let (thread, message, _, created) = db.append_message(
        &target_thread_id,
        "agent",
        &caller.actor,
        "assistant",
        &req.content,
        content_type,
        Some(&metadata),
        None,
        req.client_message_id.as_deref(),
        false,
    )?;

    if created {
        state.publish_event(
            &caller.account_id,
            "chat.message",
            Some(thread.id.clone()),
            json!({ "thread_id": thread.id, "message": message }),
        );
        // Suppress push only when an active user SSE tab is watching and the message isn't priority.
        let should_push = req.priority || state.active_user_stream_count(&caller.account_id) == 0;
        if should_push && let Some(account) = state.config.account(&caller.account_id) {
            let notif = NotificationMessage {
                title: format!("Nova mensagem em {}", thread.title),
                body: message.content.chars().take(180).collect(),
                deep_link_path: format!("/chat/{}", thread.id),
                event_type: "chat.agent_message".to_string(),
                entity_id: message.id.clone(),
                outbox_id: None,
            };
            dispatch_notification(&state.config, account, db, notif);
        }
    }

    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(json!({ "thread": thread, "message": message })),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct PlatformInboxQuery {
    limit: Option<i64>,
}

async fn platform_inbox(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<PlatformInboxQuery>,
) -> AppResult<Json<serde_json::Value>> {
    caller.require_agent()?;
    let db = state.account_db(&caller.account_id)?;
    let events = db.list_platform_inbox(query.limit.unwrap_or(50))?;
    Ok(Json(json!({ "events": events })))
}

async fn platform_stream(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    caller.require_agent()?;
    let db = state.account_db(&caller.account_id)?;
    let backlog = db.list_platform_inbox(100)?;
    let (rx, _guard) = state.subscribe_events(&caller.account_id, false)?;

    let mut initial_events: Vec<Result<Event, Infallible>> = Vec::with_capacity(backlog.len() + 1);
    initial_events.push(Ok(Event::default()
        .event("ready")
        .data(json!({ "account_id": caller.account_id }).to_string())));
    for ev in backlog {
        initial_events.push(Ok(Event::default()
            .event("platform.inbox")
            .data(json!({ "event": ev }).to_string())));
    }
    let initial = stream::iter(initial_events);

    let live = stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if ev.event != "platform.inbox" {
                        continue;
                    }
                    let sse_ev = Event::default()
                        .event("platform.inbox")
                        .data(ev.payload.to_string());
                    return Some((Ok(sse_ev), rx));
                }
                Err(RecvError::Lagged(skipped)) => {
                    let sse_ev = Event::default()
                        .event("lagged")
                        .data(json!({ "skipped": skipped }).to_string());
                    return Some((Ok(sse_ev), rx));
                }
                Err(RecvError::Closed) => return None,
            }
        }
    });

    let combined = futures_util::StreamExt::chain(initial, live);
    Ok(Sse::new(combined).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

async fn get_vapid_public_key(
    State(state): State<AppState>,
    _caller: Caller,
) -> AppResult<Json<serde_json::Value>> {
    let public_key = state
        .config
        .integrations
        .vapid_public_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            state
                .config
                .integrations
                .vapid_private_key_file
                .as_deref()
                .and_then(|p| VapidKeyPair::load_from_file(p).ok())
                .map(|kp| kp.public_key_b64())
        });
    let enabled = public_key.is_some();
    Ok(Json(json!({
        "enabled": enabled,
        "public_key": public_key,
    })))
}

async fn list_push_subscriptions(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let subscriptions = db.list_push_subscriptions(false)?;
    Ok(Json(json!({ "subscriptions": subscriptions })))
}

async fn create_push_subscription(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<CreatePushSubscriptionRequest>,
) -> AppResult<Response> {
    caller.require_user()?;
    crate::push::validate_push_endpoint_resolved(
        &req.endpoint,
        state.config.integrations.push_allow_private_endpoints,
    )
    .await
    .map_err(AppError::BadRequest)?;
    let db = state.account_db(&caller.account_id)?;
    let sub = db.upsert_push_subscription(&req)?;
    Ok((StatusCode::CREATED, Json(json!({ "subscription": sub }))).into_response())
}

async fn delete_push_subscription(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    caller.require_user()?;
    let db = state.account_db(&caller.account_id)?;
    db.delete_push_subscription(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn notification_status(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<NotificationStatusResponse>> {
    let db = state.account_db(&caller.account_id)?;
    let subs = db.list_push_subscriptions(false)?;
    let active_subscriptions = subs.iter().filter(|s| s.status == "active").count();
    let expired_subscriptions = subs.iter().filter(|s| s.status == "expired").count();
    let vapid_configured = state.config.integrations.vapid_private_key_file.is_some()
        || state.config.integrations.vapid_public_key.is_some();
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    let telegram_fallback_configured = account
        .fallback_telegram_chat_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        && state.config.integrations.telegram_bot_token_file.is_some();
    let deadman_ping_configured = state
        .config
        .integrations
        .deadman_ping_url
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    Ok(Json(NotificationStatusResponse {
        vapid_configured,
        active_subscriptions,
        expired_subscriptions,
        telegram_fallback_configured,
        deadman_ping_configured,
    }))
}

#[derive(Debug, Deserialize)]
struct VoiceSettingsQuery {
    device_id: Option<String>,
}

async fn voice_status(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<VoiceSettingsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    let user_settings = db.get_voice_user_settings()?;
    let device_settings = query
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|did| db.get_voice_device_settings(did))
        .transpose()?;

    let gateway_url = state.config.effective_agenttalk_url();
    let gw_client = AgentTalkClient::new(&gateway_url)?;
    let gw_token = load_account_agenttalk_token(account);
    let (gateway_online, gateway_status, gateway_error) =
        match gw_client.voice_status(gw_token.as_deref()).await {
            Ok(val) => (true, Some(val), None),
            Err(err) => (false, None, Some(err.to_string())),
        };

    Ok(Json(json!({
        "gateway_url": gateway_url,
        "gateway_online": gateway_online,
        "gateway_status": gateway_status,
        "gateway_error": gateway_error,
        "bridge_transport": state.voice_bridge.transport_kind(),
        "active_bridge_sessions": state.voice_bridge.active_sessions(),
        "voice_languages": account.voice_languages,
        "stt_endpoints": state.config.integrations.stt_endpoints,
        "user_settings": user_settings,
        "device_settings": device_settings,
    })))
}

async fn get_voice_settings(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<VoiceSettingsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let user_settings = db.get_voice_user_settings()?;
    let device_settings = query
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|did| db.get_voice_device_settings(did))
        .transpose()?;
    Ok(Json(json!({
        "user_settings": user_settings,
        "device_settings": device_settings,
    })))
}

async fn update_voice_settings(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<UpdateVoiceSettingsRequest>,
) -> AppResult<Json<serde_json::Value>> {
    caller.require_user()?;
    let db = state.account_db(&caller.account_id)?;
    let validated_engine = req
        .engine_preference
        .as_deref()
        .map(validate_engine_preference)
        .transpose()?;
    let user_settings = db.upsert_voice_user_settings(
        validated_engine.as_deref(),
        req.default_language.as_deref(),
        req.auto_tts,
    )?;

    let device_settings = if let Some(ref did) = req.device_id {
        let stt = match req.stt_location.as_deref() {
            Some(loc) => validate_stt_location(loc)?,
            None => db.get_voice_device_settings(did)?.stt_location,
        };
        Some(db.upsert_voice_device_settings(did, &stt)?)
    } else {
        None
    };

    Ok(Json(json!({
        "user_settings": user_settings,
        "device_settings": device_settings,
    })))
}

async fn create_voice_token(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<CreateVoiceTokenRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let creds = load_livekit_credentials(&state.config.integrations)?;
    let room_name = match req
        .room_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(room) => {
            validate_room_ownership(&caller.account_id, room)?;
            room.to_string()
        }
        None => scoped_room_name(&caller.account_id),
    };
    let ttl_secs = req.ttl_secs.unwrap_or(600);
    let identity = format!("user_{}_{}", caller.account_id, caller.actor);
    let token = mint_livekit_token(
        &creds.api_key,
        &creds.api_secret,
        &room_name,
        &identity,
        &caller.actor,
        ttl_secs,
    )
    .map_err(|e| AppError::Internal(format!("failed to mint livekit token: {e}")))?;

    Ok(Json(json!({
        "livekit_url": creds.public_url,
        "room_name": room_name,
        "identity": identity,
        "token": token,
        "ttl_secs": ttl_secs.clamp(60, 3600),
    })))
}

async fn start_voice_call(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<StartVoiceCallRequest>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    let creds = load_livekit_credentials(&state.config.integrations)?;

    let user_settings = db.get_voice_user_settings()?;
    let engine_preference = match req.engine_preference.as_deref() {
        Some(raw) => validate_engine_preference(raw)?,
        None => user_settings.engine_preference,
    };
    let stt_location = match req.stt_location.as_deref() {
        Some(raw) => validate_stt_location(raw)?,
        None => match req.device_id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(did) => db.get_voice_device_settings(did)?.stt_location,
            None => "auto".to_string(),
        },
    };
    let language = req
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or(user_settings.default_language);

    let resolved_thread_id = match req
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(tid) => Some(
            db.get_thread(tid)?
                .ok_or_else(|| AppError::NotFound(format!("thread '{tid}' not found")))?
                .id,
        ),
        None => None,
    };

    let room_name = scoped_room_name(&caller.account_id);
    let output_rate = match req.output_rate {
        Some(16000) => 16000,
        _ => 24000,
    };

    let gw_client = AgentTalkClient::new(state.config.effective_agenttalk_url())?;
    let mut gateway_session_id: Option<String> = None;
    let mut gateway_live_ws_url: Option<String> = None;

    if let Some(gw_token) = load_account_agenttalk_token(account) {
        let sess = gw_client
            .create_session(&gw_token, Some(&format!("Voice call ({language})")), None)
            .await?;
        let ws_url =
            gw_client.live_ws_url(&sess.session_id, &engine_preference, output_rate, &language);
        gateway_session_id = Some(sess.session_id);
        gateway_live_ws_url = Some(ws_url);
    }

    let bot_identity = format!("bot_{}", account.agent_profile);
    let bot_token = mint_livekit_token(
        &creds.api_key,
        &creds.api_secret,
        &room_name,
        &bot_identity,
        &account.agent_profile,
        600,
    )
    .map_err(|e| AppError::Internal(format!("failed to mint bot livekit token: {e}")))?;

    let bridge = state
        .voice_bridge
        .start_bridge(BridgeStartParams {
            account_id: caller.account_id.clone(),
            room_name: room_name.clone(),
            livekit_server_url: creds.server_url.clone(),
            bot_livekit_token: bot_token,
            gateway_live_ws_url: gateway_live_ws_url.clone(),
            engine_preference: engine_preference.clone(),
            stt_location: stt_location.clone(),
            language: language.clone(),
        })
        .await?;

    let user_identity = format!("user_{}_{}", caller.account_id, caller.actor);
    let user_token = mint_livekit_token(
        &creds.api_key,
        &creds.api_secret,
        &room_name,
        &user_identity,
        &caller.actor,
        600,
    )
    .map_err(|e| AppError::Internal(format!("failed to mint user livekit token: {e}")))?;

    let call = db.create_voice_call(
        resolved_thread_id.as_deref(),
        &room_name,
        gateway_session_id.as_deref(),
        &language,
        &engine_preference,
        &stt_location,
    )?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "call": call,
            "livekit_url": creds.public_url,
            "livekit_token": user_token,
            "identity": user_identity,
            "gateway_live_ws_url": gateway_live_ws_url,
            "bridge": bridge,
        })),
    )
        .into_response())
}

async fn end_voice_call(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let existing = db
        .get_voice_call(&id)?
        .ok_or_else(|| AppError::NotFound(format!("voice call '{id}' not found")))?;
    let _ = state.voice_bridge.stop_bridge(&existing.room_name).await;

    if let Some(ref gw_sess_id) = existing.gateway_session_id
        && let Some(account) = state.config.account(&caller.account_id)
        && let Some(gw_token) = load_account_agenttalk_token(account)
        && let Ok(gw_client) = AgentTalkClient::new(state.config.effective_agenttalk_url())
    {
        let _ = gw_client.close_session(&gw_token, gw_sess_id).await;
    }

    let ended = db.end_voice_call(&id)?;
    Ok(Json(json!({ "call": ended })))
}

#[derive(Debug, Deserialize)]
struct VoiceNoteUploadQuery {
    thread_id: Option<String>,
    language: Option<String>,
    filename: Option<String>,
    duration_secs: Option<f64>,
    stt_location: Option<String>,
    device_id: Option<String>,
}

async fn upload_voice_note(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Query(query): Query<VoiceNoteUploadQuery>,
    body: Bytes,
) -> AppResult<Response> {
    if body.is_empty() {
        return Err(AppError::BadRequest("voice note body is empty".to_string()));
    }
    if body.len() > state.config.effective_max_upload_bytes() {
        return Err(AppError::BadRequest(
            "voice note exceeds configured max_upload_bytes".to_string(),
        ));
    }

    let content_type_hdr = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let mut thread_id = query.thread_id.clone();
    let mut language = query.language.clone();
    let mut filename = query.filename.clone();
    let mut duration_secs = query.duration_secs;
    let mut stt_location = query.stt_location.clone();
    let mut device_id = query.device_id.clone();
    let audio_bytes: Vec<u8>;
    let mut audio_ct: Option<String> = None;

    if content_type_hdr
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        let parts = parse_multipart_form(content_type_hdr, &body)?;
        let mut found_file: Option<(Vec<u8>, Option<String>, Option<String>)> = None;
        for part in parts {
            match part.name.as_str() {
                "file" | "audio" => {
                    found_file = Some((part.data, part.filename, part.content_type));
                }
                "thread_id" => {
                    let v = String::from_utf8_lossy(&part.data).trim().to_string();
                    if !v.is_empty() {
                        thread_id = Some(v);
                    }
                }
                "language" => {
                    let v = String::from_utf8_lossy(&part.data).trim().to_string();
                    if !v.is_empty() {
                        language = Some(v);
                    }
                }
                "duration_secs" => {
                    if let Ok(d) = String::from_utf8_lossy(&part.data).trim().parse::<f64>() {
                        duration_secs = Some(d);
                    }
                }
                "stt_location" => {
                    let v = String::from_utf8_lossy(&part.data).trim().to_string();
                    if !v.is_empty() {
                        stt_location = Some(v);
                    }
                }
                "device_id" => {
                    let v = String::from_utf8_lossy(&part.data).trim().to_string();
                    if !v.is_empty() {
                        device_id = Some(v);
                    }
                }
                _ => {}
            }
        }
        let Some((bytes_vec, fname, ct)) = found_file else {
            return Err(AppError::BadRequest(
                "multipart upload missing 'file' audio field".to_string(),
            ));
        };
        if bytes_vec.is_empty() {
            return Err(AppError::BadRequest(
                "uploaded audio file is empty".to_string(),
            ));
        }
        audio_bytes = bytes_vec;
        if fname.is_some() {
            filename = fname;
        }
        audio_ct = ct;
    } else {
        audio_bytes = body.to_vec();
        if !content_type_hdr.is_empty() {
            audio_ct = Some(content_type_hdr.to_string());
        }
    }

    let format = detect_audio_format(filename.as_deref(), audio_ct.as_deref())?;
    let db = state.account_db(&caller.account_id)?;

    let target_thread_ref = thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("geral");
    let thread = db
        .get_thread(target_thread_ref)?
        .ok_or_else(|| AppError::NotFound(format!("thread '{target_thread_ref}' not found")))?;

    let effective_stt_location = match stt_location {
        Some(loc) => Some(validate_stt_location(&loc)?),
        None => match device_id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(did) => Some(db.get_voice_device_settings(did)?.stt_location),
            None => None,
        },
    };

    let note_id = Uuid::new_v4().to_string();
    let stored_filename = filename
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{note_id}.{}", format.extension));
    let media_dir = state.config.account_media_dir(&caller.account_id);
    let (rel_path, _) =
        save_voice_note_file(&media_dir, &note_id, format.extension, &audio_bytes).await?;

    let stt_url = resolve_stt_url(
        &state.config.integrations,
        effective_stt_location.as_deref(),
    );
    let stt = transcribe_audio(
        stt_url.as_deref(),
        &stored_filename,
        format.mime_type,
        &audio_bytes,
        language.as_deref(),
    )
    .await;

    let mut note = db.insert_voice_note(
        &note_id,
        Some(&thread.id),
        None,
        &stored_filename,
        format.mime_type,
        audio_bytes.len() as i64,
        duration_secs,
        language.as_deref(),
        stt.transcript.as_deref(),
        stt.endpoint.as_deref(),
        &stt.status,
        stt.error.as_deref(),
        &rel_path,
    )?;

    let message_content = note
        .transcript
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("[Voice note: {}]", note.filename));
    let (role, emit_outbox) = match caller.kind {
        CallerKind::User => ("user", true),
        CallerKind::Agent => ("assistant", false),
    };
    let meta = json!({
        "voice_note_id": note.id,
        "filename": note.filename,
        "mime_type": note.mime_type,
        "size_bytes": note.size_bytes,
        "duration_secs": note.duration_secs,
        "stt_status": note.stt_status,
        "audio_url": format!("/api/v1/voice-notes/{}/audio", note.id),
    });
    let (updated_thread, message, outbox, _) = db.append_message(
        &thread.id,
        caller.kind.as_str(),
        &caller.actor,
        role,
        &message_content,
        "voice_note",
        Some(&meta),
        Some(&note.id),
        None,
        emit_outbox,
    )?;
    db.link_voice_note_message(&note.id, &message.id)?;
    note.message_id = Some(message.id.clone());

    state.publish_event(
        &caller.account_id,
        "chat.message",
        Some(updated_thread.id.clone()),
        json!({ "thread_id": updated_thread.id, "message": message }),
    );
    if let Some(ev) = outbox {
        state.publish_event(
            &caller.account_id,
            "platform.inbox",
            Some(updated_thread.id.clone()),
            json!({ "event": ev }),
        );
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "voice_note": note,
            "message": message,
        })),
    )
        .into_response())
}

async fn get_voice_note(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let note = db
        .get_voice_note(&id)?
        .ok_or_else(|| AppError::NotFound(format!("voice note '{id}' not found")))?;
    Ok(Json(json!({ "voice_note": note })))
}

async fn stream_voice_note_audio(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let db = state.account_db(&caller.account_id)?;
    let note = db
        .get_voice_note(&id)?
        .ok_or_else(|| AppError::NotFound(format!("voice note '{id}' not found")))?;
    let media_dir = state.config.account_media_dir(&caller.account_id);
    let full_path = resolve_voice_note_path(&media_dir, &note.storage_rel_path)?;
    stream_file_with_range(&full_path, &note.mime_type, &headers, Some(&note.filename)).await
}

fn require_radio_dir(state: &AppState, account_id: &str) -> AppResult<std::path::PathBuf> {
    let account = state
        .config
        .account(account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    if !account.features.radio {
        return Err(AppError::Forbidden(
            "radio feature is disabled for this account".to_string(),
        ));
    }
    state
        .config
        .account_radio_dir(account)
        .ok_or_else(|| AppError::NotFound("radio_dir is not configured".to_string()))
}

async fn list_radio_episodes(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<serde_json::Value>> {
    let radio_dir = require_radio_dir(&state, &caller.account_id)?;
    let db = state.account_db(&caller.account_id)?;
    let playback = db.list_radio_playback_states()?;
    let episodes = list_episodes(&radio_dir, &playback)?;
    Ok(Json(json!({ "episodes": episodes })))
}

async fn get_radio_episode(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    if !is_safe_episode_id(&id) {
        return Err(AppError::BadRequest("invalid episode id".to_string()));
    }
    let radio_dir = require_radio_dir(&state, &caller.account_id)?;
    let db = state.account_db(&caller.account_id)?;
    let playback = db.list_radio_playback_states()?;
    let episode = list_episodes(&radio_dir, &playback)?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| AppError::NotFound(format!("episode '{id}' not found")))?;
    Ok(Json(json!({ "episode": episode })))
}

async fn stream_radio_episode(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let radio_dir = require_radio_dir(&state, &caller.account_id)?;
    let (path, mime) = resolve_episode_audio_path(&radio_dir, &id)?;
    let fname = path.file_name().and_then(|s| s.to_str());
    stream_file_with_range(&path, mime, &headers, fname).await
}

async fn update_radio_playback(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(req): Json<UpdateRadioPlaybackRequest>,
) -> AppResult<Json<serde_json::Value>> {
    if !is_safe_episode_id(&id) {
        return Err(AppError::BadRequest("invalid episode id".to_string()));
    }
    let radio_dir = require_radio_dir(&state, &caller.account_id)?;
    let _ = resolve_episode_audio_path(&radio_dir, &id)?;
    let db = state.account_db(&caller.account_id)?;
    let state_row = db.upsert_radio_playback_state(&id, req.position_secs, req.completed)?;
    Ok(Json(json!({ "playback": state_row })))
}

async fn analyze_ats(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Response> {
    if body.is_empty() {
        return Err(AppError::BadRequest(
            "ATS analyze body is empty".to_string(),
        ));
    }
    let account = state
        .config
        .account(&caller.account_id)
        .ok_or_else(|| AppError::Forbidden("account not configured".to_string()))?;
    let default_template = account.template.as_deref().unwrap_or("general").to_string();

    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let mut resume_text: Option<String> = None;
    let mut resume_pdf: Option<Vec<u8>> = None;
    let mut job_description: Option<String> = None;
    let mut job_id: Option<String> = None;
    let mut template: Option<String> = None;

    if content_type
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        let parts = parse_multipart_form(content_type, &body)?;
        for part in parts {
            match part.name.as_str() {
                "file" | "resume" => {
                    let is_pdf = part
                        .filename
                        .as_deref()
                        .is_some_and(|f| f.to_ascii_lowercase().ends_with(".pdf"))
                        || part
                            .content_type
                            .as_deref()
                            .is_some_and(|ct| ct.to_ascii_lowercase().contains("pdf"))
                        || part.data.starts_with(b"%PDF-");
                    if is_pdf {
                        resume_pdf = Some(part.data);
                    } else {
                        resume_text = Some(String::from_utf8_lossy(&part.data).into_owned());
                    }
                }
                "resume_text" => {
                    let v = String::from_utf8_lossy(&part.data).into_owned();
                    if !v.trim().is_empty() {
                        resume_text = Some(v);
                    }
                }
                "job_description" => {
                    let v = String::from_utf8_lossy(&part.data).into_owned();
                    if !v.trim().is_empty() {
                        job_description = Some(v);
                    }
                }
                "job_id" => {
                    let v = String::from_utf8_lossy(&part.data).trim().to_string();
                    if !v.is_empty() {
                        job_id = Some(v);
                    }
                }
                "template" => {
                    let v = String::from_utf8_lossy(&part.data).trim().to_string();
                    if !v.is_empty() {
                        template = Some(v);
                    }
                }
                _ => {}
            }
        }
    } else if content_type
        .to_ascii_lowercase()
        .starts_with("application/pdf")
    {
        resume_pdf = Some(body.to_vec());
    } else {
        let req: AtsAnalyzeJsonRequest = serde_json::from_slice(&body)
            .map_err(|e| AppError::BadRequest(format!("invalid ATS analyze JSON: {e}")))?;
        resume_text = req.resume_text;
        job_description = req.job_description;
        job_id = req.job_id;
        template = req.template;
        if let Some(ref b64) = req.resume_pdf_base64
            && !b64.trim().is_empty()
        {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(b64.trim()))
                .map_err(|e| AppError::BadRequest(format!("invalid resume_pdf_base64: {e}")))?;
            resume_pdf = Some(decoded);
        }
    }

    let max_pdf = state
        .config
        .effective_max_upload_bytes()
        .min(DEFAULT_MAX_PDF_BYTES);

    let extraction = if let Some(pdf_bytes) = resume_pdf {
        extract_pdf_text(&pdf_bytes, max_pdf, DEFAULT_PDFTOTEXT_TIMEOUT).await?
    } else if let Some(text) = resume_text.filter(|t| !t.trim().is_empty()) {
        build_extraction_metrics(&text, "text")
    } else {
        return Err(AppError::BadRequest(
            "provide resume_text, resume_pdf_base64, or a multipart PDF/text file".to_string(),
        ));
    };

    let effective_template = template.unwrap_or(default_template);
    let analysis = analyze_resume(&extraction, job_description.as_deref(), &effective_template);
    let result_val = serde_json::to_value(&analysis)
        .map_err(|e| AppError::Internal(format!("failed to encode ATS analysis: {e}")))?;

    let db = state.account_db(&caller.account_id)?;
    if let Some(ref jid) = job_id
        && db.get_job(jid)?.is_none()
    {
        return Err(AppError::NotFound(format!("job '{jid}' not found")));
    }

    let record = db.insert_ats_analysis(
        job_id.as_deref(),
        &analysis.template,
        &analysis.mode,
        analysis.overall_score,
        &result_val,
    )?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": record.id,
            "job_id": record.job_id,
            "created_at": record.created_at,
            "analysis": analysis,
        })),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct ListAtsQuery {
    job_id: Option<String>,
    limit: Option<i64>,
}

async fn list_ats_analyses(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ListAtsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let analyses = db.list_ats_analyses(query.job_id.as_deref(), query.limit.unwrap_or(50))?;
    Ok(Json(json!({ "analyses": analyses })))
}

async fn get_ats_analysis(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let db = state.account_db(&caller.account_id)?;
    let analysis = db
        .get_ats_analysis(&id)?
        .ok_or_else(|| AppError::NotFound(format!("ATS analysis '{id}' not found")))?;
    Ok(Json(json!({ "analysis": analysis })))
}

async fn check_ats_guardrail(
    _caller: Caller,
    Json(req): Json<AtsGuardrailRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let report = validate_rewrite_guardrail(&req.base_resume_text, &req.proposed_resume_text);
    Ok(Json(json!({ "guardrail": report })))
}
