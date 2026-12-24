import { lazy, Suspense, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import {
  ArrowLeft,
  FileText,
  Hash,
  Mic,
  Phone,
  Search,
  Send,
  Square,
  Volume2,
  X,
} from "lucide-react";
import {
  apiClient,
  type Approval,
  type ApprovalDecision,
  type ApprovalMode,
  type ApprovalPayload,
  type ChatMessage,
  type ChatSearchHit,
  type ChatThread,
  type Job,
} from "../api";
import { ApprovalCard } from "../components/ApprovalCard";
import { MarkdownView } from "../components/MarkdownView";
import {
  JOB_STAGE_META,
  formatDateTimeBr,
  formatDuration,
  getOrCreateDeviceId,
} from "../lib/format";

// Lazy-load LiveKit WebRTC SDK only when the user opens a live voice call.
const VoiceCallDrawer = lazy(() =>
  import("../components/VoiceCallDrawer").then((m) => ({ default: m.VoiceCallDrawer })),
);

interface ChatPageProps {
  threads: ChatThread[];
  selectedThreadId: string | null;
  messages: ChatMessage[];
  jobsById: Record<string, Job>;
  approvalsById: Record<string, Approval>;
  pendingApprovalJobIds: Set<string>;
  approvalMode?: ApprovalMode;
  onSelectThread: (threadId: string | null) => void;
  onSendMessage: (threadId: string, content: string) => Promise<void>;
  onMarkRead: (threadId: string, lastMessageId?: string) => Promise<void>;
  onDecideApproval: (approval: Approval, decision: ApprovalDecision, note?: string) => Promise<void>;
  onCreateApprovalRevision: (approval: Approval, updatedPayload: ApprovalPayload) => Promise<void>;
  onMarkApplied?: (approval: Approval, note?: string) => Promise<void>;
  onOpenDossier: (job: Job) => void;
}

const SLASH_COMMANDS = ["/model", "/reasoning", "/stop", "/new"];

export function ChatPage({
  threads,
  selectedThreadId,
  messages,
  jobsById,
  approvalsById,
  pendingApprovalJobIds,
  approvalMode = "two_stage",
  onSelectThread,
  onSendMessage,
  onMarkRead,
  onDecideApproval,
  onCreateApprovalRevision,
  onMarkApplied,
  onOpenDossier,
}: ChatPageProps) {
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchHits, setSearchHits] = useState<ChatSearchHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [callDrawerOpen, setCallDrawerOpen] = useState(false);

  // Voice note recorder state
  const [recording, setRecording] = useState(false);
  const [recordingSecs, setRecordingSecs] = useState(0);
  const [uploadingNote, setUploadingNote] = useState(false);
  const mediaRecorderRef = useRef<MediaRecorder | null>(null);
  const recordedChunksRef = useRef<Blob[]>([]);
  const recordTimerRef = useRef<number | null>(null);
  const recordStartRef = useRef<number>(0);
  const messagesEndRef = useRef<HTMLDivElement | null>(null);

  const selectedThread = useMemo(
    () => threads.find((t) => t.id === selectedThreadId) ?? null,
    [threads, selectedThreadId],
  );
  const selectedJob = selectedThread?.job_id ? jobsById[selectedThread.job_id] : undefined;

  const sortedThreads = useMemo(() => {
    return [...threads].sort((a, b) => {
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      const aTime = a.last_message_at ?? a.updated_at;
      const bTime = b.last_message_at ?? b.updated_at;
      return bTime.localeCompare(aTime);
    });
  }, [threads]);

  // Mark thread read when opened or when new messages arrive while viewing.
  useEffect(() => {
    if (!selectedThreadId || messages.length === 0) return;
    const lastId = messages[messages.length - 1]?.id;
    if (selectedThread && selectedThread.unread_count > 0) {
      void onMarkRead(selectedThreadId, lastId);
    }
  }, [selectedThreadId, messages, selectedThread, onMarkRead]);

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages.length, selectedThreadId]);

  useEffect(() => {
    const q = searchQuery.trim();
    if (!q) {
      setSearchHits(null);
      return;
    }
    const timer = window.setTimeout(() => {
      setSearching(true);
      apiClient
        .searchChat(q)
        .then(setSearchHits)
        .catch(() => setSearchHits([]))
        .finally(() => setSearching(false));
    }, 250);
    return () => window.clearTimeout(timer);
  }, [searchQuery]);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!selectedThreadId || !draft.trim()) return;
    const text = draft.trim();
    setSending(true);
    setSendError(null);
    setDraft("");
    try {
      await onSendMessage(selectedThreadId, text);
    } catch (err) {
      setDraft(text);
      setSendError(err instanceof Error ? err.message : "Erro ao enviar mensagem.");
    } finally {
      setSending(false);
    }
  };

  const stopRecordingTimer = () => {
    if (recordTimerRef.current !== null) {
      window.clearInterval(recordTimerRef.current);
      recordTimerRef.current = null;
    }
  };

  const startVoiceNote = async () => {
    if (!selectedThreadId) return;
    if (typeof MediaRecorder === "undefined" || !navigator.mediaDevices?.getUserMedia) {
      setSendError("Gravação de áudio não suportada neste navegador.");
      return;
    }
    setSendError(null);
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const preferredTypes = ["audio/webm;codecs=opus", "audio/mp4", "audio/ogg"];
      const mimeType = preferredTypes.find((t) => MediaRecorder.isTypeSupported(t)) ?? "";
      const recorder = new MediaRecorder(stream, mimeType ? { mimeType } : undefined);
      recordedChunksRef.current = [];
      mediaRecorderRef.current = recorder;

      recorder.ondataavailable = (ev) => {
        if (ev.data.size > 0) recordedChunksRef.current.push(ev.data);
      };

      recorder.onstop = () => {
        stream.getTracks().forEach((t) => t.stop());
        stopRecordingTimer();
        const chunks = recordedChunksRef.current;
        if (chunks.length === 0) return;
        const type = recorder.mimeType || "audio/webm";
        const ext = type.includes("mp4") ? "m4a" : type.includes("ogg") ? "ogg" : "webm";
        const blob = new Blob(chunks, { type });
        const durationSecs = Math.max(1, Math.round((Date.now() - recordStartRef.current) / 1000));
        setUploadingNote(true);
        void apiClient
          .uploadVoiceNote({
            blob,
            filename: `nota-voz-${Date.now()}.${ext}`,
            threadId: selectedThreadId,
            language: selectedThread?.language ?? "pt-BR",
            durationSecs,
            deviceId: getOrCreateDeviceId(),
          })
          .catch((err: Error) => {
            setSendError(err.message || "Falha ao enviar nota de voz.");
          })
          .finally(() => {
            setUploadingNote(false);
            setRecordingSecs(0);
          });
      };

      recordStartRef.current = Date.now();
      setRecordingSecs(0);
      setRecording(true);
      recordTimerRef.current = window.setInterval(() => {
        setRecordingSecs(Math.floor((Date.now() - recordStartRef.current) / 1000));
      }, 500);
      recorder.start();
    } catch (err) {
      setSendError(err instanceof Error ? err.message : "Permissão de microfone negada.");
    }
  };

  const stopAndSendVoiceNote = () => {
    setRecording(false);
    mediaRecorderRef.current?.stop();
  };

  const cancelVoiceNote = () => {
    setRecording(false);
    stopRecordingTimer();
    recordedChunksRef.current = [];
    if (mediaRecorderRef.current && mediaRecorderRef.current.state !== "inactive") {
      mediaRecorderRef.current.onstop = () => {
        mediaRecorderRef.current?.stream.getTracks().forEach((t) => t.stop());
      };
      mediaRecorderRef.current.stop();
    }
    setRecordingSecs(0);
  };

  const renderMessage = (msg: ChatMessage) => {
    const isUser = msg.role === "user";
    const linkedApprovalId =
      msg.metadata_json?.approval_id ?? msg.metadata_json?.card?.approval_id;
    const linkedApproval = linkedApprovalId ? approvalsById[linkedApprovalId] : undefined;
    const voiceAudioUrl =
      msg.metadata_json?.audio_url ??
      (msg.voice_note_id ? apiClient.voiceNoteAudioUrl(msg.voice_note_id) : undefined);

    if (linkedApproval) {
      return (
        <div key={msg.id} className="my-2">
          <ApprovalCard
            approval={linkedApproval}
            job={jobsById[linkedApproval.job_id]}
            compact
            approvalMode={approvalMode}
            onDecide={onDecideApproval}
            onCreateRevision={onCreateApprovalRevision}
            onMarkApplied={onMarkApplied}
          />
        </div>
      );
    }

    return (
      <div key={msg.id} className={`flex ${isUser ? "justify-end" : "justify-start"}`}>
        <div
          className={`max-w-[88%] rounded-2xl px-3.5 py-2.5 text-sm shadow-xs sm:max-w-[75%] ${
            isUser
              ? "bg-sky-600 text-white"
              : "border border-slate-200 bg-white text-slate-800 dark:border-slate-800 dark:bg-slate-900 dark:text-slate-100"
          }`}
        >
          {!isUser && (
            <p className="mb-1 text-[11px] font-semibold text-sky-700 dark:text-sky-400">
              {msg.sender_actor}
            </p>
          )}

          {voiceAudioUrl && (
            <div className="mb-2">
              <audio controls preload="none" src={voiceAudioUrl} className="h-8 w-full max-w-xs" />
            </div>
          )}

          {isUser ? (
            <p className="whitespace-pre-wrap">{msg.content}</p>
          ) : (
            <MarkdownView content={msg.content} compact />
          )}

          {msg.metadata_json?.card?.options && msg.metadata_json.card.options.length > 0 && (
            <div className="mt-2 flex flex-wrap gap-1.5">
              {msg.metadata_json.card.options.map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => {
                    if (selectedThreadId) {
                      void onSendMessage(selectedThreadId, opt.label);
                    }
                  }}
                  className="rounded-lg border border-sky-300 bg-sky-50 px-2.5 py-1 text-xs font-medium text-sky-900 hover:bg-sky-100 dark:border-sky-800 dark:bg-sky-950/60 dark:text-sky-200"
                >
                  {opt.label}
                </button>
              ))}
            </div>
          )}

          <p
            className={`mt-1 text-right text-[10px] ${
              isUser ? "text-sky-100/80" : "text-slate-400"
            }`}
          >
            {formatDateTimeBr(msg.created_at)}
          </p>
        </div>
      </div>
    );
  };

  return (
    <div className="flex h-full min-h-0 flex-1 overflow-hidden">
      {/* Thread list panel */}
      <aside
        aria-label="Lista de conversas"
        className={`flex w-full flex-col border-r border-slate-200 bg-white lg:w-80 lg:shrink-0 dark:border-slate-800 dark:bg-slate-900 ${
          selectedThreadId ? "hidden lg:flex" : "flex"
        }`}
      >
        <div className="border-b border-slate-200 p-3 dark:border-slate-800">
          <div className="relative">
            <Search className="pointer-events-none absolute top-2.5 left-2.5 h-4 w-4 text-slate-400" />
            <input
              type="search"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Buscar mensagens (FTS)…"
              aria-label="Buscar nas conversas"
              className="w-full rounded-xl border border-slate-200 bg-slate-50 py-2 pr-8 pl-8 text-xs text-slate-900 dark:border-slate-800 dark:bg-slate-950 dark:text-slate-100"
            />
            {searchQuery && (
              <button
                type="button"
                aria-label="Limpar busca"
                onClick={() => setSearchQuery("")}
                className="absolute top-2 right-2 text-slate-400 hover:text-slate-600"
              >
                <X className="h-4 w-4" />
              </button>
            )}
          </div>
        </div>

        <div className="flex-1 overflow-y-auto">
          {searchHits !== null ? (
            <div className="p-2">
              <p className="px-2 pb-1.5 text-[11px] font-semibold text-slate-500">
                {searching ? "Buscando…" : `${searchHits.length} resultado(s) encontrados`}
              </p>
              <ul className="space-y-1">
                {searchHits.map((hit) => (
                  <li key={hit.message_id}>
                    <button
                      type="button"
                      onClick={() => {
                        setSearchQuery("");
                        onSelectThread(hit.thread_id);
                      }}
                      className="w-full rounded-xl p-2.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800"
                    >
                      <p className="truncate text-xs font-semibold text-sky-700 dark:text-sky-400">
                        {hit.thread_title}
                      </p>
                      <p className="mt-0.5 line-clamp-2 text-xs text-slate-600 dark:text-slate-300">
                        {hit.snippet}
                      </p>
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          ) : (
            <ul className="divide-y divide-slate-100 dark:divide-slate-800/70">
              {sortedThreads.map((thread) => {
                const job = thread.job_id ? jobsById[thread.job_id] : undefined;
                const hasPending = Boolean(thread.job_id && pendingApprovalJobIds.has(thread.job_id));
                const active = thread.id === selectedThreadId;
                return (
                  <li key={thread.id}>
                    <button
                      type="button"
                      onClick={() => onSelectThread(thread.id)}
                      className={`flex w-full items-start gap-2.5 px-3 py-3 text-left transition-colors ${
                        active
                          ? "bg-sky-50 dark:bg-sky-950/40"
                          : "hover:bg-slate-50 dark:hover:bg-slate-800/50"
                      }`}
                    >
                      <div className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-slate-100 text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                        {thread.kind === "voice" ? (
                          <Volume2 className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />
                        ) : (
                          <Hash className="h-4 w-4 text-sky-600 dark:text-sky-400" />
                        )}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-1.5">
                          <span className="truncate text-sm font-semibold text-slate-900 dark:text-slate-100">
                            {thread.title}
                          </span>
                          {thread.unread_count > 0 && (
                            <span className="shrink-0 rounded-full bg-sky-600 px-1.5 py-0.5 text-[10px] font-bold text-white">
                              {thread.unread_count}
                            </span>
                          )}
                        </div>
                        {(job || hasPending) && (
                          <div className="mt-1 flex flex-wrap gap-1">
                            {job && (
                              <span
                                className={`rounded-full px-1.5 py-0.5 text-[10px] font-medium ${JOB_STAGE_META[job.stage].colorClass}`}
                              >
                                {JOB_STAGE_META[job.stage].label}
                              </span>
                            )}
                            {hasPending && (
                              <span className="rounded-full bg-amber-100 px-1.5 py-0.5 text-[10px] font-semibold text-amber-900 dark:bg-amber-900/60 dark:text-amber-200">
                                Aprovação pendente
                              </span>
                            )}
                          </div>
                        )}
                        {thread.last_message_preview && (
                          <p className="mt-1 truncate text-xs text-slate-500 dark:text-slate-400">
                            {thread.last_message_preview}
                          </p>
                        )}
                      </div>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </aside>

      {/* Active conversation view */}
      <section
        aria-label="Conversa selecionada"
        className={`flex min-w-0 flex-1 flex-col bg-slate-50 dark:bg-slate-950 ${
          selectedThreadId ? "flex" : "hidden lg:flex"
        }`}
      >
        {selectedThread ? (
          <>
            <header className="flex items-center justify-between gap-2 border-b border-slate-200 bg-white px-3 py-2.5 dark:border-slate-800 dark:bg-slate-900">
              <div className="flex min-w-0 items-center gap-2">
                <button
                  type="button"
                  onClick={() => onSelectThread(null)}
                  aria-label="Voltar para lista de conversas"
                  className="rounded-lg p-1.5 text-slate-600 hover:bg-slate-100 lg:hidden dark:text-slate-300 dark:hover:bg-slate-800"
                >
                  <ArrowLeft className="h-5 w-5" />
                </button>
                <div className="min-w-0">
                  <h2 className="truncate text-sm font-bold text-slate-900 dark:text-slate-50">
                    {selectedThread.title}
                  </h2>
                  {selectedJob ? (
                    <p className="truncate text-[11px] text-slate-500 dark:text-slate-400">
                      {JOB_STAGE_META[selectedJob.stage].label}
                      {selectedJob.score !== null ? ` · Nota ${Math.round(selectedJob.score)}` : ""}
                    </p>
                  ) : (
                    <p className="truncate text-[11px] text-slate-500 dark:text-slate-400">
                      Idioma: {selectedThread.language ?? "pt-BR"}
                    </p>
                  )}
                </div>
              </div>

              <div className="flex shrink-0 items-center gap-1.5">
                {selectedJob?.dossier_path && (
                  <button
                    type="button"
                    onClick={() => onOpenDossier(selectedJob)}
                    className="inline-flex items-center gap-1 rounded-xl border border-slate-200 px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
                  >
                    <FileText className="h-3.5 w-3.5" />
                    <span className="hidden sm:inline">Dossiê</span>
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => setCallDrawerOpen(true)}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-700"
                >
                  <Phone className="h-3.5 w-3.5" />
                  Ligar
                </button>
              </div>
            </header>

            <div className="flex-1 space-y-2.5 overflow-y-auto px-3 py-4">
              {messages.length === 0 ? (
                <p className="py-12 text-center text-xs text-slate-500">
                  Nenhuma mensagem nesta conversa ainda. Envie um texto, comando `/` ou nota de voz.
                </p>
              ) : (
                messages.map(renderMessage)
              )}
              <div ref={messagesEndRef} />
            </div>

            <div className="border-t border-slate-200 bg-white px-3 py-2 dark:border-slate-800 dark:bg-slate-900">
              {/* Quick slash command chips */}
              <div className="mb-2 flex gap-1.5 overflow-x-auto pb-0.5">
                {SLASH_COMMANDS.map((cmd) => (
                  <button
                    key={cmd}
                    type="button"
                    onClick={() => setDraft((prev) => (prev ? `${prev} ${cmd}` : `${cmd} `))}
                    className="shrink-0 rounded-full border border-slate-200 bg-slate-50 px-2 py-0.5 font-mono text-[11px] text-slate-600 hover:bg-slate-100 dark:border-slate-800 dark:bg-slate-950 dark:text-slate-300"
                  >
                    {cmd}
                  </button>
                ))}
              </div>

              {sendError && (
                <p role="alert" className="mb-1.5 text-xs text-rose-600 dark:text-rose-400">
                  {sendError}
                </p>
              )}

              {recording ? (
                <div className="flex items-center justify-between gap-2 rounded-xl border border-rose-300 bg-rose-50 px-3 py-2 dark:border-rose-800 dark:bg-rose-950/40">
                  <span className="flex items-center gap-2 text-xs font-semibold text-rose-800 dark:text-rose-200">
                    <span className="h-2.5 w-2.5 animate-pulse rounded-full bg-rose-600" />
                    Gravando nota de voz · {formatDuration(recordingSecs)}
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={cancelVoiceNote}
                      className="rounded-lg border border-slate-300 px-2.5 py-1 text-xs font-medium dark:border-slate-700"
                    >
                      Cancelar
                    </button>
                    <button
                      type="button"
                      onClick={stopAndSendVoiceNote}
                      className="inline-flex items-center gap-1 rounded-lg bg-rose-600 px-3 py-1 text-xs font-semibold text-white hover:bg-rose-700"
                    >
                      <Square className="h-3 w-3" /> Enviar áudio
                    </button>
                  </div>
                </div>
              ) : (
                <form onSubmit={(e) => void handleSubmit(e)} className="flex items-end gap-2">
                  <button
                    type="button"
                    disabled={uploadingNote}
                    onClick={() => void startVoiceNote()}
                    aria-label="Gravar nota de voz"
                    className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-slate-200 text-slate-600 hover:bg-slate-100 disabled:opacity-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
                  >
                    <Mic className="h-4 w-4" />
                  </button>
                  <label htmlFor="chat-composer" className="sr-only">
                    Escrever mensagem
                  </label>
                  <textarea
                    id="chat-composer"
                    rows={1}
                    value={draft}
                    onChange={(e) => setDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.shiftKey) {
                        e.preventDefault();
                        void handleSubmit(e);
                      }
                    }}
                    placeholder={
                      uploadingNote ? "Enviando nota de voz…" : "Escreva uma mensagem ou comando /…"
                    }
                    className="max-h-32 min-h-10 flex-1 resize-none rounded-xl border border-slate-300 bg-slate-50 px-3 py-2 text-sm text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-slate-100"
                  />
                  <button
                    type="submit"
                    disabled={sending || !draft.trim()}
                    aria-label="Enviar mensagem"
                    className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-sky-600 text-white hover:bg-sky-700 disabled:opacity-50"
                  >
                    <Send className="h-4 w-4" />
                  </button>
                </form>
              )}
            </div>

            {callDrawerOpen && (
              <Suspense fallback={null}>
                <VoiceCallDrawer
                  open={callDrawerOpen}
                  threadId={selectedThread.id}
                  threadTitle={selectedThread.title}
                  defaultLanguage={selectedThread.language ?? "pt-BR"}
                  onClose={() => setCallDrawerOpen(false)}
                />
              </Suspense>
            )}
          </>
        ) : (
          <div className="flex flex-1 items-center justify-center p-6 text-center text-sm text-slate-500">
            Selecione uma conversa à esquerda para visualizar mensagens e aprovações inline.
          </div>
        )}
      </section>
    </div>
  );
}
