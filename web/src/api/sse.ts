// Pure SSE state reducer and EventSource subscription wrapper for /api/v1/chat/stream.

import type { Approval, ChatMessage, ChatThread, ThreadReadState } from "./types";

export type SseConnectionState = "connecting" | "open" | "reconnecting" | "closed";

export interface LiveHubState {
  connection: SseConnectionState;
  activeThreadId: string | null;
  threads: ChatThread[];
  messagesByThread: Record<string, ChatMessage[]>;
  approvals: Approval[];
  needsResync: boolean;
  /** True once the first `ready` arrived; any later `ready` is a reconnect with possibly missed frames. */
  hasConnectedOnce: boolean;
}

export type LiveHubAction =
  | { type: "connection.changed"; status: SseConnectionState }
  | { type: "thread.selected"; threadId: string | null }
  | { type: "threads.loaded"; threads: ChatThread[] }
  | { type: "messages.loaded"; threadId: string; messages: ChatMessage[] }
  | { type: "approvals.loaded"; approvals: Approval[] }
  | { type: "sse.ready" }
  | { type: "sse.chat_message"; threadId: string; message: ChatMessage }
  | { type: "sse.read_state"; readState: ThreadReadState }
  | { type: "sse.approval_upsert"; approval: Approval }
  | { type: "sse.lagged"; skipped: number }
  | { type: "resync.completed" };

export const initialLiveHubState: LiveHubState = {
  connection: "connecting",
  activeThreadId: null,
  threads: [],
  messagesByThread: {},
  approvals: [],
  needsResync: false,
  hasConnectedOnce: false,
};

function mergeMessage(existing: ChatMessage[], incoming: ChatMessage): ChatMessage[] {
  const idx = existing.findIndex(
    (m) =>
      m.id === incoming.id ||
      (Boolean(incoming.client_message_id) && m.client_message_id === incoming.client_message_id),
  );
  if (idx >= 0) {
    const next = [...existing];
    next[idx] = incoming;
    return next;
  }
  return [...existing, incoming];
}

function upsertApproval(existing: Approval[], incoming: Approval): Approval[] {
  const idx = existing.findIndex((a) => a.id === incoming.id);
  if (idx >= 0) {
    const next = [...existing];
    next[idx] = incoming;
    return next;
  }
  return [incoming, ...existing];
}

export function chatSseReducer(state: LiveHubState, action: LiveHubAction): LiveHubState {
  switch (action.type) {
    case "connection.changed":
      return { ...state, connection: action.status };

    case "thread.selected":
      return { ...state, activeThreadId: action.threadId };

    case "threads.loaded":
      return { ...state, threads: action.threads };

    case "messages.loaded":
      return {
        ...state,
        messagesByThread: {
          ...state.messagesByThread,
          [action.threadId]: action.messages,
        },
      };

    case "approvals.loaded":
      return { ...state, approvals: action.approvals };

    case "sse.ready":
      // EventSource reconnects silently and the hub does not replay chat frames, so a
      // second `ready` means messages may have been missed while disconnected.
      return {
        ...state,
        connection: "open",
        hasConnectedOnce: true,
        needsResync: state.hasConnectedOnce ? true : state.needsResync,
      };

    case "sse.chat_message": {
      const { threadId, message } = action;
      const existingList = state.messagesByThread[threadId] ?? [];
      const alreadyPresent = existingList.some(
        (m) =>
          m.id === message.id ||
          (Boolean(message.client_message_id) && m.client_message_id === message.client_message_id),
      );
      const updatedMessages = mergeMessage(existingList, message);
      const isViewingThread = state.activeThreadId === threadId;
      const shouldIncrementUnread = !alreadyPresent && !isViewingThread && message.role !== "user";

      const threadExists = state.threads.some((t) => t.id === threadId);
      const updatedThreads = threadExists
        ? state.threads.map((t) =>
            t.id === threadId
              ? {
                  ...t,
                  last_message_preview: message.content.slice(0, 140),
                  last_message_at: message.created_at,
                  updated_at: message.created_at,
                  unread_count: shouldIncrementUnread ? t.unread_count + 1 : t.unread_count,
                }
              : t,
          )
        : state.threads;

      return {
        ...state,
        threads: updatedThreads,
        messagesByThread: {
          ...state.messagesByThread,
          [threadId]: updatedMessages,
        },
        needsResync: threadExists ? state.needsResync : true,
      };
    }

    case "sse.read_state": {
      const { thread_id } = action.readState;
      return {
        ...state,
        threads: state.threads.map((t) =>
          t.id === thread_id ? { ...t, unread_count: 0 } : t,
        ),
      };
    }

    case "sse.approval_upsert":
      return {
        ...state,
        approvals: upsertApproval(state.approvals, action.approval),
      };

    case "sse.lagged":
      return {
        ...state,
        needsResync: true,
      };

    case "resync.completed":
      return { ...state, needsResync: false };
  }
}

export function connectChatStream(
  url: string,
  dispatch: (action: LiveHubAction) => void,
): () => void {
  if (typeof EventSource === "undefined") {
    dispatch({ type: "connection.changed", status: "closed" });
    return () => {};
  }

  let closed = false;
  let source: EventSource | null = null;
  let retryTimer: number | null = null;
  let attempt = 0;

  const open = () => {
    if (closed) return;
    dispatch({
      type: "connection.changed",
      status: attempt === 0 ? "connecting" : "reconnecting",
    });

    source = new EventSource(url, { withCredentials: true });

    source.addEventListener("ready", () => {
      attempt = 0;
      dispatch({ type: "sse.ready" });
    });

    source.addEventListener("chat.message", (ev) => {
      try {
        const parsed = JSON.parse((ev as MessageEvent<string>).data) as {
          thread_id?: string;
          message?: ChatMessage;
        };
        if (parsed.message) {
          dispatch({
            type: "sse.chat_message",
            threadId: parsed.thread_id ?? parsed.message.thread_id,
            message: parsed.message,
          });
        }
      } catch {
        // Ignore malformed SSE frames so the stream stays alive.
      }
    });

    source.addEventListener("chat.read_state", (ev) => {
      try {
        const parsed = JSON.parse((ev as MessageEvent<string>).data) as {
          read_state?: ThreadReadState;
        };
        if (parsed.read_state) {
          dispatch({ type: "sse.read_state", readState: parsed.read_state });
        }
      } catch {
        // Ignore malformed frame.
      }
    });

    const handleApprovalEvent = (ev: Event) => {
      try {
        const parsed = JSON.parse((ev as MessageEvent<string>).data) as {
          approval?: Approval;
        };
        if (parsed.approval) {
          dispatch({ type: "sse.approval_upsert", approval: parsed.approval });
        }
      } catch {
        // Ignore malformed frame.
      }
    };

    source.addEventListener("approval.created", handleApprovalEvent);
    source.addEventListener("approval.decided", handleApprovalEvent);
    source.addEventListener("approval.withdrawn", handleApprovalEvent);

    source.addEventListener("lagged", (ev) => {
      try {
        const parsed = JSON.parse((ev as MessageEvent<string>).data) as { skipped?: number };
        dispatch({ type: "sse.lagged", skipped: parsed.skipped ?? 0 });
      } catch {
        dispatch({ type: "sse.lagged", skipped: 0 });
      }
    });

    source.onerror = () => {
      source?.close();
      source = null;
      if (closed) return;
      attempt += 1;
      dispatch({ type: "connection.changed", status: "reconnecting" });
      // Exponential backoff capped at 15s for mobile reconnection resilience.
      const delayMs = Math.min(15_000, 1000 * 2 ** Math.min(attempt - 1, 4));
      retryTimer = window.setTimeout(open, delayMs);
    };
  };

  open();

  return () => {
    closed = true;
    if (retryTimer !== null) window.clearTimeout(retryTimer);
    source?.close();
    dispatch({ type: "connection.changed", status: "closed" });
  };
}
