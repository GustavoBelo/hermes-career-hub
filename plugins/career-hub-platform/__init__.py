"""Hermes Agent `kind: platform` plugin entrypoint for hermes-career-hub."""

from __future__ import annotations

import dataclasses
import os
from typing import Any

from .adapter import (
    DEFAULT_BACKOFF_SCHEDULE,
    CareerHubGatewayAdapter,
    CareerHubPlatformAdapter,
    MessageDeduplicator,
    MessageEvent,
)
from .client import PlatformHubClient, PlatformHubError, send_telegram_offline_fallback

__all__ = [
    "CareerHubGatewayAdapter",
    "CareerHubPlatformAdapter",
    "DEFAULT_BACKOFF_SCHEDULE",
    "MessageDeduplicator",
    "MessageEvent",
    "PlatformHubClient",
    "PlatformHubError",
    "register",
    "send_telegram_offline_fallback",
]

REQUIRED_ENV = ["CAREER_HUB_URL", "CAREER_HUB_TOKEN"]


def _resolve_setting(ctx: Any, key: str, pconfig: Any = None) -> str | None:
    """Resolve plugin config/secret from PlatformConfig, Hermes context, then env."""
    extra = getattr(pconfig, "extra", None)
    if isinstance(extra, dict) and extra.get(key):
        return str(extra[key]).strip()
    if isinstance(pconfig, dict) and pconfig.get(key):
        return str(pconfig[key]).strip()
    if ctx is not None:
        for method_name in ("extra_or_secret", "get_scoped_secret", "get_secret", "get_config"):
            fn = getattr(ctx, method_name, None)
            if callable(fn):
                val = fn(key)
                if val:
                    return str(val).strip()
        cfg = getattr(ctx, "config", None)
        if isinstance(cfg, dict) and cfg.get(key):
            return str(cfg[key]).strip()
    try:
        from agent.secret_scope import current_secret_scope

        scope = current_secret_scope()
        if isinstance(scope, dict) and scope.get(key):
            return str(scope[key]).strip()
    except ImportError:
        pass
    env_val = os.environ.get(key)
    return env_val.strip() if env_val else None


def _filter_platform_entry_kwargs(candidate_kwargs: dict[str, Any]) -> dict[str, Any]:
    """Filter optional PlatformEntry kwargs when Hermes gateway.platform_registry is importable."""
    try:
        from gateway.platform_registry import PlatformEntry

        if dataclasses.is_dataclass(PlatformEntry):
            valid_fields = {f.name for f in dataclasses.fields(PlatformEntry)}
            return {k: v for k, v in candidate_kwargs.items() if k in valid_fields}
    except ImportError:
        pass
    return dict(candidate_kwargs)


def register(ctx: Any) -> dict[str, Any]:
    """Unconditionally register the career-hub platform with Hermes."""

    def check_requirements() -> bool:
        return True

    def is_connected(*args: Any, **kwargs: Any) -> bool:
        pconfig = args[0] if args else kwargs.get("config") or kwargs.get("pconfig")
        url = _resolve_setting(ctx, "CAREER_HUB_URL", pconfig)
        token = _resolve_setting(ctx, "CAREER_HUB_TOKEN", pconfig)
        return bool(url and token)

    def adapter_factory(pconfig: Any = None) -> CareerHubGatewayAdapter:
        return CareerHubGatewayAdapter(pconfig, ctx=ctx)

    def standalone_send(
        target: str | None,
        content: str,
        *,
        priority: bool = True,
        client_message_id: str | None = None,
    ) -> dict[str, Any]:
        base_url = _resolve_setting(ctx, "CAREER_HUB_URL") or ""
        token = _resolve_setting(ctx, "CAREER_HUB_TOKEN") or ""
        home_channel = _resolve_setting(ctx, "CAREER_HUB_HOME_CHANNEL") or "geral"
        tg_token = _resolve_setting(ctx, "FALLBACK_TELEGRAM_BOT_TOKEN")
        tg_chat = _resolve_setting(ctx, "FALLBACK_TELEGRAM_CHAT_ID")
        tg_api_base = (
            _resolve_setting(ctx, "FALLBACK_TELEGRAM_API_BASE") or "https://api.telegram.org"
        )
        adapter = CareerHubPlatformAdapter(
            base_url=base_url,
            token=token,
            home_channel=home_channel,
            fallback_telegram_bot_token=tg_token,
            fallback_telegram_chat_id=tg_chat,
            telegram_api_base=tg_api_base,
        )
        return adapter.standalone_send(
            target,
            content,
            priority=priority,
            client_message_id=client_message_id,
        )

    def env_enablement() -> dict[str, Any] | None:
        url = _resolve_setting(ctx, "CAREER_HUB_URL")
        token = _resolve_setting(ctx, "CAREER_HUB_TOKEN")
        if not url or not token:
            return None
        return {
            "CAREER_HUB_URL": url,
            "CAREER_HUB_TOKEN": token,
            "CAREER_HUB_HOME_CHANNEL": _resolve_setting(ctx, "CAREER_HUB_HOME_CHANNEL") or "geral",
        }

    optional_entry_kwargs: dict[str, Any] = {
        "is_connected": is_connected,
        "env_enablement_fn": env_enablement,
        "trusted_inbound": True,
        "cron_deliver_env_var": CareerHubPlatformAdapter.cron_deliver_env_var,
        "standalone_sender_fn": standalone_send,
        "credential_exclusive": CareerHubPlatformAdapter.credential_exclusive,
    }
    entry_kwargs = _filter_platform_entry_kwargs(optional_entry_kwargs)

    register_platform = getattr(ctx, "register_platform", None)
    if callable(register_platform):
        register_platform(
            name="career_hub",
            label="Career Hub",
            adapter_factory=adapter_factory,
            check_fn=check_requirements,
            required_env=list(REQUIRED_ENV),
            install_hint="Set CAREER_HUB_URL and CAREER_HUB_TOKEN to connect to hermes-career-hub.",
            **entry_kwargs,
        )

    return {
        "name": "career_hub",
        "label": "Career Hub",
        "adapter_factory": adapter_factory,
        "check_fn": check_requirements,
        "is_connected": is_connected,
        "standalone_sender_fn": standalone_send,
    }
