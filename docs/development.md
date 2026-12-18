# Develop the Codex connector

Use GNU Linux on x86-64 or ARM64. Install the toolchain pinned in `rust-toolchain.toml`, rustfmt, Clippy, a C compiler, Make, Python 3.11+, Git and `readelf`. The `sdk/` crate lives in this workspace. You do not need a gateway checkout or provider credentials.

## Source and tests

| Files under `codex/src/` | Responsibility |
| --- | --- |
| `main.rs`, `ipc.rs` | Socket ownership, frame limits and dispatch |
| `request.rs`, `attempt.rs`, `request_policy.rs`, `image.rs` | Provider request policy, headers, privacy and image conversion |
| `dialer.rs`, `content_coding.rs`, `websocket.rs` | Transport, decoding, continuation and interruption |
| `observation.rs` | Provider events and terminal outcomes |
| `control.rs`, `protocol.rs` | OAuth, model discovery and quotas |
| `settings.rs`, `identity.rs` | Settings and credential-scoped identity |

Run `make check` for documentation, formatting, Clippy, workspace tests and archive tests. `sdk/tests/observer_v4/` exercises the shared observer interface with a fictional upstream. `cargo test --locked --test child` starts a debug child and uses local upstream mocks.

## Archive contents

Run `make verify-child` to build a development archive in `target/child-package/`. This tests the **extracted** executable. `CARGO_TARGET_DIR` overrides `target/`. See [release maintenance](releasing.md) for the clean build procedure.

The archive includes `codex-connector`, `build-info.json`, `SHA256SUMS`, documentation, the project license and dependency license materials. Build metadata records the executable digest, version, IPC version, target, glibc baseline, source revision and workspace SDK. Development archives use `uncommitted` instead of claiming a source revision.
