"""Thin stdlib HTTP & SSE client for the hermes-career-hub platform API."""

from __future__ import annotations

import json
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Iterator
from typing import Any


class PlatformHubError(RuntimeError):
    """Raised when career-hub returns an HTTP or transport error."""

    def __init__(self, message: str, status_code: int | None = None, body: Any = None) -> None:
        super().__init__(message)
        self.status_code = status_code
        self.body = body


class PlatformHubClient:
    """Minimal stdlib HTTP/SSE client with short timeouts to avoid blocking the gateway."""

    def __init__(
        self,
        base_url: str,
        token: str,
        *,
        timeout: float = 10.0,
        stream_timeout: float = 30.0,
    ) -> None:
        resolved_url = base_url.strip().rstrip("/")
        resolved_token = token.strip()
        if not resolved_url:
            raise ValueError("CAREER_HUB_URL must be configured")
        if not resolved_token:
            raise ValueError("CAREER_HUB_TOKEN must be configured")
        self.base_url = resolved_url
        self.token = resolved_token
        self.timeout = timeout
        self.stream_timeout = stream_timeout

    def request(
        self,
        method: str,
        path: str,
        *,
        params: dict[str, Any] | None = None,
        payload: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        url = f"{self.base_url}{path}"
        if params:
            clean = {k: str(v) for k, v in params.items() if v is not None and str(v) != ""}
            if clean:
                url = f"{url}?{urllib.parse.urlencode(clean)}"

        headers = {
            "Authorization": f"Bearer {self.token}",
            "Accept": "application/json",
            "User-Agent": "career-hub-platform/0.1.0",
        }
        data: bytes | None = None
        if payload is not None:
            data = json.dumps(payload).encode("utf-8")
            headers["Content-Type"] = "application/json"

        req = urllib.request.Request(url, data=data, headers=headers, method=method.upper())
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                raw = resp.read().decode("utf-8")
                if not raw.strip():
                    return {}
                return json.loads(raw)
        except urllib.error.HTTPError as exc:
            try:
                raw_err = exc.read().decode("utf-8", errors="replace")
            finally:
                exc.close()
            parsed: Any = raw_err
            try:
                parsed = json.loads(raw_err)
            except json.JSONDecodeError:
                pass
            detail = parsed.get("error", raw_err) if isinstance(parsed, dict) else raw_err
            raise PlatformHubError(
                f"career-hub HTTP {exc.code}: {detail}",
                status_code=exc.code,
                body=parsed,
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            raise PlatformHubError(f"career-hub connection failed: {exc}") from exc

    def poll_inbox(self, *, limit: int = 50) -> list[dict[str, Any]]:
        data = self.request("GET", "/api/v1/platform/inbox", params={"limit": limit})
        events = data.get("events", [])
        return events if isinstance(events, list) else []

    def ack_inbox(self, event_id: str) -> dict[str, Any]:
        return self.request("POST", f"/api/v1/platform/inbox/{event_id}/ack")

    def _build_outbound_payload(
        self,
        *,
        content: str,
        thread_id: str | None = None,
        channel: str | None = None,
        job_id: str | None = None,
        content_type: str = "text",
        metadata_json: dict[str, Any] | None = None,
        card: dict[str, Any] | None = None,
        reply_to_message_id: str | None = None,
        client_message_id: str | None = None,
        priority: bool = False,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "content": content,
            "content_type": content_type,
            "priority": priority,
        }
        if thread_id:
            payload["thread_id"] = thread_id
        if channel:
            payload["channel"] = channel
        if job_id:
            payload["job_id"] = job_id
        if metadata_json is not None:
            payload["metadata_json"] = metadata_json
        if card is not None:
            payload["card"] = card
        if reply_to_message_id:
            payload["reply_to_message_id"] = reply_to_message_id
        if client_message_id:
            payload["client_message_id"] = client_message_id
        return payload

    def post_outbound(
        self,
        *,
        content: str,
        thread_id: str | None = None,
        channel: str | None = None,
        job_id: str | None = None,
        content_type: str = "text",
        metadata_json: dict[str, Any] | None = None,
        card: dict[str, Any] | None = None,
        reply_to_message_id: str | None = None,
        client_message_id: str | None = None,
        priority: bool = False,
    ) -> dict[str, Any]:
        payload = self._build_outbound_payload(
            content=content,
            thread_id=thread_id,
            channel=channel,
            job_id=job_id,
            content_type=content_type,
            metadata_json=metadata_json,
            card=card,
            reply_to_message_id=reply_to_message_id,
            client_message_id=client_message_id,
            priority=priority,
        )
        return self.request("POST", "/api/v1/platform/outbound", payload=payload)

    def post_agent_reply(
        self,
        *,
        content: str,
        thread_id: str | None = None,
        channel: str | None = None,
        job_id: str | None = None,
        content_type: str = "text",
        metadata_json: dict[str, Any] | None = None,
        card: dict[str, Any] | None = None,
        reply_to_message_id: str | None = None,
        client_message_id: str | None = None,
        priority: bool = False,
    ) -> dict[str, Any]:
        payload = self._build_outbound_payload(
            content=content,
            thread_id=thread_id,
            channel=channel,
            job_id=job_id,
            content_type=content_type,
            metadata_json=metadata_json,
            card=card,
            reply_to_message_id=reply_to_message_id,
            client_message_id=client_message_id,
            priority=priority,
        )
        return self.request("POST", "/api/v1/chat/agent-reply", payload=payload)

    def stream_inbox(self) -> Iterator[tuple[str, dict[str, Any]]]:
        """Yields `(event_name, json_data)` pairs from `GET /api/v1/platform/stream`."""
        url = f"{self.base_url}/api/v1/platform/stream"
        headers = {
            "Authorization": f"Bearer {self.token}",
            "Accept": "text/event-stream",
            "User-Agent": "career-hub-platform/0.1.0",
        }
        req = urllib.request.Request(url, headers=headers, method="GET")
        try:
            with urllib.request.urlopen(req, timeout=self.stream_timeout) as resp:
                event_name = "message"
                data_lines: list[str] = []
                for raw_line in resp:
                    line = raw_line.decode("utf-8", errors="replace").rstrip("\r\n")
                    if not line:
                        if data_lines:
                            joined = "\n".join(data_lines)
                            try:
                                parsed = json.loads(joined)
                            except json.JSONDecodeError:
                                parsed = {"raw": joined}
                            yield (event_name, parsed)
                        event_name = "message"
                        data_lines = []
                        continue
                    if line.startswith(":"):
                        continue
                    if line.startswith("event:"):
                        event_name = line[6:].strip() or "message"
                    elif line.startswith("data:"):
                        data_lines.append(line[5:].lstrip(" "))
        except urllib.error.HTTPError as exc:
            exc.close()
            raise PlatformHubError(
                f"career-hub SSE HTTP {exc.code}", status_code=exc.code
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            raise PlatformHubError(f"career-hub SSE connection failed: {exc}") from exc


def send_telegram_offline_fallback(
    *,
    bot_token: str,
    chat_id: str,
    text: str,
    api_base: str = "https://api.telegram.org",
    timeout: float = 5.0,
) -> bool:
    """Direct Telegram Bot API fallback used only when career-hub is offline (Spec 5.2 #2)."""
    clean_token = bot_token.strip()
    clean_chat = chat_id.strip()
    if not clean_token or not clean_chat:
        return False
    url = f"{api_base.rstrip('/')}/bot{clean_token}/sendMessage"
    body = json.dumps(
        {
            "chat_id": clean_chat,
            "text": f"[Fallback: Hub offline]\n{text}",
            "disable_web_page_preview": True,
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=body,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return 200 <= resp.status < 300
    except Exception:
        return False
