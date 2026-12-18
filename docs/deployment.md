# Install the Codex connector

Use a trusted `codex-connector` executable archive for `x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu`. Official builds target Debian bookworm and require glibc symbols no newer than 2.36. An older shared library package cannot run as a child.

## Configure the gateway

1. [Verify the archive and its contents](child.md#install-a-trusted-build). Compare the executable SHA-256 with the trusted build output.
2. Install the executable in a versioned directory controlled by the administrator. Use a regular file owned by root or the gateway user. Set mode `0755`. The executable runs as the gateway user and can read provider credentials.
3. Set the absolute path and executable digest in gateway TOML. Replace the example values below.

```toml
[plugins]
executable = "/opt/connectors/VERSION/codex-connector"
sha256 = "<64 lowercase hex digits>"
```

4. Start the gateway. Do not start the connector as a separate service. Confirm its status and digest in the Console, then check its [settings](configuration.md).

## Upgrade or roll back

Drain active requests before stopping the gateway. Preserve the previous binary, digest, settings and consistent database and spool backups. Switch the path and digest together. Restart the gateway and check readiness. A WebSocket continuation cannot move to a new socket. Restart unfinished OAuth flows after a connector change.

Only restore a previous pair if both programs support the persisted state. Reconcile pending token and financial operations before resuming traffic.
