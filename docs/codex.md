# Codex protocol

## Compatibility

Use a Go gateway that supports [child IPC version 1](child.md) and [settings schema 1](configuration.md). The child advertises its operations during the handshake. It uses response-observer-v4 semantics. See [archive contents](development.md#archive-contents) for build metadata.

## Supported operations

These are connector operation IDs for gateway routing, not additional HTTP endpoints. Each has one transport:

| Operation | Transport | Request |
| --- | --- | --- |
| `responses` | `sse` | HTTP Responses with `stream: true` and `store: false` |
| `responses-ws` | `websocket` | Sequential `response.create`; continuation requires the same eligible upstream connection |
| `web_search` | `non_stream` | Standalone search with its own request fields and route |
| `images_generation` | `non_stream` | JSON generation request |
| `images_edit` | `non_stream` | The gateway streams multipart data to the child, which converts it to JSON with base64 image fields |

For Responses HTTP and WebSocket, `attempt.headers` strips caller-supplied `x-codex-routing-hint` and generates the hint from the final wire `model` and `service_tier` passed by the gateway. Outbound JSON body validation passes through unknown fields and unrecognized values while keeping explicit overrides, ignored fields (such as `null` `prompt_cache_options` and sampling parameters), and explicit rejections intact.

### Image restrictions

- Generation accepts `model`, `prompt`, `background`, `n`, `quality`, and `size`. Edit requires `model`, `prompt` and one to five input images, with no mask or duplicate text fields. `input_fidelity` and `output_compression` are unsupported.
- For an edit, `background` accepts `transparent`, `opaque`, or `auto`; `quality` accepts `low`, `medium`, `high`, or `auto`. `n` is an unsigned integer. An edit's `stream` must be `false` or `0` if present.
- Generation and edit accept `output_format=gif` with optional `frame_count` (2–16) and `frame_duration_ms` (20–2000). These are sibling integers, sent as decimal text in multipart; neither is allowed for other formats. `output_format=png` is omitted.
- Edit image parts need an `image/` content type of at most 128 bytes, or a `.png`, `.jpg`, `.jpeg`, `.webp`, or `.gif` filename if the type is missing. The gateway enforces upload size limits.

### Response observation

The child observes each attempt before passing decoded bytes to the gateway. Search and images use the general SDK observer. Responses HTTP and WebSocket use the Codex classifier. Neither observer estimates missing usage.

`response.created` and `response.in_progress` provide early model and tier values, never billable counters. A terminal event may replace those values. `response.completed` and `response.incomplete` with reason `interrupted` require a valid response object for success. An absent or null object is not a terminal. A malformed object fails the stream. Missing usage alone does not make an otherwise valid completion fail.

Other incomplete responses and `response.failed` indicate failure. An `error` event ends the stream for recognized failure codes. WebSocket also recognizes a non-success status, connection-limit errors and missing previous responses. Unknown notifications, `response.cancelled`, `[DONE]` and SSE event names alone do not end the stream. The gateway handles disconnects, retries, interrupt correlation and billing.

## OAuth, models, and quotas

`oauth.endpoints/v1` provides the issuer and Responses base URL. `oauth.authorize_url/v1` constructs the PKCE S256 authorization URL. Authorization and token exchange use `http://localhost:1455/auth/callback` as the redirect. `oauth.parse_callback/v1` checks the loopback scheme, host, port and path, and extracts a nonempty code and state. Complete authorization through the gateway using that callback. Restart an unfinished flow if the connector build changes.

The child exchanges authorization codes with `oauth.exchange/v1` and refreshes tokens with `oauth.refresh/v1`. It also sends model discovery, quota and reset-credit requests. The gateway persists credentials and account state. A refresh may update a subset of tokens but must return at least one nonempty token. Permanent refresh failures require reauthorization. Quota observations are not billable request usage.
