# Codex protocol

## Compatibility

The native connector identifies itself as `codex`. Use a gateway with ABI 1 and command protocol 3 that takes operation capabilities from `attempt.describe/v1`. The plugin receives compiled settings in `metadata.settings` and supplies an opaque request context. A matching CPU architecture or ABI alone does not establish command compatibility.

The exported manifest lists supported commands and operations; release packages ship a copy as `manifest.json`. Provider settings use [schema 1](configuration.md). Package metadata and SDK provenance are described in [Development](development.md#archive-contents).

## Supported operations

These are connector operation IDs for gateway routing, not additional HTTP endpoints. Each has one transport:

| Operation | Transport | Request |
| --- | --- | --- |
| `responses` | `sse` | HTTP Responses with `stream: true` and `store: false` |
| `responses-ws` | `websocket` | Sequential `response.create`; continuation requires the same eligible upstream connection |
| `web_search` | `non_stream` | Standalone search with its own request fields and route |
| `images_generation` | `non_stream` | JSON generation request |
| `images_edit` | `non_stream` | Gateway captures client multipart data and streams the plugin's JSON/base64 edit format |

For Responses HTTP and WebSocket, `attempt.headers` strips caller-supplied `x-codex-routing-hint` and generates the hint from the final wire `model` and `service_tier` passed by the gateway. Outbound JSON body validation passes through unknown fields and unrecognized values while keeping explicit overrides, ignored fields (such as `null` `prompt_cache_options` and sampling parameters), and explicit rejections intact.

### Image restrictions

- Generation accepts `model`, `prompt`, `background`, `n`, `quality`, and `size`. Edit requires `model`, `prompt` and one to five input images, with no mask or duplicate text fields. `input_fidelity` and `output_compression` are unsupported.
- For an edit, `background` accepts `transparent`, `opaque`, or `auto`; `quality` accepts `low`, `medium`, `high`, or `auto`. `n` is an unsigned integer. An edit's `stream` must be `false` or `0` if present.
- Generation and edit accept `output_format=gif` with optional `frame_count` (2–16) and `frame_duration_ms` (20–2000). These are sibling integers, sent as decimal text in multipart; neither is allowed for other formats. `output_format=png` is omitted.
- Edit image parts need an `image/` content type of at most 128 bytes, or a `.png`, `.jpg`, `.jpeg`, `.webp`, or `.gif` filename if the type is missing. The gateway enforces upload size limits.

### Operation descriptors and usage

`attempt.describe/v1` takes an operation and returns its capability flags, supported transport, response mode, and usage descriptor. All Codex operations declare `auth_mode: host_oauth` and select `session-id`, `thread-id`, and `x-codex-window-id` for the request context, subject to gateway header policy. They return provider responses unchanged and declare `{"parser":"general","format":"open_ai_responses"}` for usage. The gateway parses the actual upstream counters.

## OAuth, models, and quotas

`oauth.endpoints/v1` provides the issuer and Responses base URL. `oauth.authorize_url/v1` constructs the PKCE S256 authorization URL. Authorization and token exchange use `http://localhost:1455/auth/callback` as the redirect. `oauth.parse_callback/v1` checks the loopback scheme, host, port and path, and extracts a nonempty code and state. Complete authorization through the gateway using that callback. Restart an unfinished flow if the plugin generation changes.

`oauth.exchange_plan/v1` and `oauth.refresh_plan/v1` build token requests. `oauth.exchange_parse/v1` and `oauth.refresh_parse/v1` parse the gateway's token responses. The connector also exports the seven legacy command names without the `oauth.` prefix and `/v1` suffix.

The connector plans token exchange, refresh, model discovery, quota reads and reset-credit consumption; the gateway executes the plans. A refresh may update a subset of tokens but must return at least one nonempty token. Permanent refresh failures require reauthorization. A failed backend request is not by itself a reason to replace credentials. Quota-window observations are account data, not billable request usage.
