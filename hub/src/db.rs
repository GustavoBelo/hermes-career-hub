use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{
    Approval, ApprovalGate, ApprovalStatus, AtsAnalysisRecord, ChatMessage, ChatSearchHit,
    ChatThread, CreateApprovalRequest, CreateJobRequest, CreatePushSubscriptionRequest,
    CreateScheduleRequest, CreateThreadRequest, DashboardSummary, DecideApprovalRequest, Job,
    JobStage, JobStageHistory, OutboxEvent, PushSubscription, RadioPlaybackState, Schedule,
    ScheduleStatus, ThreadKind, ThreadReadState, UpdateJobRequest, UpdateScheduleStatusRequest,
    UserInfo, UserSessionInfo, VoiceCall, VoiceDeviceSettings, VoiceNote, VoiceUserSettings,
    WeeklyScoreboard, WithdrawApprovalRequest,
};

const HUB_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    account_id TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'member',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL,
    user_agent TEXT,
    created_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    revoked_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_sessions_token_hash ON sessions(token_hash);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);

CREATE TABLE IF NOT EXISTS agent_tokens (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    account_id TEXT NOT NULL,
    label TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_used_at TEXT,
    revoked_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_agent_tokens_token_hash ON agent_tokens(token_hash);

CREATE TABLE IF NOT EXISTS login_rate_limits (
    key TEXT PRIMARY KEY,
    attempts INTEGER NOT NULL,
    window_started_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

const ACCOUNT_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    external_key TEXT UNIQUE,
    company TEXT NOT NULL,
    title TEXT NOT NULL,
    stage TEXT NOT NULL,
    stage_since TEXT NOT NULL,
    source_url TEXT,
    location TEXT,
    compensation TEXT,
    currency TEXT,
    work_model TEXT,
    score REAL,
    dossier_path TEXT,
    notes TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_jobs_stage ON jobs(stage);
CREATE INDEX IF NOT EXISTS idx_jobs_updated_at ON jobs(updated_at DESC);

CREATE TABLE IF NOT EXISTS job_stage_history (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    from_stage TEXT,
    to_stage TEXT NOT NULL,
    reason TEXT,
    actor TEXT NOT NULL,
    changed_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_job_stage_history_job_id ON job_stage_history(job_id, changed_at DESC);

CREATE TABLE IF NOT EXISTS approvals (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    gate TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    revision_number INTEGER NOT NULL DEFAULT 1,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL,
    decided_at TEXT,
    decided_by TEXT,
    decision_note TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_approvals_job_gate_revision
    ON approvals(job_id, gate, revision_number);
CREATE INDEX IF NOT EXISTS idx_approvals_status ON approvals(status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_approvals_job_id ON approvals(job_id);

CREATE TABLE IF NOT EXISTS schedules (
    id TEXT PRIMARY KEY,
    job_id TEXT REFERENCES jobs(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    proposed_start TEXT NOT NULL,
    proposed_end TEXT NOT NULL,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    status TEXT NOT NULL,
    calendar_agent_status TEXT NOT NULL DEFAULT 'pending_handoff',
    external_event_id TEXT,
    conflict_alternatives_json TEXT,
    notes TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_schedules_status ON schedules(status, proposed_start ASC);

CREATE TABLE IF NOT EXISTS outbox (
    id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    dedupe_key TEXT UNIQUE,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    delivery_attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at TEXT NOT NULL,
    acked_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_outbox_status ON outbox(status, created_at ASC);

CREATE TABLE IF NOT EXISTS chat_threads (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    slug TEXT UNIQUE,
    job_id TEXT UNIQUE REFERENCES jobs(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    language TEXT,
    auto_tts INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_chat_threads_updated ON chat_threads(pinned DESC, updated_at DESC);

CREATE TABLE IF NOT EXISTS chat_messages (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    sender_kind TEXT NOT NULL,
    sender_actor TEXT NOT NULL,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    content_type TEXT NOT NULL DEFAULT 'text',
    metadata_json TEXT,
    voice_note_id TEXT,
    client_message_id TEXT UNIQUE,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_chat_messages_thread ON chat_messages(thread_id, created_at ASC);

CREATE TABLE IF NOT EXISTS thread_read_state (
    thread_id TEXT PRIMARY KEY REFERENCES chat_threads(id) ON DELETE CASCADE,
    last_read_message_id TEXT,
    last_read_at TEXT NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    message_id UNINDEXED,
    thread_id UNINDEXED,
    content,
    thread_title
);

CREATE TABLE IF NOT EXISTS push_subscriptions (
    id TEXT PRIMARY KEY,
    endpoint TEXT NOT NULL UNIQUE,
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    device_label TEXT,
    preview_mode TEXT NOT NULL DEFAULT 'full',
    quiet_hours_start TEXT,
    quiet_hours_end TEXT,
    quiet_hours_utc_offset_minutes INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active',
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_push_subscriptions_status ON push_subscriptions(status);

CREATE TABLE IF NOT EXISTS voice_user_settings (
    account_id TEXT PRIMARY KEY,
    engine_preference TEXT NOT NULL DEFAULT 'auto',
    default_language TEXT NOT NULL DEFAULT 'pt',
    auto_tts INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS voice_device_settings (
    device_id TEXT PRIMARY KEY,
    stt_location TEXT NOT NULL DEFAULT 'auto',
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS voice_calls (
    id TEXT PRIMARY KEY,
    thread_id TEXT REFERENCES chat_threads(id) ON DELETE SET NULL,
    room_name TEXT NOT NULL,
    gateway_session_id TEXT,
    language TEXT NOT NULL,
    engine_preference TEXT NOT NULL,
    stt_location TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TEXT NOT NULL,
    ended_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_voice_calls_created ON voice_calls(created_at DESC);

CREATE TABLE IF NOT EXISTS voice_notes (
    id TEXT PRIMARY KEY,
    thread_id TEXT REFERENCES chat_threads(id) ON DELETE SET NULL,
    message_id TEXT,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    duration_secs REAL,
    language TEXT,
    transcript TEXT,
    stt_endpoint TEXT,
    stt_status TEXT NOT NULL,
    stt_error TEXT,
    storage_rel_path TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_voice_notes_thread ON voice_notes(thread_id, created_at DESC);

CREATE TABLE IF NOT EXISTS radio_playback_state (
    episode_id TEXT PRIMARY KEY,
    position_secs REAL NOT NULL DEFAULT 0,
    completed INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ats_analyses (
    id TEXT PRIMARY KEY,
    job_id TEXT REFERENCES jobs(id) ON DELETE SET NULL,
    template TEXT NOT NULL,
    mode TEXT NOT NULL,
    overall_score REAL NOT NULL,
    result_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ats_analyses_created ON ats_analyses(created_at DESC);
"#;

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
}

fn configure_wal_connection(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;
    Ok(())
}

pub fn init_hub_db(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir {}", parent.display()))?;
    }
    let conn = Connection::open(path)
        .with_context(|| format!("failed to open hub db {}", path.display()))?;
    configure_wal_connection(&conn)?;
    conn.execute_batch(HUB_SCHEMA)?;
    Ok(())
}

/// `CREATE TABLE IF NOT EXISTS` never alters existing tables, so columns added after the
/// first release need an explicit, idempotent migration.
fn add_column_if_missing(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let exists = conn
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |r| r.get::<_, String>(1))?
        .any(|name| name.is_ok_and(|n| n == column));
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

pub fn init_account_db(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir {}", parent.display()))?;
    }
    let conn = Connection::open(path)
        .with_context(|| format!("failed to open account db {}", path.display()))?;
    configure_wal_connection(&conn)?;
    conn.execute_batch(ACCOUNT_SCHEMA)?;
    add_column_if_missing(
        &conn,
        "push_subscriptions",
        "quiet_hours_utc_offset_minutes",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Ensure a default `#geral` thread always exists for general chat and cron deliveries.
    let now = now_rfc3339();
    conn.execute(
        "INSERT OR IGNORE INTO chat_threads (id, kind, slug, job_id, title, language, auto_tts, pinned, created_at, updated_at)
         VALUES (?1, 'general', 'geral', NULL, 'General', NULL, 0, 1, ?2, ?2)",
        params![Uuid::new_v4().to_string(), now],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct HubDb {
    path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct UserRecord {
    pub info: UserInfo,
    pub password_hash: String,
}

#[derive(Debug, Clone)]
pub struct SessionRecord {
    pub id: String,
    pub user_id: String,
    pub username: String,
    pub account_id: String,
    pub role: String,
    pub expires_at: String,
}

#[derive(Debug, Clone)]
pub struct AgentTokenRecord {
    pub id: String,
    pub account_id: String,
    pub label: String,
}

impl HubDb {
    pub fn new(path: PathBuf) -> Result<Self> {
        init_hub_db(&path)?;
        Ok(Self { path })
    }

    pub fn open(&self) -> AppResult<Connection> {
        let conn = Connection::open(&self.path).map_err(|e| AppError::Internal(e.to_string()))?;
        configure_wal_connection(&conn).map_err(|e| AppError::Internal(e.to_string()))?;
        Ok(conn)
    }

    pub fn create_user(
        &self,
        username: &str,
        password_hash: &str,
        account_id: &str,
        role: &str,
    ) -> Result<UserInfo> {
        let conn = Connection::open(&self.path)?;
        configure_wal_connection(&conn)?;
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        conn.execute(
            "INSERT INTO users (id, username, password_hash, account_id, role, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, username, password_hash, account_id, role, now],
        )
        .with_context(|| format!("failed to insert user '{username}'"))?;
        Ok(UserInfo {
            id,
            username: username.to_string(),
            account_id: account_id.to_string(),
            role: role.to_string(),
        })
    }

    pub fn find_user_by_username(&self, username: &str) -> AppResult<Option<UserRecord>> {
        let conn = self.open()?;
        conn.query_row(
            "SELECT id, username, password_hash, account_id, role
             FROM users WHERE username = ?1",
            params![username],
            |row| {
                Ok(UserRecord {
                    info: UserInfo {
                        id: row.get(0)?,
                        username: row.get(1)?,
                        account_id: row.get(3)?,
                        role: row.get(4)?,
                    },
                    password_hash: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(AppError::from)
    }

    pub fn create_session(
        &self,
        token_hash: &str,
        user: &UserInfo,
        user_agent: Option<&str>,
        ttl_days: i64,
    ) -> AppResult<String> {
        let conn = self.open()?;
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let expires_str = (now + Duration::days(ttl_days)).to_rfc3339();
        conn.execute(
            "INSERT INTO sessions (id, token_hash, user_id, account_id, user_agent, created_at, last_seen_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
            params![
                id,
                token_hash,
                user.id,
                user.account_id,
                user_agent,
                now_str,
                expires_str
            ],
        )?;
        Ok(id)
    }

    pub fn validate_session(
        &self,
        token_hash: &str,
        ttl_days: i64,
    ) -> AppResult<Option<SessionRecord>> {
        let conn = self.open()?;
        let record: Option<SessionRecord> = conn
            .query_row(
                "SELECT s.id, s.user_id, u.username, s.account_id, u.role, s.expires_at
                 FROM sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash = ?1 AND s.revoked_at IS NULL",
                params![token_hash],
                |row| {
                    Ok(SessionRecord {
                        id: row.get(0)?,
                        user_id: row.get(1)?,
                        username: row.get(2)?,
                        account_id: row.get(3)?,
                        role: row.get(4)?,
                        expires_at: row.get(5)?,
                    })
                },
            )
            .optional()?;

        let Some(rec) = record else {
            return Ok(None);
        };

        let expires = DateTime::parse_from_rfc3339(&rec.expires_at)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now() - Duration::seconds(1));
        if expires <= Utc::now() {
            return Ok(None);
        }

        let now = Utc::now();
        let new_expires = (now + Duration::days(ttl_days)).to_rfc3339();
        let _ = conn.execute(
            "UPDATE sessions SET last_seen_at = ?1, expires_at = ?2 WHERE id = ?3",
            params![now.to_rfc3339(), new_expires, rec.id],
        );

        Ok(Some(rec))
    }

    pub fn revoke_session(&self, token_hash: &str) -> AppResult<bool> {
        let conn = self.open()?;
        let updated = conn.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE token_hash = ?2 AND revoked_at IS NULL",
            params![now_rfc3339(), token_hash],
        )?;
        Ok(updated > 0)
    }

    pub fn list_active_sessions(
        &self,
        user_id: &str,
        current_session_id: Option<&str>,
    ) -> AppResult<Vec<UserSessionInfo>> {
        let conn = self.open()?;
        let now = Utc::now();
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(user_agent, ''), created_at, last_seen_at, expires_at
             FROM sessions
             WHERE user_id = ?1 AND revoked_at IS NULL
             ORDER BY last_seen_at DESC",
        )?;
        let rows = stmt.query_map(params![user_id], |row| {
            let id: String = row.get(0)?;
            let user_agent: String = row.get(1)?;
            let created_at: String = row.get(2)?;
            let last_seen_at: String = row.get(3)?;
            let expires_at: String = row.get(4)?;
            Ok((id, user_agent, created_at, last_seen_at, expires_at))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, user_agent, created_at, last_seen_at, expires_at) = row?;
            let expires = DateTime::parse_from_rfc3339(&expires_at)
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|_| now - Duration::seconds(1));
            if expires <= now {
                continue;
            }
            let is_current = current_session_id.is_some_and(|cur| cur == id);
            out.push(UserSessionInfo {
                id,
                user_agent,
                created_at,
                last_seen_at,
                expires_at,
                is_current,
                current: is_current,
            });
        }
        Ok(out)
    }

    pub fn revoke_session_by_id_for_user(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> AppResult<bool> {
        let conn = self.open()?;
        let updated = conn.execute(
            "UPDATE sessions
             SET revoked_at = ?1
             WHERE id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
            params![now_rfc3339(), session_id, user_id],
        )?;
        Ok(updated > 0)
    }

    pub fn create_agent_token(
        &self,
        token_hash: &str,
        account_id: &str,
        label: &str,
    ) -> Result<String> {
        let conn = Connection::open(&self.path)?;
        configure_wal_connection(&conn)?;
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        conn.execute(
            "INSERT INTO agent_tokens (id, token_hash, account_id, label, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, token_hash, account_id, label, now],
        )?;
        Ok(id)
    }

    pub fn validate_agent_token(&self, token_hash: &str) -> AppResult<Option<AgentTokenRecord>> {
        let conn = self.open()?;
        let rec: Option<AgentTokenRecord> = conn
            .query_row(
                "SELECT id, account_id, label
                 FROM agent_tokens
                 WHERE token_hash = ?1 AND revoked_at IS NULL",
                params![token_hash],
                |row| {
                    Ok(AgentTokenRecord {
                        id: row.get(0)?,
                        account_id: row.get(1)?,
                        label: row.get(2)?,
                    })
                },
            )
            .optional()?;
        if let Some(ref token) = rec {
            let _ = conn.execute(
                "UPDATE agent_tokens SET last_used_at = ?1 WHERE id = ?2",
                params![now_rfc3339(), token.id],
            );
        }
        Ok(rec)
    }

    pub fn check_rate_limit(
        &self,
        keys: &[String],
        max_attempts: u32,
        window_secs: i64,
    ) -> AppResult<bool> {
        let conn = self.open()?;
        let now = Utc::now().timestamp();
        for key in keys {
            let row: Option<(u32, i64)> = conn
                .query_row(
                    "SELECT attempts, window_started_at FROM login_rate_limits WHERE key = ?1",
                    params![key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((attempts, started)) = row
                && now - started < window_secs
                && attempts >= max_attempts
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn record_failed_login(&self, keys: &[String], window_secs: i64) -> AppResult<()> {
        let mut conn = self.open()?;
        let tx = conn.transaction()?;
        let now = Utc::now().timestamp();
        for key in keys {
            let row: Option<(u32, i64)> = tx
                .query_row(
                    "SELECT attempts, window_started_at FROM login_rate_limits WHERE key = ?1",
                    params![key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match row {
                Some((attempts, started)) if now - started < window_secs => {
                    tx.execute(
                        "UPDATE login_rate_limits SET attempts = ?1, updated_at = ?2 WHERE key = ?3",
                        params![attempts + 1, now, key],
                    )?;
                }
                _ => {
                    tx.execute(
                        "INSERT INTO login_rate_limits (key, attempts, window_started_at, updated_at)
                         VALUES (?1, 1, ?2, ?2)
                         ON CONFLICT(key) DO UPDATE SET attempts = 1, window_started_at = ?2, updated_at = ?2",
                        params![key, now],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_rate_limit(&self, key: &str) -> AppResult<()> {
        let conn = self.open()?;
        conn.execute("DELETE FROM login_rate_limits WHERE key = ?1", params![key])?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct AccountDb {
    path: PathBuf,
    account_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Created,
    Updated,
    Unchanged,
}

impl AccountDb {
    pub fn new(path: PathBuf, account_id: String) -> Result<Self> {
        init_account_db(&path)?;
        Ok(Self { path, account_id })
    }

    pub fn open(&self) -> AppResult<Connection> {
        let conn = Connection::open(&self.path).map_err(|e| AppError::Internal(e.to_string()))?;
        configure_wal_connection(&conn).map_err(|e| AppError::Internal(e.to_string()))?;
        Ok(conn)
    }

    pub fn list_jobs(&self, stage: Option<JobStage>, query: Option<&str>) -> AppResult<Vec<Job>> {
        let conn = self.open()?;
        let mut sql = String::from(
            "SELECT id, external_key, company, title, stage, stage_since, source_url, location,
                    compensation, currency, work_model, score, dossier_path, notes, created_at, updated_at
             FROM jobs WHERE 1 = 1",
        );
        let mut bind_values: Vec<String> = Vec::new();
        if let Some(st) = stage {
            bind_values.push(st.as_str().to_string());
            sql.push_str(&format!(" AND stage = ?{}", bind_values.len()));
        }
        if let Some(q) = query
            && !q.trim().is_empty()
        {
            let pattern = format!("%{}%", q.trim().to_ascii_lowercase());
            bind_values.push(pattern);
            let idx = bind_values.len();
            sql.push_str(&format!(
                " AND (lower(company) LIKE ?{idx} OR lower(title) LIKE ?{idx} OR lower(coalesce(notes, '')) LIKE ?{idx})"
            ));
        }
        sql.push_str(" ORDER BY updated_at DESC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind_values.iter()), row_to_job)?;
        let mut jobs = Vec::new();
        for item in rows {
            jobs.push(item?);
        }
        Ok(jobs)
    }

    pub fn get_job(&self, id: &str) -> AppResult<Option<Job>> {
        let conn = self.open()?;
        conn.query_row(
            "SELECT id, external_key, company, title, stage, stage_since, source_url, location,
                    compensation, currency, work_model, score, dossier_path, notes, created_at, updated_at
             FROM jobs WHERE id = ?1",
            params![id],
            row_to_job,
        )
        .optional()
        .map_err(AppError::from)
    }

    pub fn get_job_history(&self, job_id: &str) -> AppResult<Vec<JobStageHistory>> {
        let conn = self.open()?;
        let mut stmt = conn.prepare(
            "SELECT id, job_id, from_stage, to_stage, reason, actor, changed_at
             FROM job_stage_history WHERE job_id = ?1 ORDER BY changed_at DESC",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            let from_raw: Option<String> = row.get(2)?;
            let to_raw: String = row.get(3)?;
            Ok(JobStageHistory {
                id: row.get(0)?,
                job_id: row.get(1)?,
                from_stage: from_raw.and_then(|s| JobStage::from_str(&s).ok()),
                to_stage: JobStage::from_str(&to_raw).unwrap_or(JobStage::New),
                reason: row.get(4)?,
                actor: row.get(5)?,
                changed_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn upsert_job(
        &self,
        req: &CreateJobRequest,
        actor: &str,
        emit_outbox: bool,
    ) -> AppResult<(Job, UpsertOutcome)> {
        if req.company.trim().is_empty() || req.title.trim().is_empty() {
            return Err(AppError::BadRequest(
                "company and title must be non-empty".to_string(),
            ));
        }

        let given_since = req
            .stage_since
            .as_deref()
            .map(normalize_stage_since)
            .transpose()?;

        let mut conn = self.open()?;
        let tx = conn.transaction()?;
        let now = now_rfc3339();
        let target_stage = req.stage.unwrap_or(JobStage::New);

        if let Some(ref ext_key) = req.external_key
            && !ext_key.trim().is_empty()
            && let Some(existing) = tx
                .query_row(
                    "SELECT id, external_key, company, title, stage, stage_since, source_url, location,
                            compensation, currency, work_model, score, dossier_path, notes, created_at, updated_at
                     FROM jobs WHERE external_key = ?1",
                    params![ext_key],
                    row_to_job,
                )
                .optional()?
        {
            let new_stage = req.stage.unwrap_or(existing.stage);
            let stage_since = match given_since {
                Some(since) => since,
                None if new_stage != existing.stage => now.clone(),
                None => existing.stage_since.clone(),
            };
            let changed = existing.company != req.company
                || existing.title != req.title
                || existing.stage != new_stage
                || existing.stage_since != stage_since
                || existing.source_url != req.source_url
                || existing.location != req.location
                || existing.compensation != req.compensation
                || existing.currency != req.currency
                || existing.work_model != req.work_model
                || existing.score != req.score
                || existing.dossier_path != req.dossier_path
                || existing.notes != req.notes;

            if !changed {
                tx.commit()?;
                return Ok((existing, UpsertOutcome::Unchanged));
            }

            tx.execute(
                "UPDATE jobs
                 SET company = ?1, title = ?2, stage = ?3, stage_since = ?4,
                     source_url = ?5, location = ?6, compensation = ?7, currency = ?8,
                     work_model = ?9, score = ?10, dossier_path = ?11, notes = ?12,
                     updated_at = ?13
                 WHERE id = ?14",
                params![
                    req.company,
                    req.title,
                    new_stage.as_str(),
                    stage_since,
                    req.source_url,
                    req.location,
                    req.compensation,
                    req.currency,
                    req.work_model,
                    req.score,
                    req.dossier_path,
                    req.notes,
                    now,
                    existing.id
                ],
            )?;

            if new_stage != existing.stage {
                tx.execute(
                    "INSERT INTO job_stage_history (id, job_id, from_stage, to_stage, reason, actor, changed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        Uuid::new_v4().to_string(),
                        existing.id,
                        existing.stage.as_str(),
                        new_stage.as_str(),
                        Some("upsert stage update"),
                        actor,
                        stage_since
                    ],
                )?;
            }

            let updated = Job {
                id: existing.id,
                external_key: existing.external_key,
                company: req.company.clone(),
                title: req.title.clone(),
                stage: new_stage,
                stage_since,
                source_url: req.source_url.clone(),
                location: req.location.clone(),
                compensation: req.compensation.clone(),
                currency: req.currency.clone(),
                work_model: req.work_model.clone(),
                score: req.score,
                dossier_path: req.dossier_path.clone(),
                notes: req.notes.clone(),
                created_at: existing.created_at,
                updated_at: now,
            };
            tx.commit()?;
            return Ok((updated, UpsertOutcome::Updated));
        }

        let id = Uuid::new_v4().to_string();
        let stage_since = given_since.unwrap_or_else(|| now.clone());
        tx.execute(
            "INSERT INTO jobs (id, external_key, company, title, stage, stage_since, source_url, location,
                               compensation, currency, work_model, score, dossier_path, notes, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
            params![
                id,
                req.external_key,
                req.company,
                req.title,
                target_stage.as_str(),
                stage_since,
                req.source_url,
                req.location,
                req.compensation,
                req.currency,
                req.work_model,
                req.score,
                req.dossier_path,
                req.notes,
                now
            ],
        )?;

        tx.execute(
            "INSERT INTO job_stage_history (id, job_id, from_stage, to_stage, reason, actor, changed_at)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6)",
            params![
                Uuid::new_v4().to_string(),
                id,
                target_stage.as_str(),
                Some("created"),
                actor,
                stage_since
            ],
        )?;

        if emit_outbox {
            insert_outbox_tx(
                &tx,
                "job.created",
                &id,
                Some(&format!("job_created:{id}")),
                &json!({
                    "job_id": id,
                    "company": req.company,
                    "title": req.title,
                    "stage": target_stage,
                }),
                &now,
            )?;
        }

        let job = Job {
            id,
            external_key: req.external_key.clone(),
            company: req.company.clone(),
            title: req.title.clone(),
            stage: target_stage,
            stage_since,
            source_url: req.source_url.clone(),
            location: req.location.clone(),
            compensation: req.compensation.clone(),
            currency: req.currency.clone(),
            work_model: req.work_model.clone(),
            score: req.score,
            dossier_path: req.dossier_path.clone(),
            notes: req.notes.clone(),
            created_at: now.clone(),
            updated_at: now,
        };
        tx.commit()?;
        Ok((job, UpsertOutcome::Created))
    }

    pub fn update_job(&self, id: &str, req: &UpdateJobRequest, actor: &str) -> AppResult<Job> {
        let mut conn = self.open()?;
        let tx = conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT id, external_key, company, title, stage, stage_since, source_url, location,
                        compensation, currency, work_model, score, dossier_path, notes, created_at, updated_at
                 FROM jobs WHERE id = ?1",
                params![id],
                row_to_job,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("job '{id}' not found")))?;

        let now = now_rfc3339();
        let company = req.company.clone().unwrap_or(existing.company);
        let title = req.title.clone().unwrap_or(existing.title);
        if company.trim().is_empty() || title.trim().is_empty() {
            return Err(AppError::BadRequest(
                "company and title must be non-empty".to_string(),
            ));
        }
        let stage = req.stage.unwrap_or(existing.stage);
        let stage_since = if stage != existing.stage {
            now.clone()
        } else {
            existing.stage_since
        };
        let source_url = req.source_url.clone().or(existing.source_url);
        let location = req.location.clone().or(existing.location);
        let compensation = req.compensation.clone().or(existing.compensation);
        let currency = req.currency.clone().or(existing.currency);
        let work_model = req.work_model.clone().or(existing.work_model);
        let score = req.score.or(existing.score);
        let dossier_path = req.dossier_path.clone().or(existing.dossier_path);
        let notes = req.notes.clone().or(existing.notes);

        tx.execute(
            "UPDATE jobs
             SET company = ?1, title = ?2, stage = ?3, stage_since = ?4,
                 source_url = ?5, location = ?6, compensation = ?7, currency = ?8,
                 work_model = ?9, score = ?10, dossier_path = ?11, notes = ?12,
                 updated_at = ?13
             WHERE id = ?14",
            params![
                company,
                title,
                stage.as_str(),
                stage_since,
                source_url,
                location,
                compensation,
                currency,
                work_model,
                score,
                dossier_path,
                notes,
                now,
                id
            ],
        )?;

        if stage != existing.stage {
            tx.execute(
                "INSERT INTO job_stage_history (id, job_id, from_stage, to_stage, reason, actor, changed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    Uuid::new_v4().to_string(),
                    id,
                    existing.stage.as_str(),
                    stage.as_str(),
                    Some("job updated"),
                    actor,
                    now
                ],
            )?;
        }

        let updated = Job {
            id: existing.id,
            external_key: existing.external_key,
            company,
            title,
            stage,
            stage_since,
            source_url,
            location,
            compensation,
            currency,
            work_model,
            score,
            dossier_path,
            notes,
            created_at: existing.created_at,
            updated_at: now,
        };
        tx.commit()?;
        Ok(updated)
    }

    pub fn delete_job(&self, id: &str) -> AppResult<()> {
        let conn = self.open()?;
        let affected = conn.execute("DELETE FROM jobs WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("job '{id}' not found")));
        }
        Ok(())
    }

    pub fn move_job_stage(
        &self,
        id: &str,
        new_stage: JobStage,
        reason: Option<&str>,
        actor: &str,
    ) -> AppResult<(Job, OutboxEvent)> {
        let mut conn = self.open()?;
        let tx = conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT id, external_key, company, title, stage, stage_since, source_url, location,
                        compensation, currency, work_model, score, dossier_path, notes, created_at, updated_at
                 FROM jobs WHERE id = ?1",
                params![id],
                row_to_job,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("job '{id}' not found")))?;

        let now = now_rfc3339();
        tx.execute(
            "UPDATE jobs SET stage = ?1, stage_since = ?2, updated_at = ?2 WHERE id = ?3",
            params![new_stage.as_str(), now, id],
        )?;

        tx.execute(
            "INSERT INTO job_stage_history (id, job_id, from_stage, to_stage, reason, actor, changed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                Uuid::new_v4().to_string(),
                id,
                existing.stage.as_str(),
                new_stage.as_str(),
                reason,
                actor,
                now
            ],
        )?;

        let outbox = insert_outbox_tx(
            &tx,
            "job.stage_changed",
            id,
            None,
            &json!({
                "job_id": id,
                "from_stage": existing.stage,
                "to_stage": new_stage,
                "reason": reason,
                "actor": actor,
            }),
            &now,
        )?;

        let updated = Job {
            stage: new_stage,
            stage_since: now.clone(),
            updated_at: now,
            ..existing
        };
        tx.commit()?;
        Ok((updated, outbox))
    }

    pub fn get_approval(&self, id: &str) -> AppResult<Option<Approval>> {
        let conn = self.open()?;
        let found = conn
            .query_row(
                "SELECT id, job_id, gate, revision_id, revision_number, payload_json, status,
                        decided_at, decided_by, decision_note, created_at, updated_at
                 FROM approvals WHERE id = ?1",
                params![id],
                row_to_approval,
            )
            .optional()?;
        Ok(found)
    }

    pub fn list_approvals(
        &self,
        status: Option<ApprovalStatus>,
        job_id: Option<&str>,
        gate: Option<ApprovalGate>,
    ) -> AppResult<Vec<Approval>> {
        let conn = self.open()?;
        let mut sql = String::from(
            "SELECT id, job_id, gate, revision_id, revision_number, payload_json, status,
                    decided_at, decided_by, decision_note, created_at, updated_at
             FROM approvals WHERE 1 = 1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(st) = status {
            binds.push(st.as_str().to_string());
            sql.push_str(&format!(" AND status = ?{}", binds.len()));
        }
        if let Some(jid) = job_id {
            binds.push(jid.to_string());
            sql.push_str(&format!(" AND job_id = ?{}", binds.len()));
        }
        if let Some(g) = gate {
            binds.push(g.as_str().to_string());
            sql.push_str(&format!(" AND gate = ?{}", binds.len()));
        }
        sql.push_str(" ORDER BY created_at DESC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), row_to_approval)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn create_approval(
        &self,
        req: &CreateApprovalRequest,
        actor: &str,
        authored_by: &str,
    ) -> AppResult<(Approval, OutboxEvent, bool)> {
        let mut conn = self.open()?;
        // IMMEDIATE takes the write lock up front so concurrent creates for the same
        // (job, gate) serialize instead of both computing the same revision number.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        let job_exists: Option<String> = tx
            .query_row(
                "SELECT id FROM jobs WHERE id = ?1",
                params![req.job_id],
                |r| r.get(0),
            )
            .optional()?;
        if job_exists.is_none() {
            return Err(AppError::NotFound(format!(
                "job '{}' not found",
                req.job_id
            )));
        }

        let client_revision_id = req
            .revision_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        // Retries carrying the same caller-supplied revision_id return the stored row.
        if let Some(ref rid) = client_revision_id {
            let existing = tx
                .query_row(
                    "SELECT id, job_id, gate, revision_id, revision_number, payload_json, status,
                            decided_at, decided_by, decision_note, created_at, updated_at
                     FROM approvals WHERE job_id = ?1 AND gate = ?2 AND revision_id = ?3",
                    params![req.job_id, req.gate.as_str(), rid],
                    row_to_approval,
                )
                .optional()?;
            if let Some(approval) = existing {
                let dedupe_key =
                    format!("approval_created:{}:{}", approval.id, approval.revision_id);
                let outbox = tx
                    .query_row(
                        "SELECT id, event_type, entity_id, dedupe_key, payload_json, status,
                                delivery_attempts, last_error, created_at, acked_at
                         FROM outbox WHERE dedupe_key = ?1",
                        params![dedupe_key],
                        row_to_outbox,
                    )
                    .optional()?
                    .ok_or_else(|| {
                        AppError::Conflict(format!(
                            "approval '{}' exists without its outbox event",
                            approval.id
                        ))
                    })?;
                tx.commit()?;
                return Ok((approval, outbox, false));
            }
        }

        let max_rev: i64 = tx.query_row(
            "SELECT coalesce(max(revision_number), 0) FROM approvals WHERE job_id = ?1 AND gate = ?2",
            params![req.job_id, req.gate.as_str()],
            |r| r.get(0),
        )?;
        let revision_number = max_rev + 1;
        let id = Uuid::new_v4().to_string();
        let revision_id =
            client_revision_id.unwrap_or_else(|| format!("rev_{}", Uuid::new_v4().simple()));

        let mut payload = normalize_approval_payload(req.payload_json.clone());
        // authored_by is derived from the authenticated caller, never from the payload.
        if let Value::Object(ref mut map) = payload {
            map.insert("authored_by".to_string(), json!(authored_by));
        }
        let payload_str = serde_json::to_string(&payload)
            .map_err(|e| AppError::BadRequest(format!("invalid payload_json: {e}")))?;
        let now = now_rfc3339();

        // Rev. N+1 replaces any still-pending Rev. N so only one revision can be decided.
        tx.execute(
            "UPDATE approvals SET status = 'superseded', updated_at = ?3
             WHERE job_id = ?1 AND gate = ?2 AND status = 'pending'",
            params![req.job_id, req.gate.as_str(), now],
        )?;

        tx.execute(
            "INSERT INTO approvals (id, job_id, gate, revision_id, revision_number, payload_json, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?7)",
            params![
                id,
                req.job_id,
                req.gate.as_str(),
                revision_id,
                revision_number,
                payload_str,
                now
            ],
        )?;

        let outbox = insert_outbox_tx(
            &tx,
            "approval.created",
            &id,
            Some(&format!("approval_created:{id}:{revision_id}")),
            &json!({
                "approval_id": id,
                "job_id": req.job_id,
                "gate": req.gate,
                "revision_id": revision_id,
                "revision_number": revision_number,
                "actor": actor,
            }),
            &now,
        )?;

        let approval = Approval {
            id,
            job_id: req.job_id.clone(),
            gate: req.gate,
            revision_id,
            revision_number,
            payload_json: payload,
            status: ApprovalStatus::Pending,
            decided_at: None,
            decided_by: None,
            decision_note: None,
            created_at: now.clone(),
            updated_at: now,
        };
        tx.commit()?;
        Ok((approval, outbox, true))
    }

    pub fn decide_approval(
        &self,
        id: &str,
        req: &DecideApprovalRequest,
        actor: &str,
    ) -> AppResult<(Approval, OutboxEvent)> {
        if req.revision_id.trim().is_empty() {
            return Err(AppError::BadRequest("revision_id is required".to_string()));
        }

        let mut conn = self.open()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT id, job_id, gate, revision_id, revision_number, payload_json, status,
                        decided_at, decided_by, decision_note, created_at, updated_at
                 FROM approvals WHERE id = ?1",
                params![id],
                row_to_approval,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("approval '{id}' not found")))?;

        if existing.status != ApprovalStatus::Pending {
            return Err(AppError::Conflict(format!(
                "approval '{id}' already decided with status '{}'",
                existing.status.as_str()
            )));
        }

        if existing.revision_id != req.revision_id {
            return Err(AppError::Conflict(format!(
                "revision_id mismatch for approval '{id}'"
            )));
        }

        let new_status = req.decision.as_status();
        let now = now_rfc3339();
        let affected = tx.execute(
            "UPDATE approvals
             SET status = ?1, decided_at = ?2, decided_by = ?3, decision_note = ?4, updated_at = ?2
             WHERE id = ?5 AND revision_id = ?6 AND status = 'pending'",
            params![
                new_status.as_str(),
                now,
                actor,
                req.decision_note,
                id,
                req.revision_id
            ],
        )?;
        if affected != 1 {
            return Err(AppError::Conflict(format!(
                "approval '{id}' could not be decided (concurrent update)"
            )));
        }

        // Deduplication key enforces exactly-once outbox dispatch per (approval, revision).
        let dedupe_key = format!("approval_decide:{}:{}", id, existing.revision_id);
        let outbox = insert_outbox_tx(
            &tx,
            "approval.decided",
            id,
            Some(&dedupe_key),
            &json!({
                "approval_id": id,
                "job_id": existing.job_id,
                "gate": existing.gate,
                "revision_id": existing.revision_id,
                "revision_number": existing.revision_number,
                "decision": new_status,
                "decision_note": req.decision_note,
                "decided_by": actor,
            }),
            &now,
        )?;

        let updated = Approval {
            status: new_status,
            decided_at: Some(now.clone()),
            decided_by: Some(actor.to_string()),
            decision_note: req.decision_note.clone(),
            updated_at: now,
            ..existing
        };
        tx.commit()?;
        Ok((updated, outbox))
    }

    /// Retires a pending approval that no longer needs an answer, e.g. one the user already
    /// decided on another channel. It only ever ends as `superseded`, so an agent can take its
    /// own question back but never answer it. Returns whether this call changed the row.
    pub fn withdraw_approval(
        &self,
        id: &str,
        req: &WithdrawApprovalRequest,
    ) -> AppResult<(Approval, bool)> {
        let mut conn = self.open()?;
        // IMMEDIATE serializes with a decision arriving at the same time: whoever commits
        // first wins and the other gets a conflict.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT id, job_id, gate, revision_id, revision_number, payload_json, status,
                        decided_at, decided_by, decision_note, created_at, updated_at
                 FROM approvals WHERE id = ?1",
                params![id],
                row_to_approval,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("approval '{id}' not found")))?;

        if existing.revision_id != req.revision_id {
            return Err(AppError::Conflict(format!(
                "revision_id mismatch for approval '{id}'"
            )));
        }
        match existing.status {
            ApprovalStatus::Pending => {}
            ApprovalStatus::Superseded => return Ok((existing, false)),
            decided => {
                return Err(AppError::Conflict(format!(
                    "approval '{id}' already decided with status '{}'",
                    decided.as_str()
                )));
            }
        }

        let now = now_rfc3339();
        // decided_at stays empty: nobody decided it here, and the scoreboard reads it as a
        // turnaround sample.
        tx.execute(
            "UPDATE approvals SET status = 'superseded', decision_note = ?1, updated_at = ?2
             WHERE id = ?3 AND status = 'pending'",
            params![req.reason, now, id],
        )?;
        tx.commit()?;
        let updated = Approval {
            status: ApprovalStatus::Superseded,
            decision_note: req.reason.clone(),
            updated_at: now,
            ..existing
        };
        Ok((updated, true))
    }

    pub fn list_schedules(
        &self,
        status: Option<ScheduleStatus>,
        job_id: Option<&str>,
    ) -> AppResult<Vec<Schedule>> {
        let conn = self.open()?;
        let mut sql = String::from(
            "SELECT id, job_id, title, proposed_start, proposed_end, timezone, status,
                    calendar_agent_status, external_event_id, conflict_alternatives_json,
                    notes, created_at, updated_at
             FROM schedules WHERE 1 = 1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(st) = status {
            binds.push(st.as_str().to_string());
            sql.push_str(&format!(" AND status = ?{}", binds.len()));
        }
        if let Some(jid) = job_id {
            binds.push(jid.to_string());
            sql.push_str(&format!(" AND job_id = ?{}", binds.len()));
        }
        sql.push_str(" ORDER BY proposed_start ASC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), row_to_schedule)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn create_schedule(
        &self,
        req: &CreateScheduleRequest,
        actor: &str,
    ) -> AppResult<(Schedule, OutboxEvent)> {
        if req.title.trim().is_empty()
            || req.proposed_start.trim().is_empty()
            || req.proposed_end.trim().is_empty()
        {
            return Err(AppError::BadRequest(
                "title, proposed_start, and proposed_end are required".to_string(),
            ));
        }

        let mut conn = self.open()?;
        let tx = conn.transaction()?;

        if let Some(ref jid) = req.job_id {
            let exists: Option<String> = tx
                .query_row("SELECT id FROM jobs WHERE id = ?1", params![jid], |r| {
                    r.get(0)
                })
                .optional()?;
            if exists.is_none() {
                return Err(AppError::NotFound(format!("job '{jid}' not found")));
            }
        }

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let timezone = req
            .timezone
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("UTC")
            .to_string();

        tx.execute(
            "INSERT INTO schedules (id, job_id, title, proposed_start, proposed_end, timezone,
                                    status, calendar_agent_status, notes, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'proposed', 'pending_handoff', ?7, ?8, ?8)",
            params![
                id,
                req.job_id,
                req.title,
                req.proposed_start,
                req.proposed_end,
                timezone,
                req.notes,
                now
            ],
        )?;

        let outbox = insert_outbox_tx(
            &tx,
            "schedule.proposed",
            &id,
            Some(&format!("schedule_proposed:{id}")),
            &json!({
                "schedule_id": id,
                "job_id": req.job_id,
                "title": req.title,
                "proposed_start": req.proposed_start,
                "proposed_end": req.proposed_end,
                "timezone": timezone,
                "calendar_agent_status": "pending_handoff",
                "actor": actor,
            }),
            &now,
        )?;

        let schedule = Schedule {
            id,
            job_id: req.job_id.clone(),
            title: req.title.clone(),
            proposed_start: req.proposed_start.clone(),
            proposed_end: req.proposed_end.clone(),
            timezone,
            status: ScheduleStatus::Proposed,
            calendar_agent_status: "pending_handoff".to_string(),
            external_event_id: None,
            conflict_alternatives_json: None,
            notes: req.notes.clone(),
            created_at: now.clone(),
            updated_at: now,
        };
        tx.commit()?;
        Ok((schedule, outbox))
    }

    pub fn update_schedule_status(
        &self,
        id: &str,
        req: &UpdateScheduleStatusRequest,
        actor: &str,
    ) -> AppResult<(Schedule, OutboxEvent)> {
        if req.calendar_agent_status.trim().is_empty() {
            return Err(AppError::BadRequest(
                "calendar_agent_status must be non-empty".to_string(),
            ));
        }

        let mut conn = self.open()?;
        let tx = conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT id, job_id, title, proposed_start, proposed_end, timezone, status,
                        calendar_agent_status, external_event_id, conflict_alternatives_json,
                        notes, created_at, updated_at
                 FROM schedules WHERE id = ?1",
                params![id],
                row_to_schedule,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("schedule '{id}' not found")))?;

        let now = now_rfc3339();
        let proposed_start = req
            .proposed_start
            .clone()
            .unwrap_or(existing.proposed_start);
        let proposed_end = req.proposed_end.clone().unwrap_or(existing.proposed_end);
        let external_event_id = req.external_event_id.clone().or(existing.external_event_id);
        let conflict_alternatives = req
            .conflict_alternatives_json
            .clone()
            .or(existing.conflict_alternatives_json);
        let conflict_str = conflict_alternatives
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| {
                AppError::BadRequest(format!("invalid conflict_alternatives_json: {e}"))
            })?;
        let notes = req.notes.clone().or(existing.notes);

        tx.execute(
            "UPDATE schedules
             SET status = ?1, calendar_agent_status = ?2, proposed_start = ?3, proposed_end = ?4,
                 external_event_id = ?5, conflict_alternatives_json = ?6, notes = ?7, updated_at = ?8
             WHERE id = ?9",
            params![
                req.status.as_str(),
                req.calendar_agent_status,
                proposed_start,
                proposed_end,
                external_event_id,
                conflict_str,
                notes,
                now,
                id
            ],
        )?;

        let outbox = insert_outbox_tx(
            &tx,
            "schedule.updated",
            id,
            None,
            &json!({
                "schedule_id": id,
                "job_id": existing.job_id,
                "status": req.status,
                "calendar_agent_status": req.calendar_agent_status,
                "external_event_id": external_event_id,
                "actor": actor,
            }),
            &now,
        )?;

        let updated = Schedule {
            id: existing.id,
            job_id: existing.job_id,
            title: existing.title,
            proposed_start,
            proposed_end,
            timezone: existing.timezone,
            status: req.status,
            calendar_agent_status: req.calendar_agent_status.clone(),
            external_event_id,
            conflict_alternatives_json: conflict_alternatives,
            notes,
            created_at: existing.created_at,
            updated_at: now,
        };
        tx.commit()?;
        Ok((updated, outbox))
    }

    /// Lists events for the `career-hub-tools` consumer. `chat.*` events belong to the
    /// platform adapter's inbox and are excluded so the two consumers never overlap.
    pub fn list_outbox(&self, status: Option<&str>, limit: i64) -> AppResult<Vec<OutboxEvent>> {
        let conn = self.open()?;
        let clamped_limit = limit.clamp(1, 500);
        let (sql, binds): (String, Vec<String>) = if let Some(st) = status {
            (
                "SELECT id, event_type, entity_id, dedupe_key, payload_json, status,
                        delivery_attempts, last_error, created_at, acked_at
                 FROM outbox WHERE status = ?1 AND event_type NOT LIKE 'chat.%'
                 ORDER BY created_at ASC LIMIT ?2"
                    .to_string(),
                vec![st.to_string(), clamped_limit.to_string()],
            )
        } else {
            (
                "SELECT id, event_type, entity_id, dedupe_key, payload_json, status,
                        delivery_attempts, last_error, created_at, acked_at
                 FROM outbox WHERE event_type NOT LIKE 'chat.%'
                 ORDER BY created_at ASC LIMIT ?1"
                    .to_string(),
                vec![clamped_limit.to_string()],
            )
        };

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), row_to_outbox)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn ack_outbox(&self, id: &str) -> AppResult<OutboxEvent> {
        let conn = self.open()?;
        let now = now_rfc3339();
        let affected = conn.execute(
            "UPDATE outbox SET status = 'acked', acked_at = coalesce(acked_at, ?1) WHERE id = ?2",
            params![now, id],
        )?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("outbox event '{id}' not found")));
        }
        conn.query_row(
            "SELECT id, event_type, entity_id, dedupe_key, payload_json, status,
                    delivery_attempts, last_error, created_at, acked_at
             FROM outbox WHERE id = ?1",
            params![id],
            row_to_outbox,
        )
        .map_err(AppError::from)
    }

    pub fn record_outbox_delivery_attempt(&self, id: &str, error: Option<&str>) -> AppResult<()> {
        let conn = self.open()?;
        conn.execute(
            "UPDATE outbox SET delivery_attempts = delivery_attempts + 1, last_error = ?1 WHERE id = ?2",
            params![error, id],
        )?;
        Ok(())
    }

    pub fn dashboard_summary(&self) -> AppResult<DashboardSummary> {
        let conn = self.open()?;
        let mut jobs_by_stage: BTreeMap<String, i64> = JobStage::ALL
            .iter()
            .map(|s| (s.as_str().to_string(), 0))
            .collect();

        let mut total_jobs = 0_i64;
        let mut stmt = conn.prepare("SELECT stage, COUNT(*) FROM jobs GROUP BY stage")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (stage, count) = row?;
            total_jobs += count;
            jobs_by_stage.insert(stage, count);
        }

        let pending_approvals: i64 = conn.query_row(
            "SELECT COUNT(*) FROM approvals WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )?;
        let upcoming_schedules: i64 = conn.query_row(
            "SELECT COUNT(*) FROM schedules WHERE status IN ('proposed', 'confirmed', 'rescheduled')",
            [],
            |r| r.get(0),
        )?;
        let pending_outbox: i64 = conn.query_row(
            "SELECT COUNT(*) FROM outbox WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )?;

        Ok(DashboardSummary {
            account_id: self.account_id.clone(),
            total_jobs,
            jobs_by_stage,
            pending_approvals,
            upcoming_schedules,
            pending_outbox,
        })
    }

    pub fn weekly_scoreboard(&self) -> AppResult<WeeklyScoreboard> {
        let conn = self.open()?;
        let now = Utc::now();
        let since = (now - Duration::days(7)).to_rfc3339();
        let week_label = now.format("%G-W%V").to_string();

        let jobs_evaluated: i64 = conn.query_row(
            "SELECT COUNT(*) FROM jobs
             WHERE created_at >= ?1 OR (score IS NOT NULL AND updated_at >= ?1)",
            params![since],
            |r| r.get(0),
        )?;

        let applications_submitted: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT job_id) FROM (
                SELECT job_id FROM job_stage_history WHERE to_stage = 'applied' AND changed_at >= ?1
                UNION
                SELECT id AS job_id FROM jobs WHERE stage = 'applied' AND stage_since >= ?1
             )",
            params![since],
            |r| r.get(0),
        )?;

        let interviews_scheduled: i64 = conn.query_row(
            "SELECT COUNT(*) FROM schedules
             WHERE created_at >= ?1 AND status != 'cancelled'",
            params![since],
            |r| r.get(0),
        )?;

        let responses_received: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT job_id) FROM (
                SELECT job_id FROM job_stage_history
                WHERE to_stage IN ('screening', 'interview', 'offer', 'rejected') AND changed_at >= ?1
                UNION
                SELECT id AS job_id FROM jobs
                WHERE stage IN ('screening', 'interview', 'offer', 'rejected') AND stage_since >= ?1
             )",
            params![since],
            |r| r.get(0),
        )?;

        let mut stmt = conn.prepare(
            "SELECT created_at, decided_at FROM approvals
             WHERE decided_at IS NOT NULL AND decided_at >= ?1",
        )?;
        let rows = stmt.query_map(params![since], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;

        let mut turnaround_sum_hours = 0.0_f64;
        let mut turnaround_count = 0_u64;
        for row in rows {
            let (created_raw, decided_raw) = row?;
            if let (Ok(created), Ok(decided)) = (
                DateTime::parse_from_rfc3339(&created_raw),
                DateTime::parse_from_rfc3339(&decided_raw),
            ) {
                let secs = (decided.with_timezone(&Utc) - created.with_timezone(&Utc))
                    .num_seconds()
                    .max(0);
                turnaround_sum_hours += secs as f64 / 3600.0;
                turnaround_count += 1;
            }
        }
        let approval_turnaround_hours = if turnaround_count > 0 {
            let avg = turnaround_sum_hours / turnaround_count as f64;
            Some((avg * 10.0).round() / 10.0)
        } else {
            None
        };

        Ok(WeeklyScoreboard {
            week_label,
            jobs_evaluated,
            applications_submitted,
            interviews_scheduled,
            responses_received,
            approval_turnaround_hours,
        })
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn list_threads(
        &self,
        kind: Option<ThreadKind>,
        job_id: Option<&str>,
    ) -> AppResult<Vec<ChatThread>> {
        let conn = self.open()?;
        let mut sql = String::from(
            "SELECT t.id, t.kind, t.slug, t.job_id, t.title, t.language, t.auto_tts, t.pinned,
                    t.created_at, t.updated_at,
                    (SELECT COUNT(*) FROM chat_messages m
                     WHERE m.thread_id = t.id
                       AND (r.last_read_at IS NULL OR m.created_at > r.last_read_at)) AS unread_count,
                    (SELECT m2.content FROM chat_messages m2
                     WHERE m2.thread_id = t.id ORDER BY m2.created_at DESC, m2.rowid DESC LIMIT 1) AS last_preview,
                    (SELECT m3.created_at FROM chat_messages m3
                     WHERE m3.thread_id = t.id ORDER BY m3.created_at DESC, m3.rowid DESC LIMIT 1) AS last_at
             FROM chat_threads t
             LEFT JOIN thread_read_state r ON r.thread_id = t.id
             WHERE 1 = 1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(k) = kind {
            binds.push(k.as_str().to_string());
            sql.push_str(&format!(" AND t.kind = ?{}", binds.len()));
        }
        if let Some(jid) = job_id
            && !jid.trim().is_empty()
        {
            binds.push(jid.trim().to_string());
            sql.push_str(&format!(" AND t.job_id = ?{}", binds.len()));
        }
        sql.push_str(" ORDER BY t.pinned DESC, t.updated_at DESC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), row_to_chat_thread)?;
        let mut threads = Vec::new();
        for item in rows {
            threads.push(item?);
        }
        Ok(threads)
    }

    pub fn get_thread(&self, id_or_slug: &str) -> AppResult<Option<ChatThread>> {
        let conn = self.open()?;
        get_thread_conn(&conn, id_or_slug)
    }

    pub fn create_or_get_thread(
        &self,
        req: &CreateThreadRequest,
    ) -> AppResult<(ChatThread, UpsertOutcome)> {
        let mut conn = self.open()?;
        let tx = conn.transaction()?;

        let inferred_kind = if req.job_id.is_some() {
            req.kind.unwrap_or(ThreadKind::Job)
        } else {
            req.kind.unwrap_or(ThreadKind::Topic)
        };

        if let Some(ref job_id) = req.job_id {
            let trimmed_job = job_id.trim();
            if trimmed_job.is_empty() {
                return Err(AppError::BadRequest("job_id must not be empty".to_string()));
            }
            let job_meta: Option<(String, String)> = tx
                .query_row(
                    "SELECT company, title FROM jobs WHERE id = ?1",
                    params![trimmed_job],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((company, job_title)) = job_meta else {
                return Err(AppError::NotFound(format!("job '{trimmed_job}' not found")));
            };

            if let Some(existing_id) = tx
                .query_row(
                    "SELECT id FROM chat_threads WHERE job_id = ?1",
                    params![trimmed_job],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                let thread = get_thread_conn(&tx, &existing_id)?.ok_or_else(|| {
                    AppError::Internal("existing job thread vanished".to_string())
                })?;
                tx.commit()?;
                return Ok((thread, UpsertOutcome::Unchanged));
            }

            let title = req
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{company} - {job_title}"));

            let id = Uuid::new_v4().to_string();
            let now = now_rfc3339();
            tx.execute(
                "INSERT INTO chat_threads (id, kind, slug, job_id, title, language, auto_tts, pinned, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                params![
                    id,
                    inferred_kind.as_str(),
                    req.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                    trimmed_job,
                    title,
                    req.language,
                    i64::from(req.auto_tts.unwrap_or(false)),
                    i64::from(req.pinned.unwrap_or(false)),
                    now
                ],
            )?;
            let thread = get_thread_conn(&tx, &id)?
                .ok_or_else(|| AppError::Internal("created job thread missing".to_string()))?;
            tx.commit()?;
            return Ok((thread, UpsertOutcome::Created));
        }

        if let Some(ref slug) = req.slug {
            let trimmed_slug = slug.trim();
            if !trimmed_slug.is_empty()
                && let Some(existing) = get_thread_conn(&tx, trimmed_slug)?
            {
                tx.commit()?;
                return Ok((existing, UpsertOutcome::Unchanged));
            }
        }

        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| req.slug.clone())
            .ok_or_else(|| AppError::BadRequest("title or slug is required".to_string()))?;

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO chat_threads (id, kind, slug, job_id, title, language, auto_tts, pinned, created_at, updated_at)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id,
                inferred_kind.as_str(),
                req.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                title,
                req.language,
                i64::from(req.auto_tts.unwrap_or(false)),
                i64::from(req.pinned.unwrap_or(false)),
                now
            ],
        )?;
        let thread = get_thread_conn(&tx, &id)?
            .ok_or_else(|| AppError::Internal("created thread missing".to_string()))?;
        tx.commit()?;
        Ok((thread, UpsertOutcome::Created))
    }

    pub fn list_messages(
        &self,
        thread_id_or_slug: &str,
        limit: i64,
        before: Option<&str>,
    ) -> AppResult<Vec<ChatMessage>> {
        let conn = self.open()?;
        let thread = get_thread_conn(&conn, thread_id_or_slug)?
            .ok_or_else(|| AppError::NotFound(format!("thread '{thread_id_or_slug}' not found")))?;

        let capped = limit.clamp(1, 200);
        let mut messages = Vec::new();
        if let Some(before_ts) = before.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, sender_kind, sender_actor, role, content, content_type,
                        metadata_json, voice_note_id, client_message_id, created_at
                 FROM chat_messages
                 WHERE thread_id = ?1 AND created_at < ?2
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT ?3",
            )?;
            let rows =
                stmt.query_map(params![thread.id, before_ts, capped], row_to_chat_message)?;
            for item in rows {
                messages.push(item?);
            }
            messages.reverse();
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, sender_kind, sender_actor, role, content, content_type,
                        metadata_json, voice_note_id, client_message_id, created_at
                 FROM chat_messages
                 WHERE thread_id = ?1
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![thread.id, capped], row_to_chat_message)?;
            for item in rows {
                messages.push(item?);
            }
            messages.reverse();
        }
        Ok(messages)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_message(
        &self,
        thread_id_or_slug: &str,
        sender_kind: &str,
        sender_actor: &str,
        role: &str,
        content: &str,
        content_type: &str,
        metadata_json: Option<&Value>,
        voice_note_id: Option<&str>,
        client_message_id: Option<&str>,
        emit_user_outbox: bool,
    ) -> AppResult<(ChatThread, ChatMessage, Option<OutboxEvent>, bool)> {
        let trimmed = content.trim();
        if trimmed.is_empty() && content_type == "text" {
            return Err(AppError::BadRequest(
                "message content must not be empty".to_string(),
            ));
        }

        let mut conn = self.open()?;
        let tx = conn.transaction()?;

        let thread = get_thread_conn(&tx, thread_id_or_slug)?
            .ok_or_else(|| AppError::NotFound(format!("thread '{thread_id_or_slug}' not found")))?;

        if let Some(cid) = client_message_id.map(str::trim).filter(|s| !s.is_empty())
            && let Some(existing) = tx
                .query_row(
                    "SELECT id, thread_id, sender_kind, sender_actor, role, content, content_type,
                            metadata_json, voice_note_id, client_message_id, created_at
                     FROM chat_messages WHERE client_message_id = ?1",
                    params![cid],
                    row_to_chat_message,
                )
                .optional()?
        {
            tx.commit()?;
            return Ok((thread, existing, None, false));
        }

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let meta_str = metadata_json
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| {
                AppError::Internal(format!("failed to serialize message metadata: {e}"))
            })?;

        tx.execute(
            "INSERT INTO chat_messages
                (id, thread_id, sender_kind, sender_actor, role, content, content_type, metadata_json, voice_note_id, client_message_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                thread.id,
                sender_kind,
                sender_actor,
                role,
                content,
                content_type,
                meta_str,
                voice_note_id,
                client_message_id.map(str::trim).filter(|s| !s.is_empty()),
                now
            ],
        )?;

        tx.execute(
            "INSERT INTO messages_fts (message_id, thread_id, content, thread_title)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, thread.id, content, thread.title],
        )?;

        tx.execute(
            "UPDATE chat_threads SET updated_at = ?1 WHERE id = ?2",
            params![now, thread.id],
        )?;

        let outbox = if emit_user_outbox {
            // The agent sees one conversation, not the app around it: say which job it is about.
            let job = match thread.job_id.as_deref() {
                Some(job_id) => tx
                    .query_row(
                        "SELECT external_key, company, title FROM jobs WHERE id = ?1",
                        params![job_id],
                        |r| {
                            Ok(json!({
                                "external_key": r.get::<_, Option<String>>(0)?,
                                "company": r.get::<_, String>(1)?,
                                "title": r.get::<_, String>(2)?,
                            }))
                        },
                    )
                    .optional()?,
                None => None,
            };
            let ev = insert_outbox_tx(
                &tx,
                "chat.user_message",
                &id,
                Some(&format!("chat_msg:{id}")),
                &json!({
                    "message_id": id,
                    "thread_id": thread.id,
                    "thread_slug": thread.slug,
                    "thread_kind": thread.kind,
                    "job_id": thread.job_id,
                    "job": job,
                    "sender_actor": sender_actor,
                    "content": content,
                    "content_type": content_type,
                    "voice_note_id": voice_note_id,
                    "metadata": metadata_json,
                }),
                &now,
            )?;
            Some(ev)
        } else {
            None
        };

        let msg = ChatMessage {
            id,
            thread_id: thread.id.clone(),
            sender_kind: sender_kind.to_string(),
            sender_actor: sender_actor.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            content_type: content_type.to_string(),
            metadata_json: metadata_json.cloned(),
            voice_note_id: voice_note_id.map(ToString::to_string),
            client_message_id: client_message_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            created_at: now,
        };

        let updated_thread = get_thread_conn(&tx, &thread.id)?.unwrap_or(thread);
        tx.commit()?;
        Ok((updated_thread, msg, outbox, true))
    }

    pub fn mark_thread_read(
        &self,
        thread_id_or_slug: &str,
        last_read_message_id: Option<&str>,
    ) -> AppResult<ThreadReadState> {
        let conn = self.open()?;
        let thread = get_thread_conn(&conn, thread_id_or_slug)?
            .ok_or_else(|| AppError::NotFound(format!("thread '{thread_id_or_slug}' not found")))?;
        let now = now_rfc3339();
        let resolved_msg_id = match last_read_message_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(mid) => Some(mid.to_string()),
            None => conn
                .query_row(
                    "SELECT id FROM chat_messages WHERE thread_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    params![thread.id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?,
        };
        conn.execute(
            "INSERT INTO thread_read_state (thread_id, last_read_message_id, last_read_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(thread_id) DO UPDATE SET last_read_message_id = excluded.last_read_message_id, last_read_at = excluded.last_read_at",
            params![thread.id, resolved_msg_id, now],
        )?;
        Ok(ThreadReadState {
            thread_id: thread.id,
            last_read_message_id: resolved_msg_id,
            last_read_at: now,
        })
    }

    pub fn search_messages(
        &self,
        query: &str,
        thread_id: Option<&str>,
        limit: i64,
    ) -> AppResult<Vec<ChatSearchHit>> {
        let fts_query = sanitize_fts5_query(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.open()?;
        let capped = limit.clamp(1, 100);
        let mut hits = Vec::new();

        if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
            let resolved = get_thread_conn(&conn, tid)?
                .map(|t| t.id)
                .unwrap_or_else(|| tid.to_string());
            let mut stmt = conn.prepare(
                "SELECT f.message_id, f.thread_id, f.thread_title, m.role, m.sender_actor,
                        snippet(messages_fts, 2, '[', ']', '...', 16), m.created_at
                 FROM messages_fts f
                 JOIN chat_messages m ON m.id = f.message_id
                 WHERE messages_fts MATCH ?1 AND f.thread_id = ?2
                 ORDER BY bm25(messages_fts), m.created_at DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![fts_query, resolved, capped], row_to_search_hit)?;
            for item in rows {
                hits.push(item?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT f.message_id, f.thread_id, f.thread_title, m.role, m.sender_actor,
                        snippet(messages_fts, 2, '[', ']', '...', 16), m.created_at
                 FROM messages_fts f
                 JOIN chat_messages m ON m.id = f.message_id
                 WHERE messages_fts MATCH ?1
                 ORDER BY bm25(messages_fts), m.created_at DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![fts_query, capped], row_to_search_hit)?;
            for item in rows {
                hits.push(item?);
            }
        }
        Ok(hits)
    }

    /// Only events the platform adapter consumes. `approval.decided` stays on `/outbox`
    /// for `career-hub-tools`; acking it here would hide it from that consumer.
    pub fn list_platform_inbox(&self, limit: i64) -> AppResult<Vec<OutboxEvent>> {
        let conn = self.open()?;
        let capped = limit.clamp(1, 200);
        let mut stmt = conn.prepare(
            "SELECT id, event_type, entity_id, dedupe_key, payload_json, status,
                    delivery_attempts, last_error, created_at, acked_at
             FROM outbox
             WHERE status = 'pending'
               AND event_type IN ('chat.user_message', 'card.action')
             ORDER BY created_at ASC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![capped], row_to_outbox)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn upsert_push_subscription(
        &self,
        req: &CreatePushSubscriptionRequest,
    ) -> AppResult<PushSubscription> {
        let endpoint = req.endpoint.trim();
        if endpoint.is_empty()
            || !(endpoint.starts_with("https://") || endpoint.starts_with("http://"))
        {
            return Err(AppError::BadRequest(
                "push subscription endpoint must be a valid http(s) URL".to_string(),
            ));
        }
        let p256dh = req.keys.p256dh.trim();
        let auth = req.keys.auth.trim();
        if p256dh.is_empty() || auth.is_empty() {
            return Err(AppError::BadRequest(
                "push subscription keys p256dh and auth are required".to_string(),
            ));
        }
        let preview_mode = match req.preview_mode.as_deref().map(str::trim) {
            Some("discreet") => "discreet",
            None | Some("") | Some("full") => "full",
            Some(other) => {
                return Err(AppError::BadRequest(format!(
                    "invalid preview_mode '{other}' (expected 'full' or 'discreet')"
                )));
            }
        };

        let quiet_start = normalize_quiet_hour(req.quiet_hours_start.as_deref())?;
        let quiet_end = normalize_quiet_hour(req.quiet_hours_end.as_deref())?;
        let offset_minutes = req.quiet_hours_utc_offset_minutes.unwrap_or(0);
        if !(-14 * 60..=14 * 60).contains(&offset_minutes) {
            return Err(AppError::BadRequest(
                "quiet_hours_utc_offset_minutes must be within +/-840".to_string(),
            ));
        }

        let conn = self.open()?;
        let now = now_rfc3339();
        let new_id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO push_subscriptions
                (id, endpoint, p256dh, auth, device_label, preview_mode, quiet_hours_start, quiet_hours_end, quiet_hours_utc_offset_minutes, status, last_error, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', NULL, ?10, ?10)
             ON CONFLICT(endpoint) DO UPDATE SET
                p256dh = excluded.p256dh,
                auth = excluded.auth,
                device_label = excluded.device_label,
                preview_mode = excluded.preview_mode,
                quiet_hours_start = excluded.quiet_hours_start,
                quiet_hours_end = excluded.quiet_hours_end,
                quiet_hours_utc_offset_minutes = excluded.quiet_hours_utc_offset_minutes,
                status = 'active',
                last_error = NULL,
                updated_at = excluded.updated_at",
            params![
                new_id,
                endpoint,
                p256dh,
                auth,
                req.device_label,
                preview_mode,
                quiet_start,
                quiet_end,
                offset_minutes,
                now
            ],
        )?;

        conn.query_row(
            "SELECT id, endpoint, p256dh, auth, device_label, preview_mode,
                    quiet_hours_start, quiet_hours_end, quiet_hours_utc_offset_minutes,
                    status, last_error, created_at, updated_at
             FROM push_subscriptions WHERE endpoint = ?1",
            params![endpoint],
            row_to_push_subscription,
        )
        .map_err(AppError::from)
    }

    pub fn list_push_subscriptions(&self, active_only: bool) -> AppResult<Vec<PushSubscription>> {
        let conn = self.open()?;
        let sql = if active_only {
            "SELECT id, endpoint, p256dh, auth, device_label, preview_mode,
                    quiet_hours_start, quiet_hours_end, quiet_hours_utc_offset_minutes,
                    status, last_error, created_at, updated_at
             FROM push_subscriptions WHERE status = 'active' ORDER BY updated_at DESC"
        } else {
            "SELECT id, endpoint, p256dh, auth, device_label, preview_mode,
                    quiet_hours_start, quiet_hours_end, quiet_hours_utc_offset_minutes,
                    status, last_error, created_at, updated_at
             FROM push_subscriptions ORDER BY updated_at DESC"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], row_to_push_subscription)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn delete_push_subscription(&self, id: &str) -> AppResult<()> {
        let conn = self.open()?;
        let affected = conn.execute("DELETE FROM push_subscriptions WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(AppError::NotFound(format!(
                "push subscription '{id}' not found"
            )));
        }
        Ok(())
    }

    pub fn mark_push_subscription_expired(&self, id: &str, reason: &str) -> AppResult<()> {
        let conn = self.open()?;
        conn.execute(
            "UPDATE push_subscriptions SET status = 'expired', last_error = ?1, updated_at = ?2 WHERE id = ?3",
            params![reason, now_rfc3339(), id],
        )?;
        Ok(())
    }

    pub fn record_push_subscription_error(&self, id: &str, reason: &str) -> AppResult<()> {
        let conn = self.open()?;
        conn.execute(
            "UPDATE push_subscriptions SET last_error = ?1, updated_at = ?2 WHERE id = ?3",
            params![reason, now_rfc3339(), id],
        )?;
        Ok(())
    }

    pub fn get_voice_user_settings(&self) -> AppResult<VoiceUserSettings> {
        let conn = self.open()?;
        let row = conn
            .query_row(
                "SELECT account_id, engine_preference, default_language, auto_tts, updated_at
                 FROM voice_user_settings WHERE account_id = ?1",
                params![self.account_id],
                |r| {
                    let auto_tts: i64 = r.get(3)?;
                    Ok(VoiceUserSettings {
                        account_id: r.get(0)?,
                        engine_preference: r.get(1)?,
                        default_language: r.get(2)?,
                        auto_tts: auto_tts != 0,
                        updated_at: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_else(|| VoiceUserSettings {
            account_id: self.account_id.clone(),
            engine_preference: "auto".to_string(),
            default_language: "pt".to_string(),
            auto_tts: false,
            updated_at: now_rfc3339(),
        }))
    }

    pub fn upsert_voice_user_settings(
        &self,
        engine_preference: Option<&str>,
        default_language: Option<&str>,
        auto_tts: Option<bool>,
    ) -> AppResult<VoiceUserSettings> {
        let current = self.get_voice_user_settings()?;
        let next_engine = engine_preference
            .map(ToString::to_string)
            .unwrap_or(current.engine_preference);
        let next_lang = default_language
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(current.default_language);
        let next_auto_tts = auto_tts.unwrap_or(current.auto_tts);
        let now = now_rfc3339();
        let conn = self.open()?;
        conn.execute(
            "INSERT INTO voice_user_settings (account_id, engine_preference, default_language, auto_tts, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account_id) DO UPDATE SET
                engine_preference = excluded.engine_preference,
                default_language = excluded.default_language,
                auto_tts = excluded.auto_tts,
                updated_at = excluded.updated_at",
            params![
                self.account_id,
                next_engine,
                next_lang,
                i64::from(next_auto_tts),
                now
            ],
        )?;
        Ok(VoiceUserSettings {
            account_id: self.account_id.clone(),
            engine_preference: next_engine,
            default_language: next_lang,
            auto_tts: next_auto_tts,
            updated_at: now,
        })
    }

    pub fn get_voice_device_settings(&self, device_id: &str) -> AppResult<VoiceDeviceSettings> {
        let conn = self.open()?;
        let row = conn
            .query_row(
                "SELECT device_id, stt_location, updated_at
                 FROM voice_device_settings WHERE device_id = ?1",
                params![device_id],
                |r| {
                    Ok(VoiceDeviceSettings {
                        device_id: r.get(0)?,
                        stt_location: r.get(1)?,
                        updated_at: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_else(|| VoiceDeviceSettings {
            device_id: device_id.to_string(),
            stt_location: "auto".to_string(),
            updated_at: now_rfc3339(),
        }))
    }

    pub fn upsert_voice_device_settings(
        &self,
        device_id: &str,
        stt_location: &str,
    ) -> AppResult<VoiceDeviceSettings> {
        let clean_id = device_id.trim();
        if clean_id.is_empty() || clean_id.len() > 128 {
            return Err(AppError::BadRequest(
                "device_id must be 1..=128 characters".to_string(),
            ));
        }
        let now = now_rfc3339();
        let conn = self.open()?;
        conn.execute(
            "INSERT INTO voice_device_settings (device_id, stt_location, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(device_id) DO UPDATE SET
                stt_location = excluded.stt_location,
                updated_at = excluded.updated_at",
            params![clean_id, stt_location, now],
        )?;
        Ok(VoiceDeviceSettings {
            device_id: clean_id.to_string(),
            stt_location: stt_location.to_string(),
            updated_at: now,
        })
    }

    pub fn create_voice_call(
        &self,
        thread_id: Option<&str>,
        room_name: &str,
        gateway_session_id: Option<&str>,
        language: &str,
        engine_preference: &str,
        stt_location: &str,
    ) -> AppResult<VoiceCall> {
        let conn = self.open()?;
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        conn.execute(
            "INSERT INTO voice_calls
                (id, thread_id, room_name, gateway_session_id, language, engine_preference, stt_location, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8)",
            params![
                id,
                thread_id,
                room_name,
                gateway_session_id,
                language,
                engine_preference,
                stt_location,
                now
            ],
        )?;
        Ok(VoiceCall {
            id,
            thread_id: thread_id.map(ToString::to_string),
            room_name: room_name.to_string(),
            gateway_session_id: gateway_session_id.map(ToString::to_string),
            language: language.to_string(),
            engine_preference: engine_preference.to_string(),
            stt_location: stt_location.to_string(),
            status: "active".to_string(),
            created_at: now,
            ended_at: None,
        })
    }

    pub fn get_voice_call(&self, id: &str) -> AppResult<Option<VoiceCall>> {
        let conn = self.open()?;
        conn.query_row(
            "SELECT id, thread_id, room_name, gateway_session_id, language, engine_preference, stt_location, status, created_at, ended_at
             FROM voice_calls WHERE id = ?1",
            params![id],
            row_to_voice_call,
        )
        .optional()
        .map_err(AppError::from)
    }

    pub fn end_voice_call(&self, id: &str) -> AppResult<VoiceCall> {
        let conn = self.open()?;
        let now = now_rfc3339();
        let affected = conn.execute(
            "UPDATE voice_calls SET status = 'ended', ended_at = coalesce(ended_at, ?1) WHERE id = ?2",
            params![now, id],
        )?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("voice call '{id}' not found")));
        }
        conn.query_row(
            "SELECT id, thread_id, room_name, gateway_session_id, language, engine_preference, stt_location, status, created_at, ended_at
             FROM voice_calls WHERE id = ?1",
            params![id],
            row_to_voice_call,
        )
        .map_err(AppError::from)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_voice_note(
        &self,
        id: &str,
        thread_id: Option<&str>,
        message_id: Option<&str>,
        filename: &str,
        mime_type: &str,
        size_bytes: i64,
        duration_secs: Option<f64>,
        language: Option<&str>,
        transcript: Option<&str>,
        stt_endpoint: Option<&str>,
        stt_status: &str,
        stt_error: Option<&str>,
        storage_rel_path: &str,
    ) -> AppResult<VoiceNote> {
        let conn = self.open()?;
        let now = now_rfc3339();
        conn.execute(
            "INSERT INTO voice_notes
                (id, thread_id, message_id, filename, mime_type, size_bytes, duration_secs, language,
                 transcript, stt_endpoint, stt_status, stt_error, storage_rel_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                id,
                thread_id,
                message_id,
                filename,
                mime_type,
                size_bytes,
                duration_secs,
                language,
                transcript,
                stt_endpoint,
                stt_status,
                stt_error,
                storage_rel_path,
                now
            ],
        )?;
        Ok(VoiceNote {
            id: id.to_string(),
            thread_id: thread_id.map(ToString::to_string),
            message_id: message_id.map(ToString::to_string),
            filename: filename.to_string(),
            mime_type: mime_type.to_string(),
            size_bytes,
            duration_secs,
            language: language.map(ToString::to_string),
            transcript: transcript.map(ToString::to_string),
            stt_endpoint: stt_endpoint.map(ToString::to_string),
            stt_status: stt_status.to_string(),
            stt_error: stt_error.map(ToString::to_string),
            storage_rel_path: storage_rel_path.to_string(),
            created_at: now,
        })
    }

    pub fn link_voice_note_message(&self, note_id: &str, message_id: &str) -> AppResult<()> {
        let conn = self.open()?;
        conn.execute(
            "UPDATE voice_notes SET message_id = ?1 WHERE id = ?2",
            params![message_id, note_id],
        )?;
        Ok(())
    }

    pub fn get_voice_note(&self, id: &str) -> AppResult<Option<VoiceNote>> {
        let conn = self.open()?;
        conn.query_row(
            "SELECT id, thread_id, message_id, filename, mime_type, size_bytes, duration_secs,
                    language, transcript, stt_endpoint, stt_status, stt_error, storage_rel_path, created_at
             FROM voice_notes WHERE id = ?1",
            params![id],
            row_to_voice_note,
        )
        .optional()
        .map_err(AppError::from)
    }

    pub fn list_radio_playback_states(
        &self,
    ) -> AppResult<std::collections::HashMap<String, RadioPlaybackState>> {
        let conn = self.open()?;
        let mut stmt = conn.prepare(
            "SELECT episode_id, position_secs, completed, updated_at FROM radio_playback_state",
        )?;
        let rows = stmt.query_map([], |r| {
            let completed: i64 = r.get(2)?;
            Ok(RadioPlaybackState {
                episode_id: r.get(0)?,
                position_secs: r.get(1)?,
                completed: completed != 0,
                updated_at: r.get(3)?,
            })
        })?;
        let mut map = std::collections::HashMap::new();
        for item in rows {
            let st = item?;
            map.insert(st.episode_id.clone(), st);
        }
        Ok(map)
    }

    pub fn upsert_radio_playback_state(
        &self,
        episode_id: &str,
        position_secs: f64,
        completed: bool,
    ) -> AppResult<RadioPlaybackState> {
        let now = now_rfc3339();
        let clamped_pos = if position_secs.is_finite() && position_secs >= 0.0 {
            position_secs
        } else {
            0.0
        };
        let conn = self.open()?;
        conn.execute(
            "INSERT INTO radio_playback_state (episode_id, position_secs, completed, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(episode_id) DO UPDATE SET
                position_secs = excluded.position_secs,
                completed = excluded.completed,
                updated_at = excluded.updated_at",
            params![episode_id, clamped_pos, i64::from(completed), now],
        )?;
        Ok(RadioPlaybackState {
            episode_id: episode_id.to_string(),
            position_secs: clamped_pos,
            completed,
            updated_at: now,
        })
    }

    pub fn insert_ats_analysis(
        &self,
        job_id: Option<&str>,
        template: &str,
        mode: &str,
        overall_score: f64,
        result_json: &Value,
    ) -> AppResult<AtsAnalysisRecord> {
        let conn = self.open()?;
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let raw_json = serde_json::to_string(result_json)
            .map_err(|e| AppError::Internal(format!("failed to serialize ATS result: {e}")))?;
        conn.execute(
            "INSERT INTO ats_analyses (id, job_id, template, mode, overall_score, result_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, job_id, template, mode, overall_score, raw_json, now],
        )?;
        Ok(AtsAnalysisRecord {
            id,
            job_id: job_id.map(ToString::to_string),
            template: template.to_string(),
            mode: mode.to_string(),
            overall_score,
            result_json: result_json.clone(),
            created_at: now,
        })
    }

    pub fn list_ats_analyses(
        &self,
        job_id: Option<&str>,
        limit: i64,
    ) -> AppResult<Vec<AtsAnalysisRecord>> {
        let conn = self.open()?;
        let capped = limit.clamp(1, 100);
        let mut out = Vec::new();
        if let Some(jid) = job_id.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT id, job_id, template, mode, overall_score, result_json, created_at
                 FROM ats_analyses WHERE job_id = ?1 ORDER BY created_at DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![jid, capped], row_to_ats_analysis)?;
            for item in rows {
                out.push(item?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, job_id, template, mode, overall_score, result_json, created_at
                 FROM ats_analyses ORDER BY created_at DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![capped], row_to_ats_analysis)?;
            for item in rows {
                out.push(item?);
            }
        }
        Ok(out)
    }

    pub fn get_ats_analysis(&self, id: &str) -> AppResult<Option<AtsAnalysisRecord>> {
        let conn = self.open()?;
        conn.query_row(
            "SELECT id, job_id, template, mode, overall_score, result_json, created_at
             FROM ats_analyses WHERE id = ?1",
            params![id],
            row_to_ats_analysis,
        )
        .optional()
        .map_err(AppError::from)
    }
}

fn row_to_ats_analysis(row: &rusqlite::Row<'_>) -> rusqlite::Result<AtsAnalysisRecord> {
    let raw: String = row.get(5)?;
    let result_json = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    Ok(AtsAnalysisRecord {
        id: row.get(0)?,
        job_id: row.get(1)?,
        template: row.get(2)?,
        mode: row.get(3)?,
        overall_score: row.get(4)?,
        result_json,
        created_at: row.get(6)?,
    })
}

fn row_to_voice_call(row: &rusqlite::Row<'_>) -> rusqlite::Result<VoiceCall> {
    Ok(VoiceCall {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        room_name: row.get(2)?,
        gateway_session_id: row.get(3)?,
        language: row.get(4)?,
        engine_preference: row.get(5)?,
        stt_location: row.get(6)?,
        status: row.get(7)?,
        created_at: row.get(8)?,
        ended_at: row.get(9)?,
    })
}

fn row_to_voice_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<VoiceNote> {
    Ok(VoiceNote {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        message_id: row.get(2)?,
        filename: row.get(3)?,
        mime_type: row.get(4)?,
        size_bytes: row.get(5)?,
        duration_secs: row.get(6)?,
        language: row.get(7)?,
        transcript: row.get(8)?,
        stt_endpoint: row.get(9)?,
        stt_status: row.get(10)?,
        stt_error: row.get(11)?,
        storage_rel_path: row.get(12)?,
        created_at: row.get(13)?,
    })
}

/// Quiet hours are stored as canonical `HH:MM`; blank means unset.
fn normalize_quiet_hour(raw: Option<&str>) -> AppResult<Option<String>> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    chrono::NaiveTime::parse_from_str(raw, "%H:%M")
        .map(|t| Some(t.format("%H:%M").to_string()))
        .map_err(|_| AppError::BadRequest(format!("invalid quiet hour '{raw}' (expected HH:MM)")))
}

fn row_to_push_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<PushSubscription> {
    Ok(PushSubscription {
        id: row.get(0)?,
        endpoint: row.get(1)?,
        p256dh: row.get(2)?,
        auth: row.get(3)?,
        device_label: row.get(4)?,
        preview_mode: row.get(5)?,
        quiet_hours_start: row.get(6)?,
        quiet_hours_end: row.get(7)?,
        quiet_hours_utc_offset_minutes: row.get(8)?,
        status: row.get(9)?,
        last_error: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn sanitize_fts5_query(raw: &str) -> String {
    raw.split_whitespace()
        .filter_map(|tok| {
            let clean = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-');
            if clean.is_empty() {
                None
            } else {
                let escaped = clean.replace('"', "\"\"");
                Some(format!("\"{escaped}\"*"))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn get_thread_conn(conn: &Connection, id_or_slug: &str) -> AppResult<Option<ChatThread>> {
    conn.query_row(
        "SELECT t.id, t.kind, t.slug, t.job_id, t.title, t.language, t.auto_tts, t.pinned,
                t.created_at, t.updated_at,
                (SELECT COUNT(*) FROM chat_messages m
                 WHERE m.thread_id = t.id
                   AND (r.last_read_at IS NULL OR m.created_at > r.last_read_at)) AS unread_count,
                (SELECT m2.content FROM chat_messages m2
                 WHERE m2.thread_id = t.id ORDER BY m2.created_at DESC, m2.rowid DESC LIMIT 1) AS last_preview,
                (SELECT m3.created_at FROM chat_messages m3
                 WHERE m3.thread_id = t.id ORDER BY m3.created_at DESC, m3.rowid DESC LIMIT 1) AS last_at
         FROM chat_threads t
         LEFT JOIN thread_read_state r ON r.thread_id = t.id
         WHERE t.id = ?1 OR t.slug = ?1",
        params![id_or_slug],
        row_to_chat_thread,
    )
    .optional()
    .map_err(AppError::from)
}

fn row_to_chat_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatThread> {
    let kind_raw: String = row.get(1)?;
    let auto_tts: i64 = row.get(6)?;
    let pinned: i64 = row.get(7)?;
    Ok(ChatThread {
        id: row.get(0)?,
        kind: ThreadKind::from_str(&kind_raw).unwrap_or(ThreadKind::Topic),
        slug: row.get(2)?,
        job_id: row.get(3)?,
        title: row.get(4)?,
        language: row.get(5)?,
        auto_tts: auto_tts != 0,
        pinned: pinned != 0,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        unread_count: row.get(10)?,
        last_message_preview: row.get(11)?,
        last_message_at: row.get(12)?,
    })
}

fn row_to_chat_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatMessage> {
    let meta_raw: Option<String> = row.get(7)?;
    let metadata_json = meta_raw.and_then(|s| serde_json::from_str::<Value>(&s).ok());
    Ok(ChatMessage {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        sender_kind: row.get(2)?,
        sender_actor: row.get(3)?,
        role: row.get(4)?,
        content: row.get(5)?,
        content_type: row.get(6)?,
        metadata_json,
        voice_note_id: row.get(8)?,
        client_message_id: row.get(9)?,
        created_at: row.get(10)?,
    })
}

fn row_to_search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatSearchHit> {
    Ok(ChatSearchHit {
        message_id: row.get(0)?,
        thread_id: row.get(1)?,
        thread_title: row.get(2)?,
        role: row.get(3)?,
        sender_actor: row.get(4)?,
        snippet: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn insert_outbox_tx(
    tx: &rusqlite::Transaction<'_>,
    event_type: &str,
    entity_id: &str,
    dedupe_key: Option<&str>,
    payload: &Value,
    now: &str,
) -> AppResult<OutboxEvent> {
    let id = Uuid::new_v4().to_string();
    let payload_str = serde_json::to_string(payload)
        .map_err(|e| AppError::Internal(format!("failed to serialize outbox payload: {e}")))?;
    tx.execute(
        "INSERT INTO outbox (id, event_type, entity_id, dedupe_key, payload_json, status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
        params![id, event_type, entity_id, dedupe_key, payload_str, now],
    )
    .map_err(|e| {
        if let rusqlite::Error::SqliteFailure(err, _) = &e
            && err.code == rusqlite::ErrorCode::ConstraintViolation
        {
            return AppError::Conflict("duplicate outbox event".to_string());
        }
        AppError::from(e)
    })?;

    Ok(OutboxEvent {
        id,
        event_type: event_type.to_string(),
        entity_id: entity_id.to_string(),
        dedupe_key: dedupe_key.map(ToString::to_string),
        payload_json: payload.clone(),
        status: "pending".to_string(),
        delivery_attempts: 0,
        last_error: None,
        created_at: now.to_string(),
        acked_at: None,
    })
}

/// Stage dates are compared as text in SQL, so a caller's offset is converted to the same UTC
/// form the hub writes. A date ahead of the hub's clock counts as now.
fn normalize_stage_since(raw: &str) -> AppResult<String> {
    let parsed = DateTime::parse_from_rfc3339(raw.trim())
        .map_err(|e| AppError::BadRequest(format!("invalid stage_since '{raw}': {e}")))?
        .with_timezone(&Utc);
    Ok(parsed.min(Utc::now()).to_rfc3339())
}

fn normalize_approval_payload(input: Option<Value>) -> Value {
    match input {
        Some(Value::Object(mut map)) => {
            map.entry("summary").or_insert_with(|| json!(""));
            map.entry("cv").or_insert_with(|| json!(""));
            map.entry("letter").or_insert_with(|| json!(""));
            map.entry("form_answers").or_insert_with(|| json!({}));
            Value::Object(map)
        }
        Some(other) => other,
        None => json!({
            "summary": "",
            "cv": "",
            "letter": "",
            "form_answers": {}
        }),
    }
}

fn row_to_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let stage_raw: String = row.get(4)?;
    Ok(Job {
        id: row.get(0)?,
        external_key: row.get(1)?,
        company: row.get(2)?,
        title: row.get(3)?,
        stage: JobStage::from_str(&stage_raw).unwrap_or(JobStage::New),
        stage_since: row.get(5)?,
        source_url: row.get(6)?,
        location: row.get(7)?,
        compensation: row.get(8)?,
        currency: row.get(9)?,
        work_model: row.get(10)?,
        score: row.get(11)?,
        dossier_path: row.get(12)?,
        notes: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn row_to_approval(row: &rusqlite::Row<'_>) -> rusqlite::Result<Approval> {
    let gate_raw: String = row.get(2)?;
    let payload_raw: String = row.get(5)?;
    let status_raw: String = row.get(6)?;
    let payload_json = serde_json::from_str(&payload_raw).unwrap_or_else(|_| json!({}));
    Ok(Approval {
        id: row.get(0)?,
        job_id: row.get(1)?,
        gate: ApprovalGate::from_str(&gate_raw).unwrap_or(ApprovalGate::Prepare),
        revision_id: row.get(3)?,
        revision_number: row.get(4)?,
        payload_json,
        status: ApprovalStatus::from_str(&status_raw).unwrap_or(ApprovalStatus::Pending),
        decided_at: row.get(7)?,
        decided_by: row.get(8)?,
        decision_note: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn row_to_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<Schedule> {
    let status_raw: String = row.get(6)?;
    let conflict_raw: Option<String> = row.get(9)?;
    let conflict_alternatives_json =
        conflict_raw.and_then(|s| serde_json::from_str::<Value>(&s).ok());
    Ok(Schedule {
        id: row.get(0)?,
        job_id: row.get(1)?,
        title: row.get(2)?,
        proposed_start: row.get(3)?,
        proposed_end: row.get(4)?,
        timezone: row.get(5)?,
        status: ScheduleStatus::from_str(&status_raw).unwrap_or(ScheduleStatus::Proposed),
        calendar_agent_status: row.get(7)?,
        external_event_id: row.get(8)?,
        conflict_alternatives_json,
        notes: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn row_to_outbox(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxEvent> {
    let payload_raw: String = row.get(4)?;
    let payload_json = serde_json::from_str(&payload_raw).unwrap_or_else(|_| json!({}));
    Ok(OutboxEvent {
        id: row.get(0)?,
        event_type: row.get(1)?,
        entity_id: row.get(2)?,
        dedupe_key: row.get(3)?,
        payload_json,
        status: row.get(5)?,
        delivery_attempts: row.get(6)?,
        last_error: row.get(7)?,
        created_at: row.get(8)?,
        acked_at: row.get(9)?,
    })
}
