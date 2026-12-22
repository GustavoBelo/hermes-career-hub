use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{AccountFeatures, ApprovalMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStage {
    New,
    Triaged,
    Preparing,
    AwaitingApproval,
    Submitting,
    Applied,
    Screening,
    Interview,
    Offer,
    Hired,
    Rejected,
    Withdrawn,
    Closed,
}

impl JobStage {
    pub const ALL: &'static [JobStage] = &[
        JobStage::New,
        JobStage::Triaged,
        JobStage::Preparing,
        JobStage::AwaitingApproval,
        JobStage::Submitting,
        JobStage::Applied,
        JobStage::Screening,
        JobStage::Interview,
        JobStage::Offer,
        JobStage::Hired,
        JobStage::Rejected,
        JobStage::Withdrawn,
        JobStage::Closed,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Triaged => "triaged",
            Self::Preparing => "preparing",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Submitting => "submitting",
            Self::Applied => "applied",
            Self::Screening => "screening",
            Self::Interview => "interview",
            Self::Offer => "offer",
            Self::Hired => "hired",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
            Self::Closed => "closed",
        }
    }
}

impl fmt::Display for JobStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobStage {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "new" | "nova" => Ok(Self::New),
            "triaged" | "triagem" | "curada" => Ok(Self::Triaged),
            "preparing" | "preparando" => Ok(Self::Preparing),
            "awaiting_approval" | "aguardando_aprovacao" => Ok(Self::AwaitingApproval),
            "submitting" | "enviando" => Ok(Self::Submitting),
            "applied" | "aplicada" | "enviada" => Ok(Self::Applied),
            "screening" | "rh" | "triagem_rh" => Ok(Self::Screening),
            "interview" | "entrevista" => Ok(Self::Interview),
            "offer" | "proposta" => Ok(Self::Offer),
            "hired" | "contratado" | "contratada" => Ok(Self::Hired),
            "rejected" | "rejeitada" | "recusada" => Ok(Self::Rejected),
            "withdrawn" | "desistida" => Ok(Self::Withdrawn),
            "closed" | "encerrada" => Ok(Self::Closed),
            other => Err(format!("invalid job stage: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalGate {
    Prepare,
    Submit,
    Message,
}

impl ApprovalGate {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::Submit => "submit",
            Self::Message => "message",
        }
    }
}

impl FromStr for ApprovalGate {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "prepare" => Ok(Self::Prepare),
            "submit" => Ok(Self::Submit),
            "message" => Ok(Self::Message),
            other => Err(format!("invalid approval gate: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    ChangesRequested,
    /// Retired before a decision: a newer revision for the same (job, gate) replaced it, or the
    /// agent withdrew it.
    Superseded,
    /// The agent could not carry out the approved action.
    Failed,
}

impl ApprovalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::ChangesRequested => "changes_requested",
            Self::Superseded => "superseded",
            Self::Failed => "failed",
        }
    }
}

impl FromStr for ApprovalStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "changes_requested" => Ok(Self::ChangesRequested),
            "superseded" => Ok(Self::Superseded),
            "failed" => Ok(Self::Failed),
            other => Err(format!("invalid approval status: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approved,
    Rejected,
    ChangesRequested,
}

impl ApprovalDecision {
    pub fn as_status(&self) -> ApprovalStatus {
        match self {
            Self::Approved => ApprovalStatus::Approved,
            Self::Rejected => ApprovalStatus::Rejected,
            Self::ChangesRequested => ApprovalStatus::ChangesRequested,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    Proposed,
    Confirmed,
    Rescheduled,
    Canceled,
}

impl ScheduleStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Confirmed => "confirmed",
            Self::Rescheduled => "rescheduled",
            Self::Canceled => "canceled",
        }
    }
}

impl FromStr for ScheduleStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "proposed" => Ok(Self::Proposed),
            "confirmed" => Ok(Self::Confirmed),
            "rescheduled" => Ok(Self::Rescheduled),
            "canceled" | "cancelled" => Ok(Self::Canceled),
            other => Err(format!("invalid schedule status: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: String,
    pub username: String,
    pub account_id: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeResponse {
    pub kind: String,
    pub actor: String,
    pub account_id: String,
    pub role: String,
    pub agent_profile: String,
    pub approval_mode: ApprovalMode,
    pub features: AccountFeatures,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSessionInfo {
    pub id: String,
    pub user_agent: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
    pub is_current: bool,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub external_key: Option<String>,
    pub company: String,
    pub title: String,
    pub stage: JobStage,
    pub stage_since: String,
    pub source_url: Option<String>,
    pub location: Option<String>,
    pub compensation: Option<String>,
    pub currency: Option<String>,
    pub work_model: Option<String>,
    pub score: Option<f64>,
    pub dossier_path: Option<String>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobStageHistory {
    pub id: String,
    pub job_id: String,
    pub from_stage: Option<JobStage>,
    pub to_stage: JobStage,
    pub reason: Option<String>,
    pub actor: String,
    pub changed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobDetailResponse {
    pub job: Job,
    pub history: Vec<JobStageHistory>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateJobRequest {
    pub external_key: Option<String>,
    pub company: String,
    pub title: String,
    pub stage: Option<JobStage>,
    /// When the job really entered `stage` (RFC 3339, defaults to now). An agent mirroring a
    /// funnel kept elsewhere sets it so time in stage and the weekly scoreboard don't restart
    /// on the day of the sync.
    pub stage_since: Option<String>,
    pub source_url: Option<String>,
    pub location: Option<String>,
    pub compensation: Option<String>,
    pub currency: Option<String>,
    pub work_model: Option<String>,
    pub score: Option<f64>,
    pub dossier_path: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateJobRequest {
    pub company: Option<String>,
    pub title: Option<String>,
    pub stage: Option<JobStage>,
    pub source_url: Option<String>,
    pub location: Option<String>,
    pub compensation: Option<String>,
    pub currency: Option<String>,
    pub work_model: Option<String>,
    pub score: Option<f64>,
    pub dossier_path: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MoveStageRequest {
    pub stage: JobStage,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub job_id: String,
    pub gate: ApprovalGate,
    pub revision_id: String,
    pub revision_number: i64,
    pub payload_json: Value,
    pub status: ApprovalStatus,
    pub decided_at: Option<String>,
    pub decided_by: Option<String>,
    pub decision_note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateApprovalRequest {
    pub job_id: String,
    pub gate: ApprovalGate,
    pub revision_id: Option<String>,
    #[serde(alias = "payload")]
    pub payload_json: Option<Value>,
    /// Queue the approval without interrupting the user, for cards already announced on
    /// another channel.
    #[serde(default)]
    pub silent: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WithdrawApprovalRequest {
    pub revision_id: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DecideApprovalRequest {
    pub revision_id: String,
    pub decision: ApprovalDecision,
    pub decision_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub job_id: Option<String>,
    pub title: String,
    pub proposed_start: String,
    pub proposed_end: String,
    pub timezone: String,
    pub status: ScheduleStatus,
    pub calendar_agent_status: String,
    pub external_event_id: Option<String>,
    pub conflict_alternatives_json: Option<Value>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateScheduleRequest {
    pub job_id: Option<String>,
    pub title: String,
    pub proposed_start: String,
    pub proposed_end: String,
    pub timezone: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateScheduleStatusRequest {
    pub status: ScheduleStatus,
    pub calendar_agent_status: String,
    pub proposed_start: Option<String>,
    pub proposed_end: Option<String>,
    pub external_event_id: Option<String>,
    pub conflict_alternatives_json: Option<Value>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxEvent {
    pub id: String,
    pub event_type: String,
    pub entity_id: String,
    pub dedupe_key: Option<String>,
    pub payload_json: Value,
    pub status: String,
    pub delivery_attempts: i64,
    pub last_error: Option<String>,
    pub created_at: String,
    pub acked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DossierResponse {
    pub job_id: String,
    pub path: String,
    pub content: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardSummary {
    pub account_id: String,
    pub total_jobs: i64,
    pub jobs_by_stage: BTreeMap<String, i64>,
    pub pending_approvals: i64,
    pub upcoming_schedules: i64,
    pub pending_outbox: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeeklyScoreboard {
    pub week_label: String,
    pub jobs_evaluated: i64,
    pub applications_submitted: i64,
    pub interviews_scheduled: i64,
    pub responses_received: i64,
    pub approval_turnaround_hours: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    General,
    Job,
    Voice,
    Topic,
}

impl ThreadKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Job => "job",
            Self::Voice => "voice",
            Self::Topic => "topic",
        }
    }
}

impl FromStr for ThreadKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "general" | "geral" => Ok(Self::General),
            "job" | "vaga" => Ok(Self::Job),
            "voice" | "voz" => Ok(Self::Voice),
            "topic" | "topico" => Ok(Self::Topic),
            other => Err(format!("invalid thread kind: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatThread {
    pub id: String,
    pub kind: ThreadKind,
    pub slug: Option<String>,
    pub job_id: Option<String>,
    pub title: String,
    pub language: Option<String>,
    pub auto_tts: bool,
    pub pinned: bool,
    pub unread_count: i64,
    pub last_message_preview: Option<String>,
    pub last_message_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub thread_id: String,
    pub sender_kind: String,
    pub sender_actor: String,
    pub role: String,
    pub content: String,
    pub content_type: String,
    pub metadata_json: Option<Value>,
    pub voice_note_id: Option<String>,
    pub client_message_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSearchHit {
    pub message_id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub role: String,
    pub sender_actor: String,
    pub snippet: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadReadState {
    pub thread_id: String,
    pub last_read_message_id: Option<String>,
    pub last_read_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateThreadRequest {
    pub kind: Option<ThreadKind>,
    pub slug: Option<String>,
    pub job_id: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
    pub auto_tts: Option<bool>,
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateMessageRequest {
    pub content: String,
    pub content_type: Option<String>,
    pub metadata_json: Option<Value>,
    pub client_message_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MarkReadRequest {
    pub last_read_message_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlatformOutboundRequest {
    pub thread_id: Option<String>,
    pub channel: Option<String>,
    pub job_id: Option<String>,
    pub content: String,
    pub content_type: Option<String>,
    pub metadata_json: Option<Value>,
    pub card: Option<Value>,
    pub reply_to_message_id: Option<String>,
    pub client_message_id: Option<String>,
    #[serde(default)]
    pub priority: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushSubscription {
    pub id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub device_label: Option<String>,
    pub preview_mode: String,
    pub quiet_hours_start: Option<String>,
    pub quiet_hours_end: Option<String>,
    /// Minutes to add to UTC to get the device's local time (quiet hours are local `HH:MM`).
    pub quiet_hours_utc_offset_minutes: i32,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PushSubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreatePushSubscriptionRequest {
    pub endpoint: String,
    pub keys: PushSubscriptionKeys,
    pub device_label: Option<String>,
    pub preview_mode: Option<String>,
    pub quiet_hours_start: Option<String>,
    pub quiet_hours_end: Option<String>,
    #[serde(default)]
    pub quiet_hours_utc_offset_minutes: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationStatusResponse {
    pub vapid_configured: bool,
    pub active_subscriptions: usize,
    pub expired_subscriptions: usize,
    pub telegram_fallback_configured: bool,
    pub deadman_ping_configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceUserSettings {
    pub account_id: String,
    pub engine_preference: String,
    pub default_language: String,
    pub auto_tts: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceDeviceSettings {
    pub device_id: String,
    pub stt_location: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateVoiceSettingsRequest {
    pub engine_preference: Option<String>,
    pub default_language: Option<String>,
    pub auto_tts: Option<bool>,
    pub device_id: Option<String>,
    pub stt_location: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceCall {
    pub id: String,
    pub thread_id: Option<String>,
    pub room_name: String,
    pub gateway_session_id: Option<String>,
    pub language: String,
    pub engine_preference: String,
    pub stt_location: String,
    pub status: String,
    pub created_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateVoiceTokenRequest {
    pub room_name: Option<String>,
    pub ttl_secs: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StartVoiceCallRequest {
    pub thread_id: Option<String>,
    pub language: Option<String>,
    pub engine_preference: Option<String>,
    pub device_id: Option<String>,
    pub stt_location: Option<String>,
    pub output_rate: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceNote {
    pub id: String,
    pub thread_id: Option<String>,
    pub message_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub duration_secs: Option<f64>,
    pub language: Option<String>,
    pub transcript: Option<String>,
    pub stt_endpoint: Option<String>,
    pub stt_status: String,
    pub stt_error: Option<String>,
    pub storage_rel_path: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioPlaybackState {
    pub episode_id: String,
    pub position_secs: f64,
    pub completed: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpdateRadioPlaybackRequest {
    pub position_secs: f64,
    #[serde(default)]
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtsAnalysisRecord {
    pub id: String,
    pub job_id: Option<String>,
    pub template: String,
    pub mode: String,
    pub overall_score: f64,
    pub result_json: Value,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AtsAnalyzeJsonRequest {
    pub resume_text: Option<String>,
    pub resume_pdf_base64: Option<String>,
    pub job_description: Option<String>,
    pub job_id: Option<String>,
    pub template: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AtsGuardrailRequest {
    pub base_resume_text: String,
    pub proposed_resume_text: String,
}
