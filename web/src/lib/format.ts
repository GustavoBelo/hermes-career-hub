import type { ApprovalGate, ApprovalStatus, JobStage, ScheduleStatus } from "../api/types";

export const JOB_STAGE_META: Record<
  JobStage,
  { label: string; colorClass: string; order: number }
> = {
  new: { label: "Nova", colorClass: "bg-slate-200 text-slate-800 dark:bg-slate-700 dark:text-slate-100", order: 1 },
  triaged: { label: "Triagem", colorClass: "bg-sky-100 text-sky-900 dark:bg-sky-900/50 dark:text-sky-200", order: 2 },
  preparing: { label: "Preparando", colorClass: "bg-indigo-100 text-indigo-900 dark:bg-indigo-900/50 dark:text-indigo-200", order: 3 },
  awaiting_approval: { label: "Aguardando aprovação", colorClass: "bg-amber-100 text-amber-900 dark:bg-amber-900/50 dark:text-amber-200", order: 4 },
  submitting: { label: "Enviando", colorClass: "bg-cyan-100 text-cyan-900 dark:bg-cyan-900/50 dark:text-cyan-200", order: 5 },
  applied: { label: "Enviada", colorClass: "bg-blue-100 text-blue-900 dark:bg-blue-900/50 dark:text-blue-200", order: 6 },
  screening: { label: "Triagem RH", colorClass: "bg-purple-100 text-purple-900 dark:bg-purple-900/50 dark:text-purple-200", order: 7 },
  interview: { label: "Entrevista", colorClass: "bg-violet-100 text-violet-900 dark:bg-violet-900/50 dark:text-violet-200", order: 8 },
  offer: { label: "Proposta", colorClass: "bg-emerald-100 text-emerald-900 dark:bg-emerald-900/50 dark:text-emerald-200", order: 9 },
  hired: { label: "Contratado", colorClass: "bg-green-200 text-green-950 dark:bg-green-900/60 dark:text-green-100", order: 10 },
  rejected: { label: "Recusada", colorClass: "bg-rose-100 text-rose-900 dark:bg-rose-900/50 dark:text-rose-200", order: 11 },
  withdrawn: { label: "Desistida", colorClass: "bg-zinc-200 text-zinc-800 dark:bg-zinc-800 dark:text-zinc-300", order: 12 },
  closed: { label: "Encerrada", colorClass: "bg-zinc-200 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-400", order: 13 },
};

export const ACTIVE_KANBAN_STAGES: JobStage[] = [
  "new",
  "triaged",
  "preparing",
  "awaiting_approval",
  "applied",
  "screening",
  "interview",
  "offer",
];

export const CURATION_KANBAN_STAGES: JobStage[] = [
  "new",
  "triaged",
  "applied",
  "screening",
  "interview",
  "offer",
];

export const CURATION_ALL_STAGES: JobStage[] = [
  "new",
  "triaged",
  "applied",
  "screening",
  "interview",
  "offer",
  "hired",
  "rejected",
  "withdrawn",
  "closed",
];

export const CURATION_STAGE_LABEL_OVERRIDES: Partial<Record<JobStage, string>> = {
  triaged: "Interesse",
  applied: "Aplicada",
  rejected: "Descartada",
};

export function stageLabel(stage: JobStage, isCuration: boolean): string {
  if (isCuration && CURATION_STAGE_LABEL_OVERRIDES[stage]) {
    return CURATION_STAGE_LABEL_OVERRIDES[stage]!;
  }
  return JOB_STAGE_META[stage].label;
}

export const CURATION_APPLIED_MARKER = "[ja-me-candidatei]";

export const CURATION_REJECTION_REASONS = [
  "Fora da minha área",
  "Senioridade errada",
  "Longe / presencial",
  "Empresa não interessa",
  "Já fechou",
] as const;

export function isCurationAppliedNote(note: string | null | undefined): boolean {
  return Boolean(note && note.trim().startsWith(CURATION_APPLIED_MARKER));
}

export function stripCurationAppliedMarker(note: string | null | undefined): string {
  if (!note) return "";
  return note.replace(/^\[ja-me-candidatei\]\s*/i, "").trim();
}

export const APPROVAL_GATE_LABELS: Record<ApprovalGate, string> = {
  prepare: "Portão 1 · Preparar pacote",
  submit: "Portão 2 · Envio definitivo",
  message: "Mensagem / Texto externo",
};

export const APPROVAL_STATUS_LABELS: Record<ApprovalStatus, string> = {
  pending: "Pendente",
  approved: "Aprovado",
  rejected: "Rejeitado",
  changes_requested: "Ajustes solicitados",
  superseded: "Substituída",
  failed: "Falhou",
};

export const SCHEDULE_STATUS_LABELS: Record<ScheduleStatus, string> = {
  proposed: "Proposta",
  confirmed: "Confirmada",
  rescheduled: "Reagendada",
  canceled: "Cancelada",
};

export function formatTimeInStage(isoDate: string): string {
  const ts = Date.parse(isoDate);
  if (Number.isNaN(ts)) return "--";
  const diffMs = Math.max(0, Date.now() - ts);
  const hours = Math.floor(diffMs / 3_600_000);
  if (hours < 1) return "< 1h na etapa";
  if (hours < 24) return `${hours}h na etapa`;
  const days = Math.floor(hours / 24);
  return `${days}d na etapa`;
}

export function formatDateTimeBr(isoDate: string | null | undefined): string {
  if (!isoDate) return "--";
  const d = new Date(isoDate);
  if (Number.isNaN(d.getTime())) return isoDate;
  return new Intl.DateTimeFormat("pt-BR", {
    day: "2-digit",
    month: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  }).format(d);
}

export function formatCompensation(comp: string | null, currency: string | null): string {
  if (!comp) return "Remuneração a combinar";
  const cur = currency?.trim().toUpperCase();
  return cur ? `${cur} ${comp}` : comp;
}

export function formatDuration(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds)) return "--:--";
  const total = Math.max(0, Math.floor(seconds));
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (!bytes || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function getOrCreateDeviceId(): string {
  const key = "career_hub_device_id";
  try {
    const existing = localStorage.getItem(key);
    if (existing) return existing;
    const generated =
      typeof crypto !== "undefined" && "randomUUID" in crypto
        ? `dev_${crypto.randomUUID().slice(0, 12)}`
        : `dev_${Date.now().toString(36)}`;
    localStorage.setItem(key, generated);
    return generated;
  } catch {
    return "dev_ephemeral";
  }
}

export interface VttCue {
  startSecs: number;
  endSecs: number;
  text: string;
}

function parseVttTimestamp(raw: string): number {
  const parts = raw.trim().split(":").map(Number);
  if (parts.length === 3) return parts[0] * 3600 + parts[1] * 60 + parts[2];
  if (parts.length === 2) return parts[0] * 60 + parts[1];
  return 0;
}

export function parseVtt(vttText: string): VttCue[] {
  const blocks = vttText.replace(/\r\n/g, "\n").split(/\n{2,}/);
  const cues: VttCue[] = [];
  for (const block of blocks) {
    const lines = block
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean);
    const timeLineIdx = lines.findIndex((l) => l.includes("-->"));
    if (timeLineIdx < 0) continue;
    const [startRaw, endRaw] = lines[timeLineIdx].split("-->").map((s) => s.trim().split(" ")[0]);
    const text = lines.slice(timeLineIdx + 1).join(" ").trim();
    if (!text) continue;
    cues.push({
      startSecs: parseVttTimestamp(startRaw),
      endSecs: parseVttTimestamp(endRaw),
      text,
    });
  }
  return cues;
}
