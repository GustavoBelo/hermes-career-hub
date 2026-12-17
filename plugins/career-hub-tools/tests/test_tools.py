"""Unit tests for the career-hub-tools Hermes plugin using a local mock HTTP server."""

from __future__ import annotations

import importlib.util
import json
import os
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from unittest import mock

# Load the hyphenated package directory cleanly as `career_hub_tools`.
PLUGIN_DIR = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "career_hub_tools",
    PLUGIN_DIR / "__init__.py",
    submodule_search_locations=[str(PLUGIN_DIR)],
)
assert SPEC is not None and SPEC.loader is not None
PLUGIN = importlib.util.module_from_spec(SPEC)
sys.modules["career_hub_tools"] = PLUGIN
SPEC.loader.exec_module(PLUGIN)


class _MockHubState:
    def __init__(self) -> None:
        self.requests: list[dict[str, Any]] = []
        self.next_status: int = 200
        self.next_body: dict[str, Any] = {"ok": True}


def _make_handler(state: _MockHubState) -> type[BaseHTTPRequestHandler]:
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def _handle(self) -> None:
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length).decode("utf-8") if length > 0 else ""
            body = json.loads(raw) if raw else None
            state.requests.append(
                {
                    "method": self.command,
                    "path": self.path,
                    "auth": self.headers.get("Authorization"),
                    "body": body,
                }
            )
            payload = json.dumps(state.next_body).encode("utf-8")
            self.send_response(state.next_status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def do_GET(self) -> None:
            self._handle()

        def do_POST(self) -> None:
            self._handle()

    return Handler


class CareerHubToolsTest(unittest.TestCase):
    def setUp(self) -> None:
        self.state = _MockHubState()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _make_handler(self.state))
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.base_url = f"http://127.0.0.1:{self.port}"
        self.token = "cht_test_token_alice"
        self.env_patch = mock.patch.dict(
            os.environ,
            {"CAREER_HUB_URL": self.base_url, "CAREER_HUB_TOKEN": self.token},
            clear=False,
        )
        self.env_patch.start()

    def tearDown(self) -> None:
        self.env_patch.stop()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)

    def test_hub_list_jobs(self) -> None:
        self.state.next_body = {"jobs": [{"id": "job-1", "company": "Acme"}]}
        res = PLUGIN.hub_list_jobs(stage="triaged", query="acme")
        self.assertEqual(res["jobs"][0]["id"], "job-1")
        req = self.state.requests[-1]
        self.assertEqual(req["method"], "GET")
        self.assertEqual(req["auth"], f"Bearer {self.token}")
        self.assertIn("/api/v1/jobs?", req["path"])
        self.assertIn("stage=triaged", req["path"])
        self.assertIn("q=acme", req["path"])

    def test_hub_upsert_job(self) -> None:
        self.state.next_status = 201
        self.state.next_body = {"job": {"id": "job-2", "company": "Acme", "title": "Staff Eng"}}
        res = PLUGIN.hub_upsert_job(
            company="Acme",
            title="Staff Eng",
            external_key="legacy:vagas/acme/_dossie.md",
            stage="triaged",
            score=91.5,
        )
        self.assertEqual(res["job"]["id"], "job-2")
        req = self.state.requests[-1]
        self.assertEqual(req["method"], "POST")
        self.assertEqual(req["path"], "/api/v1/jobs")
        self.assertEqual(req["body"]["external_key"], "legacy:vagas/acme/_dossie.md")
        self.assertEqual(req["body"]["score"], 91.5)

    def test_hub_move_stage(self) -> None:
        self.state.next_body = {"job": {"id": "job-2", "stage": "preparing"}}
        res = PLUGIN.hub_move_stage(job_id="job-2", stage="preparing", reason="approved gate 1")
        self.assertEqual(res["job"]["stage"], "preparing")
        req = self.state.requests[-1]
        self.assertEqual(req["path"], "/api/v1/jobs/job-2/stage")
        self.assertEqual(req["body"], {"stage": "preparing", "reason": "approved gate 1"})

    def test_hub_create_approval(self) -> None:
        self.state.next_status = 201
        self.state.next_body = {
            "approval": {"id": "app-1", "revision_id": "rev_1", "status": "pending"}
        }
        res = PLUGIN.hub_create_approval(
            job_id="job-2",
            gate="submit",
            revision_id="rev_1",
            payload={
                "summary": "Ready to submit",
                "cv": "cv.pdf",
                "letter": "Hello team",
                "form_answers": {"work_auth": "yes"},
            },
        )
        self.assertEqual(res["approval"]["revision_id"], "rev_1")
        req = self.state.requests[-1]
        self.assertEqual(req["path"], "/api/v1/approvals")
        self.assertEqual(req["body"]["gate"], "submit")
        self.assertEqual(req["body"]["payload_json"]["cv"], "cv.pdf")

    def test_hub_poll_and_ack_outbox(self) -> None:
        self.state.next_body = {"events": [{"id": "evt-1", "event_type": "approval.decided"}]}
        polled = PLUGIN.hub_poll_outbox(status="pending", limit=10)
        self.assertEqual(len(polled["events"]), 1)
        self.assertEqual(self.state.requests[-1]["path"], "/api/v1/outbox?status=pending&limit=10")

        self.state.next_body = {"event": {"id": "evt-1", "status": "acked"}}
        acked = PLUGIN.hub_ack_outbox(event_id="evt-1")
        self.assertEqual(acked["event"]["status"], "acked")
        self.assertEqual(self.state.requests[-1]["path"], "/api/v1/outbox/evt-1/ack")

    def test_hub_propose_and_update_schedule(self) -> None:
        self.state.next_status = 201
        self.state.next_body = {"schedule": {"id": "sch-1", "status": "proposed"}}
        proposed = PLUGIN.hub_propose_schedule(
            title="Technical Interview",
            proposed_start="2026-12-20T14:00:00Z",
            proposed_end="2026-12-20T15:00:00Z",
            timezone="America/Sao_Paulo",
            job_id="job-2",
        )
        self.assertEqual(proposed["schedule"]["id"], "sch-1")
        self.assertEqual(self.state.requests[-1]["path"], "/api/v1/schedules")

        self.state.next_status = 200
        self.state.next_body = {
            "schedule": {
                "id": "sch-1",
                "status": "confirmed",
                "calendar_agent_status": "booked",
            }
        }
        updated = PLUGIN.hub_update_schedule(
            schedule_id="sch-1",
            status="confirmed",
            calendar_agent_status="booked",
            external_event_id="cal_evt_123",
        )
        self.assertEqual(updated["schedule"]["status"], "confirmed")
        req = self.state.requests[-1]
        self.assertEqual(req["path"], "/api/v1/schedules/sch-1/status")
        self.assertEqual(req["body"]["external_event_id"], "cal_evt_123")

    def test_http_error_raises_career_hub_error(self) -> None:
        self.state.next_status = 409
        self.state.next_body = {"error": "conflict: revision_id mismatch"}
        with self.assertRaises(PLUGIN.CareerHubError) as ctx:
            PLUGIN.hub_ack_outbox(event_id="evt-conflict")
        self.assertEqual(ctx.exception.status_code, 409)
        self.assertIn("revision_id mismatch", str(ctx.exception))

    def test_timeout_and_os_errors_raise_career_hub_error(self) -> None:
        for exc in (TimeoutError("read timed out"), ConnectionResetError("reset by peer")):
            with mock.patch("urllib.request.urlopen", side_effect=exc):
                with self.assertRaises(PLUGIN.CareerHubError) as ctx:
                    PLUGIN.hub_poll_outbox()
            self.assertIn("connection failed", str(ctx.exception))

    def test_register_binds_all_eight_tools_with_strict_hermes_signature(self) -> None:
        class StrictHermesPluginContext:
            def __init__(self, config: dict[str, str] | None = None) -> None:
                self.config = config or {}
                self.tools: dict[str, dict[str, Any]] = {}

            def register_tool(
                self,
                name: str,
                toolset: str,
                schema: dict[str, Any],
                handler: Any,
                check_fn: Any = None,
                requires_env: list[str] | None = None,
                is_async: bool = False,
                description: str = "",
                emoji: str = "",
                override: bool = False,
            ) -> None:
                self.tools[name] = {
                    "name": name,
                    "toolset": toolset,
                    "schema": schema,
                    "handler": handler,
                    "check_fn": check_fn,
                    "requires_env": requires_env,
                    "is_async": is_async,
                    "description": description,
                    "emoji": emoji,
                    "override": override,
                }

        # Registration must succeed even before env/config is injected.
        with mock.patch.dict(os.environ, {}, clear=True):
            ctx = StrictHermesPluginContext()
            names = PLUGIN.register(ctx)
        self.assertEqual(
            names,
            [
                "hub_list_jobs",
                "hub_upsert_job",
                "hub_move_stage",
                "hub_create_approval",
                "hub_poll_outbox",
                "hub_ack_outbox",
                "hub_propose_schedule",
                "hub_update_schedule",
            ],
        )
        for tool_name in names:
            entry = ctx.tools[tool_name]
            self.assertEqual(entry["toolset"], "career_hub")
            self.assertEqual(entry["requires_env"], ["CAREER_HUB_URL", "CAREER_HUB_TOKEN"])
            self.assertEqual(entry["schema"]["name"], tool_name)
            self.assertEqual(entry["schema"]["parameters"]["type"], "object")
            self.assertIn("properties", entry["schema"]["parameters"])
            self.assertIn("required", entry["schema"]["parameters"])
            self.assertTrue(entry["description"])

        # Direct keyword invocation (backward-compatible) resolves env lazily at call time.
        self.state.next_body = {"jobs": []}
        list_fn = ctx.tools["hub_list_jobs"]["handler"]
        self.assertEqual(list_fn(), {"jobs": []})
        self.assertEqual(list_fn(stage="triaged"), {"jobs": []})
        self.assertIn("stage=triaged", self.state.requests[-1]["path"])

        # Hermes convention: positional args dict plus runtime kwargs.
        self.state.next_body = {"jobs": [{"id": "job-9"}]}
        res = list_fn({"stage": "applied", "query": "acme"}, task_id="task-1", session_id="s-1")
        self.assertEqual(res["jobs"][0]["id"], "job-9")
        self.assertIn("stage=applied", self.state.requests[-1]["path"])
        self.assertIn("q=acme", self.state.requests[-1]["path"])

    def test_plugin_manifest_omits_unsupported_tools_kind(self) -> None:
        manifest = (PLUGIN_DIR / "plugin.yaml").read_text(encoding="utf-8")
        self.assertNotIn("kind: tools", manifest)
        self.assertIn("provides_tools:", manifest)
        for spec in PLUGIN.TOOL_SPECS:
            self.assertIn(f"- {spec['name']}", manifest)


if __name__ == "__main__":
    unittest.main()
