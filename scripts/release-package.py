#!/usr/bin/env python3
"""Build and verify trusted Codex child release archives."""

import gzip
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

from package_licenses import dependency_licenses

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE_REPOSITORY = "https://github.com/oai404iao/ai-gateway-connectors"
BINARY = "codex-connector"
TARGET_MACHINES = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}
GLIBC_BASELINE = (2, 36)
MAX_ARCHIVE_MEMBERS = 10_000
MAX_ARCHIVE_BYTES = 512 * 1024 * 1024
MAX_MEMBER_BYTES = 256 * 1024 * 1024


def build_child(target, package_id):
    build = subprocess.run(
        ["cargo", "build", "--locked", "--release", "--package", "ai-gateway-connector-codex",
         "--bin", BINARY, "--target", target, "--message-format=json"],
        cwd=ROOT, stdout=subprocess.PIPE, text=True,
    )
    executables = []
    for line in build.stdout.splitlines():
        message = json.loads(line)
        if message["reason"] == "compiler-message":
            print(message["message"]["rendered"], file=sys.stderr, end="")
        if (message["reason"] == "compiler-artifact" and message["package_id"] == package_id
                and message["target"]["name"] == BINARY and message["target"]["kind"] == ["bin"]
                and message.get("executable")):
            executables.append(pathlib.Path(message["executable"]))
    build.check_returncode()
    if len(executables) != 1:
        raise ValueError("Cargo did not report exactly one Codex executable artifact")
    return executables[0]


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def verify_glibc_requirements(version_info):
    names = set(re.findall(r"Name:\s+(GLIBC_\S+)", version_info))
    if not names:
        raise ValueError("executable has no inspectable GNU libc version requirements")
    for name in names:
        suffix = name.removeprefix("GLIBC_")
        if not re.fullmatch(r"\d+\.\d+(?:\.\d+)?", suffix):
            raise ValueError("executable requires an unsupported GNU libc ABI")
        version = tuple(int(part) for part in suffix.split("."))
        padded = (*version, *(0 for _ in range(3 - len(version))))
        if padded > (*GLIBC_BASELINE, 0):
            raise ValueError("executable requires GNU libc newer than Debian bookworm (2.36)")


def inspect_child(path, target):
    with path.open("rb") as source:
        header = source.read(20)
    if (
        len(header) != 20
        or header[:6] != b"\x7fELF\x02\x01"
        or int.from_bytes(header[18:20], "little") != TARGET_MACHINES[target]
    ):
        raise ValueError("executable is not a supported 64-bit little-endian ELF target")
    verify_glibc_requirements(subprocess.check_output(
        ["readelf", "--version-info", "--wide", str(path)], text=True,
    ))


def source_revision(development):
    if development:
        return "uncommitted"
    if subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=all"], cwd=ROOT):
        raise ValueError("release packaging requires a clean checkout; use --development for local checks")
    return subprocess.check_output(["git", "rev-parse", "--verify", "HEAD^{commit}"], cwd=ROOT, text=True).strip()


def verify_provenance(info, development):
    if info.get("source_repository") != SOURCE_REPOSITORY:
        raise ValueError("unexpected source repository")
    revision = info.get("source_revision")
    if development and revision == "uncommitted":
        return
    if not isinstance(revision, str) or not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("release package requires a full source commit")
    if subprocess.check_output(["git", "cat-file", "-t", revision], cwd=ROOT, text=True).strip() != "commit":
        raise ValueError("source revision is not a commit")
    manifest = subprocess.check_output(["git", "show", f"{revision}:Cargo.toml"], cwd=ROOT, text=True)
    if tomllib.loads(manifest)["workspace"]["package"]["version"] != info["connector_version"]:
        raise ValueError("source commit version does not match packaged connector version")
    lock = subprocess.check_output(["git", "show", f"{revision}:Cargo.lock"], cwd=ROOT, text=True)
    sdk_sources = [p.get("source") for p in tomllib.loads(lock)["package"]
                   if p["name"] == "ai-gateway-connector-sdk"]
    sdk_source = info.get("sdk_source")
    if sdk_source == "workspace:sdk" and sdk_sources == [None]:
        workspace = tomllib.loads(manifest)["workspace"]
        if workspace.get("dependencies", {}).get("ai-gateway-connector-sdk") != {"path": "sdk"}:
            raise ValueError("SDK source does not match the workspace manifest")
        subprocess.run(["git", "cat-file", "-e", f"{revision}:sdk/src/lib.rs"], cwd=ROOT, check=True)
        return
    raise ValueError("SDK source does not match the workspace lockfile")


def build(version, target, development):
    if target not in TARGET_MACHINES or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("invalid version or target")
    revision = source_revision(development)
    check_version = [ROOT / "scripts/check-release-version.sh", version]
    if not development:
        check_version.append("--require-pinned-sdk")
    subprocess.run(check_version, cwd=ROOT, check=True)
    metadata = json.loads(
        subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target], cwd=ROOT)
    )
    package_id, = [p["id"] for p in metadata["packages"] if p["id"] in metadata["workspace_members"]
                   and p["name"] == "ai-gateway-connector-codex"]
    source = build_child(target, package_id)
    target_directory = pathlib.Path(metadata["target_directory"])
    output = target_directory / ("child-package" if development else "release-package")
    output.mkdir(parents=True, exist_ok=True)
    name = f"{BINARY}-{version}-{target}"
    archive = output / f"{name}.tar.gz"
    with tempfile.TemporaryDirectory(prefix=".package-", dir=output) as temporary:
        stage = pathlib.Path(temporary) / name
        stage.mkdir()
        shutil.copyfile(source, stage / BINARY)
        (stage / BINARY).chmod(0o755)
        for filename in ("LICENSE", "README.md", "CHANGELOG.md"):
            shutil.copyfile(ROOT / filename, stage / filename)
        shutil.copytree(ROOT / "docs", stage / "docs")
        sdk_source = dependency_licenses(stage, metadata)
        if source_revision(development) != revision:
            raise ValueError("source commit changed during release build")
        write_json(
            stage / "build-info.json",
            {
                "schema_version": 1,
                "ipc_version": 1,
                "connector_version": version,
                "target": target,
                "glibc_baseline": ".".join(map(str, GLIBC_BASELINE)),
                "executable": BINARY,
                "executable_sha256": sha256(stage / BINARY),
                "source_repository": SOURCE_REPOSITORY,
                "source_revision": revision,
                "sdk_source": sdk_source,
            },
        )
        files = sorted(path for path in stage.rglob("*") if path.is_file())
        (stage / "SHA256SUMS").write_text(
            "".join(f"{sha256(path)}  {path.relative_to(stage).as_posix()}\n" for path in files)
        )
        pending = pathlib.Path(temporary) / archive.name
        with tarfile.open(pending, "w:gz") as destination:
            destination.add(stage, arcname=name)
        checksum = pending.with_suffix(".gz.sha256")
        checksum.write_text(f"{sha256(pending)}  {archive.name}\n")
        verify(pending, development)
        pending.replace(archive)
        checksum.replace(output / checksum.name)
    print(archive)


class BoundedArchiveReader:
    def __init__(self, source):
        self.source = source
        self.read_bytes = 0

    def read(self, size):
        remaining = MAX_ARCHIVE_BYTES - self.read_bytes
        data = self.source.read(min(size, remaining + 1) if size >= 0 else remaining + 1)
        self.read_bytes += len(data)
        if self.read_bytes > MAX_ARCHIVE_BYTES:
            raise ValueError("archive exceeds the uncompressed size limit")
        return data


def extract_archive(archive, destination):
    if destination.is_symlink() or not destination.is_dir() or any(destination.iterdir()):
        raise ValueError("archive destination must be a fresh private directory")
    if archive.stat().st_size > MAX_ARCHIVE_BYTES:
        raise ValueError("archive exceeds the compressed size limit")
    seen = set()
    total_bytes = 0
    with gzip.open(archive, "rb") as expanded:
        with tarfile.open(fileobj=BoundedArchiveReader(expanded), mode="r|") as source:
            for member in source:
                if len(seen) >= MAX_ARCHIVE_MEMBERS:
                    raise ValueError("archive exceeds the member count limit")
                name = member.name
                path = pathlib.PurePosixPath(name)
                if (
                    not name or len(name) > 4096 or len(path.parts) > 32
                    or path.is_absolute() or pathlib.PureWindowsPath(name).drive
                    or "\\" in name or any(ord(char) < 32 or ord(char) == 127 for char in name)
                    or any(part in ("", ".", "..") for part in name.split("/"))
                    or path.as_posix() != name
                ):
                    raise ValueError("archive contains an unsafe or noncanonical path")
                normalized = path.as_posix()
                if normalized in seen:
                    raise ValueError("archive contains duplicate entries")
                seen.add(normalized)
                if member.type not in (tarfile.REGTYPE, tarfile.AREGTYPE, tarfile.DIRTYPE) \
                        or member.sparse is not None:
                    raise ValueError("archive contains nonregular entries")
                if not 0 <= member.size <= MAX_MEMBER_BYTES or (member.isdir() and member.size):
                    raise ValueError("archive member exceeds the size limit")
                total_bytes += member.size
                if total_bytes > MAX_ARCHIVE_BYTES:
                    raise ValueError("archive exceeds the total size limit")
                parent = destination
                for part in path.parts if member.isdir() else path.parts[:-1]:
                    parent /= part
                    parent.mkdir(mode=0o700, exist_ok=True)
                    if parent.is_symlink() or not parent.is_dir():
                        raise ValueError("archive entry conflicts with a directory")
                if member.isdir():
                    continue
                contents = source.extractfile(member)
                if contents is None:
                    raise ValueError("archive regular file has no contents")
                with contents, (destination / normalized).open("xb") as output:
                    os.fchmod(output.fileno(), 0o600)
                    remaining = member.size
                    while remaining:
                        chunk = contents.read(min(remaining, 1024 * 1024))
                        if not chunk:
                            raise ValueError("archive member is truncated")
                        output.write(chunk)
                        remaining -= len(chunk)


def verify(archive, development):
    archive = archive.resolve()
    checksum = archive.with_suffix(archive.suffix + ".sha256").read_text()
    if checksum != f"{sha256(archive)}  {archive.name}\n":
        raise ValueError("archive checksum mismatch")
    with tempfile.TemporaryDirectory(prefix=".verify-", dir=archive.parent) as temporary:
        extraction = pathlib.Path(temporary)
        extract_archive(archive, extraction)
        roots = list(extraction.iterdir())
        if len(roots) != 1 or not roots[0].is_dir():
            raise ValueError("archive must contain a single package directory")
        stage = roots[0]
        files = {path.relative_to(stage).as_posix() for path in stage.rglob("*") if path.is_file()}
        required = {
            BINARY,
            "docs/child.md",
            "build-info.json",
            "SHA256SUMS",
            "LICENSE",
            "THIRD_PARTY_NOTICES.md",
            "docs/deployment.md",
            "docs/releasing.md",
        }
        if not required.issubset(files) or not any(name.startswith("LICENSES/") for name in files):
            raise ValueError("missing release or license materials")
        checked = set()
        for line in (stage / "SHA256SUMS").read_text().splitlines():
            digest, filename = line.split("  ", 1)
            if filename not in files or filename in checked or sha256(stage / filename) != digest:
                raise ValueError(f"invalid package checksum: {filename}")
            checked.add(filename)
        if checked != files - {"SHA256SUMS"}:
            raise ValueError("incomplete checksum set")
        info = json.loads((stage / "build-info.json").read_text())
        verify_provenance(info, development)
        if info["schema_version"] != 1 or info["ipc_version"] != 1:
            raise ValueError("unsupported build-info schema or IPC version")
        if info["glibc_baseline"] != ".".join(map(str, GLIBC_BASELINE)):
            raise ValueError("unsupported GNU libc baseline")
        if info["executable"] != BINARY or info["executable_sha256"] != sha256(stage / BINARY):
            raise ValueError("build-info executable digest mismatch")
        if stage.name != f"{BINARY}-{info['connector_version']}-{info['target']}" or archive.name != stage.name + ".tar.gz":
            raise ValueError("archive name does not match build-info")
        executable = stage / BINARY
        inspect_child(executable, info["target"])
        executable.chmod(0o700)
        subprocess.run(["cargo", "test", "--locked", "--test", "child"], cwd=ROOT, check=True,
                       env={**os.environ, "CODEX_TEST_EXECUTABLE": str(executable)})
        print(f"{sha256(executable)}  {BINARY}")
    print(f"verified {archive.name}")


if __name__ == "__main__":
    try:
        args = sys.argv[1:]
        development = args[-1:] == ["--development"]
        if development:
            args.pop()
        if len(args) == 3 and args[0] == "build":
            build(args[1], args[2], development)
        elif len(args) == 2 and args[0] == "verify":
            verify(pathlib.Path(args[1]), development)
        else:
            raise ValueError("usage: release-package.py (build VERSION TARGET | verify ARCHIVE) [--development]")
    except (ValueError, KeyError, OSError, tarfile.TarError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error
