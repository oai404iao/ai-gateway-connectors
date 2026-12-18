# ai-gateway-connectors

`codex-connector` is a Rust child process for the Go [ai-gateway](https://github.com/oai404iao/ai_gateway). It sends Responses HTTP and WebSocket requests, standalone searches, and image requests. It also handles provider OAuth, model discovery and quotas. The gateway stores credentials and owns routing and billing.

## Get started

1. [Install a trusted executable](docs/deployment.md) for the gateway's Linux architecture. The gateway starts it over a private Unix socket.
2. Review the [provider identity and synthetic workspace settings](docs/configuration.md).
3. [Connect an account and assign routes](https://github.com/oai404iao/ai_gateway/blob/main/docs/user/codex.md). Installing the executable does not grant client access.

See the [Codex reference](docs/codex.md) for supported operations. Contributors can [build and test](docs/development.md) or [prepare a release](docs/releasing.md).

## License

Licensed under [AGPL-3.0-only](LICENSE). Preserve corresponding source, notices and dependency licenses when redistributing binaries.
