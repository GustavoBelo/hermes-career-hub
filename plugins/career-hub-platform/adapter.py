"""Hermes Agent `kind: platform` adapter for hermes-career-hub.

Designed for strict failure containment (Spec 2.3): hub downtime, transient
HTTP errors, or handler exceptions are logged and backed off without ever
crashing the Hermes gateway or impacting sibling agent profiles.
"""

from __future__ import annotations

import asyncio
import inspect
import logging
import os
import threading
import uuid
import time
from collections import OrderedDict
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
from typing import Any

from .client import PlatformHubClient, PlatformHubError, send_telegram_offline_fallback

try:
    from gateway.platforms.base import BasePlatformAdapter as _HermesBasePlatformAdapter
except ImportError:
    _HermesBasePlatformAdapter = None  # type: ignore[assignment]

LOGGER = logging.getLogger("career_hub_platform")

# Spec 2.3 exponential backoff schedule in seconds.
DEFAULT_BACKOFF_SCHEDULE: tuple[float, ...] = (1.0, 2.0, 5.0, 15.0, 30.0)


@dataclass(frozen=True)
class MessageEvent:
    """Normalized inbound chat message delivered to the Hermes agent callback."""

    event_id: str
    message_id: str
    thread_id: str
    channel: str
    sender_actor: str
    content: str
    content_type: str = "text"
    job_id: str | None = None
    voice_note_id: str | None = None
    metadata: dict[str, Any] = field(default_factory=dict)


class MessageDeduplicator:
    """Bounded in-memory deduplicator preventing double handling across reconnects."""

    def __init__(self, *, max_entries: int = 2048, ttl_secs: float = 3600.0) -> None:
        self.max_entries = max(1, max_entries)
        self.ttl_secs = max(1.0, ttl_secs)
        self._seen: OrderedDict[str, float] = OrderedDict()

    def is_seen(self, key: str, now: float | None = None) -> bool:
        """Read-only check: True if `key` was already recorded within TTL."""
        ts = time.monotonic() if now is None else now
        self._evict_expired(ts)
        return key in self._seen

    def record(self, key: str, now: float | None = None) -> None:
        """Marks `key` as fully processed. Call only after handling and ack succeeded."""
        ts = time.monotonic() if now is None else now
        self._evict_expired(ts)
        self._seen[key] = ts
        self._seen.move_to_end(key)
        while len(self._seen) > self.max_entries:
            self._seen.popitem(last=False)

    def seen_or_record(self, key: str, now: float | None = None) -> bool:
        """Returns True if `key` was already seen within TTL; otherwise records it."""
        ts = time.monotonic() if now is None else now
        self._evict_expired(ts)
        if key in self._seen:
            self._seen.move_to_end(key)
            return True
        self._seen[key] = ts
        while len(self._seen) > self.max_entries:
            self._seen.popitem(last=False)
        return False

    def _evict_expired(self, now: float) -> None:
        cutoff = now - self.ttl_secs
        while self._seen:
            _, ts = next(iter(self._seen.items()))
            if ts < cutoff:
                self._seen.popitem(last=False)
            else:
                break


class CareerHubPlatformAdapter:
    """Thin Hermes platform adapter supporting polling, SSE streaming, cards, and crons."""

    platform_id: str = "career_hub"
    max_message_length: int = 0
    cron_deliver_env_var: str = "CAREER_HUB_HOME_CHANNEL"
    credential_exclusive: bool = True

    def __init__(
        self,
        *,
        base_url: str,
        token: str,
        home_channel: str = "geral",
        fallback_telegram_bot_token: str | None = None,
        fallback_telegram_chat_id: str | None = None,
        telegram_api_base: str = "https://api.telegram.org",
        backoff_schedule: Sequence[float] = DEFAULT_BACKOFF_SCHEDULE,
        sleep_fn: Callable[[float], None] = time.sleep,
        timeout: float = 10.0,
        stream_timeout: float = 30.0,
    ) -> None:
        self.client = PlatformHubClient(
            base_url=base_url,
            token=token,
            timeout=timeout,
            stream_timeout=stream_timeout,
        )
        self.home_channel = home_channel.strip() or "geral"
        self.fallback_telegram_bot_token = (fallback_telegram_bot_token or "").strip() or None
        self.fallback_telegram_chat_id = (fallback_telegram_chat_id or "").strip() or None
        self.telegram_api_base = telegram_api_base
        self.backoff_schedule = tuple(backoff_schedule) or DEFAULT_BACKOFF_SCHEDULE
        self._sleep = sleep_fn
        self.deduplicator = MessageDeduplicator()
        self._stop_event = threading.Event()
        self._consecutive_failures = 0

    def stop(self) -> None:
        self._stop_event.set()

    def _next_backoff(self) -> float:
        idx = min(self._consecutive_failures, len(self.backoff_schedule) - 1)
        self._consecutive_failures += 1
        return self.backoff_schedule[idx]

    def _reset_backoff(self) -> None:
        self._consecutive_failures = 0

    def _parse_inbox_event(self, raw_event: dict[str, Any]) -> MessageEvent | None:
        if raw_event.get("event_type") != "chat.user_message":
            return None
        payload = raw_event.get("payload_json")
        if not isinstance(payload, dict):
            return None
        event_id = str(raw_event.get("id") or "")
        message_id = str(payload.get("message_id") or raw_event.get("entity_id") or "")
        thread_id = str(payload.get("thread_id") or "")
        if not event_id or not thread_id:
            return None
        channel = str(payload.get("thread_slug") or thread_id)
        meta = payload.get("metadata")
        return MessageEvent(
            event_id=event_id,
            message_id=message_id,
            thread_id=thread_id,
            channel=channel,
            sender_actor=str(payload.get("sender_actor") or "user"),
            content=str(payload.get("content") or ""),
            content_type=str(payload.get("content_type") or "text"),
            job_id=payload.get("job_id"),
            voice_note_id=payload.get("voice_note_id"),
            metadata=meta if isinstance(meta, dict) else {},
        )

    def handle_inbox_event(
        self,
        raw_event: dict[str, Any],
        message_handler: Callable[[MessageEvent], str | dict[str, Any] | None],
    ) -> bool:
        """Processes a single inbox event safely without letting exceptions escape."""
        event_id = str(raw_event.get("id") or "")
        event_type = raw_event.get("event_type")

        if event_type == "card.action":
            # Card taps have no handler yet; ack them so they never pile up in the inbox.
            LOGGER.info("Acking card.action inbox event %s (no handler registered)", event_id)
            self._ack_quietly(event_id)
            return False

        msg = self._parse_inbox_event(raw_event)
        if msg is None:
            # Not ours (another consumer owns it, e.g. approval.decided on /outbox): never ack.
            LOGGER.debug("Ignoring inbox event %s of type %r", event_id, event_type)
            return False

        dedupe_key = msg.message_id or msg.event_id
        if self.deduplicator.is_seen(dedupe_key):
            self._ack_quietly(event_id)
            return False

        try:
            reply = message_handler(msg)
        except Exception as exc:
            LOGGER.exception("Hermes message handler failed for event %s: %s", event_id, exc)
            return False

        try:
            if isinstance(reply, str) and reply.strip():
                self.post_reply(
                    thread_id=msg.thread_id,
                    content=reply,
                    reply_to_message_id=msg.message_id,
                    client_message_id=f"reply:{msg.event_id}",
                )
            elif isinstance(reply, dict) and reply.get("content"):
                self.post_reply(
                    thread_id=msg.thread_id,
                    content=str(reply["content"]),
                    content_type=str(reply.get("content_type") or "text"),
                    metadata_json=reply.get("metadata_json"),
                    card=reply.get("card"),
                    reply_to_message_id=msg.message_id,
                    client_message_id=f"reply:{msg.event_id}",
                    priority=bool(reply.get("priority", False)),
                )
            self.client.ack_inbox(event_id)
        except PlatformHubError as exc:
            LOGGER.warning("Failed to post reply or ack event %s: %s", event_id, exc)
            return False

        # Recorded only after the reply and ack succeeded, so a transient failure retries.
        self.deduplicator.record(dedupe_key)
        return True

    def _ack_quietly(self, event_id: str) -> None:
        try:
            self.client.ack_inbox(event_id)
        except PlatformHubError as exc:
            LOGGER.warning("Failed to ack inbox event %s: %s", event_id, exc)

    def poll_once(
        self,
        message_handler: Callable[[MessageEvent], str | dict[str, Any] | None],
        *,
        limit: int = 50,
    ) -> int:
        """Polls pending user messages once, returning number of handled messages."""
        try:
            events = self.client.poll_inbox(limit=limit)
            self._reset_backoff()
        except PlatformHubError as exc:
            delay = self._next_backoff()
            LOGGER.warning("Hub poll failed (%s); backing off %.1fs", exc, delay)
            self._sleep(delay)
            return 0
        except Exception as exc:
            delay = self._next_backoff()
            LOGGER.exception("Unexpected error during hub poll (%s); backing off %.1fs", exc, delay)
            self._sleep(delay)
            return 0

        handled = 0
        for ev in events:
            if isinstance(ev, dict) and self.handle_inbox_event(ev, message_handler):
                handled += 1
        return handled

    def stream_once(
        self,
        message_handler: Callable[[MessageEvent], str | dict[str, Any] | None],
        *,
        max_events: int | None = None,
    ) -> int:
        """Consumes SSE events from `/api/v1/platform/stream` with crash containment."""
        handled = 0
        try:
            for event_name, data in self.client.stream_inbox():
                if self._stop_event.is_set():
                    break
                self._reset_backoff()
                if event_name == "platform.inbox" and isinstance(data, dict):
                    raw_ev = data.get("event")
                    if isinstance(raw_ev, dict) and self.handle_inbox_event(raw_ev, message_handler):
                        handled += 1
                        if max_events is not None and handled >= max_events:
                            break
        except PlatformHubError as exc:
            delay = self._next_backoff()
            LOGGER.warning("Hub SSE stream interrupted (%s); backing off %.1fs", exc, delay)
            self._sleep(delay)
        except Exception as exc:
            delay = self._next_backoff()
            LOGGER.exception("Unexpected error in SSE stream (%s); backing off %.1fs", exc, delay)
            self._sleep(delay)
        return handled

    def run_poll_loop(
        self,
        message_handler: Callable[[MessageEvent], str | dict[str, Any] | None],
        *,
        poll_interval: float = 2.0,
        max_iterations: int | None = None,
    ) -> int:
        """Continuous resilient polling loop; never raises uncaught exceptions."""
        total_handled = 0
        iterations = 0
        while not self._stop_event.is_set():
            if max_iterations is not None and iterations >= max_iterations:
                break
            iterations += 1
            before_failures = self._consecutive_failures
            total_handled += self.poll_once(message_handler)
            if self._consecutive_failures == 0 and before_failures == 0:
                if max_iterations is None or iterations < max_iterations:
                    self._sleep(poll_interval)
        return total_handled

    def post_reply(
        self,
        *,
        content: str,
        thread_id: str | None = None,
        channel: str | None = None,
        content_type: str = "text",
        metadata_json: dict[str, Any] | None = None,
        card: dict[str, Any] | None = None,
        reply_to_message_id: str | None = None,
        client_message_id: str | None = None,
        priority: bool = False,
    ) -> dict[str, Any]:
        """Posts an agent reply with bounded exponential backoff retries."""
        last_err: Exception | None = None
        for attempt in range(3):
            try:
                return self.client.post_outbound(
                    content=content,
                    thread_id=thread_id,
                    channel=channel,
                    content_type=content_type,
                    metadata_json=metadata_json,
                    card=card,
                    reply_to_message_id=reply_to_message_id,
                    client_message_id=client_message_id,
                    priority=priority,
                )
            except PlatformHubError as exc:
                last_err = exc
                if exc.status_code is not None and 400 <= exc.status_code < 500:
                    raise
                if attempt < 2:
                    self._sleep(self.backoff_schedule[min(attempt, len(self.backoff_schedule) - 1)])
        assert last_err is not None
        raise last_err

    def send_exec_approval_prompt(
        self,
        *,
        thread_id: str,
        prompt: str,
        command: str,
        approval_id: str,
    ) -> dict[str, Any]:
        return self.post_reply(
            thread_id=thread_id,
            content=prompt,
            content_type="card",
            card={
                "kind": "exec_approval",
                "approval_id": approval_id,
                "command": command,
                "actions": ["approve", "deny"],
            },
            priority=True,
        )

    def send_slash_confirm(
        self,
        *,
        thread_id: str,
        prompt: str,
        action_id: str,
    ) -> dict[str, Any]:
        return self.post_reply(
            thread_id=thread_id,
            content=prompt,
            content_type="card",
            card={"kind": "slash_confirm", "action_id": action_id, "actions": ["confirm", "cancel"]},
            priority=True,
        )

    def send_clarify(
        self,
        *,
        thread_id: str,
        question: str,
        choices: Sequence[str],
        clarify_id: str,
    ) -> dict[str, Any]:
        return self.post_reply(
            thread_id=thread_id,
            content=question,
            content_type="card",
            card={"kind": "clarify", "clarify_id": clarify_id, "choices": list(choices)},
            priority=True,
        )

    def send_choice_picker(
        self,
        *,
        thread_id: str,
        prompt: str,
        choices: Sequence[str],
        picker_id: str,
    ) -> dict[str, Any]:
        return self.post_reply(
            thread_id=thread_id,
            content=prompt,
            content_type="card",
            card={"kind": "choice_picker", "picker_id": picker_id, "choices": list(choices)},
            priority=True,
        )

    def standalone_send(
        self,
        target: str | None,
        content: str,
        *,
        priority: bool = True,
        client_message_id: str | None = None,
    ) -> dict[str, Any]:
        """Standalone sender for `hermes cron run` / `hermes send` (Spec 2.3 & 5.2 #2).

        Retries 3 short attempts against the local Hub; if the Hub is unreachable,
        falls back directly to Telegram Bot API with `[Fallback: Hub offline]`.
        Client errors (4xx such as bad auth) are not outages and never fall back.
        """
        channel = (target or self.home_channel).strip() or self.home_channel
        if channel.startswith("career_hub:"):
            channel = channel.split(":", 1)[1] or self.home_channel
        # One id per call, reused by every retry, so a lost response cannot post twice.
        message_id = client_message_id or f"standalone:{uuid.uuid4().hex}"

        last_err: str | None = None
        for attempt in range(3):
            try:
                res = self.client.post_outbound(
                    channel=channel,
                    content=content,
                    priority=priority,
                    client_message_id=message_id,
                )
                return {"delivered": True, "channel": "career_hub", "response": res}
            except PlatformHubError as exc:
                last_err = str(exc)
                code = exc.status_code
                if code is not None and 400 <= code < 500 and code not in (408, 429):
                    LOGGER.warning("Hub rejected standalone send (%s); not falling back", exc)
                    return {"delivered": False, "channel": "failed", "error": last_err}
                if attempt < 2:
                    self._sleep(self.backoff_schedule[min(attempt, len(self.backoff_schedule) - 1)])

        fallback_ok = False
        if self.fallback_telegram_bot_token and self.fallback_telegram_chat_id:
            fallback_ok = send_telegram_offline_fallback(
                bot_token=self.fallback_telegram_bot_token,
                chat_id=self.fallback_telegram_chat_id,
                text=content,
                api_base=self.telegram_api_base,
            )
        LOGGER.warning(
            "Hub unreachable after 3 attempts (%s); telegram_fallback=%s",
            last_err,
            fallback_ok,
        )
        return {
            "delivered": fallback_ok,
            "channel": "telegram_fallback" if fallback_ok else "failed",
            "error": last_err,
        }


def _resolve_from_ctx(ctx: Any, key: str) -> str | None:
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


def _resolve_pconfig_setting(pconfig: Any, ctx: Any, key: str, default: str = "") -> str:
    extra = getattr(pconfig, "extra", None)
    if isinstance(extra, dict) and extra.get(key):
        return str(extra[key]).strip()
    if isinstance(pconfig, dict) and pconfig.get(key):
        return str(pconfig[key]).strip()
    from_ctx = _resolve_from_ctx(ctx, key)
    if from_ctx:
        return from_ctx.strip()
    try:
        from agent.secret_scope import current_secret_scope

        scope = current_secret_scope()
        if isinstance(scope, dict) and scope.get(key):
            return str(scope[key]).strip()
    except ImportError:
        pass
    from_env = os.environ.get(key)
    if from_env:
        return from_env.strip()
    return default


def _build_hermes_message_event(
    *,
    text: str,
    source: Any,
    message_id: str,
    raw_message: dict[str, Any],
) -> Any:
    try:
        from gateway.platforms.base import MessageEvent as HermesMessageEvent
    except ImportError:
        HermesMessageEvent = None

    if HermesMessageEvent is None:
        return {
            "text": text,
            "source": source,
            "message_id": message_id,
            "raw_message": raw_message,
        }

    message_type: Any = "text"
    try:
        from gateway.platforms.base import MessageType as HermesMessageType

        message_type = getattr(HermesMessageType, "TEXT", "text")
    except ImportError:
        pass

    candidate_kwargs: dict[str, Any] = {
        "text": text,
        "message_type": message_type,
        "source": source,
        "message_id": message_id,
        "raw_message": raw_message,
    }
    try:
        params = inspect.signature(HermesMessageEvent).parameters
        has_var_kw = any(p.kind == inspect.Parameter.VAR_KEYWORD for p in params.values())
        if not has_var_kw:
            candidate_kwargs = {k: v for k, v in candidate_kwargs.items() if k in params}
    except (TypeError, ValueError):
        pass
    return HermesMessageEvent(**candidate_kwargs)


def _build_send_result(*, success: bool, message_id: str | None = None, error: str | None = None) -> Any:
    try:
        from gateway.platforms.base import SendResult as HermesSendResult
    except ImportError:
        HermesSendResult = None

    if HermesSendResult is not None:
        candidate_kwargs: dict[str, Any] = {"success": success}
        if message_id is not None:
            candidate_kwargs["message_id"] = message_id
        if error is not None:
            candidate_kwargs["error"] = error
        try:
            params = inspect.signature(HermesSendResult).parameters
            has_var_kw = any(p.kind == inspect.Parameter.VAR_KEYWORD for p in params.values())
            if not has_var_kw:
                candidate_kwargs = {k: v for k, v in candidate_kwargs.items() if k in params}
        except (TypeError, ValueError):
            pass
        return HermesSendResult(**candidate_kwargs)

    res: dict[str, Any] = {"success": success, "message_id": message_id}
    if error is not None:
        res["error"] = error
    return res


def _resolve_hermes_platform_enum() -> Any:
    try:
        from gateway.config import Platform

        attr = getattr(Platform, "CAREER_HUB", None)
        if attr is not None:
            return attr
        try:
            return Platform("career_hub")
        except Exception:
            return "career_hub"
    except ImportError:
        return "career_hub"


if _HermesBasePlatformAdapter is not None:
    _GatewayAdapterBase: type[Any] = _HermesBasePlatformAdapter
else:

    class _GatewayAdapterBase:  # type: ignore[no-redef]
        """Fallback base when Hermes gateway package is not installed (e.g. unit tests)."""

        def __init__(self, config: Any = None, platform: Any = "career_hub") -> None:
            self.config = config
            self.platform = platform
            self._message_handler: Callable[[Any], Any] | None = None
            self._running = False

        def set_message_handler(self, handler: Callable[[Any], Any]) -> None:
            self._message_handler = handler

        def build_source(
            self,
            *,
            chat_id: str,
            chat_name: str = "",
            chat_type: str = "dm",
            user_id: str = "",
            user_name: str = "",
            **kwargs: Any,
        ) -> dict[str, Any]:
            return {
                "platform": self.platform,
                "chat_id": chat_id,
                "chat_name": chat_name,
                "chat_type": chat_type,
                "user_id": user_id,
                "user_name": user_name,
                **kwargs,
            }

        async def handle_message(self, event: Any) -> Any:
            if self._message_handler is not None:
                res = self._message_handler(event)
                if inspect.isawaitable(res):
                    return await res
                return res
            return None


class CareerHubGatewayAdapter(_GatewayAdapterBase):
    """Async Hermes gateway adapter returned by `register_platform`'s `adapter_factory`."""

    platform_id: str = "career_hub"
    cron_deliver_env_var: str = "CAREER_HUB_HOME_CHANNEL"
    credential_exclusive: bool = True

    def __init__(
        self,
        pconfig: Any = None,
        *,
        ctx: Any = None,
        poll_interval: float | None = None,
        backoff_schedule: Sequence[float] = DEFAULT_BACKOFF_SCHEDULE,
    ) -> None:
        super().__init__(pconfig, _resolve_hermes_platform_enum())
        self._pconfig = pconfig
        self._ctx = ctx
        self.base_url = _resolve_pconfig_setting(pconfig, ctx, "CAREER_HUB_URL")
        self.token = _resolve_pconfig_setting(pconfig, ctx, "CAREER_HUB_TOKEN")
        self.home_channel = _resolve_pconfig_setting(
            pconfig, ctx, "CAREER_HUB_HOME_CHANNEL", default="geral"
        )
        raw_interval = (
            poll_interval
            if poll_interval is not None
            else _resolve_pconfig_setting(pconfig, ctx, "CAREER_HUB_POLL_INTERVAL", default="2.0")
        )
        try:
            self.poll_interval = max(0.01, float(raw_interval))
        except (TypeError, ValueError):
            self.poll_interval = 2.0
        self.backoff_schedule = tuple(backoff_schedule) or DEFAULT_BACKOFF_SCHEDULE
        self.deduplicator = MessageDeduplicator()
        self._poll_task: asyncio.Task[None] | None = None
        self._running = False
        self._consecutive_failures = 0
        self._client: PlatformHubClient | None = None

    def _get_client(self) -> PlatformHubClient:
        if self._client is None:
            url = self.base_url or _resolve_pconfig_setting(self._pconfig, self._ctx, "CAREER_HUB_URL")
            token = self.token or _resolve_pconfig_setting(
                self._pconfig, self._ctx, "CAREER_HUB_TOKEN"
            )
            self.base_url = url
            self.token = token
            self._client = PlatformHubClient(base_url=url, token=token)
        return self._client

    def _next_backoff(self) -> float:
        idx = min(self._consecutive_failures, len(self.backoff_schedule) - 1)
        self._consecutive_failures += 1
        return self.backoff_schedule[idx]

    async def connect(self, *, is_reconnect: bool = False) -> bool:
        try:
            self._get_client()
        except ValueError as exc:
            LOGGER.warning("Cannot connect career_hub gateway adapter: %s", exc)
            return False

        if self._poll_task is not None and not self._poll_task.done():
            return True

        self._running = True
        self._consecutive_failures = 0
        self._poll_task = asyncio.create_task(self._poll_loop())
        return True

    async def disconnect(self) -> None:
        self._running = False
        task = self._poll_task
        self._poll_task = None
        if task is not None:
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass

    async def get_chat_info(self, chat_id: str) -> dict[str, Any]:
        return {"name": chat_id, "type": "dm"}

    async def _process_inbox_event(self, raw_event: dict[str, Any]) -> bool:
        event_id = str(raw_event.get("id") or "")
        event_type = raw_event.get("event_type")
        client = self._get_client()

        if event_type == "card.action":
            if event_id:
                try:
                    await asyncio.to_thread(client.ack_inbox, event_id)
                except PlatformHubError as exc:
                    LOGGER.warning("Failed to ack card.action %s: %s", event_id, exc)
            return False

        if event_type != "chat.user_message":
            return False

        payload = raw_event.get("payload_json")
        if not isinstance(payload, dict):
            return False

        thread_id = str(payload.get("thread_id") or "")
        if not event_id or not thread_id:
            return False

        message_id = str(payload.get("message_id") or raw_event.get("entity_id") or event_id)
        user_id = str(payload.get("sender_actor") or "user")
        content = str(payload.get("content") or "")

        dedupe_key = message_id or event_id
        if self.deduplicator.is_seen(dedupe_key):
            try:
                await asyncio.to_thread(client.ack_inbox, event_id)
            except PlatformHubError as exc:
                LOGGER.warning("Failed to ack duplicate event %s: %s", event_id, exc)
            return False

        # Without the topic, a reply in a job's chat ("yes to 1, 70k") says nothing about which job it is.
        job = payload.get("job")
        topic = None
        if isinstance(job, dict):
            topic = f"Job {job.get('company')} · {job.get('title')} (key: {job.get('external_key')})"
        source = self.build_source(
            chat_id=thread_id,
            chat_name=thread_id,
            chat_type="dm",
            user_id=user_id,
            user_name=user_id,
            chat_topic=topic,
        )
        event = _build_hermes_message_event(
            text=content,
            source=source,
            message_id=message_id,
            raw_message=raw_event,
        )

        try:
            await self.handle_message(event)
        except Exception as exc:
            LOGGER.exception("Hermes gateway handle_message failed for event %s: %s", event_id, exc)
            return False

        try:
            await asyncio.to_thread(client.ack_inbox, event_id)
        except PlatformHubError as exc:
            LOGGER.warning("Failed to ack inbox event %s after handling: %s", event_id, exc)
            return False

        self.deduplicator.record(dedupe_key)
        return True

    async def _poll_loop(self) -> None:
        while self._running:
            try:
                client = self._get_client()
                events = await asyncio.to_thread(client.poll_inbox, limit=50)
                self._consecutive_failures = 0
                for raw_event in events:
                    if not self._running:
                        break
                    if isinstance(raw_event, dict):
                        await self._process_inbox_event(raw_event)
                delay = self.poll_interval
            except asyncio.CancelledError:
                raise
            except (PlatformHubError, Exception) as exc:
                delay = self._next_backoff()
                LOGGER.warning("CareerHub gateway poll error (%s); backing off %.1fs", exc, delay)

            if self._running:
                await asyncio.sleep(delay)

    async def send(
        self,
        chat_id: str,
        content: str,
        reply_to: str | None = None,
        thread_id: str | None = None,
        **kwargs: Any,
    ) -> Any:
        target = (thread_id or chat_id or self.home_channel).strip() or self.home_channel
        if target.startswith("career_hub:"):
            target = target.split(":", 1)[1] or self.home_channel
        try:
            client = self._get_client()
            res = await asyncio.to_thread(
                client.post_agent_reply,
                content=content,
                thread_id=target,
                content_type=str(kwargs.get("content_type") or "text"),
                metadata_json=kwargs.get("metadata_json"),
                card=kwargs.get("card"),
                reply_to_message_id=reply_to,
                client_message_id=kwargs.get("client_message_id"),
                priority=bool(kwargs.get("priority", False)),
            )
            msg = res.get("message") if isinstance(res, dict) else None
            msg_id = str(msg.get("id")) if isinstance(msg, dict) and msg.get("id") else None
            return _build_send_result(success=True, message_id=msg_id)
        except (PlatformHubError, ValueError, Exception) as exc:
            LOGGER.warning("CareerHub gateway send failed: %s", exc)
            return _build_send_result(success=False, error=str(exc))
