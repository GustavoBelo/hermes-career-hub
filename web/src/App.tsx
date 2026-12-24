import { useCallback, useEffect, useMemo, useReducer, useState } from "react";
import {
  Briefcase,
  CheckSquare,
  Menu,
  MessageSquare,
  Moon,
  Radio,
  Sun,
  Wifi,
  WifiOff,
} from "lucide-react";
import {
  apiClient,
  ApiError,
  chatSseReducer,
  connectChatStream,
  initialLiveHubState,
  type Approval,
  type ApprovalDecision,
  type ApprovalPayload,
  type Job,
  type JobStage,
  type MeResponse,
} from "./api";
import { DossierModal } from "./components/DossierModal";
import { RadioMiniPlayer } from "./components/RadioMiniPlayer";
import { CURATION_APPLIED_MARKER } from "./lib/format";
import { removeCurrentDevicePush } from "./pwa/push";
import { useAppRouter, type AppTab } from "./lib/router";
import { useTheme } from "./lib/theme";
import { ApprovalsPage } from "./pages/ApprovalsPage";
import { ChatPage } from "./pages/ChatPage";
import { FunnelPage } from "./pages/FunnelPage";
import { LoginPage } from "./pages/LoginPage";
import { MorePage } from "./pages/MorePage";
import { RadioPage } from "./pages/RadioPage";
import { RadioPlayerProvider } from "./state/radioContext";

export function App() {
  const { mode: themeMode, setMode: setThemeMode, cycleTheme } = useTheme();
  const { route, navigate } = useAppRouter();
  const [authState, setAuthState] = useState<"loading" | "authenticated" | "unauthenticated">(
    "loading",
  );
  const [me, setMe] = useState<MeResponse | null>(null);
  const [jobs, setJobs] = useState<Job[]>([]);
  const [dossierJob, setDossierJob] = useState<Job | null>(null);
  const [liveState, dispatch] = useReducer(chatSseReducer, initialLiveHubState);

  const loadAccountData = useCallback(async () => {
    const [threads, approvals, jobList] = await Promise.all([
      apiClient.listThreads(),
      apiClient.listApprovals(),
      apiClient.listJobs(),
    ]);
    dispatch({ type: "threads.loaded", threads });
    dispatch({ type: "approvals.loaded", approvals });
    setJobs(jobList);
  }, []);

  const checkSession = useCallback(async () => {
    setAuthState("loading");
    try {
      const profile = await apiClient.me();
      setMe(profile);
      setAuthState("authenticated");
      await loadAccountData();
    } catch (err) {
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        setMe(null);
        setAuthState("unauthenticated");
      } else {
        setMe(null);
        setAuthState("unauthenticated");
      }
    }
  }, [loadAccountData]);

  useEffect(() => {
    void checkSession();
  }, [checkSession]);

  // Connect live SSE stream once authenticated.
  useEffect(() => {
    if (authState !== "authenticated") return;
    return connectChatStream(apiClient.chatStreamUrl(), dispatch);
  }, [authState]);

  // Resync threads, approvals and the open thread after lagged frames, an unknown thread
  // or an SSE reconnect (frames sent while disconnected are never replayed).
  const activeThreadId = liveState.activeThreadId;
  useEffect(() => {
    if (authState !== "authenticated" || !liveState.needsResync) return;
    const tasks: Promise<unknown>[] = [loadAccountData()];
    if (activeThreadId) {
      tasks.push(
        apiClient
          .listMessages(activeThreadId, { limit: 100 })
          .then((messages) =>
            dispatch({ type: "messages.loaded", threadId: activeThreadId, messages }),
          ),
      );
    }
    void Promise.allSettled(tasks).finally(() => dispatch({ type: "resync.completed" }));
  }, [authState, liveState.needsResync, activeThreadId, loadAccountData]);

  // Sync active thread selection with URL route.
  useEffect(() => {
    dispatch({ type: "thread.selected", threadId: route.tab === "chat" ? route.threadId : null });
  }, [route.tab, route.threadId]);

  // Fetch messages when a thread is opened.
  useEffect(() => {
    if (authState !== "authenticated" || route.tab !== "chat" || !route.threadId) return;
    const tid = route.threadId;
    void apiClient
      .listMessages(tid, { limit: 100 })
      .then((messages) => dispatch({ type: "messages.loaded", threadId: tid, messages }))
      .catch(() => {});
  }, [authState, route.tab, route.threadId]);

  const jobsById = useMemo(
    () => Object.fromEntries(jobs.map((j) => [j.id, j])),
    [jobs],
  );
  // A card can arrive live for a job created after the page loaded; without the job it would
  // show only an id.
  const hasUnknownJob = liveState.approvals.some(
    (a) => a.status === "pending" && !jobsById[a.job_id],
  );
  useEffect(() => {
    if (authState !== "authenticated" || !hasUnknownJob) return;
    void apiClient
      .listJobs()
      .then(setJobs)
      .catch(() => {});
  }, [authState, hasUnknownJob]);
  const approvalsById = useMemo(
    () => Object.fromEntries(liveState.approvals.map((a) => [a.id, a])),
    [liveState.approvals],
  );
  const pendingApprovalJobIds = useMemo(
    () =>
      new Set(
        liveState.approvals.filter((a) => a.status === "pending").map((a) => a.job_id),
      ),
    [liveState.approvals],
  );

  const totalUnread = useMemo(
    () => liveState.threads.reduce((acc, t) => acc + t.unread_count, 0),
    [liveState.threads],
  );
  const pendingApprovalsCount = useMemo(
    () => liveState.approvals.filter((a) => a.status === "pending").length,
    [liveState.approvals],
  );

  const handleSelectThread = useCallback(
    (threadId: string | null) => {
      navigate(threadId ? `/chat/${encodeURIComponent(threadId)}` : "/chat");
    },
    [navigate],
  );

  const handleSendMessage = useCallback(async (threadId: string, content: string) => {
    const clientMessageId = `cli_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
    const res = await apiClient.postMessage(threadId, {
      content,
      client_message_id: clientMessageId,
    });
    dispatch({ type: "sse.chat_message", threadId, message: res.message });
  }, []);

  const handleMarkRead = useCallback(async (threadId: string, lastMessageId?: string) => {
    const readState = await apiClient.markThreadRead(threadId, lastMessageId);
    dispatch({ type: "sse.read_state", readState });
  }, []);

  const handleDecideApproval = useCallback(
    async (approval: Approval, decision: ApprovalDecision, note?: string) => {
      const updated = await apiClient.decideApproval(approval.id, {
        revision_id: approval.revision_id,
        decision,
        decision_note: note,
      });
      dispatch({ type: "sse.approval_upsert", approval: updated });
    },
    [],
  );

  const handleMarkApplied = useCallback(async (approval: Approval, note?: string) => {
    const clean = note?.trim();
    const fullNote = clean ? `${CURATION_APPLIED_MARKER} ${clean}` : CURATION_APPLIED_MARKER;
    const updated = await apiClient.decideApproval(approval.id, {
      revision_id: approval.revision_id,
      decision: "approved",
      decision_note: fullNote,
    });
    dispatch({ type: "sse.approval_upsert", approval: updated });
    const moved = await apiClient.moveJobStage(approval.job_id, "applied");
    setJobs((prev) => prev.map((j) => (j.id === approval.job_id ? moved : j)));
  }, []);

  const handleCreateApprovalRevision = useCallback(
    async (approval: Approval, updatedPayload: ApprovalPayload) => {
      const created = await apiClient.createApproval({
        job_id: approval.job_id,
        gate: approval.gate,
        payload_json: updatedPayload,
      });
      dispatch({ type: "sse.approval_upsert", approval: created });
    },
    [],
  );

  const handleMoveStage = useCallback(async (jobId: string, stage: JobStage) => {
    const updated = await apiClient.moveJobStage(jobId, stage);
    setJobs((prev) => prev.map((j) => (j.id === jobId ? updated : j)));
  }, []);

  const handleOpenJobChat = useCallback(
    async (job: Job) => {
      const thread = await apiClient.createOrGetThread({
        kind: "job",
        job_id: job.id,
        title: `${job.company} · ${job.title}`,
      });
      const latestThreads = await apiClient.listThreads();
      dispatch({ type: "threads.loaded", threads: latestThreads });
      navigate(`/chat/${encodeURIComponent(thread.id)}`);
    },
    [navigate],
  );

  const handleLogout = useCallback(async () => {
    // Must run before the session is revoked: the DELETE needs the cookie.
    await removeCurrentDevicePush(apiClient);
    await apiClient.logout().catch(() => {});
    setMe(null);
    setAuthState("unauthenticated");
  }, []);

  if (authState === "loading") {
    return (
      <main className="flex min-h-screen items-center justify-center bg-slate-50 text-sm text-slate-500 dark:bg-slate-950 dark:text-slate-400">
        Verificando sessão…
      </main>
    );
  }

  if (authState !== "authenticated" || !me) {
    return <LoginPage onSuccess={() => void checkSession()} />;
  }

  const radioEnabled = me.features?.radio !== false;
  const approvalMode = me.approval_mode ?? "two_stage";
  const navItems: Array<{
    id: AppTab;
    label: string;
    path: string;
    icon: typeof MessageSquare;
    badge?: number;
  }> = [
    { id: "chat", label: "Chat", path: "/chat", icon: MessageSquare, badge: totalUnread },
    {
      id: "aprovacoes",
      label: approvalMode === "curation_only" ? "Curadoria" : "Aprovações",
      path: "/aprovacoes",
      icon: CheckSquare,
      badge: pendingApprovalsCount,
    },
    { id: "funil", label: "Funil", path: "/funil", icon: Briefcase },
    ...(radioEnabled
      ? [{ id: "radio" as const, label: "Rádio", path: "/radio", icon: Radio }]
      : []),
    { id: "perfil", label: "Mais", path: "/perfil", icon: Menu },
  ];

  const activeTab = !radioEnabled && route.tab === "radio" ? "chat" : route.tab;

  return (
    <RadioPlayerProvider>
      <div className="flex h-full flex-col bg-slate-50 text-slate-900 dark:bg-slate-950 dark:text-slate-100">
        {/* Top bar */}
        <header className="flex h-12 shrink-0 items-center justify-between border-b border-slate-200 bg-white px-3 dark:border-slate-800 dark:bg-slate-900">
          <div className="flex items-center gap-2">
            <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-sky-600 text-xs font-extrabold text-white">
              H
            </span>
            <span className="text-sm font-bold tracking-tight">Central de Carreira</span>
          </div>

          <div className="flex items-center gap-2">
            <span
              className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                liveState.connection === "open"
                  ? "bg-emerald-100 text-emerald-900 dark:bg-emerald-900/50 dark:text-emerald-200"
                  : "bg-amber-100 text-amber-900 dark:bg-amber-900/50 dark:text-amber-200"
              }`}
            >
              {liveState.connection === "open" ? (
                <>
                  <Wifi className="h-3 w-3" /> Ao vivo
                </>
              ) : (
                <>
                  <WifiOff className="h-3 w-3" /> Reconectando
                </>
              )}
            </span>

            <button
              type="button"
              onClick={cycleTheme}
              aria-label={`Alternar tema (atual: ${themeMode})`}
              className="rounded-lg p-1.5 text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
            >
              {themeMode === "dark" ? (
                <Moon className="h-4 w-4" />
              ) : (
                <Sun className="h-4 w-4" />
              )}
            </button>
          </div>
        </header>

        {/* Body: desktop left rail + main viewport */}
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <nav
            aria-label="Navegação principal"
            className="hidden w-52 shrink-0 flex-col border-r border-slate-200 bg-white p-2 lg:flex dark:border-slate-800 dark:bg-slate-900"
          >
            <ul className="space-y-1">
              {navItems.map(({ id, label, path, icon: Icon, badge }) => {
                const active = activeTab === id;
                return (
                  <li key={id}>
                    <button
                      type="button"
                      onClick={() => navigate(path)}
                      aria-current={active ? "page" : undefined}
                      className={`flex w-full items-center justify-between rounded-xl px-3 py-2.5 text-sm font-medium transition-colors ${
                        active
                          ? "bg-sky-50 text-sky-700 dark:bg-sky-950/60 dark:text-sky-300"
                          : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
                      }`}
                    >
                      <span className="flex items-center gap-2.5">
                        <Icon className="h-4 w-4" />
                        {label}
                      </span>
                      {badge !== undefined && badge > 0 && (
                        <span className="rounded-full bg-sky-600 px-1.5 py-0.5 text-[10px] font-bold text-white">
                          {badge}
                        </span>
                      )}
                    </button>
                  </li>
                );
              })}
            </ul>
          </nav>

          <main className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            {activeTab === "chat" && (
              <ChatPage
                threads={liveState.threads}
                selectedThreadId={route.threadId}
                messages={route.threadId ? liveState.messagesByThread[route.threadId] ?? [] : []}
                jobsById={jobsById}
                approvalsById={approvalsById}
                pendingApprovalJobIds={pendingApprovalJobIds}
                approvalMode={approvalMode}
                onSelectThread={handleSelectThread}
                onSendMessage={handleSendMessage}
                onMarkRead={handleMarkRead}
                onDecideApproval={handleDecideApproval}
                onCreateApprovalRevision={handleCreateApprovalRevision}
                onMarkApplied={handleMarkApplied}
                onOpenDossier={setDossierJob}
              />
            )}

            {activeTab === "aprovacoes" && (
              <ApprovalsPage
                approvals={liveState.approvals}
                jobsById={jobsById}
                approvalMode={approvalMode}
                onDecide={handleDecideApproval}
                onCreateRevision={handleCreateApprovalRevision}
                onMarkApplied={handleMarkApplied}
              />
            )}

            {activeTab === "funil" && (
              <FunnelPage
                jobs={jobs}
                pendingApprovalJobIds={pendingApprovalJobIds}
                approvalMode={approvalMode}
                onMoveStage={handleMoveStage}
                onOpenJobChat={handleOpenJobChat}
                onOpenDossier={setDossierJob}
              />
            )}

            {activeTab === "radio" && radioEnabled && <RadioPage />}

            {activeTab === "perfil" && (
              <MorePage
                me={me}
                jobs={jobs}
                themeMode={themeMode}
                onChangeTheme={setThemeMode}
                onLogout={handleLogout}
              />
            )}
          </main>
        </div>

        {/* Persistent radio mini-player */}
        <RadioMiniPlayer onOpenRadio={() => navigate("/radio")} />

        {/* Mobile fixed bottom navigation (5 tabs) */}
        <nav
          aria-label="Navegação inferior"
          className="pb-safe shrink-0 border-t border-slate-200 bg-white lg:hidden dark:border-slate-800 dark:bg-slate-900"
        >
          <ul
            className="grid"
            style={{ gridTemplateColumns: `repeat(${navItems.length}, minmax(0, 1fr))` }}
          >
            {navItems.map(({ id, label, path, icon: Icon, badge }) => {
              const active = activeTab === id;
              return (
                <li key={id}>
                  <button
                    type="button"
                    onClick={() => navigate(path)}
                    aria-current={active ? "page" : undefined}
                    className={`relative flex w-full flex-col items-center justify-center gap-0.5 py-2 text-[11px] font-medium ${
                      active
                        ? "text-sky-600 dark:text-sky-400"
                        : "text-slate-500 dark:text-slate-400"
                    }`}
                  >
                    <span className="relative">
                      <Icon className="h-5 w-5" />
                      {badge !== undefined && badge > 0 && (
                        <span className="absolute -top-1.5 -right-2.5 min-w-4 rounded-full bg-sky-600 px-1 text-center text-[9px] font-bold text-white">
                          {badge > 99 ? "99+" : badge}
                        </span>
                      )}
                    </span>
                    <span>{label}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        </nav>

        <DossierModal
          jobId={dossierJob?.id ?? null}
          jobTitle={dossierJob ? `${dossierJob.company} · ${dossierJob.title}` : undefined}
          onClose={() => setDossierJob(null)}
        />
      </div>
    </RadioPlayerProvider>
  );
}

export default App;
