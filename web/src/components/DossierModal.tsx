import { useEffect, useState } from "react";
import { FileText, X } from "lucide-react";
import { apiClient, type DossierResponse } from "../api";
import { formatBytes } from "../lib/format";
import { MarkdownView } from "./MarkdownView";

interface DossierModalProps {
  jobId: string | null;
  jobTitle?: string;
  onClose: () => void;
}

export function DossierModal({ jobId, jobTitle, onClose }: DossierModalProps) {
  const [dossier, setDossier] = useState<DossierResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!jobId) return;
    let active = true;
    setLoading(true);
    setError(null);
    setDossier(null);
    apiClient
      .getJobDossier(jobId)
      .then((res) => {
        if (active) setDossier(res);
      })
      .catch((err: Error) => {
        if (active) setError(err.message || "Não foi possível carregar o dossiê.");
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [jobId]);

  useEffect(() => {
    if (!jobId) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [jobId, onClose]);

  if (!jobId) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center bg-slate-950/60 p-0 sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-label="Visualizador de dossiê somente leitura"
    >
      <div className="flex max-h-[88vh] w-full max-w-2xl flex-col rounded-t-2xl border border-slate-200 bg-white shadow-xl sm:rounded-2xl dark:border-slate-800 dark:bg-slate-900">
        <div className="flex items-center justify-between border-b border-slate-200 px-4 py-3 dark:border-slate-800">
          <div className="flex min-w-0 items-center gap-2">
            <FileText className="h-4 w-4 shrink-0 text-sky-600 dark:text-sky-400" />
            <div className="min-w-0">
              <h2 className="truncate text-sm font-semibold">
                {jobTitle ? `Dossiê · ${jobTitle}` : "Dossiê da vaga"}
              </h2>
              {dossier && (
                <p className="truncate font-mono text-[11px] text-slate-500 dark:text-slate-400">
                  {dossier.path} · sha256:{dossier.sha256.slice(0, 8)} · {formatBytes(dossier.bytes)}
                </p>
              )}
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Fechar dossiê"
            className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-900 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <div className="overflow-y-auto px-4 py-4 text-slate-700 dark:text-slate-200">
          {loading && <p className="text-sm text-slate-500">Carregando dossiê somente leitura…</p>}
          {error && (
            <div className="rounded-xl border border-rose-300 bg-rose-50 p-3 text-sm text-rose-800 dark:border-rose-800 dark:bg-rose-950/40 dark:text-rose-200">
              {error}
            </div>
          )}
          {dossier && <MarkdownView content={dossier.content} />}
        </div>
      </div>
    </div>
  );
}
