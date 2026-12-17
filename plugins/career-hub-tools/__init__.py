"""Hermes Agent tool plugin entrypoint for hermes-career-hub."""

from __future__ import annotations

import inspect
import os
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

REQUIRED_ENV = ["CAREER_HUB_URL", "CAREER_HUB_TOKEN"]


def _resolve_setting(ctx: Any, key: str) -> str | None:
    """Resolve scoped plugin config or secret from Hermes context before env fallback."""
    if ctx is not None:
        for method_name in ("get_scoped_secret", "get_secret", "get_config"):
            fn = getattr(ctx, method_name, None)
            if callable(fn):
                val = fn(key)
                if val:
                    return str(val)
        cfg = getattr(ctx, "config", None)
        if isinstance(cfg, dict) and cfg.get(key):
            return str(cfg[key])
    try:
        from agent.secret_scope import current_secret_scope

        scope = current_secret_scope()
        if isinstance(scope, dict) and scope.get(key):
            return str(scope[key])
    except ImportError:
        pass
    env_val = os.environ.get(key)
    return env_val if env_val else None


def register(ctx: Any) -> list[str]:
    """Register all career-hub tools with a Hermes plugin context."""

    def make_bound(handler: Any) -> Any:
        accepted_params = {
            name for name in inspect.signature(handler).parameters if name != "client"
        }

        def _wrapped(args: dict[str, Any] | None = None, **kwargs: Any) -> dict[str, Any]:
            # Resolve credentials lazily at call time so registration never fails before env injection.
            base_url = _resolve_setting(ctx, "CAREER_HUB_URL")
            token = _resolve_setting(ctx, "CAREER_HUB_TOKEN")
            client = CareerHubClient(base_url=base_url, token=token)
            if args is not None:
                if not isinstance(args, dict):
                    raise TypeError("tool args must be a dict when passed positionally")
                call_kwargs = {k: v for k, v in args.items() if k in accepted_params}
                for k, v in kwargs.items():
                    if k in accepted_params and k not in call_kwargs:
                        call_kwargs[k] = v
                return handler(client=client, **call_kwargs)
            return handler(client=client, **kwargs)

        _wrapped.__name__ = handler.__name__
        _wrapped.__doc__ = handler.__doc__
        return _wrapped

    registered: list[str] = []
    register_tool = getattr(ctx, "register_tool", None)
    for spec in TOOL_SPECS:
        schema = spec["schema"]
        bound = make_bound(spec["handler"])
        if callable(register_tool):
            register_tool(
                name=schema["name"],
                toolset="career_hub",
                schema=schema,
                handler=bound,
                requires_env=list(REQUIRED_ENV),
                description=schema["description"],
            )
        registered.append(schema["name"])
    return registered
