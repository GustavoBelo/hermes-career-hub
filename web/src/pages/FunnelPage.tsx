import { useMemo, useState } from "react";
import { Briefcase, ExternalLink, FileText, MessageSquare, Search } from "lucide-react";
import type { ApprovalMode, Job, JobStage } from "../api/types";
import {
  ACTIVE_KANBAN_STAGES,
  CURATION_ALL_STAGES,
  CURATION_KANBAN_STAGES,
  JOB_STAGE_META,
  formatCompensation,
  formatTimeInStage,
  stageLabel,
} from "../lib/format";

interface FunnelPageProps {
  jobs: Job[];
  pendingApprovalJobIds: Set<string>;
  approvalMode?: ApprovalMode;
  onMoveStage: (jobId: string, stage: JobStage) => Promise<void>;
  onOpenJobChat: (job: Job) => Promise<void>;
  onOpenDossier: (job: Job) => void;
}

function JobCard({
  job,
  hasPendingApproval,
  isCuration,
  onMoveStage,
  onOpenJobChat,
  onOpenDossier,
}: {
  job: Job;
  hasPendingApproval: boolean;
  isCuration: boolean;
  onMoveStage: (jobId: string, stage: JobStage) => Promise<void>;
  onOpenJobChat: (job: Job) => Promise<void>;
  onOpenDossier: (job: Job) => void;
}) {
  const [busy, setBusy] = useState(false);
  const stageInfo = JOB_STAGE_META[job.stage];
  const stageOptions = isCuration
    ? CURATION_ALL_STAGES.includes(job.stage)
      ? CURATION_ALL_STAGES
      : [job.stage, ...CURATION_ALL_STAGES]
    : (Object.keys(JOB_STAGE_META) as JobStage[]);

  return (
    <article className="rounded-2xl border border-slate-200 bg-white p-3.5 shadow-sm dark:border-slate-800 dark:bg-slate-900">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <p className="truncate text-xs font-semibold text-sky-700 dark:text-sky-400">
            {job.company}
          </p>
          <h3 className="text-sm font-bold text-slate-900 dark:text-slate-50">{job.title}</h3>
        </div>
        {job.score !== null && (
          <span className="shrink-0 rounded-lg bg-slate-100 px-2 py-0.5 font-mono text-xs font-bold text-slate-800 dark:bg-slate-800 dark:text-slate-100">
            Nota {Math.round(job.score)}
          </span>
        )}
      </div>

      <div className="mt-2 flex flex-wrap items-center gap-1.5 text-[11px]">
        <span className={`rounded-full px-2 py-0.5 font-medium ${stageInfo.colorClass}`}>
          {stageLabel(job.stage, isCuration)}
        </span>
        <span className="rounded-full bg-slate-100 px-2 py-0.5 text-slate-600 dark:bg-slate-800 dark:text-slate-300">
          {formatTimeInStage(job.stage_since)}
        </span>
        {hasPendingApproval && (
          <span className="rounded-full bg-amber-100 px-2 py-0.5 font-semibold text-amber-900 dark:bg-amber-900/60 dark:text-amber-200">
            {isCuration ? "Para avaliar" : "Aprovação pendente"}
          </span>
        )}
      </div>

      <dl className="mt-2.5 space-y-1 text-xs text-slate-600 dark:text-slate-300">
        <div>
          <dt className="sr-only">Remuneração</dt>
          <dd className="font-medium">{formatCompensation(job.compensation, job.currency)}</dd>
        </div>
        {(job.work_model || job.location) && (
          <div className="text-[11px] text-slate-500 dark:text-slate-400">
            {[job.work_model, job.location].filter(Boolean).join(" · ")}
          </div>
        )}
      </dl>

      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            void onOpenJobChat(job).finally(() => setBusy(false));
          }}
          className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-xl bg-sky-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-sky-700 disabled:opacity-50"
        >
          <MessageSquare className="h-3.5 w-3.5" />
          Abrir conversa da vaga
        </button>

        {job.source_url && (
          <a
            href={job.source_url}
            target="_blank"
            rel="noopener noreferrer"
            className="inline-flex items-center gap-1 rounded-xl border border-slate-300 px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
          >
            <ExternalLink className="h-3.5 w-3.5" />
            Vaga
          </a>
        )}

        {job.dossier_path && (
          <button
            type="button"
            onClick={() => onOpenDossier(job)}
            className="inline-flex items-center gap-1 rounded-xl border border-slate-300 px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
          >
            <FileText className="h-3.5 w-3.5" />
            Dossiê
          </button>
        )}
      </div>

      <div className="mt-2.5">
        <label className="flex items-center gap-2 text-[11px] text-slate-500 dark:text-slate-400">
          <span>Mover etapa:</span>
          <select
            aria-label={`Mover etapa da vaga ${job.title}`}
            value={job.stage}
            disabled={busy}
            onChange={(e) => {
              const next = e.target.value as JobStage;
              setBusy(true);
              void onMoveStage(job.id, next).finally(() => setBusy(false));
            }}
            className="flex-1 rounded-lg border border-slate-200 bg-slate-50 px-2 py-1 text-xs text-slate-800 dark:border-slate-700 dark:bg-slate-950 dark:text-slate-200"
          >
            {stageOptions.map((st) => (
              <option key={st} value={st}>
                {stageLabel(st, isCuration)}
              </option>
            ))}
          </select>
        </label>
      </div>
    </article>
  );
}

export function FunnelPage({
  jobs,
  pendingApprovalJobIds,
  approvalMode = "two_stage",
  onMoveStage,
  onOpenJobChat,
  onOpenDossier,
}: FunnelPageProps) {
  const isCuration = approvalMode === "curation_only";
  const kanbanStages = isCuration ? CURATION_KANBAN_STAGES : ACTIVE_KANBAN_STAGES;
  const filterStages = isCuration ? CURATION_ALL_STAGES : (Object.keys(JOB_STAGE_META) as JobStage[]);
  const [query, setQuery] = useState("");
  const [stageFilter, setStageFilter] = useState<"all" | JobStage>("all");

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return jobs.filter((j) => {
      if (stageFilter !== "all" && j.stage !== stageFilter) return false;
      if (q && !`${j.company} ${j.title} ${j.currency ?? ""} ${j.location ?? ""}`.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [jobs, query, stageFilter]);

  return (
    <div className="space-y-4 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-lg font-bold">Funil de Vagas</h1>
          <p className="text-xs text-slate-500 dark:text-slate-400">
            {filtered.length} vaga(s) · Lista no celular e Kanban no desktop.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Search className="pointer-events-none absolute top-2.5 left-2.5 h-3.5 w-3.5 text-slate-400" />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Buscar empresa, cargo, moeda…"
              aria-label="Buscar vagas no funil"
              className="rounded-xl border border-slate-200 bg-white py-1.5 pr-3 pl-8 text-xs dark:border-slate-800 dark:bg-slate-900"
            />
          </div>

          <select
            aria-label="Filtrar etapa do funil"
            value={stageFilter}
            onChange={(e) => setStageFilter(e.target.value as "all" | JobStage)}
            className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs dark:border-slate-800 dark:bg-slate-900"
          >
            <option value="all">Todas as etapas</option>
            {filterStages.map((st) => (
              <option key={st} value={st}>
                {stageLabel(st, isCuration)}
              </option>
            ))}
          </select>
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="rounded-2xl border border-dashed border-slate-300 p-8 text-center dark:border-slate-800">
          <Briefcase className="mx-auto h-8 w-8 text-slate-400" />
          <p className="mt-2 text-sm font-medium text-slate-600 dark:text-slate-300">
            Nenhuma vaga encontrada com os filtros atuais.
          </p>
        </div>
      ) : (
        <>
          {/* Mobile-first vertical list */}
          <div className="space-y-3 lg:hidden">
            {filtered.map((job) => (
              <JobCard
                key={job.id}
                job={job}
                hasPendingApproval={pendingApprovalJobIds.has(job.id)}
                isCuration={isCuration}
                onMoveStage={onMoveStage}
                onOpenJobChat={onOpenJobChat}
                onOpenDossier={onOpenDossier}
              />
            ))}
          </div>

          {/* Desktop Kanban board */}
          <div className="hidden gap-3 overflow-x-auto pb-4 lg:flex">
            {kanbanStages.map((stage) => {
              const colJobs = filtered.filter((j) => j.stage === stage);
              const meta = JOB_STAGE_META[stage];
              const label = stageLabel(stage, isCuration);
              return (
                <section
                  key={stage}
                  aria-label={`Coluna ${label}`}
                  className="w-76 shrink-0 rounded-2xl border border-slate-200/80 bg-slate-100/70 p-2.5 dark:border-slate-800 dark:bg-slate-900/50"
                >
                  <header className="mb-2 flex items-center justify-between px-1">
                    <span className={`rounded-full px-2.5 py-0.5 text-xs font-semibold ${meta.colorClass}`}>
                      {label}
                    </span>
                    <span className="font-mono text-xs text-slate-500">{colJobs.length}</span>
                  </header>
                  <div className="space-y-2.5">
                    {colJobs.map((job) => (
                      <JobCard
                        key={job.id}
                        job={job}
                        hasPendingApproval={pendingApprovalJobIds.has(job.id)}
                        isCuration={isCuration}
                        onMoveStage={onMoveStage}
                        onOpenJobChat={onOpenJobChat}
                        onOpenDossier={onOpenDossier}
                      />
                    ))}
                    {colJobs.length === 0 && (
                      <p className="py-6 text-center text-xs text-slate-400">Vazio</p>
                    )}
                  </div>
                </section>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}
