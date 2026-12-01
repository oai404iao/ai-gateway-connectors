#!/usr/bin/env python3
"""Validate repository Markdown structure, local links, and docs/index.md coverage."""

from __future__ import annotations

import re
import sys
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parent.parent
MARKDOWN_LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")


def markdown_files() -> list[Path]:
    files = [REPO_ROOT / "README.md", REPO_ROOT / "AGENTS.md"]
    files.extend(sorted((REPO_ROOT / "docs").rglob("*.md")))
    return files


def content_lines_outside_fences(lines: list[str]) -> list[tuple[int, str]]:
    outside: list[tuple[int, str]] = []
    fence: str | None = None
    for line_number, line in enumerate(lines, 1):
        marker = line.lstrip()[:3]
        if marker in {"```", "~~~"}:
            if fence is None:
                fence = marker
            elif fence == marker:
                fence = None
            continue
        if fence is None:
            outside.append((line_number, line))
    return outside


def check_file(path: Path) -> tuple[list[str], set[Path]]:
    errors: list[str] = []
    linked_targets: set[Path] = set()
    lines = path.read_text(encoding="utf-8").splitlines()
    outside = content_lines_outside_fences(lines)

    h1 = [line for _, line in outside if line.startswith("# ")]
    if len(h1) != 1:
        errors.append(f"{path.relative_to(REPO_ROOT)}: expected one H1, found {len(h1)}")

    for line_number, line in outside:
        for raw_target in MARKDOWN_LINK.findall(line):
            target = raw_target.strip().split(maxsplit=1)[0].strip("<>")
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            path_target = target.split("#", 1)[0]
            if not path_target:
                continue
            resolved = (path.parent / path_target).resolve()
            if not resolved.exists():
                errors.append(
                    f"{path.relative_to(REPO_ROOT)}:{line_number}: "
                    f"missing local link target {target}"
                )
            else:
                linked_targets.add(resolved)

    return errors, linked_targets


def main() -> int:
    files = markdown_files()
    errors: list[str] = []
    index_links: set[Path] = set()
    index_path = (REPO_ROOT / "docs" / "index.md").resolve()

    for path in files:
        if not path.exists():
            errors.append(f"{path.relative_to(REPO_ROOT)}: file does not exist")
            continue
        file_errors, targets = check_file(path)
        errors.extend(file_errors)
        if path.resolve() == index_path:
            index_links = targets

    for doc_file in sorted((REPO_ROOT / "docs").glob("*.md")):
        if doc_file.resolve() == index_path:
            continue
        if doc_file.resolve() not in index_links:
            errors.append(
                f"{doc_file.relative_to(REPO_ROOT)}: not linked from docs/index.md"
            )

    if errors:
        print("documentation validation failed:", file=sys.stderr)
        for error in errors:
            print(f"- {error}", file=sys.stderr)
        return 1

    print(f"documentation validation passed ({len(files)} Markdown files)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
