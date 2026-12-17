import { useCallback, useEffect, useState } from "react";

export type AppTab = "chat" | "aprovacoes" | "funil" | "radio" | "perfil";

export interface RouteState {
  tab: AppTab;
  threadId: string | null;
}

export function parseRoute(pathname: string): RouteState {
  const clean = pathname.replace(/\/+$/, "") || "/chat";
  if (clean.startsWith("/chat/")) {
    const threadId = decodeURIComponent(clean.slice("/chat/".length));
    return { tab: "chat", threadId: threadId || null };
  }
  if (clean === "/chat" || clean === "/") return { tab: "chat", threadId: null };
  if (clean === "/aprovacoes") return { tab: "aprovacoes", threadId: null };
  if (clean === "/funil") return { tab: "funil", threadId: null };
  if (clean === "/radio") return { tab: "radio", threadId: null };
  if (clean === "/perfil") return { tab: "perfil", threadId: null };
  return { tab: "chat", threadId: null };
}

export function useAppRouter() {
  const [route, setRoute] = useState<RouteState>(() => parseRoute(window.location.pathname));

  useEffect(() => {
    const onPop = () => setRoute(parseRoute(window.location.pathname));
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, []);

  const navigate = useCallback((path: string) => {
    if (window.location.pathname !== path) {
      window.history.pushState({}, "", path);
    }
    setRoute(parseRoute(path));
  }, []);

  return { route, navigate };
}
