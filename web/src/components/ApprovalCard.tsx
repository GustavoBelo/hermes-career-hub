import { useState } from "react";
import { CheckCircle2, Edit3, FileCheck2, ShieldAlert, XCircle } from "lucide-react";
import type { Approval, ApprovalDecision, ApprovalPayload, Job } from "../api/types";
import {
  APPROVAL_GATE_LABELS,
  APPROVAL_STATUS_LABELS,
  formatBytes,
  formatDateTimeBr,
} from "../lib/format";
import { ApprovalFileModal } from "./ApprovalFileModal";

interface ApprovalCardProps {
  approval: Approval;
  job?: Job;
  compact?: boolean;
  onDecide: (approval: Approval, decision: ApprovalDecision, note?: string) => Promise<void>;
  onCreateRevision: (approval: Approval, updatedPayload: ApprovalPayload) => Promise<void>;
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
  onDecide,
  onCreateRevision,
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
  const isGate2 = approval.gate === "submit";
  const files = Array.isArray(payload.files) ? payload.files : [];
  const overallSha = payload.sha256 || files[0]?.sha256 || approval.revision_id;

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
      : approval.status === "approved"
        ? "bg-emerald-100 text-emerald-900 dark:bg-emerald-900/50 dark:text-emerald-200"
        : "bg-rose-100 text-rose-900 dark:bg-rose-900/50 dark:text-rose-200";

  return (
    <article
      // A long link in the text must wrap, or it makes the whole card wider than a phone.
      className={`rounded-2xl border border-slate-200 bg-white wrap-anywhere shadow-sm dark:border-slate-800 dark:bg-slate-900 ${
        compact ? "p-3" : "p-4"
      }`}
      aria-label={`Aprovação Rev. ${approval.revision_number}`}
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="rounded-full bg-sky-100 px-2 py-0.5 text-xs font-semibold text-sky-900 dark:bg-sky-900/50 dark:text-sky-200">
              {APPROVAL_GATE_LABELS[approval.gate]}
            </span>
            <span className="rounded-full bg-slate-100 px-2 py-0.5 font-mono text-xs font-medium text-slate-700 dark:bg-slate-800 dark:text-slate-300">
              Rev. {approval.revision_number}
            </span>
            <span className={`rounded-full px-2 py-0.5 text-xs font-medium ${statusBadgeClass}`}>
              {APPROVAL_STATUS_LABELS[approval.status]}
            </span>
          </div>
          <h3 className="mt-1.5 text-sm font-semibold text-slate-900 dark:text-slate-50">
            {job ? `${job.company} · ${job.title}` : `Vaga ${approval.job_id}`}
          </h3>
          <p className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
            ID revisão: {approval.revision_id} · sha256:{shortSha(overallSha)}
            {payload.authored_by === "human" ? " · editado por humano" : ""}
          </p>
        </div>
        <span className="text-[11px] text-slate-500 dark:text-slate-400">
          {formatDateTimeBr(approval.created_at)}
        </span>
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
            Arquivos do pacote ({files.length}):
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

          {!armedGate2 && (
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

          {!compact && (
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
          Decidido por {approval.decided_by ?? "usuário"} em {formatDateTimeBr(approval.decided_at)}
          {approval.decision_note ? `: "${approval.decision_note}"` : ""}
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
