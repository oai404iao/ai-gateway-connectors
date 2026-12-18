"""Collect license material for the Codex executable archive."""

import pathlib
import shutil

ROOT = pathlib.Path(__file__).resolve().parent.parent


def dependency_licenses(stage, metadata):
    notices = [
        "# Third-party notices",
        "",
        "Generated from the locked Cargo dependency graph. These license texts",
        "and notices accompany binary redistribution; see LICENSE for project terms.",
        "",
    ]
    sdk_source = None
    for package in sorted(metadata["packages"], key=lambda item: (item["name"], item["version"])):
        if package["id"] in metadata["workspace_members"]:
            if package["name"] == "ai-gateway-connector-sdk":
                if pathlib.Path(package["manifest_path"]).resolve() != ROOT / "sdk/Cargo.toml":
                    raise ValueError("unexpected workspace SDK path")
                sdk_source = "workspace:sdk"
            continue
        name = f'{package["name"]}-{package["version"]}'
        source = pathlib.Path(package["manifest_path"]).parent
        destination = stage / "LICENSES" / name
        destination.mkdir(parents=True)
        texts = [
            path
            for path in source.iterdir()
            if path.name.lower().startswith(("license", "licence", "copying", "notice"))
        ]
        if package.get("license_file"):
            declared = source / package["license_file"]
            if declared not in texts:
                texts.append(declared)
        if not texts and name == "alloc-stdlib-0.3.0":
            # The std wrapper omits the shared repository license from its crate archive.
            texts = [pathlib.Path(other["manifest_path"]).parent / "LICENSE"
                     for other in metadata["packages"]
                     if other["name"] == "alloc-no-stdlib"
                     and other["repository"] == package["repository"]
                     and other["license"] == package["license"]]
        if not texts and package.get("license") == "AGPL-3.0-only":
            texts = [ROOT / "LICENSE"]
        if not texts:
            raise ValueError(f"missing dependency license material: {name}")
        for text in texts:
            if text.is_dir():
                shutil.copytree(text, destination / text.name, dirs_exist_ok=True)
            else:
                shutil.copyfile(text, destination / text.name)
        notices.extend(
            [
                f"## {name}",
                "",
                f"License expression: `{package.get('license') or 'see license files'}`",
                "",
                f"License material: `LICENSES/{name}/`",
                "",
            ]
        )
    if sdk_source is None:
        raise ValueError("locked dependency graph has no connector SDK")
    (stage / "THIRD_PARTY_NOTICES.md").write_text("\n".join(notices))
    return sdk_source
