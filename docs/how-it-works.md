# How Hermes Career Hub Works

`hermes-career-hub` is a self-hosted career operations hub and mobile-first chat PWA built for [Hermes Agent](https://github.com/NousResearch/hermes-agent). It replaces chat-bot workarounds with a dedicated, isolated interface for job pipelines, two-stage submission approvals, real-time agent chat, live full-duplex voice calls, and audio briefings.

There is **no interactive setup wizard**. The hub never modifies `~/.hermes/` or external configuration files automatically; setup is explicit and verifiable with the read-only `career-hub doctor` command.

## Architecture at a Glance

```text
  Mobile PWA / Desktop Browser (Private Tailnet HTTPS, e.g. :8443)
  [React + TypeScript SPA: Chat · Approvals · Funnel · Radio · More]
           │ HTTPS / REST / SSE / Web Push           │ WebRTC (Opus + Browser AEC)
           ▼                                         ▼
  ┌─────────────────────────────────────────┐  ┌────────────────────────────────┐
  │ career-hub (Rust · Axum + SQLite WAL)   │  │ LiveKit Server (Optional)      │
  │ 127.0.0.1:8090                          │  │ 127.0.0.1:7880 + Tailnet UDP   │
  │ • Serves static SPA from web/dist       │  │ • Ephemeral per-call room      │
  │ • Argon2id auth + HttpOnly 30d cookies  │  │ • Short-lived JWT per account  │
  │ • hub.db + isolated <account>.db files  │  └───────────────┬────────────────┘
  │ • Chat, FTS5, Approvals, Outbox, Radio  │                  │ Audio bridge
  │ • Short subprocesses: pdftotext/ffmpeg  │                  ▼
  │ • Web Push (VAPID) + Telegram fallback  │  ┌────────────────────────────────┐
  └─────────▲────────────────────▲──────────┘  │ agenttalk-gateway (Optional)   │
            │ Local API / SSE    │             │ 127.0.0.1:8787                 │
            │ (Scoped Bearer)    │             │ • 4-tier live voice failover   │
            ▼                    │             │ • Cost/quota guardrails        │
  ┌──────────────────────────────┴──────────┐  │ • Delegates turns to agent     │
  │ Hermes Agent Gateway (Selected Profiles)│  └────────────────────────────────┘
  │ • career-hub-tools (HTTP tool plugin)   │
  │ • career-hub-platform (Chat/cron bridge)│
  └─────────────────────────────────────────┘
```

## Core Components

### 1. Rust Hub (`hub/`)
- **Single binary, low memory footprint:** Serves both the REST/SSE API (`/api/v1/*`) and the pre-built static React assets from `web/dist` without requiring Node.js in production.
- **Physical multi-user isolation:** Authentication credentials and sessions live in `hub.db`, while every account gets its own isolated SQLite WAL database (`data/profiles/<account>.db`), isolated media folder, isolated scoped agent token, and isolated read-only dossier root (`repo_root`) with path-traversal protection and blocked sensitive file patterns.
- **Immutable approvals (no double-submit):** Every approval item is tied to an immutable `(approval_id, revision_id)` pair. Approving from either the Approvals queue or an inline Chat card invokes the exact same transactional endpoint. Gate 2 (`submit`) requires two-tap confirmation displaying the revision number, attached files, and `sha256[:8]`. Inline edits create a new human-authored revision (`Rev. N+1`).
- **Mirroring another channel:** An agent that also asks for decisions elsewhere (a forum, another chat) can keep both queues in step. `POST /approvals` with `"silent": true` queues a card without notifying, `POST /approvals/{id}/withdraw` retires a pending card already decided on the other side (it can only end as `superseded`, never approved), and `stage_since` on `POST /jobs` keeps the real date a job entered its stage.
- **Package files:** Each entry of `payload_json.files` that has a `path` inside the account's `repo_root` opens from the card: `GET /approvals/{id}/files/{n}` returns the file and `?page=N` one page of a PDF as an image (`pdftoppm`, from poppler). When the entry has a `sha256`, a file that changed since then is refused with `409`, so what you read is what you approve.
- **Job chats:** A message sent in a job's chat reaches the agent with the job's key, company and title, and the Hermes adapter shows them as the channel topic.
- **Transactional outbox & notifications:** Decisions and user messages are persisted in SQLite and broadcast via SSE. When no active tab is open (or for priority alerts), the hub delivers encrypted Web Push notifications (VAPID) and can fall back to Telegram if Web Push fails.

### 2. React + TypeScript PWA (`web/`)
- **Mobile-first 5-tab layout:** Chat, Approvals, Funnel (list on mobile, Kanban on desktop), Radio (Range-streamed episodes with chapters, searchable `.vtt` transcripts, Media Session lock-screen controls, and a persistent mini-player), and More (CVs & ATS analysis, read-only schedule view, weekly scoreboard, voice/STT settings, push notifications, and session management).
- **Offline shell & Web Push:** A lightweight Service Worker caches the application shell for instant startup and handles incoming push notifications without caching authenticated API traffic.
- **Zero tracking and zero external CDNs:** Uses system fonts and self-hosted static bundles only.

### 3. Live Voice & Asynchronous Voice Notes (Optional)
- **Live calls:** Browser WebRTC via `livekit-client` with native echo cancellation (`echoCancellation`, `noiseSuppression`, `autoGainControl`) enables full-duplex calls and barge-in on mobile Safari and desktop browsers. Tokens are minted per account and room ownership is strictly enforced.
- **4-tier failover:** When paired with `agenttalk-gateway`, voice sessions inherit provider cost caps and quota guards across cloud live engines down to a local STT/TTS cascade, with a per-device STT endpoint selector (`auto`, `this-device`, fast workstation worker, or local host).
- **Voice notes:** Recorded directly in Chat with `MediaRecorder`, uploaded via `POST /api/v1/voice-notes`, transcribed through the configured STT endpoint, and playable inline via HTTP Range streaming.

### 4. Thin Hermes Plugins (`plugins/`)
- **`career-hub-tools`:** Exposes `hub_*` tools over local HTTP so a career agent can upsert jobs, move funnel stages, submit approval packages, poll/ack outbox events, and propose schedules.
- **`career-hub-platform`:** Connects a Hermes profile's chat, cron deliveries, and interactive cards to the hub over local authenticated endpoints while keeping unrelated profiles untouched.

### 5. Read-Only Diagnostics (`career-hub doctor`)
`career-hub doctor --config config.local.toml` inspects prerequisites (`pdftotext`, `ffmpeg`), configuration syntax, secret file permissions (`0600`), SQLite WAL health, dossier isolation rules, and optional local voice/Tailnet services, printing `OK / WARN / FAIL` without creating or modifying any files.
