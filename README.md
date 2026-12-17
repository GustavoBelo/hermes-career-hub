# hermes-career-hub

Self-hosted career operations hub for Hermes Agent: job funnel, immutable
approval inbox, read-only dossier viewer, interview scheduling handoff,
real-time chat, Web Push VAPID notifications, LiveKit/`agenttalk-gateway` voice
orchestration, voice notes STT, HTTP Range radio streaming, clean-room
deterministic ATS scoring, and multi-user isolation, built in Rust (Axum +
SQLite WAL) and React + TypeScript.

## Architecture

- `hub/`: Rust HTTP/API server, Argon2id authentication, per-account isolated
  SQLite WAL databases (with FTS5), clean-room ATS engine (`pdftotext -layout`),
  Web Push VAPID (`career-hub vapid generate`), read-only `career-hub doctor`,
  and CLI utilities.
- `web/`: React + TypeScript mobile-first PWA served statically by `hub/`.
- `plugins/career-hub-tools/`: thin Python Hermes Agent tool plugin.
- `plugins/career-hub-platform/`: thin Python Hermes Agent `kind: platform`
  adapter (polling/SSE, exponential backoff, native interactive cards, and
  offline-hub Telegram fallback).
- `docs/`: manual setup guides (`how-it-works.md`, `hermes-setup.md`). No
  interactive wizard modifies `~/.hermes/`.

## API (`/api/v1`)

- **Health & Auth:** `GET /healthz`, `POST /auth/login`, `POST /auth/logout`,
  `GET /auth/me`
- **Jobs & Dossiers:** `GET|POST /jobs`, `GET|PUT|DELETE /jobs/{id}`,
  `POST /jobs/{id}/stage`, `GET /jobs/{id}/dossier`, `GET /dashboard/summary`
- **Approvals, Schedules & Outbox:** `GET|POST /approvals`,
  `POST /approvals/{id}/decide`, `GET|POST /schedules`,
  `POST /schedules/{id}/status`, `GET /outbox`, `POST /outbox/{id}/ack`.
  Deciding approvals (and deleting jobs, managing push subscriptions or voice
  settings) requires a user session; agent tokens receive `403`. A new
  revision supersedes the pending one, and `/outbox` never returns `chat.*`
  events (those flow through `/platform/inbox`).
- **Chat & Platform Plugin:** `GET|POST /chat/threads`, `GET /chat/threads/{id}`,
  `GET|POST /chat/threads/{id}/messages`, `POST /chat/threads/{id}/read`,
  `GET /chat/search`, `GET /chat/stream` (SSE),
  `POST /platform/outbound` (alias `POST /chat/agent-reply`),
  `GET /platform/inbox`, `POST /platform/inbox/{id}/ack`,
  `GET /platform/stream` (SSE)
- **Web Push & Notifications:** `GET /push/vapid-public-key`,
  `GET|POST /push/subscriptions`, `DELETE /push/subscriptions/{id}`,
  `GET /notifications/status`
- **Live Voice (LiveKit + `agenttalk-gateway`):** `GET /voice/status`,
  `GET|PUT /voice/settings`, `POST /voice/token`, `POST /voice/calls`,
  `POST /voice/calls/{id}/end`
- **Voice Notes:** `POST /voice-notes`, `GET /voice-notes/{id}`,
  `GET /voice-notes/{id}/audio`
- **Radio:** `GET /radio/episodes`, `GET /radio/episodes/{id}`,
  `GET /radio/episodes/{id}/stream` (HTTP `Range` 206/416),
  `PUT /radio/episodes/{id}/playback`
- **Clean-Room ATS Engine:** `POST /ats/analyze`, `GET /ats/analyses`,
  `GET /ats/analyses/{id}`, `POST /ats/guardrail`

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
