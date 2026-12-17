import { createContext, useContext } from "react";
import type { RadioEpisode } from "../api";

export interface RadioPlayerContextValue {
  currentEpisode: RadioEpisode | null;
  isPlaying: boolean;
  currentTime: number;
  duration: number;
  playEpisode: (episode: RadioEpisode, startAtSecs?: number) => void;
  togglePlay: () => void;
  seekTo: (secs: number) => void;
  skipBy: (deltaSecs: number) => void;
  stop: () => void;
}

export const RadioPlayerContext = createContext<RadioPlayerContextValue | null>(null);

export function useRadioPlayer() {
  const ctx = useContext(RadioPlayerContext);
  if (!ctx) throw new Error("useRadioPlayer must be used inside RadioPlayerProvider");
  return ctx;
}
