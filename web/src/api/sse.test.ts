import { describe, expect, it } from "vitest";
import { chatSseReducer, initialLiveHubState, type LiveHubState } from "./sse";
import type { Approval, ChatMessage, ChatThread } from "./types";

const baseThread: ChatThread = {
  id: "thread_1",
  kind: "job",
  slug: "job-1",
  job_id: "job_1",
  title: "Northstar Labs · Staff Engineer",
  language: "pt-BR",
  auto_tts: false,
  pinned: false,
  unread_count: 0,
  last_message_preview: null,
  last_message_at: null,
  created_at: "2026-12-17T10:00:00Z",
  updated_at: "2026-12-17T10:00:00Z",
};

const makeMessage = (overrides: Partial<ChatMessage> = {}): ChatMessage => ({
  id: "msg_1",
  thread_id: "thread_1",
  sender_kind: "agent",
  sender_actor: "career-agent",
  role: "assistant",
  content: "Pacote pronto para revisão.",
  content_type: "text",
  metadata_json: null,
  voice_note_id: null,
  client_message_id: null,
  created_at: "2026-12-17T10:05:00Z",
  ...overrides,
});

const makeApproval = (overrides: Partial<Approval> = {}): Approval => ({
  id: "apr_1",
  job_id: "job_1",
  gate: "submit",
  revision_id: "rev_1",
  revision_number: 1,
  payload_json: {},
  status: "pending",
  decided_at: null,
  decided_by: null,
  decision_note: null,
  created_at: "2026-12-17T10:00:00Z",
  updated_at: "2026-12-17T10:00:00Z",
  ...overrides,
});

describe("chatSseReducer", () => {
  it("marks connection open on sse.ready", () => {
    const next = chatSseReducer(initialLiveHubState, { type: "sse.ready" });
    expect(next.connection).toBe("open");
    expect(next.needsResync).toBe(false);
  });

  it("requests a resync on every reconnect but not on the first ready", () => {
    const first = chatSseReducer(initialLiveHubState, { type: "sse.ready" });
    expect(first.needsResync).toBe(false);

    const dropped = chatSseReducer(first, { type: "connection.changed", status: "reconnecting" });
    const reconnected = chatSseReducer(dropped, { type: "sse.ready" });
    expect(reconnected.connection).toBe("open");
    expect(reconnected.needsResync).toBe(true);

    const done = chatSseReducer(reconnected, { type: "resync.completed" });
    expect(done.needsResync).toBe(false);
    expect(chatSseReducer(done, { type: "sse.ready" }).needsResync).toBe(true);
  });

  it("appends messages, deduplicates by id/client_message_id, and increments unread when inactive", () => {
    let state: LiveHubState = {
      ...initialLiveHubState,
      threads: [baseThread],
      activeThreadId: null,
    };

    const incoming = makeMessage({ id: "msg_1", client_message_id: "cli_1" });
    state = chatSseReducer(state, {
      type: "sse.chat_message",
      threadId: "thread_1",
      message: incoming,
    });
    expect(state.messagesByThread["thread_1"]).toHaveLength(1);
    expect(state.threads[0].unread_count).toBe(1);
    expect(state.threads[0].last_message_preview).toBe("Pacote pronto para revisão.");

    // Duplicate delivery must not double-append or double-increment unread.
    state = chatSseReducer(state, {
      type: "sse.chat_message",
      threadId: "thread_1",
      message: makeMessage({ id: "msg_1", client_message_id: "cli_1" }),
    });
    expect(state.messagesByThread["thread_1"]).toHaveLength(1);
    expect(state.threads[0].unread_count).toBe(1);
  });

  it("does not increment unread when viewing the thread and resets on read_state", () => {
    let state: LiveHubState = {
      ...initialLiveHubState,
      threads: [{ ...baseThread, unread_count: 3 }],
      activeThreadId: "thread_1",
    };

    state = chatSseReducer(state, {
      type: "sse.chat_message",
      threadId: "thread_1",
      message: makeMessage({ id: "msg_2" }),
    });
    expect(state.threads[0].unread_count).toBe(3);

    state = chatSseReducer(state, {
      type: "sse.read_state",
      readState: {
        thread_id: "thread_1",
        last_read_message_id: "msg_2",
        last_read_at: "2026-12-17T10:06:00Z",
      },
    });
    expect(state.threads[0].unread_count).toBe(0);
  });

  it("upserts approvals and flags resync on lagged events", () => {
    let state = chatSseReducer(initialLiveHubState, {
      type: "sse.approval_upsert",
      approval: makeApproval({ status: "pending" }),
    });
    expect(state.approvals).toHaveLength(1);
    expect(state.approvals[0].status).toBe("pending");

    state = chatSseReducer(state, {
      type: "sse.approval_upsert",
      approval: makeApproval({ status: "approved" }),
    });
    expect(state.approvals).toHaveLength(1);
    expect(state.approvals[0].status).toBe("approved");

    state = chatSseReducer(state, { type: "sse.lagged", skipped: 4 });
    expect(state.needsResync).toBe(true);
  });
});
