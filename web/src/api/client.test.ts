import { describe, expect, it, vi } from "vitest";
import { ApiError, HubApiClient } from "./client";

function mockResponse(body: unknown, status = 200, contentType = "application/json") {
  return new Response(status === 204 ? null : JSON.stringify(body), {
    status,
    headers: { "Content-Type": contentType },
  });
}

describe("HubApiClient", () => {
  it("sends credentials=include on login and parses user response", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      mockResponse({
        user: { id: "u1", username: "alice", account_id: "alice", role: "owner" },
      }),
    );
    const client = new HubApiClient({ baseUrl: "/api/v1", fetchImpl: fetchMock });

    const res = await client.login("alice", "s3cr3t");

    expect(res.user.account_id).toBe("alice");
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/v1/auth/login",
      expect.objectContaining({
        method: "POST",
        credentials: "include",
      }),
    );
  });

  it("throws typed ApiError with server message on non-2xx responses", async () => {
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(mockResponse({ error: "invalid credentials" }, 401));
    const client = new HubApiClient({ fetchImpl: fetchMock });

    await expect(client.login("alice", "wrong")).rejects.toMatchObject({
      name: "ApiError",
      status: 401,
      message: "invalid credentials",
    });
    expect(new ApiError(401, "x")).toBeInstanceOf(Error);
  });

  it("posts approval decision with revision_id and decision payload", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      mockResponse({
        approval: {
          id: "apr_1",
          job_id: "job_1",
          gate: "submit",
          revision_id: "rev_abc",
          revision_number: 2,
          payload_json: {},
          status: "approved",
          decided_at: "2026-12-17T12:00:00Z",
          decided_by: "alice",
          decision_note: "ok",
          created_at: "2026-12-17T10:00:00Z",
          updated_at: "2026-12-17T12:00:00Z",
        },
      }),
    );
    const client = new HubApiClient({ fetchImpl: fetchMock });

    const updated = await client.decideApproval("apr_1", {
      revision_id: "rev_abc",
      decision: "approved",
      decision_note: "ok",
    });

    expect(updated.status).toBe("approved");
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe("/api/v1/approvals/apr_1/decide");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(String(init?.body))).toEqual({
      revision_id: "rev_abc",
      decision: "approved",
      decision_note: "ok",
    });
  });

  it("requests LiveKit token from POST /voice/token", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      mockResponse({
        livekit_url: "wss://hub.example.ts.net:8443/livekit",
        room_name: "call_alice_1",
        identity: "user_alice",
        token: "jwt-token",
        ttl_secs: 600,
      }),
    );
    const client = new HubApiClient({ fetchImpl: fetchMock });

    const tok = await client.createVoiceToken({ ttl_secs: 600 });

    expect(tok.token).toBe("jwt-token");
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/v1/voice/token",
      expect.objectContaining({ method: "POST", credentials: "include" }),
    );
  });

  it("returns null gracefully when assumed optional endpoints return 404", async () => {
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(mockResponse({ error: "endpoint not found" }, 404))
      .mockResolvedValueOnce(mockResponse({ error: "endpoint not found" }, 404));
    const client = new HubApiClient({ fetchImpl: fetchMock });

    expect(await client.listSessions()).toBeNull();
    expect(await client.weeklyScoreboard()).toBeNull();
  });
});
