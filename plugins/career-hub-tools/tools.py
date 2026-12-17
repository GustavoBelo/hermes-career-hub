"""Hermes tool functions for hermes-career-hub."""

from __future__ import annotations

from typing import Any
import urllib.parse

from .client import CareerHubClient


def _client(
    client: CareerHubClient | None = None,
    *,
    base_url: str | None = None,
    token: str | None = None,
) -> CareerHubClient:
    if client is not None:
        return client
    return CareerHubClient(base_url=base_url, token=token)


def hub_list_jobs(
    *,
    stage: str | None = None,
    query: str | None = None,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """List jobs in the authenticated account's funnel."""
    return _client(client).request("GET", "/api/v1/jobs", params={"stage": stage, "q": query})


def hub_upsert_job(
    *,
    company: str,
    title: str,
    external_key: str | None = None,
    stage: str | None = None,
    source_url: str | None = None,
    location: str | None = None,
    compensation: str | None = None,
    currency: str | None = None,
    work_model: str | None = None,
    score: float | None = None,
    dossier_path: str | None = None,
    notes: str | None = None,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Create a job or idempotently update an existing job matching external_key."""
    body: dict[str, Any] = {"company": company, "title": title}
    optional = {
        "external_key": external_key,
        "stage": stage,
        "source_url": source_url,
        "location": location,
        "compensation": compensation,
        "currency": currency,
        "work_model": work_model,
        "score": score,
        "dossier_path": dossier_path,
        "notes": notes,
    }
    for key, value in optional.items():
        if value is not None:
            body[key] = value
    return _client(client).request("POST", "/api/v1/jobs", payload=body)


def hub_move_stage(
    *,
    job_id: str,
    stage: str,
    reason: str | None = None,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Move a job to a new funnel stage and record stage history."""
    encoded = urllib.parse.quote(job_id, safe="")
    body: dict[str, Any] = {"stage": stage}
    if reason is not None:
        body["reason"] = reason
    return _client(client).request("POST", f"/api/v1/jobs/{encoded}/stage", payload=body)


def hub_create_approval(
    *,
    job_id: str,
    gate: str,
    payload: dict[str, Any] | None = None,
    revision_id: str | None = None,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Create a pending approval revision for Gate 1 (prepare), Gate 2 (submit), or message."""
    body: dict[str, Any] = {
        "job_id": job_id,
        "gate": gate,
        "payload_json": payload or {},
    }
    if revision_id is not None:
        body["revision_id"] = revision_id
    return _client(client).request("POST", "/api/v1/approvals", payload=body)


def hub_poll_outbox(
    *,
    status: str = "pending",
    limit: int = 50,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Poll persisted outbox events for the authenticated account."""
    return _client(client).request(
        "GET",
        "/api/v1/outbox",
        params={"status": status, "limit": limit},
    )


def hub_ack_outbox(
    *,
    event_id: str,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Acknowledge a processed outbox event."""
    encoded = urllib.parse.quote(event_id, safe="")
    return _client(client).request("POST", f"/api/v1/outbox/{encoded}/ack", payload={})


def hub_propose_schedule(
    *,
    title: str,
    proposed_start: str,
    proposed_end: str,
    timezone: str = "UTC",
    job_id: str | None = None,
    notes: str | None = None,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Propose an interview schedule for calendar-agent handoff."""
    body: dict[str, Any] = {
        "title": title,
        "proposed_start": proposed_start,
        "proposed_end": proposed_end,
        "timezone": timezone,
    }
    if job_id is not None:
        body["job_id"] = job_id
    if notes is not None:
        body["notes"] = notes
    return _client(client).request("POST", "/api/v1/schedules", payload=body)


def hub_update_schedule(
    *,
    schedule_id: str,
    status: str,
    calendar_agent_status: str,
    proposed_start: str | None = None,
    proposed_end: str | None = None,
    external_event_id: str | None = None,
    conflict_alternatives_json: Any = None,
    notes: str | None = None,
    client: CareerHubClient | None = None,
) -> dict[str, Any]:
    """Update interview schedule status after calendar-agent arbitration."""
    encoded = urllib.parse.quote(schedule_id, safe="")
    body: dict[str, Any] = {
        "status": status,
        "calendar_agent_status": calendar_agent_status,
    }
    optional = {
        "proposed_start": proposed_start,
        "proposed_end": proposed_end,
        "external_event_id": external_event_id,
        "conflict_alternatives_json": conflict_alternatives_json,
        "notes": notes,
    }
    for key, value in optional.items():
        if value is not None:
            body[key] = value
    return _client(client).request("POST", f"/api/v1/schedules/{encoded}/status", payload=body)


TOOL_SPECS: list[dict[str, Any]] = [
    {
        "name": "hub_list_jobs",
        "description": "List jobs in the career-hub funnel for this account.",
        "handler": hub_list_jobs,
    },
    {
        "name": "hub_upsert_job",
        "description": "Create or idempotently update a job in career-hub.",
        "handler": hub_upsert_job,
    },
    {
        "name": "hub_move_stage",
        "description": "Transition a job to a new funnel stage.",
        "handler": hub_move_stage,
    },
    {
        "name": "hub_create_approval",
        "description": "Create an immutable pending approval revision in career-hub.",
        "handler": hub_create_approval,
    },
    {
        "name": "hub_poll_outbox",
        "description": "Fetch pending outbox events from career-hub.",
        "handler": hub_poll_outbox,
    },
    {
        "name": "hub_ack_outbox",
        "description": "Acknowledge an outbox event after processing.",
        "handler": hub_ack_outbox,
    },
    {
        "name": "hub_propose_schedule",
        "description": "Register an interview schedule proposal for calendar-agent arbitration.",
        "handler": hub_propose_schedule,
    },
    {
        "name": "hub_update_schedule",
        "description": "Update a schedule status after calendar-agent feedback.",
        "handler": hub_update_schedule,
    },
]
