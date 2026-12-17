import { Pause, Play, RotateCcw, RotateCw, X } from "lucide-react";
import { formatDuration } from "../lib/format";
import { useRadioPlayer } from "../state/radioStore";

export function RadioMiniPlayer({ onOpenRadio }: { onOpenRadio: () => void }) {
  const { currentEpisode, isPlaying, currentTime, duration, togglePlay, skipBy, stop } =
    useRadioPlayer();

  if (!currentEpisode) return null;

  const total = duration || currentEpisode.duration_secs || 0;
  const pct = total > 0 ? Math.min(100, Math.round((currentTime / total) * 100)) : 0;

  return (
    <aside
      aria-label="Mini-player da Rádio"
      className="border-t border-slate-200 bg-white/95 px-3 py-2 backdrop-blur dark:border-slate-800 dark:bg-slate-900/95"
    >
      <div className="mx-auto flex max-w-5xl items-center gap-2.5">
        <button
          type="button"
          onClick={togglePlay}
          aria-label={isPlaying ? "Pausar episódio" : "Reproduzir episódio"}
          className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-sky-600 text-white hover:bg-sky-700"
        >
          {isPlaying ? <Pause className="h-4 w-4" /> : <Play className="h-4 w-4 translate-x-0.5" />}
        </button>

        <button
          type="button"
          onClick={onOpenRadio}
          className="min-w-0 flex-1 text-left"
        >
          <p className="truncate text-xs font-semibold text-slate-900 dark:text-slate-100">
            {currentEpisode.title}
          </p>
          <div className="mt-1 flex items-center gap-2">
            <div className="h-1 flex-1 overflow-hidden rounded-full bg-slate-200 dark:bg-slate-800">
              <div className="h-full bg-sky-500" style={{ width: `${pct}%` }} />
            </div>
            <span className="font-mono text-[10px] text-slate-500 dark:text-slate-400">
              {formatDuration(currentTime)} / {formatDuration(total)}
            </span>
          </div>
        </button>

        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            onClick={() => skipBy(-15)}
            aria-label="Voltar 15 segundos"
            className="rounded-lg p-1.5 text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
          >
            <RotateCcw className="h-4 w-4" />
          </button>
          <button
            type="button"
            onClick={() => skipBy(15)}
            aria-label="Avançar 15 segundos"
            className="rounded-lg p-1.5 text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
          >
            <RotateCw className="h-4 w-4" />
          </button>
          <button
            type="button"
            onClick={stop}
            aria-label="Fechar mini-player"
            className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>
    </aside>
  );
}
