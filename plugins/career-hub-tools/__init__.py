"""Hermes Agent tool plugin entrypoint for hermes-career-hub."""

from __future__ import annotations

from typing import Any

from .client import CareerHubClient, CareerHubError
from .tools import (
    TOOL_SPECS,
    hub_ack_outbox,
    hub_create_approval,
    hub_list_jobs,
    hub_move_stage,
    hub_poll_outbox,
    hub_propose_schedule,
    hub_update_schedule,
    hub_upsert_job,
)

__all__ = [
    "CareerHubClient",
    "CareerHubError",
    "TOOL_SPECS",
    "hub_list_jobs",
    "hub_upsert_job",
    "hub_move_stage",
    "hub_create_approval",
    "hub_poll_outbox",
    "hub_ack_outbox",
    "hub_propose_schedule",
    "hub_update_schedule",
    "register",
]


def _resolve_setting(ctx: Any, key: str) -> str | None:
    """Resolve scoped plugin config or secret from Hermes context before env fallback."""
    if ctx is None:
        return None
    for method_name in ("get_scoped_secret", "get_secret", "get_config"):
        fn = getattr(ctx, method_name, None)
        if callable(fn):
            val = fn(key)
            if val:
                return str(val)
    cfg = getattr(ctx, "config", None)
    if isinstance(cfg, dict) and cfg.get(key):
        return str(cfg[key])
    return None


def register(ctx: Any) -> list[str]:
    """Register all career-hub tools with a Hermes plugin context."""
    base_url = _resolve_setting(ctx, "CAREER_HUB_URL")
    token = _resolve_setting(ctx, "CAREER_HUB_TOKEN")

    def make_bound(handler: Any) -> Any:
        def _wrapped(**kwargs: Any) -> dict[str, Any]:
            client = CareerHubClient(base_url=base_url, token=token)
            return handler(client=client, **kwargs)

        _wrapped.__name__ = handler.__name__
        _wrapped.__doc__ = handler.__doc__
        return _wrapped

    registered: list[str] = []
    register_tool = getattr(ctx, "register_tool", None)
    for spec in TOOL_SPECS:
        bound = make_bound(spec["handler"])
        if callable(register_tool):
            register_tool(
                name=spec["name"],
                description=spec["description"],
                handler=bound,
            )
        registered.append(spec["name"])
    return registered
