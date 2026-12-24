import { useState } from "react";
import { CheckCircle2, Edit3, ExternalLink, FileCheck2, Send, ShieldAlert, XCircle } from "lucide-react";
import type { Approval, ApprovalDecision, ApprovalMode, ApprovalPayload, Job } from "../api/types";
import {
  APPROVAL_GATE_LABELS,
  APPROVAL_STATUS_LABELS,
  CURATION_APPLIED_MARKER,
  CURATION_REJECTION_REASONS,
  formatBytes,
  formatDateTimeBr,
  isCurationAppliedNote,
  stripCurationAppliedMarker,
} from "../lib/format";
import { ApprovalFileModal } from "./ApprovalFileModal";

interface ApprovalCardProps {
  approval: Approval;
  job?: Job;
  compact?: boolean;
  approvalMode?: ApprovalMode;
  onDecide: (approval: Approval, decision: ApprovalDecision, note?: string) => Promise<void>;
  onCreateRevision: (approval: Approval, updatedPayload: ApprovalPayload) => Promise<void>;
  onMarkApplied?: (approval: Approval, note?: string) => Promise<void>;
}

const PREVIEWABLE = /\.(pdf|png|jpe?g|webp|md|txt)$/i;

function shortSha(raw?: string): string {
  if (!raw) return "sem-hash";
  return raw.slice(0, 8);
}

export function ApprovalCard({
  approval,
  job,
  compact = false,
  approvalMode = "two_stage",
  onDecide,
  onCreateRevision,
  onMarkApplied,
}: ApprovalCardProps) {
  const [armedGate2, setArmedGate2] = useState(false);
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [decisionNote, setDecisionNote] = useState("");
  const [openFile, setOpenFile] = useState<number | null>(null);

  const payload = approval.payload_json ?? {};
  // The hub always normalizes payloads with an (often empty) `letter`, so an empty
  // letter must not shadow `message_text` on message-gate approvals.
  const editableField: "letter" | "message_text" | "summary" = payload.letter
    ? "letter"
    : payload.message_text !== undefined
      ? "message_text"
      : approval.gate === "message"
        ? "summary"
        : "letter";
  const initialDraft = String(payload[editableField] ?? "");
  const [draftText, setDraftText] = useState(initialDraft);

  const isPending = approval.status === "pending";
  const isCuration = approvalMode === "curation_only" && approval.gate === "prepare";
  const isCurationCv = isCuration && payload.kind === "cv_ready";
  const isGate2 = !isCuration && approval.gate === "submit";
  const files = Array.isArray(payload.files) ? payload.files : [];
  const overallSha = payload.sha256 || files[0]?.sha256 || approval.revision_id;
  const deadline = typeof payload.deadline === "string" && payload.deadline ? payload.deadline : null;
  const appliedByNote = isCuration && approval.status === "approved" && isCurationAppliedNote(approval.decision_note);

  const runDecision = async (decision: ApprovalDecision) => {
    setBusy(true);
    setError(null);
    try {
      await onDecide(approval, decision, decisionNote.trim() || undefined);
      setArmedGate2(false);
      setDecisionNote("");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Erro ao registrar decisão.");
    } finally {
      setBusy(false);
    }
  };

  const runMarkApplied = async () => {
    setBusy(true);
    setError(null);
    try {
      const note = decisionNote.trim() || undefined;
      if (onMarkApplied) {
        await onMarkApplied(approval, note);
      } else {
        const fullNote = note ? `${CURATION_APPLIED_MARKER} ${note}` : CURATION_APPLIED_MARKER;
        await onDecide(approval, "approved", fullNote);
      }
      setDecisionNote("");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Erro ao marcar como aplicada.");
    } finally {
      setBusy(false);
    }
  };

  const toggleReasonChip = (reason: string) => {
    setDecisionNote((prev) => {
      const trimmed = prev.trim();
      if (trimmed === reason) return "";
      if (!trimmed) return reason;
      if (trimmed.includes(reason)) return trimmed;
      return `${trimmed}; ${reason}`;
    });
  };

  const saveNewRevision = async () => {
    setBusy(true);
    setError(null);
    try {
      const nextPayload: ApprovalPayload = {
        ...payload,
        [editableField]: draftText,
        authored_by: "human",
        parent_revision_id: approval.revision_id,
      };
      await onCreateRevision(approval, nextPayload);
      setEditing(false);
      setArmedGate2(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Erro ao salvar nova revisão.");
    } finally {
      setBusy(false);
    }
  };

  const statusBadgeClass =
    approval.status === "pending"
      ? "bg-amber-100 text-amber-900 dark:bg-amber-900/50 dark:text-amber-200"
      : appliedByNote
        ? "bg-blue-100 text-blue-900 dark:bg-blue-900/50 dark:text-blue-200"
        : approval.status === "approved"
          ? "bg-emerald-100 text-emerald-900 dark:bg-emerald-900/50 dark:text-emerald-200"
          : "bg-rose-100 text-rose-900 dark:bg-rose-900/50 dark:text-rose-200";

  const statusLabel = isCuration
    ? approval.status === "pending"
      ? isCurationCv
        ? "Pronto para envio"
        : "Para avaliar"
      : appliedByNote
        ? "Já me candidatei"
        : approval.status === "approved"
          ? isCurationCv
            ? "Revisado"
            : "Tenho interesse"
          : approval.status === "rejected"
            ? "Não é para mim"
            : APPROVAL_STATUS_LABELS[approval.status]
    : APPROVAL_STATUS_LABELS[approval.status];

  const metaParts = isCuration
    ? [
        job?.location,
        job?.work_model,
        job?.score !== null && job?.score !== undefined ? `Nota ${Math.round(job.score)}` : null,
        deadline && deadline !== "não informado" ? `Prazo: ${deadline}` : null,
      ].filter(Boolean)
    : [];

  return (
    <article
      // A long link in the text must wrap, or it makes the whole card wider than a phone.
      className={`rounded-2xl border border-slate-200 bg-white wrap-anywhere shadow-sm dark:border-slate-800 dark:bg-slate-900 ${
        compact ? "p-3" : "p-4"
      }`}
      aria-label={isCuration ? `Curadoria · ${job?.title ?? approval.job_id}` : `Aprovação Rev. ${approval.revision_number}`}
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="rounded-full bg-sky-100 px-2 py-0.5 text-xs font-semibold text-sky-900 dark:bg-sky-900/50 dark:text-sky-200">
              {isCurationCv ? "CV ATS pronto" : isCuration ? "Curadoria" : APPROVAL_GATE_LABELS[approval.gate]}
            </span>
            {!isCuration && (
              <span className="rounded-full bg-slate-100 px-2 py-0.5 font-mono text-xs font-medium text-slate-700 dark:bg-slate-800 dark:text-slate-300">
                Rev. {approval.revision_number}
              </span>
            )}
            <span className={`rounded-full px-2 py-0.5 text-xs font-medium ${statusBadgeClass}`}>
              {statusLabel}
            </span>
          </div>
          <h3 className="mt-1.5 text-sm font-semibold text-slate-900 dark:text-slate-50">
            {job ? `${job.company} · ${job.title}` : `Vaga ${approval.job_id}`}
          </h3>
          {isCuration ? (
            metaParts.length > 0 && (
              <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                {metaParts.join(" · ")}
              </p>
            )
          ) : (
            <p className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
              ID revisão: {approval.revision_id} · sha256:{shortSha(overallSha)}
              {payload.authored_by === "human" ? " · editado por humano" : ""}
            </p>
          )}
        </div>
        <div className="flex items-center gap-2">
          {isCuration && job?.source_url && (
            <a
              href={job.source_url}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex items-center gap-1 rounded-lg border border-sky-200 bg-sky-50 px-2 py-1 text-xs font-medium text-sky-700 hover:bg-sky-100 dark:border-sky-800 dark:bg-sky-950/50 dark:text-sky-300"
            >
              Ver vaga
              <ExternalLink className="h-3 w-3" />
            </a>
          )}
          <span className="text-[11px] text-slate-500 dark:text-slate-400">
            {formatDateTimeBr(approval.created_at)}
          </span>
        </div>
      </div>

      {payload.summary && (
        <p className="mt-2.5 text-sm text-slate-700 dark:text-slate-200">{payload.summary}</p>
      )}

      {(payload.letter || payload.message_text) && !editing && (
        <div className="mt-2.5 rounded-xl bg-slate-50 p-3 text-xs whitespace-pre-wrap text-slate-700 dark:bg-slate-950/70 dark:text-slate-200">
          {payload.letter || payload.message_text}
        </div>
      )}

      {files.length > 0 && (
        <div className="mt-2.5 space-y-1">
          <p className="text-xs font-medium text-slate-600 dark:text-slate-400">
            {isCurationCv ? `Currículo ATS (${files.length}):` : `Arquivos do pacote (${files.length}):`}
          </p>
          <ul className="space-y-1">
            {files.map((f, idx) => (
              <li
                key={`${f.name}-${idx}`}
                className="flex items-center justify-between gap-2 rounded-lg border border-slate-200/80 px-2.5 py-1.5 text-xs dark:border-slate-800"
              >
                <span className="flex min-w-0 items-center gap-1.5 truncate font-medium">
                  <FileCheck2 className="h-3.5 w-3.5 shrink-0 text-sky-600 dark:text-sky-400" />
                  {f.path && PREVIEWABLE.test(f.name) ? (
                    <button
                      type="button"
                      onClick={() => setOpenFile(idx)}
                      className="truncate py-1 text-sky-700 underline underline-offset-2 dark:text-sky-300"
                    >
                      {f.name}
                    </button>
                  ) : (
                    <span className="truncate">{f.name}</span>
                  )}
                </span>
                <span className="shrink-0 font-mono text-[11px] text-slate-500 dark:text-slate-400">
                  {shortSha(f.sha256)}
                  {f.bytes ? ` · ${formatBytes(f.bytes)}` : ""}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}

      {openFile !== null && files[openFile] && (
        <ApprovalFileModal
          approvalId={approval.id}
          index={openFile}
          name={files[openFile].name}
          onClose={() => setOpenFile(null)}
        />
      )}

      {editing && isPending && (
        <div className="mt-3 space-y-2 rounded-xl border border-sky-200 bg-sky-50/50 p-3 dark:border-sky-900 dark:bg-sky-950/30">
          <label
            htmlFor={`edit-${approval.id}`}
            className="block text-xs font-semibold text-sky-950 dark:text-sky-100"
          >
            Editar conteúdo (gera Rev. {approval.revision_number + 1} imutável)
          </label>
          <textarea
            id={`edit-${approval.id}`}
            rows={5}
            value={draftText}
            onChange={(e) => setDraftText(e.target.value)}
            className="w-full rounded-lg border border-slate-300 bg-white p-2 text-sm text-slate-900 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100"
          />
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              disabled={busy}
              onClick={saveNewRevision}
              className="rounded-lg bg-sky-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-sky-700 disabled:opacity-50"
            >
              Salvar como Rev. {approval.revision_number + 1}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setDraftText(initialDraft);
                setEditing(false);
              }}
              className="rounded-lg border border-slate-300 px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
            >
              Cancelar edição
            </button>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="mt-2.5 text-xs font-medium text-rose-600 dark:text-rose-400">
          {error}
        </p>
      )}

      {isPending && (
        <div className="mt-3 space-y-2.5">
          {isGate2 && armedGate2 && (
            <div
              role="region"
              aria-label="Confirmação em dois toques do Portão 2"
              className="rounded-xl border-2 border-amber-400 bg-amber-50 p-3 dark:border-amber-600 dark:bg-amber-950/40"
            >
              <div className="flex items-start gap-2">
                <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-amber-700 dark:text-amber-300" />
                <div className="space-y-1 text-xs text-amber-950 dark:text-amber-100">
                  <p className="font-semibold">
                    Confirmar envio definitivo · Rev. {approval.revision_number}
                  </p>
                  <p className="font-mono">
                    Hash do pacote: {shortSha(overallSha)} · Arquivos:{" "}
                    {files.length > 0
                      ? files.map((f) => `${f.name} (${shortSha(f.sha256)})`).join(", ")
                      : "texto inline"}
                  </p>
                </div>
              </div>
              <div className="mt-2.5 flex flex-wrap gap-2">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => runDecision("approved")}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-700 disabled:opacity-50"
                >
                  <CheckCircle2 className="h-3.5 w-3.5" />
                  Confirmar envio definitivo
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => setArmedGate2(false)}
                  className="rounded-lg border border-amber-400 px-3 py-1.5 text-xs font-medium text-amber-950 hover:bg-amber-100 dark:border-amber-700 dark:text-amber-100 dark:hover:bg-amber-900/50"
                >
                  Cancelar
                </button>
              </div>
            </div>
          )}

          {!armedGate2 && isCuration && (
            <div className="space-y-2.5">
              <div className="flex flex-wrap items-center gap-2">
                {!isCurationCv && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void runDecision("approved")}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-emerald-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-emerald-700 disabled:opacity-50"
                  >
                    <CheckCircle2 className="h-4 w-4" />
                    Tenho interesse
                  </button>
                )}

                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void runMarkApplied()}
                  className={`inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold text-white disabled:opacity-50 ${
                    isCurationCv
                      ? "bg-emerald-600 hover:bg-emerald-700"
                      : "bg-sky-600 hover:bg-sky-700"
                  }`}
                >
                  <Send className="h-3.5 w-3.5" />
                  Já me candidatei
                </button>

                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void runDecision("rejected")}
                  className="inline-flex items-center gap-1 rounded-xl border border-rose-300 px-3 py-2 text-xs font-medium text-rose-700 hover:bg-rose-50 dark:border-rose-800 dark:text-rose-300 dark:hover:bg-rose-950/40"
                >
                  <XCircle className="h-3.5 w-3.5" />
                  Não é para mim
                </button>
              </div>

              {!compact && (
                <div className="space-y-1.5">
                  <div className="flex flex-wrap gap-1.5" role="group" aria-label="Motivos rápidos">
                    {CURATION_REJECTION_REASONS.map((reason) => {
                      const selected = decisionNote.includes(reason);
                      return (
                        <button
                          key={reason}
                          type="button"
                          disabled={busy}
                          onClick={() => toggleReasonChip(reason)}
                          className={`rounded-full border px-2.5 py-1 text-[11px] font-medium transition ${
                            selected
                              ? "border-rose-400 bg-rose-50 text-rose-800 dark:border-rose-700 dark:bg-rose-950/60 dark:text-rose-200"
                              : "border-slate-200 bg-slate-50 text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800/60 dark:text-slate-300"
                          }`}
                        >
                          {reason}
                        </button>
                      );
                    })}
                  </div>
                  <input
                    type="text"
                    value={decisionNote}
                    onChange={(e) => setDecisionNote(e.target.value)}
                    placeholder="Motivo ou observação (ajusta a busca da Kate)…"
                    aria-label="Motivo ou observação da avaliação"
                    className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs text-slate-900 placeholder:text-slate-400 dark:border-slate-800 dark:bg-slate-950 dark:text-slate-100"
                  />
                </div>
              )}
            </div>
          )}

          {!armedGate2 && !isCuration && (
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  if (isGate2) {
                    setArmedGate2(true);
                  } else {
                    void runDecision("approved");
                  }
                }}
                className="inline-flex items-center gap-1.5 rounded-xl bg-emerald-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-emerald-700 disabled:opacity-50"
              >
                <CheckCircle2 className="h-4 w-4" />
                {isGate2 ? "Aprovar envio (1/2)" : "Aprovar"}
              </button>

              {!editing && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => setEditing(true)}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-300 px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
                >
                  <Edit3 className="h-3.5 w-3.5" />
                  Editar (nova revisão)
                </button>
              )}

              <button
                type="button"
                disabled={busy}
                onClick={() => runDecision("changes_requested")}
                className="rounded-xl border border-amber-300 px-3 py-2 text-xs font-medium text-amber-900 hover:bg-amber-50 dark:border-amber-800 dark:text-amber-200 dark:hover:bg-amber-950/40"
              >
                Pedir ajustes
              </button>

              <button
                type="button"
                disabled={busy}
                onClick={() => runDecision("rejected")}
                className="inline-flex items-center gap-1 rounded-xl border border-rose-300 px-3 py-2 text-xs font-medium text-rose-700 hover:bg-rose-50 dark:border-rose-800 dark:text-rose-300 dark:hover:bg-rose-950/40"
              >
                <XCircle className="h-3.5 w-3.5" />
                Rejeitar
              </button>
            </div>
          )}

          {!compact && !isCuration && (
            <input
              type="text"
              value={decisionNote}
              onChange={(e) => setDecisionNote(e.target.value)}
              placeholder="Nota opcional para o agente (ex.: ajustar foco em Rust)…"
              aria-label="Nota opcional da decisão"
              className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs text-slate-900 placeholder:text-slate-400 dark:border-slate-800 dark:bg-slate-950 dark:text-slate-100"
            />
          )}
        </div>
      )}

      {!isPending && approval.decided_at && (
        <p className="mt-2.5 text-xs text-slate-500 dark:text-slate-400">
          {isCuration ? "Avaliado" : `Decidido por ${approval.decided_by ?? "usuário"}`} em{" "}
          {formatDateTimeBr(approval.decided_at)}
          {(() => {
            const note = isCuration
              ? stripCurationAppliedMarker(approval.decision_note)
              : approval.decision_note;
            return note ? `: "${note}"` : "";
          })()}
        </p>
      )}

      {approval.status === "superseded" && approval.decision_note && (
        <p className="mt-2.5 text-xs text-slate-500 dark:text-slate-400">
          Retirada pelo agente: &quot;{approval.decision_note}&quot;
        </p>
      )}
    </article>
  );
}
