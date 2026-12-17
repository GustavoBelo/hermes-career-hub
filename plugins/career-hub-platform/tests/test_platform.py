"""Unit tests for the career-hub-platform Hermes plugin using local mocked HTTP servers."""

from __future__ import annotations

import importlib.util
import json
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

# Load the hyphenated package directory cleanly as `career_hub_platform`.
PLUGIN_DIR = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "career_hub_platform",
    PLUGIN_DIR / "__init__.py",
    submodule_search_locations=[str(PLUGIN_DIR)],
)
assert SPEC is not None and SPEC.loader is not None
PLUGIN = importlib.util.module_from_spec(SPEC)
sys.modules["career_hub_platform"] = PLUGIN
SPEC.loader.exec_module(PLUGIN)


class _MockServerState:
    def __init__(self) -> None:
        self.inbox_events: list[dict[str, Any]] = []
        self.sse_events: list[tuple[str, dict[str, Any]]] = []
        self.outbound_posts: list[dict[str, Any]] = []
        self.acks: list[str] = []
        self.telegram_posts: list[dict[str, Any]] = []
        self.fail_inbox_times: int = 0
        self.fail_outbound_times: int = 0
        self.always_fail_outbound: bool = False
        self.outbound_error_code: int = 503
        self.outbound_attempts: list[dict[str, Any]] = []
        self.fail_ack_times: int = 0


def _make_handler(state: _MockServerState) -> type[BaseHTTPRequestHandler]:
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def _send_json(self, code: int, obj: dict[str, Any]) -> None:
            raw = json.dumps(obj).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self) -> None:
            if self.path.startswith("/api/v1/platform/inbox"):
                if state.fail_inbox_times > 0:
                    state.fail_inbox_times -= 1
                    self._send_json(503, {"error": "temporary hub outage"})
                    return
                self._send_json(200, {"events": list(state.inbox_events)})
                return

            if self.path.startswith("/api/v1/platform/stream"):
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                self.wfile.write(b'event: ready\ndata: {"account_id":"alice"}\n\n')
                for ev_name, payload in state.sse_events:
                    chunk = f"event: {ev_name}\ndata: {json.dumps(payload)}\n\n".encode("utf-8")
                    self.wfile.write(chunk)
                self.wfile.flush()
                return

            self._send_json(404, {"error": "not found"})

        def do_POST(self) -> None:
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length).decode("utf-8") if length > 0 else ""
            body = json.loads(raw) if raw else {}

            if self.path == "/api/v1/platform/outbound":
                state.outbound_attempts.append(body)
                if state.always_fail_outbound or state.fail_outbound_times > 0:
                    if state.fail_outbound_times > 0:
                        state.fail_outbound_times -= 1
                    self._send_json(state.outbound_error_code, {"error": "hub unavailable"})
                    return
                state.outbound_posts.append(
                    {
                        "auth": self.headers.get("Authorization"),
                        "body": body,
                    }
                )
                self._send_json(201, {"message": {"id": "msg-out-1", "content": body.get("content")}})
                return

            if self.path.startswith("/api/v1/platform/inbox/") and self.path.endswith("/ack"):
                ev_id = self.path.split("/")[-2]
                if state.fail_ack_times > 0:
                    state.fail_ack_times -= 1
                    self._send_json(503, {"error": "ack unavailable"})
                    return
                state.acks.append(ev_id)
                self._send_json(200, {"event": {"id": ev_id, "status": "acked"}})
                return

            if self.path.startswith("/bot") and self.path.endswith("/sendMessage"):
                state.telegram_posts.append(body)
                self._send_json(200, {"ok": True})
                return

            self._send_json(404, {"error": "not found"})

    return Handler


def _sample_inbox_event(ev_id: str = "evt-1", msg_id: str = "msg-1", content: str = "Hello agent") -> dict[str, Any]:
    return {
        "id": ev_id,
        "event_type": "chat.user_message",
        "entity_id": msg_id,
        "payload_json": {
            "message_id": msg_id,
            "thread_id": "thr-geral",
            "thread_slug": "geral",
            "sender_actor": "alice",
            "content": content,
            "content_type": "text",
        },
    }


class CareerHubPlatformTest(unittest.TestCase):
    def setUp(self) -> None:
        self.state = _MockServerState()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _make_handler(self.state))
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.base_url = f"http://127.0.0.1:{self.port}"
        self.token = "cht_platform_test_token"

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)

    def test_poll_once_handles_message_posts_reply_and_acks(self) -> None:
        self.state.inbox_events = [_sample_inbox_event("evt-1", "msg-1", "Summarize Acme role")]
        sleeps: list[float] = []
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url,
            token=self.token,
            sleep_fn=sleeps.append,
        )

        seen: list[Any] = []

        def handler(ev: Any) -> str:
            seen.append(ev)
            return f"Echo: {ev.content}"

        handled = adapter.poll_once(handler)
        self.assertEqual(handled, 1)
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0].thread_id, "thr-geral")
        self.assertEqual(len(self.state.outbound_posts), 1)
        self.assertEqual(self.state.outbound_posts[0]["auth"], f"Bearer {self.token}")
        self.assertEqual(self.state.outbound_posts[0]["body"]["content"], "Echo: Summarize Acme role")
        self.assertEqual(self.state.outbound_posts[0]["body"]["reply_to_message_id"], "msg-1")
        self.assertEqual(self.state.acks, ["evt-1"])

        # Re-polling the same unremoved event is deduplicated cleanly.
        handled_again = adapter.poll_once(handler)
        self.assertEqual(handled_again, 0)
        self.assertEqual(len(seen), 1)

    def test_stream_once_consumes_sse_events(self) -> None:
        self.state.sse_events = [
            ("platform.inbox", {"event": _sample_inbox_event("evt-sse-1", "msg-sse-1", "SSE ping")})
        ]
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url,
            token=self.token,
            sleep_fn=lambda _: None,
        )
        handled = adapter.stream_once(lambda ev: f"Got {ev.content}", max_events=1)
        self.assertEqual(handled, 1)
        self.assertEqual(self.state.outbound_posts[-1]["body"]["content"], "Got SSE ping")
        self.assertEqual(self.state.acks, ["evt-sse-1"])

    def test_backoff_and_crash_containment_on_hub_and_handler_errors(self) -> None:
        self.state.fail_inbox_times = 3
        self.state.inbox_events = [_sample_inbox_event("evt-bad", "msg-bad", "trigger error")]
        sleeps: list[float] = []
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url,
            token=self.token,
            backoff_schedule=(1.0, 2.0, 5.0),
            sleep_fn=sleeps.append,
        )

        # 3 failed polls back off exponentially without crashing.
        for _ in range(3):
            self.assertEqual(adapter.poll_once(lambda ev: "ok"), 0)
        self.assertEqual(sleeps, [1.0, 2.0, 5.0])

        # A crashing Hermes message handler is contained and never propagates.
        def failing_handler(_ev: Any) -> str:
            raise RuntimeError("simulated agent crash")

        self.assertEqual(adapter.poll_once(failing_handler), 0)
        self.assertEqual(self.state.acks, [])

    def test_interactive_cards_and_outbound_retry(self) -> None:
        self.state.fail_outbound_times = 1
        sleeps: list[float] = []
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url,
            token=self.token,
            backoff_schedule=(0.5, 1.0),
            sleep_fn=sleeps.append,
        )
        res = adapter.send_exec_approval_prompt(
            thread_id="thr-geral",
            prompt="Approve command?",
            command="cargo test",
            approval_id="exec-42",
        )
        self.assertEqual(res["message"]["id"], "msg-out-1")
        self.assertEqual(sleeps, [0.5])
        posted = self.state.outbound_posts[-1]["body"]
        self.assertEqual(posted["content_type"], "card")
        self.assertEqual(posted["card"]["kind"], "exec_approval")
        self.assertEqual(posted["card"]["approval_id"], "exec-42")

    def test_standalone_send_falls_back_to_telegram_when_hub_offline(self) -> None:
        # Scenario 2 (Spec 5.2): Hub returns 503 for all 3 attempts -> direct Telegram fallback.
        self.state.always_fail_outbound = True
        sleeps: list[float] = []
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url,
            token=self.token,
            fallback_telegram_bot_token="tg-secret-token",
            fallback_telegram_chat_id="100000001",
            telegram_api_base=self.base_url,
            backoff_schedule=(0.1, 0.2),
            sleep_fn=sleeps.append,
        )
        result = adapter.standalone_send("career_hub:geral", "Morning cron briefing")
        self.assertTrue(result["delivered"])
        self.assertEqual(result["channel"], "telegram_fallback")
        self.assertEqual(len(sleeps), 2)
        self.assertEqual(len(self.state.telegram_posts), 1)
        self.assertEqual(self.state.telegram_posts[0]["chat_id"], "100000001")
        self.assertIn("[Fallback: Hub offline]", self.state.telegram_posts[0]["text"])
        self.assertIn("Morning cron briefing", self.state.telegram_posts[0]["text"])

    def test_foreign_events_never_starve_chat_and_card_actions_are_acked(self) -> None:
        foreign = [
            {"id": f"evt-appr-{i}", "event_type": "approval.decided", "payload_json": {}}
            for i in range(60)
        ]
        card = {"id": "evt-card", "event_type": "card.action", "payload_json": {"action": "tap"}}
        self.state.inbox_events = [*foreign, card, _sample_inbox_event("evt-chat", "msg-chat", "hi")]
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url, token=self.token, sleep_fn=lambda _: None
        )
        handled = adapter.poll_once(lambda ev: "ok")
        self.assertEqual(handled, 1)
        # card.action is acked; approval.decided belongs to the /outbox consumer and is not.
        self.assertEqual(self.state.acks, ["evt-card", "evt-chat"])

    def test_failed_ack_is_retried_instead_of_silently_deduplicated(self) -> None:
        self.state.inbox_events = [_sample_inbox_event("evt-1", "msg-1", "retry me")]
        self.state.fail_ack_times = 1
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url, token=self.token, sleep_fn=lambda _: None
        )
        calls: list[str] = []

        def handler(ev: Any) -> str:
            calls.append(ev.message_id)
            return "reply"

        self.assertEqual(adapter.poll_once(handler), 0)  # ack failed -> not processed
        self.assertEqual(self.state.acks, [])
        self.assertEqual(adapter.poll_once(handler), 1)  # retried, now acked
        self.assertEqual(self.state.acks, ["evt-1"])
        self.assertEqual(calls, ["msg-1", "msg-1"])
        # The reply carries a stable id so the hub dedupes the repeated post.
        ids = {p["body"]["client_message_id"] for p in self.state.outbound_posts}
        self.assertEqual(ids, {"reply:evt-1"})
        # Fully processed now: a further poll is deduplicated.
        self.assertEqual(adapter.poll_once(handler), 0)
        self.assertEqual(len(calls), 2)

    def test_standalone_send_reuses_client_message_id_across_retries(self) -> None:
        self.state.always_fail_outbound = True
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url, token=self.token, sleep_fn=lambda _: None
        )
        adapter.standalone_send("geral", "cron text")
        ids = {b["client_message_id"] for b in self.state.outbound_attempts}
        self.assertEqual(len(self.state.outbound_attempts), 3)
        self.assertEqual(len(ids), 1)
        self.assertTrue(ids.pop().startswith("standalone:"))
        explicit = adapter.standalone_send("geral", "cron text", client_message_id="cron:42")
        self.assertEqual(explicit["channel"], "failed")
        self.assertEqual(self.state.outbound_attempts[-1]["client_message_id"], "cron:42")

    def test_standalone_send_does_not_fall_back_on_client_errors(self) -> None:
        self.state.always_fail_outbound = True
        self.state.outbound_error_code = 401
        sleeps: list[float] = []
        adapter = PLUGIN.CareerHubPlatformAdapter(
            base_url=self.base_url,
            token=self.token,
            fallback_telegram_bot_token="tg-secret-token",
            fallback_telegram_chat_id="100000001",
            telegram_api_base=self.base_url,
            sleep_fn=sleeps.append,
        )
        result = adapter.standalone_send("geral", "bad token")
        self.assertFalse(result["delivered"])
        self.assertEqual(result["channel"], "failed")
        self.assertEqual(len(self.state.outbound_attempts), 1)
        self.assertEqual(sleeps, [])
        self.assertEqual(self.state.telegram_posts, [])

    def test_register_binds_platform_adapter_via_scoped_secrets(self) -> None:
        class DummyHermesCtx:
            def __init__(self, url: str, tok: str) -> None:
                self._vals = {
                    "CAREER_HUB_URL": url,
                    "CAREER_HUB_TOKEN": tok,
                    "CAREER_HUB_HOME_CHANNEL": "geral",
                }
                self.registered: dict[str, Any] = {}

            def get_scoped_secret(self, key: str) -> str | None:
                return self._vals.get(key)

            def register_platform(self, **kwargs: Any) -> None:
                self.registered = kwargs

        ctx = DummyHermesCtx(self.base_url, self.token)
        adapter = PLUGIN.register(ctx)
        self.assertEqual(ctx.registered["platform_id"], "career_hub")
        self.assertEqual(ctx.registered["cron_deliver_env_var"], "CAREER_HUB_HOME_CHANNEL")
        self.assertTrue(ctx.registered["credential_exclusive"])
        self.assertIs(ctx.registered["adapter"], adapter)

        res = ctx.registered["standalone_sender_fn"]("career_hub:geral", "Cron ok")
        self.assertTrue(res["delivered"])
        self.assertEqual(res["channel"], "career_hub")


if __name__ == "__main__":
    unittest.main()
