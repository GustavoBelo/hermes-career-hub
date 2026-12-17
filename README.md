# hermes-career-hub

Self-hosted career operations hub for Hermes Agent: job funnel, immutable
approval inbox, read-only dossier viewer, interview scheduling handoff, and
multi-user isolation, built in Rust (Axum + SQLite) and React + TypeScript.

## Architecture

- `hub/`: Rust HTTP/API server, Argon2id authentication, per-account isolated
  SQLite WAL databases, read-only `career-hub doctor`, and CLI utilities.
- `web/`: React + TypeScript mobile-first PWA served statically by `hub/`.
- `plugins/career-hub-tools/`: thin Python Hermes Agent tool plugin.
- `docs/`: manual setup guides (`how-it-works.md`, `hermes-setup.md`). No
  interactive wizard modifies `~/.hermes/`.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
