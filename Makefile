.PHONY: help check-docs check-fast check verify-dev

VERSION := $(shell python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')

help:
	@echo "Targets:"
	@echo "  make check-docs  - Validate Markdown structure and docs/index.md links"
	@echo "  make check-fast  - Run docs, fmt, clippy (-D warnings), and shell syntax checks"
	@echo "  make check       - Run check-fast plus workspace tests and packaging unit tests"
	@echo "  make verify-dev  - Run full native development package verification (VERSION=$(VERSION))"

check-docs:
	python3 scripts/check-docs.py
	git diff --check

check-fast: check-docs
	bash -n scripts/*.sh
	cargo fmt --check
	cargo clippy --locked --workspace --all-targets -- -D warnings

check: check-fast
	cargo test --locked --workspace
	python3 scripts/test-release-package.py

verify-dev:
	./scripts/verify-release.sh "$(VERSION)" --development
