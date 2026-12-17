import { useEffect, useMemo, useState } from "react";
import { CheckCircle2, ListMusic, Pause, Play, Radio, Search } from "lucide-react";
import { apiClient, type RadioEpisode } from "../api";
import {
  formatBytes,
  formatDateTimeBr,
  formatDuration,
  parseVtt,
  type VttCue,
} from "../lib/format";
import { useRadioPlayer } from "../state/radioStore";

export function RadioPage() {
  const [episodes, setEpisodes] = useState<RadioEpisode[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [vttByEpisode, setVttByEpisode] = useState<Record<string, VttCue[]>>({});
  const [vttQuery, setVttQuery] = useState("");

  const { currentEpisode, isPlaying, currentTime, playEpisode, togglePlay, seekTo } =
    useRadioPlayer();

  useEffect(() => {
    let active = true;
    setLoading(true);
    apiClient
      .listRadioEpisodes()
      .then((list) => {
        if (!active) return;
        setEpisodes(list);
        if (list.length > 0 && !expandedId) {
          setExpandedId(list[0].id);
        }
      })
      .catch((err: Error) => {
        if (active) setError(err.message || "Não foi possível carregar os episódios.");
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!expandedId) return;
    const ep = episodes.find((e) => e.id === expandedId);
    if (!ep?.has_vtt || vttByEpisode[expandedId]) return;
    apiClient
      .getRadioVtt(expandedId)
      .then((text) => {
        if (text) {
          setVttByEpisode((prev) => ({ ...prev, [expandedId]: parseVtt(text) }));
        }
      })
      .catch(() => {});
  }, [expandedId, episodes, vttByEpisode]);

  const filteredCues = useMemo(() => {
    if (!expandedId) return [];
    const list = vttByEpisode[expandedId] ?? [];
    const q = vttQuery.trim().toLowerCase();
    if (!q) return list;
    return list.filter((c) => c.text.toLowerCase().includes(q));
  }, [expandedId, vttByEpisode, vttQuery]);

  return (
    <div className="mx-auto max-w-3xl space-y-4 p-4">
      <div>
        <h1 className="text-lg font-bold">Rádio de Boletins</h1>
        <p className="text-xs text-slate-500 dark:text-slate-400">
          Streaming com HTTP Range, capítulos clicáveis, legenda pesquisável e retomada automática.
        </p>
      </div>

      {loading && <p className="text-sm text-slate-500">Carregando episódios…</p>}
      {error && (
        <div className="rounded-xl border border-rose-300 bg-rose-50 p-3 text-xs text-rose-800 dark:border-rose-800 dark:bg-rose-950/40 dark:text-rose-200">
          {error}
        </div>
      )}

      {!loading && !error && episodes.length === 0 && (
        <div className="rounded-2xl border border-dashed border-slate-300 p-8 text-center dark:border-slate-800">
          <Radio className="mx-auto h-8 w-8 text-slate-400" />
          <p className="mt-2 text-sm font-medium text-slate-600 dark:text-slate-300">
            Nenhum episódio publicado ainda.
          </p>
        </div>
      )}

      <div className="space-y-3">
        {episodes.map((ep) => {
          const isCurrent = currentEpisode?.id === ep.id;
          const expanded = expandedId === ep.id;
          const savedPos = isCurrent ? currentTime : ep.playback?.position_secs ?? 0;
          const total = ep.duration_secs ?? 0;
          const pct = total > 0 ? Math.min(100, Math.round((savedPos / total) * 100)) : 0;

          return (
            <article
              key={ep.id}
              className="rounded-2xl border border-slate-200 bg-white p-4 shadow-sm dark:border-slate-800 dark:bg-slate-900"
            >
              <div className="flex items-start gap-3">
                <button
                  type="button"
                  onClick={() => {
                    if (isCurrent) togglePlay();
                    else playEpisode(ep);
                  }}
                  aria-label={
                    isCurrent && isPlaying ? `Pausar ${ep.title}` : `Reproduzir ${ep.title}`
                  }
                  className="mt-0.5 flex h-11 w-11 shrink-0 items-center justify-center rounded-full bg-sky-600 text-white hover:bg-sky-700"
                >
                  {isCurrent && isPlaying ? (
                    <Pause className="h-5 w-5" />
                  ) : (
                    <Play className="h-5 w-5 translate-x-0.5" />
                  )}
                </button>

                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h2 className="text-sm font-bold text-slate-900 dark:text-slate-50">
                      {ep.title}
                    </h2>
                    {ep.playback?.completed && (
                      <span className="inline-flex items-center gap-1 rounded-full bg-emerald-100 px-2 py-0.5 text-[11px] font-medium text-emerald-900 dark:bg-emerald-900/50 dark:text-emerald-200">
                        <CheckCircle2 className="h-3 w-3" /> Concluído
                      </span>
                    )}
                  </div>
                  <p className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                    {formatDateTimeBr(ep.published_at)} · {formatDuration(ep.duration_secs)} ·{" "}
                    {formatBytes(ep.size_bytes)}
                  </p>
                  {ep.description && (
                    <p className="mt-1.5 text-xs text-slate-600 dark:text-slate-300">
                      {ep.description}
                    </p>
                  )}

                  {total > 0 && (
                    <div className="mt-2 flex items-center gap-2">
                      <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-slate-200 dark:bg-slate-800">
                        <div className="h-full bg-sky-500" style={{ width: `${pct}%` }} />
                      </div>
                      <span className="font-mono text-[10px] text-slate-500">
                        {formatDuration(savedPos)} / {formatDuration(total)}
                      </span>
                    </div>
                  )}

                  <button
                    type="button"
                    onClick={() => setExpandedId(expanded ? null : ep.id)}
                    className="mt-2 text-xs font-semibold text-sky-700 hover:underline dark:text-sky-400"
                  >
                    {expanded ? "Ocultar capítulos e legenda" : "Ver capítulos e transcrição"}
                  </button>
                </div>
              </div>

              {expanded && (
                <div className="mt-4 space-y-3 border-t border-slate-200 pt-3 dark:border-slate-800">
                  {Array.isArray(ep.chapters) && ep.chapters.length > 0 && (
                    <div>
                      <h3 className="mb-1.5 flex items-center gap-1.5 text-xs font-semibold text-slate-700 dark:text-slate-300">
                        <ListMusic className="h-3.5 w-3.5" /> Capítulos
                      </h3>
                      <ul className="space-y-1">
                        {ep.chapters.map((ch, idx) => (
                          <li key={idx}>
                            <button
                              type="button"
                              onClick={() => {
                                if (isCurrent) seekTo(ch.start_secs);
                                else playEpisode(ep, ch.start_secs);
                              }}
                              className="flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-left text-xs hover:bg-slate-100 dark:hover:bg-slate-800"
                            >
                              <span>{ch.title}</span>
                              <span className="font-mono text-[11px] text-sky-700 dark:text-sky-400">
                                {formatDuration(ch.start_secs)}
                              </span>
                            </button>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {ep.has_vtt && (
                    <div>
                      <div className="mb-1.5 flex items-center justify-between gap-2">
                        <h3 className="text-xs font-semibold text-slate-700 dark:text-slate-300">
                          Transcrição (.vtt)
                        </h3>
                        <div className="relative">
                          <Search className="pointer-events-none absolute top-2 left-2 h-3 w-3 text-slate-400" />
                          <input
                            type="search"
                            value={vttQuery}
                            onChange={(e) => setVttQuery(e.target.value)}
                            placeholder="Buscar na legenda…"
                            aria-label="Buscar na transcrição do episódio"
                            className="rounded-lg border border-slate-200 bg-slate-50 py-1 pr-2 pl-6 text-xs dark:border-slate-700 dark:bg-slate-950"
                          />
                        </div>
                      </div>
                      {filteredCues.length === 0 ? (
                        <p className="text-xs text-slate-500">
                          {vttByEpisode[ep.id]
                            ? "Nenhum trecho corresponde à busca."
                            : "Legenda VTT indisponível neste servidor."}
                        </p>
                      ) : (
                        <ul className="max-h-48 space-y-1 overflow-y-auto rounded-xl bg-slate-50 p-2 text-xs dark:bg-slate-950">
                          {filteredCues.map((cue, idx) => {
                            const activeCue =
                              isCurrent &&
                              currentTime >= cue.startSecs &&
                              currentTime < cue.endSecs;
                            return (
                              <li key={idx}>
                                <button
                                  type="button"
                                  onClick={() => {
                                    if (isCurrent) seekTo(cue.startSecs);
                                    else playEpisode(ep, cue.startSecs);
                                  }}
                                  className={`flex w-full gap-2 rounded-lg px-2 py-1 text-left ${
                                    activeCue
                                      ? "bg-sky-100 font-medium text-sky-950 dark:bg-sky-900/50 dark:text-sky-100"
                                      : "hover:bg-slate-200/60 dark:hover:bg-slate-800/70"
                                  }`}
                                >
                                  <span className="shrink-0 font-mono text-[10px] text-slate-500">
                                    {formatDuration(cue.startSecs)}
                                  </span>
                                  <span>{cue.text}</span>
                                </button>
                              </li>
                            );
                          })}
                        </ul>
                      )}
                    </div>
                  )}
                </div>
              )}
            </article>
          );
        })}
      </div>
    </div>
  );
}
