import { useEffect, useState } from "react";
import {
  BarChart3,
  Bell,
  Calendar,
  FileSearch,
  LogOut,
  Mic,
  Moon,
  Shield,
  Sun,
} from "lucide-react";
import {
  apiClient,
  type AtsAnalysisRecord,
  type AtsAnalysisResult,
  type DashboardSummary,
  type Job,
  type MeResponse,
  type NotificationStatusResponse,
  type PushSubscriptionRecord,
  type Schedule,
  type SttLocation,
  type UserSessionInfo,
  type VoiceEnginePreference,
  type VoiceStatusResponse,
  type WeeklyScoreboard,
} from "../api";
import {
  SCHEDULE_STATUS_LABELS,
  formatDateTimeBr,
  getOrCreateDeviceId,
} from "../lib/format";
import type { ThemeMode } from "../lib/theme";
import { isWebPushSupported, subscribeWebPush, unsubscribeWebPush } from "../pwa/push";

type MoreSection = "ats" | "agenda" | "scoreboard" | "voice" | "push" | "sessions";

interface MorePageProps {
  me: MeResponse;
  jobs: Job[];
  themeMode: ThemeMode;
  onChangeTheme: (mode: ThemeMode) => void;
  onLogout: () => Promise<void>;
}

export function MorePage({ me, jobs, themeMode, onChangeTheme, onLogout }: MorePageProps) {
  const deviceId = getOrCreateDeviceId();
  const [section, setSection] = useState<MoreSection>("scoreboard");

  // Data states
  const [summary, setSummary] = useState<DashboardSummary | null>(null);
  const [scoreboard, setScoreboard] = useState<WeeklyScoreboard | null>(null);
  const [schedules, setSchedules] = useState<Schedule[]>([]);
  const [atsHistory, setAtsHistory] = useState<AtsAnalysisRecord[]>([]);
  const [cvFile, setCvFile] = useState<File | null>(null);
  const [resumeText, setResumeText] = useState("");
  const [jobDescription, setJobDescription] = useState("");
  const [selectedJobId, setSelectedJobId] = useState("");
  const [atsTemplate, setAtsTemplate] = useState("software-engineering");
  const [atsResult, setAtsResult] = useState<AtsAnalysisResult | null>(null);
  const [atsError, setAtsError] = useState<string | null>(null);
  const [atsBusy, setAtsBusy] = useState(false);

  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusResponse | null>(null);
  const [enginePref, setEnginePref] = useState<VoiceEnginePreference>("auto");
  const [sttLocation, setSttLocation] = useState<SttLocation>("auto");
  const [autoTts, setAutoTts] = useState(false);
  const [voiceSavedMsg, setVoiceSavedMsg] = useState<string | null>(null);

  const [notifStatus, setNotifStatus] = useState<NotificationStatusResponse | null>(null);
  const [pushSubs, setPushSubs] = useState<PushSubscriptionRecord[]>([]);
  const [previewMode, setPreviewMode] = useState<"full" | "discreet">("full");
  const [quietStart, setQuietStart] = useState("22:30");
  const [quietEnd, setQuietEnd] = useState("07:30");
  const [pushFeedback, setPushFeedback] = useState<string | null>(null);

  const [sessions, setSessions] = useState<UserSessionInfo[] | null>(null);

  useEffect(() => {
    void apiClient.dashboardSummary().then(setSummary).catch(() => {});
    void apiClient.weeklyScoreboard().then(setScoreboard).catch(() => {});
    void apiClient.listSchedules().then(setSchedules).catch(() => {});
    void apiClient.listAtsAnalyses({ limit: 20 }).then((list) => {
      setAtsHistory(list);
      if (list.length > 0) setAtsResult(list[0].result_json);
    }).catch(() => {});
    void apiClient.getVoiceStatus(deviceId).then((st) => {
      setVoiceStatus(st);
      setEnginePref((st.user_settings.engine_preference as VoiceEnginePreference) || "auto");
      setAutoTts(Boolean(st.user_settings.auto_tts));
      if (st.device_settings?.stt_location) {
        setSttLocation(st.device_settings.stt_location as SttLocation);
      }
    }).catch(() => {});
    void apiClient.getNotificationStatus().then(setNotifStatus).catch(() => {});
    void apiClient.listPushSubscriptions().then(setPushSubs).catch(() => {});
    void apiClient.listSessions().then(setSessions).catch(() => setSessions(null));
  }, [deviceId]);

  const runAts = async () => {
    if (!cvFile && !resumeText.trim()) {
      setAtsError("Envie um arquivo PDF/TXT ou cole o texto do currículo.");
      return;
    }
    setAtsBusy(true);
    setAtsError(null);
    try {
      const res = await apiClient.analyzeAts({
        file: cvFile ?? undefined,
        resumeText: resumeText.trim() || undefined,
        jobDescription: jobDescription.trim() || undefined,
        jobId: selectedJobId || undefined,
        template: atsTemplate,
      });
      setAtsResult(res.analysis);
      const updated = await apiClient.listAtsAnalyses({ limit: 20 }).catch(() => null);
      if (updated) setAtsHistory(updated);
    } catch (err) {
      setAtsError(err instanceof Error ? err.message : "Erro ao analisar currículo.");
    } finally {
      setAtsBusy(false);
    }
  };

  const saveVoiceSettings = async () => {
    setVoiceSavedMsg(null);
    try {
      await apiClient.updateVoiceSettings({
        engine_preference: enginePref,
        auto_tts: autoTts,
        device_id: deviceId,
        stt_location: sttLocation,
      });
      setVoiceSavedMsg("Preferências de voz e STT salvas.");
    } catch (err) {
      setVoiceSavedMsg(err instanceof Error ? err.message : "Erro ao salvar configurações.");
    }
  };

  const enablePush = async () => {
    setPushFeedback(null);
    try {
      const created = await subscribeWebPush(apiClient, {
        deviceLabel: `${navigator.platform || "Dispositivo"} · PWA`,
        previewMode,
        quietHoursStart: quietStart,
        quietHoursEnd: quietEnd,
      });
      setPushSubs((prev) => [created, ...prev.filter((s) => s.id !== created.id)]);
      const status = await apiClient.getNotificationStatus();
      setNotifStatus(status);
      setPushFeedback("Notificações Web Push ativadas neste aparelho.");
    } catch (err) {
      setPushFeedback(err instanceof Error ? err.message : "Falha ao ativar Web Push.");
    }
  };

  const removePushSub = async (subId: string) => {
    setPushFeedback(null);
    try {
      await unsubscribeWebPush(apiClient, subId);
      setPushSubs((prev) => prev.filter((s) => s.id !== subId));
      const status = await apiClient.getNotificationStatus();
      setNotifStatus(status);
      setPushFeedback("Assinatura removida.");
    } catch (err) {
      setPushFeedback(err instanceof Error ? err.message : "Falha ao remover assinatura.");
    }
  };

  const sections: Array<{ id: MoreSection; label: string; icon: typeof BarChart3 }> = [
    { id: "scoreboard", label: "Placar", icon: BarChart3 },
    { id: "ats", label: "CVs & ATS", icon: FileSearch },
    { id: "agenda", label: "Agenda", icon: Calendar },
    { id: "voice", label: "Voz & STT", icon: Mic },
    { id: "push", label: "Push", icon: Bell },
    { id: "sessions", label: "Sessões", icon: Shield },
  ];

  const activePushCount = pushSubs.filter((s) => s.status === "active").length;

  return (
    <div className="mx-auto max-w-4xl space-y-4 p-4">
      <div>
        <h1 className="text-lg font-bold">Mais & Configurações</h1>
        <p className="text-xs text-slate-500 dark:text-slate-400">
          Conta <span className="font-mono font-semibold">{me.account_id}</span> · Agente{" "}
          <span className="font-mono">{me.agent_profile}</span>
        </p>
      </div>

      {/* Sub-navigation pills */}
      <nav aria-label="Seções de configuração" className="flex gap-1.5 overflow-x-auto pb-1">
        {sections.map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            type="button"
            onClick={() => setSection(id)}
            aria-current={section === id ? "page" : undefined}
            className={`inline-flex shrink-0 items-center gap-1.5 rounded-xl px-3 py-2 text-xs font-semibold transition-colors ${
              section === id
                ? "bg-sky-600 text-white"
                : "border border-slate-200 bg-white text-slate-700 hover:bg-slate-100 dark:border-slate-800 dark:bg-slate-900 dark:text-slate-200 dark:hover:bg-slate-800"
            }`}
          >
            <Icon className="h-3.5 w-3.5" />
            {label}
          </button>
        ))}
      </nav>

      {/* Weekly Scoreboard */}
      {section === "scoreboard" && (
        <section className="space-y-3" aria-label="Placar semanal">
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            <div className="rounded-2xl border border-slate-200 bg-white p-3.5 dark:border-slate-800 dark:bg-slate-900">
              <p className="text-[11px] text-slate-500">Vagas avaliadas</p>
              <p className="mt-1 text-2xl font-bold">
                {scoreboard?.jobs_evaluated ?? summary?.total_jobs ?? jobs.length}
              </p>
            </div>
            <div className="rounded-2xl border border-slate-200 bg-white p-3.5 dark:border-slate-800 dark:bg-slate-900">
              <p className="text-[11px] text-slate-500">Candidaturas enviadas</p>
              <p className="mt-1 text-2xl font-bold text-sky-600 dark:text-sky-400">
                {scoreboard?.applications_submitted ?? summary?.jobs_by_stage?.applied ?? 0}
              </p>
            </div>
            <div className="rounded-2xl border border-slate-200 bg-white p-3.5 dark:border-slate-800 dark:bg-slate-900">
              <p className="text-[11px] text-slate-500">Entrevistas</p>
              <p className="mt-1 text-2xl font-bold text-emerald-600 dark:text-emerald-400">
                {scoreboard?.interviews_scheduled ?? summary?.upcoming_schedules ?? 0}
              </p>
            </div>
            <div className="rounded-2xl border border-slate-200 bg-white p-3.5 dark:border-slate-800 dark:bg-slate-900">
              <p className="text-[11px] text-slate-500">Aprovações pendentes</p>
              <p className="mt-1 text-2xl font-bold text-amber-600 dark:text-amber-400">
                {summary?.pending_approvals ?? 0}
              </p>
            </div>
          </div>

          {scoreboard && (
            <div className="rounded-2xl border border-slate-200 bg-white p-4 text-xs text-slate-600 dark:border-slate-800 dark:bg-slate-900 dark:text-slate-300">
              <p className="font-semibold text-slate-900 dark:text-slate-100">
                Resumo · {scoreboard.week_label}
              </p>
              <p className="mt-1">
                Respostas recebidas: <strong>{scoreboard.responses_received}</strong>
                {scoreboard.approval_turnaround_hours !== null
                  ? ` · Tempo médio de aprovação: ${scoreboard.approval_turnaround_hours}h`
                  : ""}
              </p>
            </div>
          )}
        </section>
      )}

      {/* CVs & ATS */}
      {section === "ats" && (
        <section className="space-y-3" aria-label="CVs e Análise ATS">
          <div className="space-y-3 rounded-2xl border border-slate-200 bg-white p-4 dark:border-slate-800 dark:bg-slate-900">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              <label className="text-xs">
                <span className="mb-1 block font-semibold">Arquivo do CV (PDF ou TXT)</span>
                <input
                  type="file"
                  accept=".pdf,.txt,.md"
                  onChange={(e) => setCvFile(e.target.files?.[0] ?? null)}
                  className="w-full rounded-xl border border-slate-300 bg-white px-2 py-1.5 text-xs dark:border-slate-700 dark:bg-slate-950"
                />
              </label>

              <label className="text-xs">
                <span className="mb-1 block font-semibold">Template ATS</span>
                <select
                  value={atsTemplate}
                  onChange={(e) => setAtsTemplate(e.target.value)}
                  className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
                >
                  <option value="software-engineering">Engenharia / TI</option>
                  <option value="marketing">Marketing</option>
                  <option value="general">Geral</option>
                </select>
              </label>

              <label className="text-xs">
                <span className="mb-1 block font-semibold">Vincular à vaga (opcional)</span>
                <select
                  value={selectedJobId}
                  onChange={(e) => setSelectedJobId(e.target.value)}
                  className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
                >
                  <option value="">Avaliação geral</option>
                  {jobs.map((j) => (
                    <option key={j.id} value={j.id}>
                      {j.company} · {j.title}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            {!cvFile && (
              <label className="block text-xs">
                <span className="mb-1 block font-semibold">Ou cole o texto do CV</span>
                <textarea
                  rows={3}
                  value={resumeText}
                  onChange={(e) => setResumeText(e.target.value)}
                  placeholder="Cole o texto do currículo caso não envie PDF…"
                  className="w-full rounded-xl border border-slate-300 bg-white p-2 text-xs dark:border-slate-700 dark:bg-slate-950"
                />
              </label>
            )}

            <label className="block text-xs">
              <span className="mb-1 block font-semibold">Descrição da vaga (opcional)</span>
              <textarea
                rows={2}
                value={jobDescription}
                onChange={(e) => setJobDescription(e.target.value)}
                placeholder="Cole os requisitos da vaga para comparar termos-chave…"
                className="w-full rounded-xl border border-slate-300 bg-white p-2 text-xs dark:border-slate-700 dark:bg-slate-950"
              />
            </label>

            {atsError && (
              <p role="alert" className="text-xs text-rose-600 dark:text-rose-400">
                {atsError}
              </p>
            )}

            <button
              type="button"
              disabled={atsBusy}
              onClick={() => void runAts()}
              className="rounded-xl bg-sky-600 px-4 py-2 text-xs font-semibold text-white hover:bg-sky-700 disabled:opacity-50"
            >
              {atsBusy ? "Analisando currículo…" : "Executar análise ATS"}
            </button>

            {atsResult && (
              <div className="space-y-3 border-t border-slate-200 pt-3 dark:border-slate-800">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h2 className="text-sm font-bold">
                    Pontuação ATS: {Math.round(atsResult.overall_score)}/100
                  </h2>
                  <span className="font-mono text-[11px] text-slate-500">
                    {atsResult.template} · {atsResult.mode} · {atsResult.detected_resume_language} ·{" "}
                    {atsResult.page_count} pág.
                  </span>
                </div>

                {atsResult.blockers.length > 0 && (
                  <div className="rounded-xl border border-rose-300 bg-rose-50 p-3 text-xs text-rose-900 dark:border-rose-800 dark:bg-rose-950/40 dark:text-rose-200">
                    <p className="font-semibold">Bloqueadores críticos</p>
                    <ul className="mt-1 list-disc pl-4">
                      {atsResult.blockers.map((b, i) => (
                        <li key={i}>{b.message}</li>
                      ))}
                    </ul>
                  </div>
                )}

                {atsResult.advisories.length > 0 && (
                  <div className="rounded-xl border border-amber-300 bg-amber-50 p-3 text-xs text-amber-900 dark:border-amber-800 dark:bg-amber-950/40 dark:text-amber-200">
                    <p className="font-semibold">Alertas informativos</p>
                    <ul className="mt-1 list-disc pl-4">
                      {atsResult.advisories.map((w, i) => (
                        <li key={i}>{w.message}</li>
                      ))}
                    </ul>
                  </div>
                )}

                <ul className="space-y-2">
                  {Object.entries(atsResult.dimensions).map(([dimKey, dim]) => (
                    <li
                      key={dimKey}
                      className="rounded-xl border border-slate-200/80 p-2.5 text-xs dark:border-slate-800"
                    >
                      <div className="flex items-center justify-between font-semibold">
                        <span className="capitalize">
                          {dimKey.replace(/_/g, " ")} ({dim.weight}%)
                        </span>
                        <span className="font-mono">{Math.round(dim.score)}/100</span>
                      </div>
                      <p className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                        {dim.summary}
                      </p>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>

          {atsHistory.length > 0 && (
            <div className="rounded-2xl border border-slate-200 bg-white p-4 dark:border-slate-800 dark:bg-slate-900">
              <h2 className="text-xs font-bold text-slate-700 dark:text-slate-300">
                Análises recentes ({atsHistory.length})
              </h2>
              <ul className="mt-2 space-y-1.5">
                {atsHistory.map((rec) => (
                  <li key={rec.id}>
                    <button
                      type="button"
                      onClick={() => setAtsResult(rec.result_json)}
                      className="flex w-full items-center justify-between rounded-xl border border-slate-200/80 px-3 py-2 text-left text-xs hover:bg-slate-50 dark:border-slate-800 dark:hover:bg-slate-800/60"
                    >
                      <span>
                        <strong>{Math.round(rec.overall_score)}/100</strong> · {rec.template} (
                        {rec.mode})
                      </span>
                      <span className="text-[11px] text-slate-500">
                        {formatDateTimeBr(rec.created_at)}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </section>
      )}

      {/* Read-only Agenda */}
      {section === "agenda" && (
        <section className="space-y-3" aria-label="Agenda somente leitura">
          <p className="text-xs text-slate-500 dark:text-slate-400">
            Visualização somente leitura dos agendamentos arbitrados pelo agente de calendário.
          </p>
          {schedules.length === 0 ? (
            <div className="rounded-2xl border border-dashed border-slate-300 p-6 text-center text-xs text-slate-500 dark:border-slate-800">
              Nenhum agendamento registrado.
            </div>
          ) : (
            <ul className="space-y-2.5">
              {schedules.map((sch) => (
                <li
                  key={sch.id}
                  className="rounded-2xl border border-slate-200 bg-white p-4 dark:border-slate-800 dark:bg-slate-900"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <h2 className="text-sm font-bold">{sch.title}</h2>
                    <span className="rounded-full bg-sky-100 px-2 py-0.5 text-[11px] font-semibold text-sky-900 dark:bg-sky-900/50 dark:text-sky-200">
                      {SCHEDULE_STATUS_LABELS[sch.status]}
                    </span>
                  </div>
                  <p className="mt-1 text-xs text-slate-600 dark:text-slate-300">
                    {formatDateTimeBr(sch.proposed_start)} até {formatDateTimeBr(sch.proposed_end)} (
                    {sch.timezone})
                  </p>
                  <p className="mt-1 font-mono text-[11px] text-slate-500">
                    Arbitragem: {sch.calendar_agent_status}
                  </p>
                  {sch.notes && (
                    <p className="mt-1.5 text-xs text-slate-600 dark:text-slate-300">{sch.notes}</p>
                  )}
                  {Array.isArray(sch.conflict_alternatives_json) &&
                    sch.conflict_alternatives_json.length > 0 && (
                      <div className="mt-2 rounded-xl bg-amber-50 p-2.5 text-xs text-amber-900 dark:bg-amber-950/40 dark:text-amber-200">
                        <p className="font-semibold">Janelas alternativas sugeridas:</p>
                        <ul className="mt-1 list-disc pl-4">
                          {sch.conflict_alternatives_json.map((alt, i) => (
                            <li key={i}>
                              {formatDateTimeBr(alt.start)} – {formatDateTimeBr(alt.end)}
                              {alt.note ? ` (${alt.note})` : ""}
                            </li>
                          ))}
                        </ul>
                      </div>
                    )}
                </li>
              ))}
            </ul>
          )}
        </section>
      )}

      {/* Voice & STT settings (Spec 3.3) */}
      {section === "voice" && (
        <section
          aria-label="Configurações de voz e STT"
          className="space-y-4 rounded-2xl border border-slate-200 bg-white p-4 dark:border-slate-800 dark:bg-slate-900"
        >
          {voiceStatus && (
            <div className="rounded-xl border border-slate-200 bg-slate-50 p-3 text-xs dark:border-slate-800 dark:bg-slate-950">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold">
                  Gateway de voz:{" "}
                  {voiceStatus.gateway_online ? "Online" : "Indisponível"}
                </span>
                <span className="font-mono text-[11px] text-slate-500">
                  {voiceStatus.bridge_transport}
                </span>
              </div>
              {voiceStatus.gateway_status?.gemini_credit && (
                <p className="mt-1.5 text-[11px] text-slate-600 dark:text-slate-300">
                  Crédito Gemini/Vertex: US${" "}
                  {voiceStatus.gateway_status.gemini_credit.remaining_usd.toFixed(2)} restantes
                  (cutoff {voiceStatus.gateway_status.gemini_credit.cutoff_date ?? "--"} ·{" "}
                  {voiceStatus.gateway_status.gemini_credit.status})
                </p>
              )}
              {voiceStatus.gateway_status?.codex_quota && (
                <p className="mt-1 text-[11px] text-slate-600 dark:text-slate-300">
                  Codex: {voiceStatus.gateway_status.codex_quota.minutes_used_5h}/
                  {voiceStatus.gateway_status.codex_quota.minutes_limit_5h} min (5h) ·{" "}
                  {voiceStatus.gateway_status.codex_quota.weekly_percent}% semanal
                </p>
              )}
              {voiceStatus.gateway_status?.stt_workers && (
                <ul className="mt-2 flex flex-wrap gap-2">
                  {voiceStatus.gateway_status.stt_workers.map((w) => (
                    <li
                      key={w.id}
                      className="rounded-lg border border-slate-200 px-2 py-1 text-[11px] dark:border-slate-800"
                    >
                      {w.label}:{" "}
                      <strong className={w.online ? "text-emerald-600" : "text-rose-600"}>
                        {w.online ? "online" : "offline"}
                      </strong>
                      {w.ewma_ms ? ` (~${w.ewma_ms} ms)` : ""}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <label className="text-xs">
              <span className="mb-1 block font-semibold">Preferência de motor (conta)</span>
              <select
                value={enginePref}
                onChange={(e) => setEnginePref(e.target.value as VoiceEnginePreference)}
                className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
              >
                <option value="auto">Automático (4 tiers)</option>
                <option value="gemini-live">Gemini Live (Vertex / AI Studio)</option>
                <option value="gpt-live-subscription">Codex GPT-Live</option>
                <option value="local-cascade">Cascata Local</option>
              </select>
            </label>

            <label className="text-xs">
              <span className="mb-1 block font-semibold">
                Localização de STT (este aparelho · {deviceId})
              </span>
              <select
                value={sttLocation}
                onChange={(e) => setSttLocation(e.target.value as SttLocation)}
                className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
              >
                <option value="auto">Automático</option>
                <option value="this-device">Este aparelho</option>
                <option value="omarchy">Workstation STT rápido (~0,4 s)</option>
                <option value="mac">Host local STT (~2,9 s)</option>
              </select>
            </label>
          </div>

          <label className="flex items-center gap-2 text-xs font-medium">
            <input
              type="checkbox"
              checked={autoTts}
              onChange={(e) => setAutoTts(e.target.checked)}
              className="h-4 w-4 rounded border-slate-300"
            />
            Ativar resposta falada automática (auto-TTS) em chats de texto
          </label>

          <div className="flex items-center gap-3">
            <button
              type="button"
              onClick={() => void saveVoiceSettings()}
              className="rounded-xl bg-sky-600 px-4 py-2 text-xs font-semibold text-white hover:bg-sky-700"
            >
              Salvar preferências de voz
            </button>
            {voiceSavedMsg && (
              <span className="text-xs text-emerald-700 dark:text-emerald-400">
                {voiceSavedMsg}
              </span>
            )}
          </div>
        </section>
      )}

      {/* Push Notifications */}
      {section === "push" && (
        <section
          aria-label="Notificações Web Push"
          className="space-y-4 rounded-2xl border border-slate-200 bg-white p-4 dark:border-slate-800 dark:bg-slate-900"
        >
          {notifStatus && (
            <div className="flex flex-wrap gap-2 text-[11px]">
              <span className="rounded-full bg-slate-100 px-2.5 py-1 dark:bg-slate-800">
                VAPID: <strong>{notifStatus.vapid_configured ? "Configurado" : "Pendente"}</strong>
              </span>
              <span className="rounded-full bg-slate-100 px-2.5 py-1 dark:bg-slate-800">
                Assinaturas ativas: <strong>{notifStatus.active_subscriptions}</strong>
              </span>
              <span className="rounded-full bg-slate-100 px-2.5 py-1 dark:bg-slate-800">
                Fallback Telegram:{" "}
                <strong>{notifStatus.telegram_fallback_configured ? "Ativo" : "Desligado"}</strong>
              </span>
            </div>
          )}

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <label className="text-xs">
              <span className="mb-1 block font-semibold">Prévia na tela bloqueada</span>
              <select
                value={previewMode}
                onChange={(e) => setPreviewMode(e.target.value as "full" | "discreet")}
                className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
              >
                <option value="full">Completa</option>
                <option value="discreet">Discreta (sem detalhes sensíveis)</option>
              </select>
            </label>
            <label className="text-xs">
              <span className="mb-1 block font-semibold">Silencioso início</span>
              <input
                type="time"
                value={quietStart}
                onChange={(e) => setQuietStart(e.target.value)}
                className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
              />
            </label>
            <label className="text-xs">
              <span className="mb-1 block font-semibold">Silencioso fim</span>
              <input
                type="time"
                value={quietEnd}
                onChange={(e) => setQuietEnd(e.target.value)}
                className="w-full rounded-xl border border-slate-300 bg-white px-2.5 py-2 text-xs dark:border-slate-700 dark:bg-slate-950"
              />
            </label>
          </div>

          <div className="flex flex-wrap items-center gap-3">
            <button
              type="button"
              disabled={!isWebPushSupported()}
              onClick={() => void enablePush()}
              className="rounded-xl bg-sky-600 px-4 py-2 text-xs font-semibold text-white hover:bg-sky-700 disabled:opacity-50"
            >
              {activePushCount > 0 ? "Atualizar Push neste aparelho" : "Ativar Web Push"}
            </button>
            {!isWebPushSupported() && (
              <span className="text-xs text-amber-700 dark:text-amber-300">
                No iOS, instale via &ldquo;Adicionar à Tela de Início&rdquo; para habilitar Web Push.
              </span>
            )}
          </div>

          {pushFeedback && <p className="text-xs text-sky-700 dark:text-sky-300">{pushFeedback}</p>}

          {pushSubs.length > 0 && (
            <ul className="space-y-2 border-t border-slate-200 pt-3 dark:border-slate-800">
              {pushSubs.map((sub) => (
                <li
                  key={sub.id}
                  className="flex items-center justify-between gap-2 rounded-xl border border-slate-200/80 px-3 py-2 text-xs dark:border-slate-800"
                >
                  <div className="min-w-0">
                    <p className="truncate font-semibold">
                      {sub.device_label ?? "Dispositivo registrado"}
                    </p>
                    <p className="text-[11px] text-slate-500">
                      Status: {sub.status} · Prévia: {sub.preview_mode}
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={() => void removePushSub(sub.id)}
                    className="rounded-lg border border-rose-300 px-2.5 py-1 text-[11px] font-medium text-rose-700 hover:bg-rose-50 dark:border-rose-800 dark:text-rose-300"
                  >
                    Desativar
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
      )}

      {/* Sessions & Theme & Logout */}
      {section === "sessions" && (
        <section
          aria-label="Sessões e aparência"
          className="space-y-4 rounded-2xl border border-slate-200 bg-white p-4 dark:border-slate-800 dark:bg-slate-900"
        >
          <div>
            <h2 className="text-sm font-bold">Aparência</h2>
            <div className="mt-2 inline-flex rounded-xl border border-slate-200 p-1 text-xs dark:border-slate-800">
              {(
                [
                  { id: "system", label: "Sistema" },
                  { id: "light", label: "Claro" },
                  { id: "dark", label: "Escuro" },
                ] as const
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => onChangeTheme(opt.id)}
                  className={`inline-flex items-center gap-1 rounded-lg px-3 py-1.5 font-medium ${
                    themeMode === opt.id
                      ? "bg-sky-600 text-white"
                      : "text-slate-600 dark:text-slate-300"
                  }`}
                >
                  {opt.id === "dark" ? (
                    <Moon className="h-3.5 w-3.5" />
                  ) : opt.id === "light" ? (
                    <Sun className="h-3.5 w-3.5" />
                  ) : null}
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          <div className="border-t border-slate-200 pt-3 dark:border-slate-800">
            <h2 className="text-sm font-bold">Sessões ativas</h2>
            {sessions === null ? (
              <p className="mt-1 text-xs text-slate-500">
                Conectado como <strong>{me.actor}</strong> (conta {me.account_id}). Cookie HttpOnly
                deslizante de 30 dias.
              </p>
            ) : (
              <ul className="mt-2 space-y-2">
                {sessions.map((s) => (
                  <li
                    key={s.id}
                    className="flex items-center justify-between gap-2 rounded-xl border border-slate-200/80 px-3 py-2 text-xs dark:border-slate-800"
                  >
                    <div>
                      <p className="font-semibold">
                        {s.user_agent} {s.is_current ? "(atual)" : ""}
                      </p>
                      <p className="text-[11px] text-slate-500">
                        Última atividade: {formatDateTimeBr(s.last_seen_at)}
                      </p>
                    </div>
                    {!s.is_current && (
                      <button
                        type="button"
                        onClick={() => {
                          void apiClient
                            .revokeSession(s.id)
                            .then(() => setSessions((prev) => prev?.filter((x) => x.id !== s.id) ?? null));
                        }}
                        className="rounded-lg border border-rose-300 px-2.5 py-1 text-[11px] font-medium text-rose-700 dark:border-rose-800 dark:text-rose-300"
                      >
                        Encerrar
                      </button>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>

          <div className="border-t border-slate-200 pt-3 dark:border-slate-800">
            <button
              type="button"
              onClick={() => void onLogout()}
              className="inline-flex items-center gap-2 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700"
            >
              <LogOut className="h-4 w-4" />
              Encerrar sessão neste aparelho
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
