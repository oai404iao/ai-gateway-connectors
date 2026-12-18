# Protocol 4 acceptance fixture

`observer-v4` is a test-only native connector, separate from the Codex workspace.
It pins the same SDK commit as Codex. From `ai-gateway-connectors`,
run these commands on Linux:

```sh
cd fixtures/observer-v4
export CARGO_TARGET_DIR="$PWD/target"
cargo test --locked
cargo build --locked
install -m 0444 target/debug/libobserver_v4.so target/observer-v4.so
sha256sum target/observer-v4.so
```

For a local integration test, pass the absolute path of the read-only copy,
its digest and `observer-v4` to `Plugin::load`. Call `validate_attempt_contract()`
then `open_observer` with interface `fixture.seal/v1` and the wire type below.
Use a loopback mock as the channel base URL, without `/v1`. The fixture keeps
request bodies, queries and response bytes unchanged. The host supplies auth.

## Mock responses

- `chat_completion` targets `/v1/chat/completions`.
- `responses` and `responses-ws` target `/v1/responses`.
- HTTP accepts JSON and SSE. Send JSON in byte chunks followed by EOF.
  The following example reports model `nova`, tier `priority`, 7 input tokens
  and 5 output tokens.

```json
{"engine":"nova","lane":"priority","bill":{"in":7,"out":5}}
```

For SSE use `text/event-stream` and end each event with a blank line. The
observer sums `tick.n` to check the final absolute `bill.out`. It never adds
the two counts together. A missing seal at EOF reports `missing_terminal`.
A malformed or inconsistent seal reports `invalid_seal` without usage.

```text
data: {"op":"tick","n":2}

data: {"op":"tick","n":3}

data: {"op":"seal","engine":"nova","lane":"priority","bill":{"in":7,"out":5}}

```

For WebSocket send each line as a separate text message. Only send `ack`
in response to a matching client interrupt. `closed` is the terminal event.

```text
{"op":"born","rid":"r1"}
{"op":"ack","rid":"r1"}
{"op":"closed","rid":"r1","bill":{"in":7,"out":5}}
```

On any wire, `{"op":"fault","reason":"busy","detail":"later"}` reports a
failure. Unknown payload fields, including a long `pad` string before `bill`,
are skipped. The parser limits nesting to 64 containers and captures at most
1 KiB per selected scalar, independent of response size.
