# Release a connector package

## Prepare the executable archive

1. Choose a new workspace version in `Cargo.toml`. Update `Cargo.lock` and add a dated [changelog](../CHANGELOG.md) entry. Review the local SDK with the connector. Never replace a published tag.
2. Run `make check` and `make verify-child` for local changes. Check the [IPC contract](child.md) against the target gateway.
3. On a clean release commit, run `./scripts/verify-release.sh VERSION`. It checks the workspace, selects the executable reported by Cargo and verifies the extracted archive. Release output goes to `target/release-package/`.

To verify a trusted archive separately, run `python3 scripts/release-package.py verify ARCHIVE` in a checkout containing the recorded commit. Use `--development` only for a development archive. Verification checks file and archive digests, ELF architecture, glibc, licenses and source provenance, then runs loopback tests against the extracted executable. It executes code and does not authenticate the publisher.

## Publish an annotated tag

After approval and successful CI on `main`, create a new annotated `vX.Y.Z` tag for the release commit. The workflow checks ancestry, version, changelog and workspace SDK. It builds on x86-64 and ARM64 in the pinned Rust bookworm image. Only the publishing job has write access. Check that both `codex-connector-VERSION-TARGET.tar.gz` archives and their `.sha256` files appear on the release. Preserve corresponding source, licenses and notices when redistributing binaries.
