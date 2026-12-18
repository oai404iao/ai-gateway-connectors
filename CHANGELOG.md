# Changelog

Notable changes are recorded here using Keep a Changelog and Semantic Versioning.
For the current source contract, see [Codex compatibility](docs/codex.md).

## [Unreleased]

### Changed

- Ship only the Linux `codex-connector` child executable. It owns provider TLS and OAuth transport. The gateway retains credentials, routing and billing.
- Keep response-observer-v4 behavior in the workspace SDK and replace the shared-library fixture with integration tests.

## [0.2.3] - 2026-12-03

### Changed

- Relax outbound JSON body validation to passthrough for unknown fields while preserving fingerprint normalization and explicit rejections.

## [0.2.2] - 2026-12-02

### Fixed

- Reject OAuth refresh responses that provide no nonempty token while continuing to accept valid partial updates.
- Reject identity header settings that cannot be used in maintenance requests, reporting the offending field before activation.
- Validate body and header preparation against the same operation/transport pairs advertised by the protocol-3 descriptor.

### Changed

- **Host contract:** operation capabilities are returned by `attempt.describe/v1`, not a separate `attempt.capabilities` command. `endpoints` returns the issuer and Responses base URL only; OAuth plans still use the loopback callback. Settings accept schema 1 and do not declare a migration command. Use this build with a gateway that consumes these contracts.
- Package verification checks the command surface required by the gateway. Development builds and clean release sources are distinguished in package provenance.

## [0.2.1] - 2026-11-20

### Changed

- Codex requires command protocol 3, with explicit operation transports and
  pass-through responses. ABI 1, settings schema 1, and the reviewed SDK pin are
  unchanged.
- Usage descriptors select the gateway's general parser for upstream Responses
  counters across HTTP, WebSocket, standalone search, and Images.
- Responses HTTP and WebSocket strip caller-supplied routing hints and accept
  prompt-cache TTLs of `30m` and `12h`. Images generation and edit support GIF
  output with optional frame count and duration.
- Native package verification checks pure typed descriptors and rejects response
  adaptation. Packaging supports isolated `CARGO_TARGET_DIR` builds.
- User documentation is organized into installation, configuration, Codex
  reference, development, and release guides, with a documentation index and
  repository `AGENTS.md`.

## [0.2.0] - 2026-10-09

### Added

- Plugin-owned settings descriptions, defaults, validation, compilation, and
  explicit schema migration commands for gateway management.
- Credential-stable installation identity, provider-owned privacy normalization,
  outbound body/header policy, and multipart field validation.
- Tests for settings isolation, fingerprint removal, pre-split installation UUID
  compatibility, and preservation of gateway billing-metadata filtering.

### Changed

- Required manifest protocol 2 and SDK 0.2's immutable configured-generation
  contract; native C ABI remained version 1. Older hosts reject the manifest.
- Request and maintenance commands use compiled plugin settings instead of
  gateway-interpreted identity fields. Request identity is opaque to the host.
- Installation guidance uses managed directories and explicit hot activation,
  with generation-isolated requests and retained native libraries.

## [0.1.0] - 2026-10-08

### Added

- Independently installed Codex connector implementing ai-gateway native ABI 1.
- OAuth exchange/refresh, model discovery, quota observations, and Responses,
  WebSocket, standalone search, and Images request adaptation commands.
- GNU Linux x86_64/aarch64 release archives with manifests, SHA-256 checksums,
  source and SDK provenance, AGPL license, and dependency notices.
