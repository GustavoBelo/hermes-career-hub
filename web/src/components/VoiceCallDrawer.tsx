import { useEffect, useRef, useState } from "react";
import { Room, RoomEvent, Track, createLocalAudioTrack, type LocalAudioTrack } from "livekit-client";
import { Mic, MicOff, PhoneOff, Radio, Sliders, X } from "lucide-react";
import {
  apiClient,
  type SttLocation,
  type VoiceEnginePreference,
  type VoiceStatusResponse,
} from "../api";
import { getOrCreateDeviceId } from "../lib/format";

interface VoiceCallDrawerProps {
  open: boolean;
  threadId: string;
  threadTitle: string;
  defaultLanguage: string;
  onClose: () => void;
}

const STT_OPTIONS: Array<{ value: SttLocation; label: string }> = [
  { value: "auto", label: "Automático" },
  { value: "this-device", label: "Este aparelho" },
  { value: "omarchy", label: "Workstation rápido (~0,4s)" },
  { value: "mac", label: "Host local (~2,9s)" },
];

const ENGINE_OPTIONS: Array<{ value: VoiceEnginePreference; label: string }> = [
  { value: "auto", label: "Automático (4 tiers)" },
  { value: "gemini-live", label: "Gemini Live (Vertex / AI Studio)" },
  { value: "gpt-live-subscription", label: "Codex GPT-Live" },
  { value: "local-cascade", label: "Cascata Local" },
];

export function VoiceCallDrawer({
  open,
  threadId,
  threadTitle,
  defaultLanguage,
  onClose,
}: VoiceCallDrawerProps) {
  const deviceId = getOrCreateDeviceId();
  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusResponse | null>(null);
  const [sttLocation, setSttLocation] = useState<SttLocation>("auto");
  const [enginePref, setEnginePref] = useState<VoiceEnginePreference>("auto");
  const [language, setLanguage] = useState(defaultLanguage || "pt-BR");
  const [callState, setCallState] = useState<"idle" | "connecting" | "connected" | "ended">("idle");
  const [callId, setCallId] = useState<string | null>(null);
  const [muted, setMuted] = useState(false);
  const [statusNote, setStatusNote] = useState<string | null>(null);
  const [transcripts, setTranscripts] = useState<Array<{ speaker: string; text: string }>>([]);

  const roomRef = useRef<Room | null>(null);
  const localTrackRef = useRef<LocalAudioTrack | null>(null);
  const remoteAudioRef = useRef<HTMLAudioElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setLanguage(defaultLanguage || "pt-BR");
    apiClient
      .getVoiceStatus(deviceId)
      .then((st) => {
        setVoiceStatus(st);
        if (st.device_settings?.stt_location) {
          setSttLocation(st.device_settings.stt_location as SttLocation);
        }
        if (st.user_settings?.engine_preference) {
          setEnginePref(st.user_settings.engine_preference as VoiceEnginePreference);
        }
      })
      .catch(() => {
        setVoiceStatus(null);
      });
  }, [open, deviceId, defaultLanguage]);

  const cleanupRoom = async () => {
    localTrackRef.current?.stop();
    localTrackRef.current = null;
    if (roomRef.current) {
      await roomRef.current.disconnect();
      roomRef.current = null;
    }
    if (callId) {
      await apiClient.endVoiceCall(callId).catch(() => {});
      setCallId(null);
    }
  };

  useEffect(() => {
    if (!open) {
      void cleanupRoom();
      setCallState("idle");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  if (!open) return null;

  const startCall = async () => {
    setCallState("connecting");
    setStatusNote(null);
    setTranscripts([]);

    try {
      let livekitUrl = "";
      let livekitToken = "";

      try {
        const started = await apiClient.startVoiceCall({
          thread_id: threadId,
          language,
          engine_preference: enginePref,
          device_id: deviceId,
          stt_location: sttLocation,
        });
        setCallId(started.call.id);
        livekitUrl = started.livekit_url;
        livekitToken = started.livekit_token;
      } catch {
        // Fallback to direct token endpoint if call-bridge route is unavailable.
        const tok = await apiClient.createVoiceToken();
        livekitUrl = tok.livekit_url;
        livekitToken = tok.token;
      }

      if (livekitToken === "mock.livekit.jwt.token") {
        setCallState("connected");
        setStatusNote("Modo local de demonstração ativo (sem servidor LiveKit real conectado).");
        setTranscripts([
          { speaker: "Agente", text: "Chamada pronta. AEC do navegador e barge-in configurados." },
        ]);
        return;
      }

      const room = new Room();
      roomRef.current = room;

      room.on(RoomEvent.TrackSubscribed, (track) => {
        if (track.kind === Track.Kind.Audio && remoteAudioRef.current) {
          track.attach(remoteAudioRef.current);
        }
      });

      room.on(RoomEvent.DataReceived, (payload) => {
        try {
          const decoded = JSON.parse(new TextDecoder().decode(payload)) as {
            type?: string;
            text?: string;
            speaker?: string;
            engine?: string;
          };
          if (decoded.type === "transcript" && decoded.text) {
            setTranscripts((prev) => [
              ...prev.slice(-30),
              { speaker: decoded.speaker ?? "Agente", text: decoded.text ?? "" },
            ]);
          } else if (decoded.type === "engine.fallback" && decoded.engine) {
            setStatusNote(`Failover automático de voz para ${decoded.engine}.`);
          }
        } catch {
          // Ignore non-JSON DataChannel messages.
        }
      });

      await room.connect(livekitUrl, livekitToken);
      // Browser AEC + noise suppression enable speakerphone barge-in on iOS Safari PWA.
      const micTrack = await createLocalAudioTrack({
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
      });
      localTrackRef.current = micTrack;
      await room.localParticipant.publishTrack(micTrack);
      setCallState("connected");
    } catch (err) {
      setCallState("idle");
      setStatusNote(err instanceof Error ? err.message : "Falha ao conectar chamada WebRTC.");
      await cleanupRoom();
    }
  };

  const toggleMute = async () => {
    const next = !muted;
    setMuted(next);
    if (localTrackRef.current) {
      if (next) await localTrackRef.current.mute();
      else await localTrackRef.current.unmute();
    }
  };

  const hangUp = async () => {
    await cleanupRoom();
    setCallState("ended");
    setMuted(false);
  };

  const handleSttChange = async (next: SttLocation) => {
    setSttLocation(next);
    await apiClient
      .updateVoiceSettings({ device_id: deviceId, stt_location: next })
      .catch(() => {});
  };

  const handleEngineChange = async (next: VoiceEnginePreference) => {
    setEnginePref(next);
    await apiClient.updateVoiceSettings({ engine_preference: next }).catch(() => {});
  };

  const gw = voiceStatus?.gateway_status;
  const credit = gw?.gemini_credit;
  const codex = gw?.codex_quota;

  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center bg-slate-950/70 sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-label="Chamada de voz ao vivo"
    >
      <div className="w-full max-w-lg rounded-t-2xl border border-slate-200 bg-white p-4 shadow-2xl sm:rounded-2xl dark:border-slate-800 dark:bg-slate-900">
        <div className="flex items-center justify-between gap-2 border-b border-slate-200 pb-3 dark:border-slate-800">
          <div className="min-w-0">
            <h2 className="truncate text-base font-semibold">Voz ao vivo · {threadTitle}</h2>
            <p className="text-xs text-slate-500 dark:text-slate-400">
              WebRTC LiveKit · AEC e barge-in ativados
            </p>
          </div>
          <button
            type="button"
            onClick={() => {
              void hangUp().finally(onClose);
            }}
            aria-label="Fechar painel de chamada"
            className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        {/* Engine & Credit Meter (Spec 3.3) */}
        <div className="mt-3 rounded-xl border border-slate-200 bg-slate-50 p-3 text-xs dark:border-slate-800 dark:bg-slate-950">
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1.5 font-semibold">
              <Radio className="h-3.5 w-3.5 text-sky-600 dark:text-sky-400" />
              Motor ativo:{" "}
              {gw?.active_engine
                ? `${gw.active_engine}${gw.active_backend ? ` (${gw.active_backend})` : ""}`
                : voiceStatus?.gateway_online
                  ? "Pronto (4 tiers)"
                  : "Gateway indisponível"}
            </span>
            {gw?.ttfa_ms !== undefined && (
              <span className="font-mono text-slate-500">TTFA ~{gw.ttfa_ms} ms</span>
            )}
          </div>

          {credit && (
            <div className="mt-2 space-y-1">
              <div className="flex justify-between text-[11px] text-slate-600 dark:text-slate-300">
                <span>Crédito Gemini/Vertex (cutoff {credit.cutoff_date ?? "--"})</span>
                <span className="font-mono">
                  US$ {credit.remaining_usd.toFixed(2)} restantes / US$ {credit.limit_usd.toFixed(0)}
                </span>
              </div>
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-slate-200 dark:bg-slate-800">
                <div
                  className="h-full rounded-full bg-emerald-500"
                  style={{
                    width: `${Math.min(100, Math.round((credit.spent_usd / Math.max(1, credit.limit_usd)) * 100))}%`,
                  }}
                />
              </div>
            </div>
          )}

          {codex && (
            <div className="mt-2 flex flex-wrap justify-between gap-2 text-[11px] text-slate-600 dark:text-slate-400">
              <span>
                Codex 5h: {codex.minutes_used_5h.toFixed(1)}/{codex.minutes_limit_5h} min
              </span>
              <span>
                Semanal: {codex.weekly_percent}% (guarda {codex.weekly_guard_percent}%)
              </span>
            </div>
          )}
        </div>

        {/* Selectors: Language, Engine, Device STT */}
        <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-3">
          <label className="text-xs">
            <span className="mb-1 block font-medium text-slate-600 dark:text-slate-400">Idioma</span>
            <select
              value={language}
              onChange={(e) => setLanguage(e.target.value)}
              disabled={callState === "connected"}
              className="w-full rounded-lg border border-slate-300 bg-white px-2 py-1.5 text-xs dark:border-slate-700 dark:bg-slate-950"
            >
              {(voiceStatus?.voice_languages ?? ["pt-BR", "en-US", "en-GB", "es"]).map((lang) => (
                <option key={lang} value={lang}>
                  {lang}
                </option>
              ))}
            </select>
          </label>

          <label className="text-xs">
            <span className="mb-1 block font-medium text-slate-600 dark:text-slate-400">Motor</span>
            <select
              value={enginePref}
              onChange={(e) => void handleEngineChange(e.target.value as VoiceEnginePreference)}
              className="w-full rounded-lg border border-slate-300 bg-white px-2 py-1.5 text-xs dark:border-slate-700 dark:bg-slate-950"
            >
              {ENGINE_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
          </label>

          <label className="text-xs">
            <span className="mb-1 flex items-center gap-1 font-medium text-slate-600 dark:text-slate-400">
              <Sliders className="h-3 w-3" /> STT (aparelho)
            </span>
            <select
              value={sttLocation}
              onChange={(e) => void handleSttChange(e.target.value as SttLocation)}
              className="w-full rounded-lg border border-slate-300 bg-white px-2 py-1.5 text-xs dark:border-slate-700 dark:bg-slate-950"
            >
              {STT_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
          </label>
        </div>

        {/* Live Transcripts */}
        <div
          className="mt-3 max-h-40 min-h-24 overflow-y-auto rounded-xl border border-slate-200 bg-slate-50 p-3 text-xs dark:border-slate-800 dark:bg-slate-950"
          aria-live="polite"
        >
          {transcripts.length === 0 ? (
            <p className="text-slate-500">
              {callState === "connected"
                ? "Ouvindo… fale naturalmente para interromper o agente quando quiser."
                : "As transcrições ao vivo da chamada aparecem aqui."}
            </p>
          ) : (
            <ul className="space-y-1.5">
              {transcripts.map((t, idx) => (
                <li key={idx}>
                  <span className="font-semibold text-sky-700 dark:text-sky-300">{t.speaker}: </span>
                  <span>{t.text}</span>
                </li>
              ))}
            </ul>
          )}
        </div>

        {statusNote && (
          <p className="mt-2 text-xs text-amber-700 dark:text-amber-300">{statusNote}</p>
        )}

        <audio ref={remoteAudioRef} autoPlay playsInline className="hidden" />

        {/* Call Actions */}
        <div className="mt-4 flex items-center justify-center gap-3">
          {callState !== "connected" ? (
            <button
              type="button"
              disabled={callState === "connecting"}
              onClick={() => void startCall()}
              className="inline-flex items-center gap-2 rounded-full bg-emerald-600 px-6 py-2.5 text-sm font-semibold text-white shadow hover:bg-emerald-700 disabled:opacity-60"
            >
              <Mic className="h-4 w-4" />
              {callState === "connecting" ? "Conectando…" : "Iniciar chamada"}
            </button>
          ) : (
            <>
              <button
                type="button"
                onClick={() => void toggleMute()}
                aria-pressed={muted}
                className={`inline-flex items-center gap-2 rounded-full px-4 py-2.5 text-sm font-medium ${
                  muted
                    ? "bg-amber-600 text-white"
                    : "border border-slate-300 text-slate-800 dark:border-slate-700 dark:text-slate-100"
                }`}
              >
                {muted ? <MicOff className="h-4 w-4" /> : <Mic className="h-4 w-4" />}
                {muted ? "Mudo" : "Microfone ativo"}
              </button>
              <button
                type="button"
                onClick={() => void hangUp()}
                className="inline-flex items-center gap-2 rounded-full bg-rose-600 px-5 py-2.5 text-sm font-semibold text-white hover:bg-rose-700"
              >
                <PhoneOff className="h-4 w-4" />
                Encerrar
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
