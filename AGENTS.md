# Working on the Codex connector

Start with [development](docs/development.md) and the [child protocol](docs/child.md). The Rust child owns provider transport. The Go gateway owns credential persistence, routing, accounting and logs.

- Keep the handshake, control commands, observer facts and integration tests in sync. IPC and the settings schema have independent versions.
- Read provider identity from `metadata.settings`. Preserve credential-scoped installation IDs. Never restore fields removed by gateway policy or log secrets and raw frames.
- Keep Codex responses pass-through. Extend the SDK Responses observer for Codex event semantics. Never bill or estimate missing usage.
- Run `make check` and `make verify-child` on supported GNU Linux. Neither requires a live provider or provider credentials.
- Write documentation in English under `docs/`. Keep [the index](docs/index.md) current. Preserve released changelog entries and license materials. [Packaging](docs/releasing.md) does not authorize publication or deployment.
