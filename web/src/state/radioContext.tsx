import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { apiClient, type RadioEpisode } from "../api";
import { RadioPlayerContext } from "./radioStore";

export function RadioPlayerProvider({ children }: { children: ReactNode }) {
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const lastSavedRef = useRef<{ id: string; sec: number }>({ id: "", sec: -1 });
  const [currentEpisode, setCurrentEpisode] = useState<RadioEpisode | null>(null);
  const [isPlaying, setIsPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);

  const persistProgress = useCallback(
    (episodeId: string, sec: number, completed: boolean, force = false) => {
      const rounded = Math.floor(sec);
      if (
        !force &&
        lastSavedRef.current.id === episodeId &&
        Math.abs(lastSavedRef.current.sec - rounded) < 8
      ) {
        return;
      }
      lastSavedRef.current = { id: episodeId, sec: rounded };
      void apiClient.updateRadioPlayback(episodeId, rounded, completed).catch(() => {});
    },
    [],
  );

  const playEpisode = useCallback((episode: RadioEpisode, startAtSecs?: number) => {
    const audio = audioRef.current;
    if (!audio) return;
    const targetSrc = apiClient.radioStreamUrl(episode.id);
    const sameEpisode = currentEpisode?.id === episode.id;
    const initialPos = startAtSecs ?? (sameEpisode ? audio.currentTime : episode.playback?.position_secs ?? 0);

    setCurrentEpisode(episode);
    if (!sameEpisode || !audio.src.endsWith(targetSrc)) {
      audio.src = targetSrc;
      audio.load();
    }
    if (Number.isFinite(initialPos) && initialPos > 0) {
      audio.currentTime = initialPos;
      setCurrentTime(initialPos);
    }
    void audio.play().catch(() => {});
  }, [currentEpisode?.id]);

  const togglePlay = useCallback(() => {
    const audio = audioRef.current;
    if (!audio || !currentEpisode) return;
    if (audio.paused) {
      void audio.play().catch(() => {});
    } else {
      audio.pause();
    }
  }, [currentEpisode]);

  const seekTo = useCallback((secs: number) => {
    const audio = audioRef.current;
    if (!audio) return;
    const clamped = Math.max(0, Math.min(secs, Number.isFinite(audio.duration) ? audio.duration : secs));
    audio.currentTime = clamped;
    setCurrentTime(clamped);
  }, []);

  const skipBy = useCallback(
    (deltaSecs: number) => {
      const audio = audioRef.current;
      if (!audio) return;
      seekTo(audio.currentTime + deltaSecs);
    },
    [seekTo],
  );

  const stop = useCallback(() => {
    const audio = audioRef.current;
    if (audio) {
      if (currentEpisode) {
        persistProgress(currentEpisode.id, audio.currentTime, false, true);
      }
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
    }
    setCurrentEpisode(null);
    setIsPlaying(false);
    setCurrentTime(0);
    setDuration(0);
  }, [currentEpisode, persistProgress]);

  // Register lock-screen Media Session metadata and +/-15s controls.
  useEffect(() => {
    if (!currentEpisode || typeof navigator === "undefined" || !("mediaSession" in navigator)) {
      return;
    }
    try {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: currentEpisode.title,
        artist: "Central de Carreira · Rádio",
        artwork: [{ src: "/icons/icon-192.png", sizes: "192x192", type: "image/png" }],
      });
      navigator.mediaSession.setActionHandler("play", () => void audioRef.current?.play());
      navigator.mediaSession.setActionHandler("pause", () => audioRef.current?.pause());
      navigator.mediaSession.setActionHandler("seekbackward", () => skipBy(-15));
      navigator.mediaSession.setActionHandler("seekforward", () => skipBy(15));
    } catch {
      // Ignore partial Media Session implementations.
    }
  }, [currentEpisode, skipBy]);

  return (
    <RadioPlayerContext.Provider
      value={{
        currentEpisode,
        isPlaying,
        currentTime,
        duration,
        playEpisode,
        togglePlay,
        seekTo,
        skipBy,
        stop,
      }}
    >
      {children}
      <audio
        ref={audioRef}
        preload="metadata"
        onPlay={() => setIsPlaying(true)}
        onPause={() => {
          setIsPlaying(false);
          if (currentEpisode && audioRef.current) {
            persistProgress(currentEpisode.id, audioRef.current.currentTime, false, true);
          }
        }}
        onTimeUpdate={() => {
          const audio = audioRef.current;
          if (!audio) return;
          setCurrentTime(audio.currentTime);
          if (currentEpisode) {
            persistProgress(currentEpisode.id, audio.currentTime, false);
          }
        }}
        onLoadedMetadata={() => {
          const audio = audioRef.current;
          if (audio && Number.isFinite(audio.duration)) {
            setDuration(audio.duration);
          }
        }}
        onEnded={() => {
          setIsPlaying(false);
          if (currentEpisode && audioRef.current) {
            persistProgress(
              currentEpisode.id,
              audioRef.current.duration || currentTime,
              true,
              true,
            );
          }
        }}
      />
    </RadioPlayerContext.Provider>
  );
}
