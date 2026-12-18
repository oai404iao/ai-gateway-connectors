# Codex child protocol

## Build and verify

Run `make verify-child` on x86-64 or ARM64 GNU Linux with the repository Rust toolchain, a C compiler, Python 3.11+, Make, Git, `readelf`, `tar` and `sha256sum`. This builds a locked release executable, packs the executable, license, notices and checksums, then runs the loopback tests against the unpacked executable. No gateway checkout or provider account is required. Run `cargo test --locked --test child` for local debug tests.

The archive and its `.sha256` companion are written to `child-package/` inside Cargo's target directory. `CARGO_TARGET_DIR` overrides the default `target/`. For a clean release build, follow [release maintenance](releasing.md).

## Install a trusted build

Use a matching Linux architecture and compatible libc. The destination needs neither Cargo nor Rust. Copy the archive and its checksum from a trusted build machine. Verify the archive first, then its contents. Substitute the generated name if the version or target differs.

```sh
name=codex-connector-0.2.3-x86_64-unknown-linux-gnu
sha256sum --check "$name.tar.gz.sha256"
tar -xzf "$name.tar.gz"
(cd "$name" && sha256sum --check --quiet SHA256SUMS)
sha256sum "$name/codex-connector"
```

Compare the executable digest with the separate build output. A checksum next to an archive does not authenticate its publisher. Install `codex-connector` as mode 0755 in a trusted directory owned by root or the Gateway user. Configure the Gateway with its absolute path and the **executable** SHA-256, not the archive digest. Keep the previous binary and matching digest together for rollback. Retain the license, notices and corresponding source when redistributing the build.

The Go gateway verifies the binary and starts `codex-connector --socket /absolute/private/path/ipc`. The parent creates and owns a mode 0700 directory and selects it as the working directory for anonymous image files. The child binds a fresh mode 0600 socket and checks the parent UID and PID for every connection. The parent owns shutdown and socket removal. Do not start the child as a separate service or send client API keys to it.

## Frames

Each frame starts with a big-endian u32 counting the kind byte and payload. The next byte is the kind. JSON payloads are at most 256 KiB. Binary chunks are at most 64 KiB. Open a separate connection for each handshake, control call, HTTP attempt or WebSocket session. Close the socket to cancel. Never log raw frames.

| Kind | Direction | Payload |
| --- | --- | --- |
| 1 Hello, 2 Ready | Parent then child | `{"version":1}` then version and supported `operations` |
| 3 Begin | Parent | `request_id` UUID, positive `attempt`, `operation`, authorized `base_url`, `access_token`, `metadata`, optional `headers` as string pairs and `proxy` |
| 4 Body, 5 EndBody | Parent | Binary chunks then empty end marker |
| 6 Head | Child | `status` and `headers` as string pairs. WS sends status 101 after dispatch |
| 7 Observation | Child | Changed `sdk/src/observation.rs` facts before the corresponding data, or at EOF. No estimated usage or pricing |
| 8 Data, 9 End | Child | Decoded bytes and empty end marker |
| 10 Error | Child | Sanitized `code` and `phase`. Never retry an uncertain dispatch automatically |
| 11 EventEnd | Child | Empty WS message boundary after its Data chunks |
| 12 Interrupt | Parent | Matching `response.interrupt` JSON while a create is active |
| 13 Control, 14 Result | Parent then child | `command`, `metadata` object, optional `proxy`, then direct JSON result without an End frame |

`metadata.credential_id` must be a UUID. Optional values include `settings` (compiled config), `account_id`, `is_fedramp`, `affinity_hash` (32 bytes as numbers) and `query`. The gateway authorizes the target and resolves proxy bypass before dispatch. `proxy` takes `url` and optionally `username` and `password` together. The child uses HTTPS except for numeric loopback test endpoints. HTTP redirects, environment proxies and transport retries are disabled.

Optional `metadata.connect_ms`, `header_ms` and `idle_ms` set positive millisecond budgets up to 24 hours. Defaults are 10, 120 and 120 seconds. Set `metadata.compression` to `zstd` for Responses HTTP request compression after adaptation.

Set `metadata.capture_diagnostics` to `true` to include raw usage and terminal frames in observations. The default is `false`. If a serialized observation exceeds 256 KiB, the child omits these two optional fields and keeps the terminal state and metering facts.

Send decoded JSON up to 32 MiB, or raw multipart for `images_edit` with the original Content-Type and boundary. The child caps multipart at 512 MiB, spools it, and encodes one to five images in chunks. The parent enforces its own lower configured limits. The child decodes gzip, deflate, Brotli and zstd responses before observation.

For `responses-ws`, `phase=connect` with `code=connect_failed` means the upstream connection failed before the first create was sent. An HTTP rejection returns `ws_handshake_rejected` or `ws_unauthorized` instead. Do not retry these rejections or a failure after `Head`. Older binaries may report an uncertain outcome instead of distinguishing these cases.

For `responses-ws`, submit each create with a new Begin and keep the same authorized identity, target and handshake headers. Only the immediately preceding response on this socket can be resumed. The child forwards late interrupt acknowledgements on that socket and rejects ambiguous IDs. To resume across client connections, the gateway must retain the original authorized socket.

## Control calls

- `settings.describe/v1`, `settings.validate/v1`, `settings.compile/v1` use the [settings schema](configuration.md).
- `oauth.endpoints/v1` returns provider defaults. `oauth.authorize_url/v1` takes `challenge` and `state`. `oauth.parse_callback/v1` takes `url`. The parent validates state and owns the verifier.
- `oauth.exchange/v1` takes `code` and `verifier`. `oauth.refresh/v1` takes `refresh_token`. The parent serializes refreshes and persists rotated credentials. `parse_identity` and `parse_expiration` take `token` and do not authenticate callers.
- `models`, `quota`, `quota_reset` take `access_token`, optional account identity and, for reset, `redeem_request_id`. For isolated tests set `metadata.endpoints` with both `issuer` and `responses_base_url` pointing at loopback mocks.

## Source attribution

The local observation and settings code in `sdk/src/` derives from `crates/connector-sdk/src/` in [ai_gateway at d6a69b2](https://github.com/oai404iao/ai_gateway/tree/d6a69b2a5627eda6850f1a34211b284b7f9a93d9/crates/connector-sdk). This workspace no longer exports the C ABI. `codex/src/content_coding.rs` and `codex/src/dialer.rs` derive from `src/upstream/content_coding.rs` and `src/upstream/websocket/dialer.rs` at the same Gateway revision. These files retain the [AGPL-3.0-only license](../LICENSE).
