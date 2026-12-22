// Isolated HTTP API client for hermes-career-hub.
// Every backend URL lives here so route adjustments stay confined to one module.

import type {
  Approval,
  ApprovalGate,
  ApprovalStatus,
  AtsAnalysisRecord,
  AtsAnalyzeResponse,
  ChatMessage,
  ChatSearchHit,
  ChatThread,
  CreateApprovalRequest,
  DashboardSummary,
  DecideApprovalRequest,
  DossierResponse,
  Job,
  JobDetailResponse,
  JobStage,
  MeResponse,
  NotificationStatusResponse,
  PushSubscriptionRecord,
  RadioEpisode,
  RadioPlaybackState,
  Schedule,
  ScheduleStatus,
  StartVoiceCallResponse,
  ThreadKind,
  ThreadReadState,
  UserInfo,
  UserSessionInfo,
  VoiceCall,
  VoiceDeviceSettings,
  VoiceNote,
  VoiceStatusResponse,
  VoiceTokenResponse,
  VoiceUserSettings,
  WeeklyScoreboard,
} from "./types";

export class ApiError extends Error {
  readonly status: number;
  readonly code?: string;

  constructor(status: number, message: string, code?: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

export interface ApiClientOptions {
  baseUrl?: string;
  fetchImpl?: typeof fetch;
}

const DEFAULT_BASE_URL = "/api/v1";

async function toApiError(res: Response): Promise<ApiError> {
  let message = `HTTP ${res.status}`;
  let code: string | undefined;
  try {
    const body = (await res.json()) as { error?: string; message?: string; code?: string };
    message = body.error || body.message || message;
    code = body.code;
  } catch {
    const text = await res.text().catch(() => "");
    if (text) message = text.slice(0, 200);
  }
  return new ApiError(res.status, message, code);
}

export class HubApiClient {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;

  constructor(options: ApiClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? DEFAULT_BASE_URL).replace(/\/$/, "");
    this.fetchImpl = options.fetchImpl ?? ((...args) => globalThis.fetch(...args));
  }

  private url(path: string, query?: Record<string, string | number | undefined | null>): string {
    const clean = path.startsWith("/") ? path : `/${path}`;
    const full = `${this.baseUrl}${clean}`;
    if (!query) return full;
    const params = new URLSearchParams();
    for (const [key, val] of Object.entries(query)) {
      if (val !== undefined && val !== null && String(val).trim() !== "") {
        params.set(key, String(val));
      }
    }
    const qs = params.toString();
    return qs ? `${full}?${qs}` : full;
  }

  private async request<T>(
    path: string,
    init: RequestInit = {},
    query?: Record<string, string | number | undefined | null>,
  ): Promise<T> {
    const headers = new Headers(init.headers);
    if (init.body && !(init.body instanceof FormData) && !headers.has("Content-Type")) {
      headers.set("Content-Type", "application/json");
    }

    const res = await this.fetchImpl(this.url(path, query), {
      ...init,
      headers,
      // Always include HttpOnly session cookie on same-origin / Tailnet requests.
      credentials: "include",
    });

    if (!res.ok) throw await toApiError(res);

    if (res.status === 204) {
      return undefined as T;
    }

    const ct = res.headers.get("Content-Type") ?? "";
    if (ct.includes("application/json")) {
      return (await res.json()) as T;
    }
    return (await res.text()) as unknown as T;
  }

  // --- Auth ---

  login(username: string, password: string): Promise<{ user: UserInfo }> {
    return this.request("/auth/login", {
      method: "POST",
      body: JSON.stringify({ username, password }),
    });
  }

  logout(): Promise<{ status: string }> {
    return this.request("/auth/logout", { method: "POST" });
  }

  me(): Promise<MeResponse> {
    return this.request("/auth/me");
  }

  // Assumed endpoint: active sessions list; falls back cleanly on 404.
  async listSessions(): Promise<UserSessionInfo[] | null> {
    try {
      const data = await this.request<{ sessions: UserSessionInfo[] }>("/auth/sessions");
      return data.sessions;
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) return null;
      throw err;
    }
  }

  async revokeSession(sessionId: string): Promise<void> {
    await this.request<void>(`/auth/sessions/${encodeURIComponent(sessionId)}`, {
      method: "DELETE",
    });
  }

  // --- Dashboard & Scoreboard ---

  dashboardSummary(): Promise<DashboardSummary> {
    return this.request("/dashboard/summary");
  }

  // Assumed endpoint: weekly scoreboard; falls back cleanly on 404.
  async weeklyScoreboard(): Promise<WeeklyScoreboard | null> {
    try {
      return await this.request<WeeklyScoreboard>("/scoreboard/weekly");
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) return null;
      throw err;
    }
  }

  // --- Jobs / Funnel ---

  async listJobs(filters?: { stage?: JobStage; q?: string }): Promise<Job[]> {
    const data = await this.request<{ jobs: Job[] }>("/jobs", {}, filters);
    return data.jobs;
  }

  getJob(jobId: string): Promise<JobDetailResponse> {
    return this.request(`/jobs/${encodeURIComponent(jobId)}`);
  }

  async moveJobStage(jobId: string, stage: JobStage, reason?: string): Promise<Job> {
    const data = await this.request<{ job: Job }>(
      `/jobs/${encodeURIComponent(jobId)}/stage`,
      {
        method: "POST",
        body: JSON.stringify({ stage, reason }),
      },
    );
    return data.job;
  }

  getJobDossier(jobId: string, file?: string): Promise<DossierResponse> {
    return this.request(`/jobs/${encodeURIComponent(jobId)}/dossier`, {}, { file });
  }

  // --- Approvals ---

  /** A file of the package; `page` asks for that page of a PDF as an image, `null` past the last one. */
  async getApprovalFile(approvalId: string, index: number, page?: number): Promise<Blob | null> {
    const path = `/approvals/${encodeURIComponent(approvalId)}/files/${index}`;
    const res = await this.fetchImpl(this.url(path, { page }), { credentials: "include" });
    if (res.status === 404 && page !== undefined && page > 1) return null;
    if (!res.ok) throw await toApiError(res);
    return res.blob();
  }

  async listApprovals(filters?: {
    status?: ApprovalStatus;
    job_id?: string;
    gate?: ApprovalGate;
  }): Promise<Approval[]> {
    const data = await this.request<{ approvals: Approval[] }>("/approvals", {}, filters);
    return data.approvals;
  }

  async createApproval(req: CreateApprovalRequest): Promise<Approval> {
    const data = await this.request<{ approval: Approval }>("/approvals", {
      method: "POST",
      body: JSON.stringify(req),
    });
    return data.approval;
  }

  async decideApproval(approvalId: string, req: DecideApprovalRequest): Promise<Approval> {
    const data = await this.request<{ approval: Approval }>(
      `/approvals/${encodeURIComponent(approvalId)}/decide`,
      {
        method: "POST",
        body: JSON.stringify(req),
      },
    );
    return data.approval;
  }

  // --- Schedules (read-only view in UI) ---

  async listSchedules(filters?: {
    status?: ScheduleStatus;
    job_id?: string;
  }): Promise<Schedule[]> {
    const data = await this.request<{ schedules: Schedule[] }>("/schedules", {}, filters);
    return data.schedules;
  }

  // --- Chat & SSE ---

  chatStreamUrl(threadId?: string): string {
    return this.url("/chat/stream", { thread_id: threadId });
  }

  async listThreads(filters?: { kind?: ThreadKind; job_id?: string }): Promise<ChatThread[]> {
    const data = await this.request<{ threads: ChatThread[] }>("/chat/threads", {}, filters);
    return data.threads;
  }

  async createOrGetThread(req: {
    kind?: ThreadKind;
    slug?: string;
    job_id?: string;
    title?: string;
    language?: string;
    auto_tts?: boolean;
    pinned?: boolean;
  }): Promise<ChatThread> {
    const data = await this.request<{ thread: ChatThread }>("/chat/threads", {
      method: "POST",
      body: JSON.stringify(req),
    });
    return data.thread;
  }

  async listMessages(
    threadId: string,
    opts?: { limit?: number; before?: string },
  ): Promise<ChatMessage[]> {
    const data = await this.request<{ messages: ChatMessage[] }>(
      `/chat/threads/${encodeURIComponent(threadId)}/messages`,
      {},
      opts,
    );
    return data.messages;
  }

  postMessage(
    threadId: string,
    req: {
      content: string;
      content_type?: string;
      metadata_json?: Record<string, unknown>;
      client_message_id?: string;
    },
  ): Promise<{ thread: ChatThread; message: ChatMessage }> {
    return this.request(`/chat/threads/${encodeURIComponent(threadId)}/messages`, {
      method: "POST",
      body: JSON.stringify(req),
    });
  }

  async markThreadRead(
    threadId: string,
    lastReadMessageId?: string,
  ): Promise<ThreadReadState> {
    const data = await this.request<{ read_state: ThreadReadState }>(
      `/chat/threads/${encodeURIComponent(threadId)}/read`,
      {
        method: "POST",
        body: JSON.stringify({ last_read_message_id: lastReadMessageId }),
      },
    );
    return data.read_state;
  }

  async searchChat(
    q: string,
    opts?: { thread_id?: string; limit?: number },
  ): Promise<ChatSearchHit[]> {
    const data = await this.request<{ hits: ChatSearchHit[] }>("/chat/search", {}, { q, ...opts });
    return data.hits;
  }

  // --- Voice & LiveKit ---

  getVoiceStatus(deviceId?: string): Promise<VoiceStatusResponse> {
    return this.request("/voice/status", {}, { device_id: deviceId });
  }

  getVoiceSettings(deviceId?: string): Promise<{
    user_settings: VoiceUserSettings;
    device_settings: VoiceDeviceSettings | null;
  }> {
    return this.request("/voice/settings", {}, { device_id: deviceId });
  }

  updateVoiceSettings(req: {
    engine_preference?: string;
    default_language?: string;
    auto_tts?: boolean;
    device_id?: string;
    stt_location?: string;
  }): Promise<{
    user_settings: VoiceUserSettings;
    device_settings: VoiceDeviceSettings | null;
  }> {
    return this.request("/voice/settings", {
      method: "PUT",
      body: JSON.stringify(req),
    });
  }

  createVoiceToken(req: { room_name?: string; ttl_secs?: number } = {}): Promise<VoiceTokenResponse> {
    return this.request("/voice/token", {
      method: "POST",
      body: JSON.stringify(req),
    });
  }

  startVoiceCall(req: {
    thread_id?: string;
    language?: string;
    engine_preference?: string;
    device_id?: string;
    stt_location?: string;
    output_rate?: number;
  }): Promise<StartVoiceCallResponse> {
    return this.request("/voice/calls", {
      method: "POST",
      body: JSON.stringify(req),
    });
  }

  async endVoiceCall(callId: string): Promise<VoiceCall> {
    const data = await this.request<{ call: VoiceCall }>(
      `/voice/calls/${encodeURIComponent(callId)}/end`,
      { method: "POST" },
    );
    return data.call;
  }

  uploadVoiceNote(params: {
    blob: Blob;
    filename: string;
    threadId: string;
    language?: string;
    durationSecs?: number;
    sttLocation?: string;
    deviceId?: string;
  }): Promise<{ voice_note: VoiceNote; message: ChatMessage }> {
    const form = new FormData();
    form.append("file", params.blob, params.filename);
    form.append("thread_id", params.threadId);
    if (params.language) form.append("language", params.language);
    if (params.durationSecs !== undefined) {
      form.append("duration_secs", String(params.durationSecs));
    }
    if (params.sttLocation) form.append("stt_location", params.sttLocation);
    if (params.deviceId) form.append("device_id", params.deviceId);
    return this.request("/voice-notes", {
      method: "POST",
      body: form,
    });
  }

  voiceNoteAudioUrl(voiceNoteId: string): string {
    return this.url(`/voice-notes/${encodeURIComponent(voiceNoteId)}/audio`);
  }

  // --- Radio ---

  async listRadioEpisodes(): Promise<RadioEpisode[]> {
    const data = await this.request<{ episodes: RadioEpisode[] }>("/radio/episodes");
    return data.episodes;
  }

  radioStreamUrl(episodeId: string): string {
    return this.url(`/radio/episodes/${encodeURIComponent(episodeId)}/stream`);
  }

  // Assumed endpoint: VTT transcript text for episodes with has_vtt=true.
  async getRadioVtt(episodeId: string): Promise<string | null> {
    try {
      return await this.request<string>(`/radio/episodes/${encodeURIComponent(episodeId)}/vtt`);
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) return null;
      throw err;
    }
  }

  async updateRadioPlayback(
    episodeId: string,
    positionSecs: number,
    completed: boolean,
  ): Promise<RadioPlaybackState> {
    const data = await this.request<{ playback: RadioPlaybackState }>(
      `/radio/episodes/${encodeURIComponent(episodeId)}/playback`,
      {
        method: "PUT",
        body: JSON.stringify({ position_secs: positionSecs, completed }),
      },
    );
    return data.playback;
  }

  // --- Web Push & Notifications ---

  getVapidPublicKey(): Promise<{ enabled: boolean; public_key: string | null }> {
    return this.request("/push/vapid-public-key");
  }

  async listPushSubscriptions(): Promise<PushSubscriptionRecord[]> {
    const data = await this.request<{ subscriptions: PushSubscriptionRecord[] }>(
      "/push/subscriptions",
    );
    return data.subscriptions;
  }

  async createPushSubscription(req: {
    endpoint: string;
    keys: { p256dh: string; auth: string };
    device_label?: string;
    preview_mode?: "full" | "discreet";
    quiet_hours_start?: string;
    quiet_hours_end?: string;
    quiet_hours_utc_offset_minutes?: number;
  }): Promise<PushSubscriptionRecord> {
    const data = await this.request<{ subscription: PushSubscriptionRecord }>(
      "/push/subscriptions",
      {
        method: "POST",
        body: JSON.stringify(req),
      },
    );
    return data.subscription;
  }

  deletePushSubscription(id: string): Promise<void> {
    return this.request(`/push/subscriptions/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  }

  getNotificationStatus(): Promise<NotificationStatusResponse> {
    return this.request("/notifications/status");
  }

  // --- Clean-room deterministic ATS engine ---

  async listAtsAnalyses(opts?: { job_id?: string; limit?: number }): Promise<AtsAnalysisRecord[]> {
    const data = await this.request<{ analyses: AtsAnalysisRecord[] }>("/ats/analyses", {}, opts);
    return data.analyses;
  }

  analyzeAts(params: {
    file?: File;
    resumeText?: string;
    jobDescription?: string;
    jobId?: string;
    template?: string;
  }): Promise<AtsAnalyzeResponse> {
    if (params.file) {
      const form = new FormData();
      form.append("file", params.file, params.file.name);
      if (params.jobDescription) form.append("job_description", params.jobDescription);
      if (params.jobId) form.append("job_id", params.jobId);
      if (params.template) form.append("template", params.template);
      return this.request("/ats/analyze", { method: "POST", body: form });
    }
    return this.request("/ats/analyze", {
      method: "POST",
      body: JSON.stringify({
        resume_text: params.resumeText,
        job_description: params.jobDescription || undefined,
        job_id: params.jobId || undefined,
        template: params.template || undefined,
      }),
    });
  }
}

export const apiClient = new HubApiClient();
