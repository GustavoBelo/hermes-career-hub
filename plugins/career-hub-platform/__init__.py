"""Hermes Agent `kind: platform` plugin entrypoint for hermes-career-hub."""

from __future__ import annotations

import os
from typing import Any

from .adapter import (
    DEFAULT_BACKOFF_SCHEDULE,
    CareerHubPlatformAdapter,
    MessageDeduplicator,
    MessageEvent,
)
from .client import PlatformHubClient, PlatformHubError, send_telegram_offline_fallback

__all__ = [
    "CareerHubPlatformAdapter",
    "DEFAULT_BACKOFF_SCHEDULE",
    "MessageDeduplicator",
    "MessageEvent",
    "PlatformHubClient",
    "PlatformHubError",
    "register",
    "send_telegram_offline_fallback",
]


def _resolve_setting(ctx: Any, key: str) -> str | None:
    """Resolves scoped plugin config/secret from Hermes context without bare env reads."""
    if ctx is None:
        return None
    for method_name in ("extra_or_secret", "get_scoped_secret", "get_secret", "get_config"):
        fn = getattr(ctx, method_name, None)
        if callable(fn):
            val = fn(key)
            if val:
                return str(val)
    cfg = getattr(ctx, "config", None)
    if isinstance(cfg, dict) and cfg.get(key):
        return str(cfg[key])
    return None


def register(ctx: Any) -> CareerHubPlatformAdapter | None:
    """Registers the career-hub platform adapter and standalone sender with Hermes."""
    base_url = _resolve_setting(ctx, "CAREER_HUB_URL") or os.environ.get("CAREER_HUB_URL") or ""
    token = _resolve_setting(ctx, "CAREER_HUB_TOKEN") or os.environ.get("CAREER_HUB_TOKEN") or ""
    if not base_url.strip():
        return None
    home_channel = (
        _resolve_setting(ctx, "CAREER_HUB_HOME_CHANNEL")
        or os.environ.get("CAREER_HUB_HOME_CHANNEL")
        or "geral"
    )
    tg_token = _resolve_setting(ctx, "FALLBACK_TELEGRAM_BOT_TOKEN") or os.environ.get(
        "FALLBACK_TELEGRAM_BOT_TOKEN"
    )
    tg_chat = _resolve_setting(ctx, "FALLBACK_TELEGRAM_CHAT_ID") or os.environ.get(
        "FALLBACK_TELEGRAM_CHAT_ID"
    )
    tg_api_base = (
        _resolve_setting(ctx, "FALLBACK_TELEGRAM_API_BASE")
        or os.environ.get("FALLBACK_TELEGRAM_API_BASE")
        or "https://api.telegram.org"
    )

    adapter = CareerHubPlatformAdapter(
        base_url=base_url,
        token=token,
        home_channel=home_channel,
        fallback_telegram_bot_token=tg_token,
        fallback_telegram_chat_id=tg_chat,
        telegram_api_base=tg_api_base,
    )

    register_platform = getattr(ctx, "register_platform", None)
    if callable(register_platform):
        register_platform(
            platform_id=adapter.platform_id,
            adapter=adapter,
            cron_deliver_env_var=adapter.cron_deliver_env_var,
            standalone_sender_fn=adapter.standalone_send,
            credential_exclusive=adapter.credential_exclusive,
        )
    return adapter
