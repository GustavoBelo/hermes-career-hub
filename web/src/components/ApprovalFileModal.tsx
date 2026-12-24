import { useEffect, useState } from "react";
import { Download, FileText, X } from "lucide-react";
import { apiClient } from "../api";

interface ApprovalFileModalProps {
  approvalId: string;
  index: number;
  name: string;
  onClose: () => void;
}

/** Shows a package file inside the app: opened by itself, it leaves an installed PWA with no way back. */
export function ApprovalFileModal({ approvalId, index, name, onClose }: ApprovalFileModalProps) {
  const [images, setImages] = useState<string[]>([]);
  const [text, setText] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [downloading, setDownloading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [actualSize, setActualSize] = useState(false);
  const isPdf = /\.pdf$/i.test(name);

  const downloadFile = async () => {
    setDownloading(true);
    setError(null);
    try {
      const blob = await apiClient.getApprovalFile(approvalId, index);
      if (!blob) return;
      const href = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = href;
      link.download = name;
      document.body.appendChild(link);
      link.click();
      link.remove();
      window.setTimeout(() => URL.revokeObjectURL(href), 1_000);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Não foi possível baixar o arquivo.");
    } finally {
      setDownloading(false);
    }
  };

  useEffect(() => {
    let active = true;
    const urls: string[] = [];
    const load = async () => {
      for (let page = 1; active; page += 1) {
        const blob = await apiClient.getApprovalFile(approvalId, index, isPdf ? page : undefined);
        if (!active || !blob) return;
        if (!blob.type.startsWith("image/")) {
          setText(await blob.text());
          return;
        }
        urls.push(URL.createObjectURL(blob));
        setImages([...urls]);
        if (!isPdf) return;
      }
    };
    load()
      .catch((err: Error) => {
        if (active) setError(err.message || "Não foi possível abrir o arquivo.");
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
      urls.forEach((url) => URL.revokeObjectURL(url));
    };
  }, [approvalId, index, isPdf]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onClose]);

  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center bg-slate-950/60 p-0 sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-label={`Arquivo ${name}`}
    >
      <div className="flex max-h-[92vh] w-full max-w-3xl flex-col rounded-t-2xl border border-slate-200 bg-white shadow-xl sm:rounded-2xl dark:border-slate-800 dark:bg-slate-900">
        <div className="flex items-center justify-between gap-2 border-b border-slate-200 px-4 py-3 dark:border-slate-800">
          <div className="flex min-w-0 items-center gap-2">
            <FileText className="h-4 w-4 shrink-0 text-sky-600 dark:text-sky-400" />
            <h2 className="truncate text-sm font-semibold">{name}</h2>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              disabled={downloading}
              onClick={() => void downloadFile()}
              className="inline-flex items-center gap-1 rounded-lg bg-sky-600 px-2.5 py-1.5 text-xs font-semibold text-white hover:bg-sky-700 disabled:opacity-50"
            >
              <Download className="h-3.5 w-3.5" />
              {downloading ? "Baixando…" : "Baixar"}
            </button>
            {images.length > 0 && (
              <button
                type="button"
                onClick={() => setActualSize((current) => !current)}
                className="rounded-lg px-2 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                {actualSize ? "Ajustar à tela" : "Ampliar"}
              </button>
            )}
            <button
              type="button"
              onClick={onClose}
              aria-label="Fechar arquivo"
              className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-900 dark:hover:bg-slate-800 dark:hover:text-slate-100"
            >
              <X className="h-5 w-5" />
            </button>
          </div>
        </div>

        <div className="space-y-2 overflow-auto bg-slate-100 p-2 dark:bg-slate-950">
          {images.map((src, i) => (
            <img
              key={src}
              src={src}
              alt={isPdf ? `Página ${i + 1} de ${name}` : name}
              className={`bg-white ${actualSize ? "max-w-none" : "w-full"}`}
            />
          ))}
          {text !== null && (
            <pre className="p-2 text-xs wrap-anywhere whitespace-pre-wrap text-slate-700 dark:text-slate-200">
              {text}
            </pre>
          )}
          {error && (
            <p role="alert" className="p-2 text-sm font-medium text-rose-700 dark:text-rose-300">
              {error}
            </p>
          )}
          {/* Says it is the end, so a page that failed to load is never taken for the last one. */}
          <p className="py-1 text-center text-xs text-slate-500">
            {loading
              ? "Carregando…"
              : isPdf && !error
                ? `Fim do arquivo · ${images.length} ${images.length === 1 ? "página" : "páginas"}`
                : ""}
          </p>
        </div>
      </div>
    </div>
  );
}
