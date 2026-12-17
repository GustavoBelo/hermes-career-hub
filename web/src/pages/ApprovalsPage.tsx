import { useMemo, useState } from "react";
import { CheckSquare } from "lucide-react";
import type {
  Approval,
  ApprovalDecision,
  ApprovalGate,
  ApprovalPayload,
  Job,
} from "../api/types";
import { ApprovalCard } from "../components/ApprovalCard";

interface ApprovalsPageProps {
  approvals: Approval[];
  jobsById: Record<string, Job>;
  onDecide: (approval: Approval, decision: ApprovalDecision, note?: string) => Promise<void>;
  onCreateRevision: (approval: Approval, updatedPayload: ApprovalPayload) => Promise<void>;
}

export function ApprovalsPage({
  approvals,
  jobsById,
  onDecide,
  onCreateRevision,
}: ApprovalsPageProps) {
  const [statusFilter, setStatusFilter] = useState<"pending" | "all">("pending");
  const [gateFilter, setGateFilter] = useState<"all" | ApprovalGate>("all");

  const filtered = useMemo(() => {
    return approvals.filter((a) => {
      if (statusFilter === "pending" && a.status !== "pending") return false;
      if (gateFilter !== "all" && a.gate !== gateFilter) return false;
      return true;
    });
  }, [approvals, statusFilter, gateFilter]);

  const pendingCount = approvals.filter((a) => a.status === "pending").length;

  return (
    <div className="mx-auto max-w-3xl space-y-4 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="text-lg font-bold">Caixa de Aprovações</h1>
          <p className="text-xs text-slate-500 dark:text-slate-400">
            {pendingCount} pendente(s) · Portão 2 exige confirmação em 2 toques com revisão e hash.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex rounded-xl border border-slate-200 bg-white p-0.5 text-xs dark:border-slate-800 dark:bg-slate-900">
            <button
              type="button"
              onClick={() => setStatusFilter("pending")}
              className={`rounded-lg px-2.5 py-1 font-medium ${
                statusFilter === "pending"
                  ? "bg-sky-600 text-white"
                  : "text-slate-600 dark:text-slate-300"
              }`}
            >
              Pendentes ({pendingCount})
            </button>
            <button
              type="button"
              onClick={() => setStatusFilter("all")}
              className={`rounded-lg px-2.5 py-1 font-medium ${
                statusFilter === "all"
                  ? "bg-sky-600 text-white"
                  : "text-slate-600 dark:text-slate-300"
              }`}
            >
              Todas ({approvals.length})
            </button>
          </div>

          <select
            aria-label="Filtrar por portão"
            value={gateFilter}
            onChange={(e) => setGateFilter(e.target.value as "all" | ApprovalGate)}
            className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs dark:border-slate-800 dark:bg-slate-900"
          >
            <option value="all">Todos os portões</option>
            <option value="submit">Portão 2 · Envio</option>
            <option value="prepare">Portão 1 · Preparar</option>
            <option value="message">Mensagem externa</option>
          </select>
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="rounded-2xl border border-dashed border-slate-300 p-8 text-center dark:border-slate-800">
          <CheckSquare className="mx-auto h-8 w-8 text-slate-400" />
          <p className="mt-2 text-sm font-medium text-slate-700 dark:text-slate-300">
            Nenhuma aprovação nesta visão.
          </p>
          <p className="text-xs text-slate-500 dark:text-slate-400">
            Novos pacotes submetidos pelo agente aparecem aqui automaticamente.
          </p>
        </div>
      ) : (
        <div className="space-y-3">
          {filtered.map((item) => (
            <ApprovalCard
              key={item.id}
              approval={item}
              job={jobsById[item.job_id]}
              onDecide={onDecide}
              onCreateRevision={onCreateRevision}
            />
          ))}
        </div>
      )}
    </div>
  );
}
