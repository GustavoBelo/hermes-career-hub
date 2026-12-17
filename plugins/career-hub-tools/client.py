"""Thin stdlib HTTP client for hermes-career-hub API v1."""

from __future__ import annotations

import json
import os
import urllib.error
import urllib.parse
import urllib.request
from typing import Any


class CareerHubError(RuntimeError):
    """Raised when career-hub returns an HTTP or transport error."""

    def __init__(self, message: str, status_code: int | None = None, body: Any = None) -> None:
        super().__init__(message)
        self.status_code = status_code
        self.body = body


class CareerHubClient:
    """Minimal synchronous HTTP client backed by urllib.request."""

    def __init__(
        self,
        base_url: str | None = None,
        token: str | None = None,
        timeout: float = 10.0,
    ) -> None:
        resolved_url = (base_url or os.environ.get("CAREER_HUB_URL") or "").strip().rstrip("/")
        resolved_token = (token or os.environ.get("CAREER_HUB_TOKEN") or "").strip()
        if not resolved_url:
            raise ValueError("CAREER_HUB_URL must be configured")
        if not resolved_token:
            raise ValueError("CAREER_HUB_TOKEN must be configured")
        self.base_url = resolved_url
        self.token = resolved_token
        self.timeout = timeout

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
            "User-Agent": "career-hub-tools/0.1.0",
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
            raw_err = exc.read().decode("utf-8", errors="replace")
            parsed: Any = raw_err
            try:
                parsed = json.loads(raw_err)
            except json.JSONDecodeError:
                pass
            detail = parsed.get("error", raw_err) if isinstance(parsed, dict) else raw_err
            raise CareerHubError(
                f"career-hub HTTP {exc.code}: {detail}",
                status_code=exc.code,
                body=parsed,
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            # URLError wraps most failures, but a socket timeout while reading the body
            # surfaces as a bare TimeoutError/OSError and must not escape to the agent.
            reason = getattr(exc, "reason", exc)
            raise CareerHubError(f"career-hub connection failed: {reason}") from exc
