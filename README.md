# hermes-career-hub

**A self-hosted command center for job hunting with a [Hermes Agent](https://github.com/NousResearch/hermes-agent).**

Your career agent finds roles, tailors CVs and drafts applications. `hermes-career-hub`
gives you one private place to watch the pipeline, chat with the agent, and
approve every submission before it goes out. Agent tokens cannot approve
anything: every submission waits for an explicit decision from a logged-in user.

It is one Rust binary (Axum + SQLite WAL) serving a mobile-first React + TypeScript
PWA, plus two thin Python plugins that connect a Hermes profile to it. You run it
on your own host and reach it over your private network.

## Who it is for

- People running a Hermes Agent profile as a career assistant who want something
  better than a chat-bot workaround for reviewing its work.
- Households or small groups sharing one host: each account gets its own
  database, media, agent token and dossier folder.
- Self-hosters who want zero tracking, no external CDNs, and setup they can read
  and verify step by step.

## What you get

- **Job funnel.** Track roles across pipeline stages, as a list on mobile and a
  Kanban board on desktop, with a dashboard summary and a weekly scoreboard (jobs
  evaluated, applications submitted, interviews scheduled, responses received,
  approval turnaround).
- **Human-in-the-loop approvals.** Each approval is pinned to an immutable
  `(approval_id, revision_id)` pair, so nothing is double-submitted. The final
  `submit` gate asks for a two-tap confirmation that shows the revision, attached
  files and a hash prefix. Inline edits create a new revision. Accounts choose
  `two_stage` or `curation_only` approval.
- **Real-time chat with your agent.** Threads (general, per job, voice, topic),
  full-text search (SQLite FTS5), live updates over SSE, and interactive cards
  that call the same approval endpoint as the Approvals tab.
- **Read-only dossier viewer.** Browse each job's markdown dossier from a per-account
  `repo_root`, with path-traversal protection and blocked sensitive file patterns.
- **Interview scheduling handoff.** The agent proposes interview slots; each
  schedule tracks its handoff to a separate calendar agent, and changes are
  published as outbox events.
- **Clean-room ATS engine.** Deterministic CV scoring from `pdftotext -layout`
  output, weighted per role template (`general`, `software-engineering`,
  `marketing`), plus a guardrail that flags rewrites that invent skills or drop
  bullets from the base CV.
- **Notifications that reach you.** Web Push (VAPID) to the installed PWA, an
  optional Telegram fallback, and an optional dead-man's-switch heartbeat.
- **Voice, optional.** Live full-duplex calls through LiveKit and
  `agenttalk-gateway`, voice notes recorded in chat and transcribed by a local
  Whisper STT endpoint, and a career "radio" of audio briefings streamed with
  HTTP `Range` support.
- **Multi-account isolation.** Credentials and sessions live in `hub.db`; every
  account gets its own SQLite WAL database. Logins use Argon2id with rate
  limiting and HttpOnly session cookies, and users can list and revoke their
  active sessions.

## How it fits together

```text
  Phone / desktop browser (private HTTPS)
        │  REST · SSE · Web Push                      WebRTC (optional)
        ▼                                                   ▼
  career-hub  (Rust · Axum · SQLite WAL)          LiveKit + agenttalk-gateway
   • serves the PWA from web/dist                   (optional live voice)
   • hub.db + one <account>.db per account
        ▲
        │  local HTTP + account-scoped bearer token
        ▼
  Hermes Agent profile
   • career-hub-tools     (hub_* tools)
   • career-hub-platform  (chat, cron deliveries, cards)
```

The full picture, including voice and diagnostics, is in
[docs/how-it-works.md](docs/how-it-works.md).

## Repository layout

| Path | What lives there |
| --- | --- |
| [`hub/`](hub/) | Rust server and `career-hub` CLI: API, auth, per-account databases, ATS engine, Web Push, radio and voice-note streaming, read-only diagnostics, legacy importer. |
| [`web/`](web/) | React + TypeScript PWA (Chat, Approvals, Funnel, Radio, More), built to `web/dist` and served by the hub. Node.js is needed at build time only. |
| [`plugins/career-hub-tools/`](plugins/career-hub-tools/) | Hermes tool plugin exposing `hub_list_jobs`, `hub_upsert_job`, `hub_move_stage`, `hub_create_approval`, `hub_poll_outbox`, `hub_ack_outbox`, `hub_propose_schedule` and `hub_update_schedule`. |
| [`plugins/career-hub-platform/`](plugins/career-hub-platform/) | Hermes `kind: platform` adapter (`career_hub`) bridging chat, cron deliveries and interactive cards, with polling/SSE, exponential backoff and an offline-hub Telegram fallback. |
| [`templates/`](templates/) | Role templates (`general`, `software-engineering`, `marketing`) for funnel stages and ATS weighting. |
| [`docs/`](docs/) | Architecture overview and the manual Hermes setup guide. |
| [`scripts/`](scripts/) | `check_public_hygiene.py`, run in CI to keep personal paths, private hostnames and secrets out of the repository. |

## Quick start

There is **no setup wizard**, and the hub never edits `~/.hermes/`. Every step is
explicit and checked by the read-only `career-hub doctor`.

```bash
# 1. Build the PWA and the server
(cd web && npm ci && npm run build)
(cd hub && cargo build --release)

# 2. Configure your host and accounts (config.local.toml is gitignored)
cp config.example.toml config.local.toml

# 3. Create a user (password on stdin) and an agent token, then check everything
printf '%s\n' 'REPLACE_WITH_STRONG_PASSWORD' | \
  ./hub/target/release/career-hub user add --config config.local.toml \
    --username alice --account alice --role owner --password-stdin
./hub/target/release/career-hub agent-token create --config config.local.toml \
  --account alice --label career-agent
./hub/target/release/career-hub doctor --config config.local.toml

# 4. Run it
./hub/target/release/career-hub serve --config config.local.toml
```

Then expose it privately (for example with `tailscale serve`) and enable the
plugins on your career profile. Next steps:

- [docs/hermes-setup.md](docs/hermes-setup.md): prerequisites, secrets, private
  HTTPS, enabling the plugins on a Hermes profile, and frontend dev mode.
- [config.example.toml](config.example.toml): every server, integration and
  per-account setting, with placeholder values.

## `career-hub` CLI

| Command | What it does |
| --- | --- |
| `career-hub serve --config <file>` | Start the HTTP/API server and serve the PWA. |
| `career-hub user add --config <file> --username <name> --account <id> [--role <role>] --password-stdin` | Create a login user with an Argon2id password read from stdin. `--role` defaults to `member`. |
| `career-hub agent-token create --config <file> --account <id> --label <label>` | Mint an account-scoped bearer token (`cht_…`) for a Hermes profile. It is printed once. |
| `career-hub vapid generate [--out-dir <dir>]` | Generate a P-256 VAPID keypair for Web Push. With `--out-dir`, writes `vapid.key` (`0600`) and `vapid.pub`; without it, prints both keys. |
| `career-hub doctor --config <file>` | Read-only diagnostics: prerequisites, config, secret file permissions, SQLite health, dossier isolation, optional services. Exits non-zero on failure. |
| `career-hub import-legacy --config <file> --account <id> --from-dir <dir> (--dry-run \| --apply)` | Import curated legacy markdown dossiers (`vagas/**/*.md`) into an account without firing notifications. |

Run `career-hub --help` or `career-hub <command> --help` for details.

## HTTP API

`GET /healthz` reports status and version. Everything else lives under `/api/v1`
and is authenticated by a user session cookie or an account-scoped agent token.

| Area | Endpoints |
| --- | --- |
| Auth & sessions | `POST /auth/login`, `POST /auth/logout`, `GET /auth/me` (caller, account, agent profile, approval mode and account features), `GET /auth/sessions`, `DELETE /auth/sessions/{id}` |
| Jobs & dossiers | `GET\|POST /jobs`, `GET\|PUT\|DELETE /jobs/{id}`, `POST /jobs/{id}/stage`, `GET /jobs/{id}/dossier` |
| Dashboard | `GET /dashboard/summary`, `GET /scoreboard/weekly` |
| Approvals, schedules & outbox | `GET\|POST /approvals`, `POST /approvals/{id}/decide`, `POST /approvals/{id}/withdraw`, `GET /approvals/{id}/files/{n}`, `GET\|POST /schedules`, `POST /schedules/{id}/status`, `GET /outbox`, `POST /outbox/{id}/ack` |
| Chat | `GET\|POST /chat/threads`, `GET /chat/threads/{id}`, `GET\|POST /chat/threads/{id}/messages`, `POST /chat/threads/{id}/read`, `GET /chat/search`, `GET /chat/stream` (SSE) |
| Platform plugin | `POST /platform/outbound` (alias `POST /chat/agent-reply`), `GET /platform/inbox`, `POST /platform/inbox/{id}/ack`, `GET /platform/stream` (SSE) |
| Web Push | `GET /push/vapid-public-key`, `GET\|POST /push/subscriptions`, `DELETE /push/subscriptions/{id}`, `GET /notifications/status` |
| Live voice | `GET /voice/status`, `GET\|PUT /voice/settings`, `POST /voice/token`, `POST /voice/calls`, `POST /voice/calls/{id}/end` |
| Voice notes | `POST /voice-notes`, `GET /voice-notes/{id}`, `GET /voice-notes/{id}/audio` |
| Radio | `GET /radio/episodes`, `GET /radio/episodes/{id}`, `GET /radio/episodes/{id}/stream` (HTTP `Range`, 206/416), `PUT /radio/episodes/{id}/playback` |
| ATS engine | `POST /ats/analyze`, `GET /ats/analyses`, `GET /ats/analyses/{id}`, `POST /ats/guardrail` |

Access rules worth knowing:

- Deciding approvals, deleting jobs, creating or deleting push subscriptions,
  changing voice settings, and listing or revoking sessions require a user
  session; agent tokens get `403`.
- `POST /platform/outbound` (and its `/chat/agent-reply` alias),
  `GET /platform/inbox` and `GET /platform/stream` accept agent tokens only.
- A new approval revision supersedes the pending one, and `/outbox` never returns
  `chat.*` events; those flow through `/platform/inbox`.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
