// Typed domain models mirroring hub/src/models.rs and hub/src/radio.rs.
// Assumed endpoints not yet implemented in hub/src/api.rs are annotated inline.

export type JobStage =
  | "new"
  | "triaged"
  | "preparing"
  | "awaiting_approval"
  | "submitting"
  | "applied"
  | "screening"
  | "interview"
  | "offer"
  | "hired"
  | "rejected"
  | "withdrawn"
  | "closed";

export type ApprovalGate = "prepare" | "submit" | "message";
export type ApprovalStatus =
  | "pending"
  | "approved"
  | "rejected"
  | "changes_requested"
  | "superseded"
  | "failed";
export type ApprovalDecision = "approved" | "rejected" | "changes_requested";
export type ScheduleStatus = "proposed" | "confirmed" | "rescheduled" | "canceled";
export type ThreadKind = "general" | "job" | "voice" | "topic";
export type ApprovalMode = "two_stage" | "curation_only";
export type VoiceEnginePreference =
  | "auto"
  | "gemini-live"
  | "gpt-live-subscription"
  | "local-cascade";
export type SttLocation = "auto" | "this-device" | "omarchy" | "mac";

export interface UserInfo {
  id: string;
  username: string;
  account_id: string;
  role: string;
}

export interface MeResponse {
  kind: string;
  actor: string;
  account_id: string;
  role: string;
  agent_profile: string;
  approval_mode: ApprovalMode;
  // Optional forward-compatible account flags.
  display_name?: string;
  features?: {
    radio?: boolean;
  };
}

export interface Job {
  id: string;
  external_key: string | null;
  company: string;
  title: string;
  stage: JobStage;
  stage_since: string;
  source_url: string | null;
  location: string | null;
  compensation: string | null;
  currency: string | null;
  work_model: string | null;
  score: number | null;
  dossier_path: string | null;
  notes: string | null;
  created_at: string;
  updated_at: string;
}

export interface JobStageHistory {
  id: string;
  job_id: string;
  from_stage: JobStage | null;
  to_stage: JobStage;
  reason: string | null;
  actor: string;
  changed_at: string;
}

export interface JobDetailResponse {
  job: Job;
  history: JobStageHistory[];
}

export interface DossierResponse {
  job_id: string;
  path: string;
  content: string;
  sha256: string;
  bytes: number;
}

export interface ApprovalFileArtifact {
  name: string;
  path?: string;
  sha256?: string;
  bytes?: number;
}

export interface ApprovalPayload {
  summary?: string;
  cv?: string;
  /** Cover letter text; same key the hub, templates and Hermes plugins use. */
  letter?: string;
  form_answers?: Record<string, string>;
  message_text?: string;
  files?: ApprovalFileArtifact[];
  sha256?: string;
  authored_by?: "agent" | "human";
  parent_revision_id?: string;
  [key: string]: unknown;
}

export interface Approval {
  id: string;
  job_id: string;
  gate: ApprovalGate;
  revision_id: string;
  revision_number: number;
  payload_json: ApprovalPayload;
  status: ApprovalStatus;
  decided_at: string | null;
  decided_by: string | null;
  decision_note: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateApprovalRequest {
  job_id: string;
  gate: ApprovalGate;
  revision_id?: string;
  payload_json?: ApprovalPayload;
}

export interface DecideApprovalRequest {
  revision_id: string;
  decision: ApprovalDecision;
  decision_note?: string;
}

export interface Schedule {
  id: string;
  job_id: string | null;
  title: string;
  proposed_start: string;
  proposed_end: string;
  timezone: string;
  status: ScheduleStatus;
  calendar_agent_status: string;
  external_event_id: string | null;
  conflict_alternatives_json: Array<{ start: string; end: string; note?: string }> | null;
  notes: string | null;
  created_at: string;
  updated_at: string;
}

export interface DashboardSummary {
  account_id: string;
  total_jobs: number;
  jobs_by_stage: Record<string, number>;
  pending_approvals: number;
  upcoming_schedules: number;
  pending_outbox: number;
}

export interface ChatThread {
  id: string;
  kind: ThreadKind;
  slug: string | null;
  job_id: string | null;
  title: string;
  language: string | null;
  auto_tts: boolean;
  pinned: boolean;
  unread_count: number;
  last_message_preview: string | null;
  last_message_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface ChatMessageMetadata {
  approval_id?: string;
  card?: {
    type?: string;
    title?: string;
    prompt?: string;
    approval_id?: string;
    options?: Array<{ id: string; label: string; style?: string }>;
  };
  voice_note_id?: string;
  filename?: string;
  mime_type?: string;
  size_bytes?: number;
  duration_secs?: number;
  stt_status?: string;
  audio_url?: string;
  [key: string]: unknown;
}

export interface ChatMessage {
  id: string;
  thread_id: string;
  sender_kind: string;
  sender_actor: string;
  role: string;
  content: string;
  content_type: string;
  metadata_json: ChatMessageMetadata | null;
  voice_note_id: string | null;
  client_message_id: string | null;
  created_at: string;
}

export interface ChatSearchHit {
  message_id: string;
  thread_id: string;
  thread_title: string;
  role: string;
  sender_actor: string;
  snippet: string;
  created_at: string;
}

export interface ThreadReadState {
  thread_id: string;
  last_read_message_id: string | null;
  last_read_at: string;
}

export interface PushSubscriptionRecord {
  id: string;
  endpoint: string;
  p256dh: string;
  auth: string;
  device_label: string | null;
  preview_mode: string;
  quiet_hours_start: string | null;
  quiet_hours_end: string | null;
  quiet_hours_utc_offset_minutes?: number;
  status: string;
  last_error: string | null;
  created_at: string;
  updated_at: string;
}

export interface NotificationStatusResponse {
  vapid_configured: boolean;
  active_subscriptions: number;
  expired_subscriptions: number;
  telegram_fallback_configured: boolean;
  deadman_ping_configured: boolean;
}

export interface VoiceUserSettings {
  account_id: string;
  engine_preference: string;
  default_language: string;
  auto_tts: boolean;
  updated_at: string;
}

export interface VoiceDeviceSettings {
  device_id: string;
  stt_location: string;
  updated_at: string;
}

export interface VoiceGatewayStatus {
  active_engine?: string;
  active_backend?: string;
  ttfa_ms?: number;
  gemini_credit?: {
    spent_usd: number;
    limit_usd: number;
    remaining_usd: number;
    cutoff_date?: string;
    status: "ok" | "warn" | "soft_stop" | "hard_stop" | "expired";
  };
  codex_quota?: {
    minutes_used_5h: number;
    minutes_limit_5h: number;
    weekly_percent: number;
    weekly_guard_percent: number;
  };
  stt_workers?: Array<{
    id: string;
    label: string;
    online: boolean;
    ewma_ms?: number;
  }>;
}

export interface VoiceStatusResponse {
  gateway_url: string;
  gateway_online: boolean;
  gateway_status: VoiceGatewayStatus | null;
  gateway_error: string | null;
  bridge_transport: string;
  active_bridge_sessions: number;
  voice_languages: string[];
  stt_endpoints: Record<string, string>;
  user_settings: VoiceUserSettings;
  device_settings: VoiceDeviceSettings | null;
}

export interface VoiceTokenResponse {
  livekit_url: string;
  room_name: string;
  identity: string;
  token: string;
  ttl_secs: number;
}

export interface VoiceCall {
  id: string;
  thread_id: string | null;
  room_name: string;
  gateway_session_id: string | null;
  language: string;
  engine_preference: string;
  stt_location: string;
  status: string;
  created_at: string;
  ended_at: string | null;
}

export interface StartVoiceCallResponse {
  call: VoiceCall;
  livekit_url: string;
  livekit_token: string;
  identity: string;
  gateway_live_ws_url: string | null;
  bridge: Record<string, unknown>;
}

export interface VoiceNote {
  id: string;
  thread_id: string | null;
  message_id: string | null;
  filename: string;
  mime_type: string;
  size_bytes: number;
  duration_secs: number | null;
  language: string | null;
  transcript: string | null;
  stt_endpoint: string | null;
  stt_status: string;
  stt_error: string | null;
  storage_rel_path: string;
  created_at: string;
}

export interface RadioChapter {
  title: string;
  start_secs: number;
}

export interface RadioPlaybackState {
  episode_id: string;
  position_secs: number;
  completed: boolean;
  updated_at: string;
}

export interface RadioEpisode {
  id: string;
  filename: string;
  title: string;
  description: string | null;
  published_at: string | null;
  duration_secs: number | null;
  size_bytes: number;
  mime_type: string;
  chapters: RadioChapter[] | null;
  has_vtt: boolean;
  summary: string | null;
  playback: RadioPlaybackState | null;
}

// --- Clean-room ATS engine (hub/src/ats.rs & hub/src/api.rs) ---

export interface AtsDimensionScore {
  score: number;
  weight: number;
  weighted_points: number;
  summary: string;
}

export interface AtsFinding {
  code: string;
  severity: string;
  message: string;
}

export interface AtsAnalysisResult {
  mode: string;
  template: string;
  overall_score: number;
  detected_resume_language: string;
  detected_job_language: string | null;
  page_count: number;
  word_count: number;
  dimensions: Record<string, AtsDimensionScore>;
  matched_keywords: string[];
  missing_keywords: string[];
  detected_sections: string[];
  missing_sections: string[];
  blockers: AtsFinding[];
  advisories: AtsFinding[];
}

export interface AtsAnalysisRecord {
  id: string;
  job_id: string | null;
  template: string;
  mode: string;
  overall_score: number;
  result_json: AtsAnalysisResult;
  created_at: string;
}

export interface AtsAnalyzeResponse {
  id: string;
  job_id: string | null;
  created_at: string;
  analysis: AtsAnalysisResult;
}

// --- Assumed optional endpoints (graceful 404 fallback) ---

export interface WeeklyScoreboard {
  week_label: string;
  jobs_evaluated: number;
  applications_submitted: number;
  interviews_scheduled: number;
  responses_received: number;
  approval_turnaround_hours: number | null;
}

export interface UserSessionInfo {
  id: string;
  user_agent: string;
  created_at: string;
  last_seen_at: string;
  is_current: boolean;
}
