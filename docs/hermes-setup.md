# Manual Setup Guide for Hermes Agent

This guide walks through building `hermes-career-hub`, provisioning accounts and secrets, and manually enabling the two Python plugins (`career-hub-tools` and `career-hub-platform`) on a specific Hermes profile.

> **Important:** `hermes-career-hub` intentionally has **no setup wizard** and never edits files under `~/.hermes/`. Every step below is explicit, reversible, and uses placeholder hosts (`hub.example.ts.net`, `192.0.2.10`). Replace them with your own private values.

## 1. Prerequisites

- **Rust toolchain** (edition 2024) to compile `hub/`
- **Node.js 22+** (build time only) to build static assets in `web/dist`
- **Poppler (`pdftotext`)** for deterministic PDF text extraction
- **Hermes Agent** (`>= 1.0.0, < 2.0.0`) with the target career profile already created
- **Optional:** `ffmpeg` (for converting iOS `audio/mp4` voice notes), `livekit-server` + `agenttalk-gateway` (for live full-duplex WebRTC voice calls), and Tailscale (for private HTTPS access)

## 2. Build Frontend and Backend

Build the static React PWA bundle first so the Rust server can serve `web/dist`:

```bash
cd web
npm ci
npm run build
cd ..
```

Build the Rust binary:

```bash
cd hub
cargo build --release
cd ..
```

The compiled binary will be at `hub/target/release/career-hub`.

## 3. Configure `config.local.toml`

Copy the example configuration (never commit `config.local.toml` or secret files to a public repository):

```bash
cp config.example.toml config.local.toml
```

Edit `config.local.toml` to set:
- `server.bind = "127.0.0.1:8090"`
- `server.static_dir = "./web/dist"`
- `server.public_url = "https://hub.example.ts.net:8443"`
- One `[[accounts]]` entry per person (for example `alice` and `bob`), each with its own `agent_profile`, `approval_mode` (`two_stage` or `curation_only`), `repo_root` (for example `/srv/career-ops` or `/srv/career-ops/partner`), and `blocked_files`.

## 4. Create Users, Agent Tokens, and VAPID Keys

Generate a VAPID keypair for PWA Web Push (stored with `chmod 0600`):

```bash
./hub/target/release/career-hub vapid generate --out-dir ./secrets
```

Reference `secrets/vapid.key` in `[integrations]` inside `config.local.toml`.

Create a login user for an account (password read safely from stdin):

```bash
printf '%s\n' 'REPLACE_WITH_STRONG_PASSWORD' | \
  ./hub/target/release/career-hub user add \
    --config config.local.toml \
    --username alice \
    --account alice \
    --role owner \
    --password-stdin
```

Mint an account-scoped bearer token for the Hermes profile (save the printed token; it is displayed once):

```bash
./hub/target/release/career-hub agent-token create \
  --config config.local.toml \
  --account alice \
  --label career-agent
```

## 5. Run Read-Only Diagnostics

Before starting the server or touching Hermes, validate your host setup with `doctor`:

```bash
./hub/target/release/career-hub doctor --config config.local.toml
```

Start the hub locally:

```bash
./hub/target/release/career-hub serve --config config.local.toml
```

## 6. Expose Privately Over Tailscale HTTPS

Expose the hub only to your private tailnet on a dedicated HTTPS port (for example `8443`). Do **not** use `tailscale funnel` (public internet) and do **not** overwrite port `443` if another service already uses it:

```bash
tailscale serve --bg --https=8443 http://127.0.0.1:8090
```

If you also run LiveKit locally on `127.0.0.1:7880`, bind it to your private tailnet interface and expose signaling under a dedicated path (for example `/livekit`) over the same private HTTPS port.

## 7. Enable the Two Hermes Plugins Manually

Install or symlink the two plugins into Hermes's plugins directory so only the profiles you explicitly opt in will load them:

```bash
mkdir -p ~/.hermes/plugins
ln -s /path/to/hermes-career-hub/plugins/career-hub-tools ~/.hermes/plugins/career-hub-tools
ln -s /path/to/hermes-career-hub/plugins/career-hub-platform ~/.hermes/plugins/career-hub-platform
```

> Enable `career-hub-tools` alone if you only want job funnel/approval tools, or enable both `career-hub-tools` and `career-hub-platform` to connect chat threads, cron deliveries, and interactive cards. Never enable these plugins on unrelated profiles (such as a separate calendar-only agent).

### 7.1 Profile `.env` (`~/.hermes/profiles/<profile>/.env`)

Ensure the file is restricted (`chmod 600`) and add the scoped credentials for this profile:

```dotenv
CAREER_HUB_URL=http://127.0.0.1:8090
CAREER_HUB_TOKEN=cht_replace_with_token_from_step_4
CAREER_HUB_HOME_CHANNEL=geral
```

### 7.2 Profile `config.yaml` (`~/.hermes/profiles/<profile>/config.yaml`)

Add the plugins to `plugins.enabled` (keep any other plugins you already use):

```yaml
plugins:
  enabled:
    - career-hub-tools
    - career-hub-platform
```

To route scheduled Hermes cron jobs to the hub's general channel, set the delivery target on each job:

```yaml
deliver: career_hub:geral
```

### 7.3 Validate Plugins and Verify Connectivity

Validate the plugins against your installed Hermes version:

```bash
hermes plugins validate ~/.hermes/plugins/career-hub-tools
hermes plugins validate ~/.hermes/plugins/career-hub-platform
```

Restart your Hermes gateway service, verify `GET http://127.0.0.1:8090/healthz`, and open `https://hub.example.ts.net:8443` on your phone or browser. On iOS Safari, use **Share -> Add to Home Screen** and launch from the installed icon to enable Web Push notifications.

## 8. Running the Frontend Standalone (Mock Dev Mode)

When working on `web/` without the Rust binary running, Vite starts a local in-memory mock server automatically:

```bash
cd web
npm run dev
```

To point Vite dev mode at a live local Rust hub instead:

```bash
cd web
VITE_API_PROXY=http://127.0.0.1:8090 npm run dev
```
