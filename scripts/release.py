#!/usr/bin/env python3
"""Release preparation, version verification, and changelog extraction helper."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CARGO_TOML = ROOT / "Cargo.toml"
TAURI_CONF = ROOT / "src-tauri" / "tauri.conf.json"
UI_PACKAGE = ROOT / "ui" / "package.json"
CHANGELOG = ROOT / "CHANGELOG.md"

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$")
WORKSPACE_SECTION_RE = re.compile(
    r"(^\[workspace\.package\]\s*\n(?:(?!\[).*\n)*?version\s*=\s*\")([^\"]+)(\")",
    re.MULTILINE,
)

INSTALL_NOTES = """\

---

### Downloads & Unsigned Build Notes

Choose the installer for your platform below:
- **macOS:** `.dmg`
- **Windows:** `.msi` or `.exe` (NSIS)
- **Linux:** `.AppImage`, `.deb`, or `.rpm`

> **Unsigned pre-1.0 builds:** These installers are not yet code-signed or notarized.
> - **macOS:** If Gatekeeper warns on first launch, right-click the app and choose **Open** (or allow it in *System Settings → Privacy & Security*).
> - **Windows:** If SmartScreen warns on first run, click **More info → Run anyway**.
"""


def run(cmd: list[str], *, check: bool = True, capture: bool = False) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=ROOT,
        check=check,
        text=True,
        capture_output=capture,
    )


def read_versions() -> dict[str, str]:
    cargo_text = CARGO_TOML.read_text(encoding="utf-8")
    match = WORKSPACE_SECTION_RE.search(cargo_text)
    if not match:
        raise SystemExit("Could not find [workspace.package] version in Cargo.toml")
    cargo_version = match.group(2)

    tauri_data = json.loads(TAURI_CONF.read_text(encoding="utf-8"))
    tauri_version = str(tauri_data.get("version", ""))

    ui_data = json.loads(UI_PACKAGE.read_text(encoding="utf-8"))
    ui_version = str(ui_data.get("version", ""))

    return {
        "Cargo.toml": cargo_version,
        "src-tauri/tauri.conf.json": tauri_version,
        "ui/package.json": ui_version,
    }


def validate_version(raw: str) -> str:
    version = raw.removeprefix("v")
    if not SEMVER_RE.match(version):
        raise SystemExit(f"Invalid SemVer version: {raw!r} (expected X.Y.Z)")
    return version


def update_manifests(version: str) -> None:
    cargo_text = CARGO_TOML.read_text(encoding="utf-8")
    new_cargo_text, count = WORKSPACE_SECTION_RE.subn(rf"\g<1>{version}\g<3>", cargo_text, count=1)
    if count != 1:
        raise SystemExit("Failed to update [workspace.package] version in Cargo.toml")
    CARGO_TOML.write_text(new_cargo_text, encoding="utf-8")

    tauri_text = TAURI_CONF.read_text(encoding="utf-8")
    new_tauri_text, count = re.subn(
        r'("version"\s*:\s*")[^"]+(")',
        rf"\g<1>{version}\g<2>",
        tauri_text,
        count=1,
    )
    if count != 1:
        raise SystemExit("Failed to update version in src-tauri/tauri.conf.json")
    TAURI_CONF.write_text(new_tauri_text, encoding="utf-8")

    ui_text = UI_PACKAGE.read_text(encoding="utf-8")
    new_ui_text, count = re.subn(
        r'("version"\s*:\s*")[^"]+(")',
        rf"\g<1>{version}\g<2>",
        ui_text,
        count=1,
    )
    if count != 1:
        raise SystemExit("Failed to update version in ui/package.json")
    UI_PACKAGE.write_text(new_ui_text, encoding="utf-8")


def roll_changelog(version: str, release_date: str) -> None:
    text = CHANGELOG.read_text(encoding="utf-8")
    if f"## [{version}]" in text:
        raise SystemExit(f"CHANGELOG.md already contains a section for [{version}]")

    marker = "## [Unreleased]"
    if marker not in text:
        raise SystemExit("CHANGELOG.md is missing an '## [Unreleased]' section")

    updated = text.replace(
        marker,
        f"{marker}\n\n## [{version}] - {release_date}",
        1,
    )
    CHANGELOG.write_text(updated, encoding="utf-8")


def extract_changelog_section(version: str) -> str:
    text = CHANGELOG.read_text(encoding="utf-8")
    pattern = re.compile(
        rf"^## \[{re.escape(version)}\](?: - [^\n]+)?\n(.*?)(?=^## \[|\Z)",
        re.MULTILINE | re.DOTALL,
    )
    match = pattern.search(text)
    if not match:
        raise SystemExit(f"Could not find section for [{version}] in CHANGELOG.md")
    return match.group(1).strip()


def cmd_verify(args: argparse.Namespace) -> None:
    expected = validate_version(args.tag)
    versions = read_versions()
    mismatches = {name: ver for name, ver in versions.items() if ver != expected}
    if mismatches:
        details = ", ".join(f"{name}={ver}" for name, ver in mismatches.items())
        raise SystemExit(f"Version mismatch for tag {args.tag!r} (expected {expected}): {details}")
    print(f"All manifest versions match {expected}: {versions}")


def cmd_notes(args: argparse.Namespace) -> None:
    version = validate_version(args.tag)
    body = extract_changelog_section(version)
    if not body:
        body = f"Release v{version}."
    if args.with_install_notes:
        body = f"{body}{INSTALL_NOTES}"
    print(body)


def cmd_prepare(args: argparse.Namespace) -> None:
    version = validate_version(args.version)
    tag = f"v{version}"

    status = run(["git", "status", "--porcelain"], capture=True).stdout.strip()
    if status:
        raise SystemExit("Working tree is not clean. Commit or stash changes before running release.")

    branch = run(["git", "branch", "--show-current"], capture=True).stdout.strip()
    if branch != "main":
        raise SystemExit(f"Releases must be cut from 'main' (currently on {branch!r}).")

    existing = run(["git", "tag", "--list", tag], capture=True).stdout.strip()
    if existing:
        raise SystemExit(f"Tag {tag} already exists.")

    today = dt.date.today().isoformat()
    update_manifests(version)
    roll_changelog(version, today)

    # Refresh Cargo.lock for workspace crates only (offline-friendly).
    run(["cargo", "update", "--workspace", "--offline"])

    run(
        [
            "git",
            "add",
            "Cargo.toml",
            "Cargo.lock",
            "src-tauri/tauri.conf.json",
            "ui/package.json",
            "CHANGELOG.md",
        ]
    )
    run(["git", "commit", "-m", f"chore(release): {tag}"])
    run(["git", "tag", "-a", tag, "-m", f"AetherMaps {tag}"])

    print(f"Prepared release {tag} on main.")
    print(f"Review the commit, then push with: git push origin main {tag}")


def main() -> None:
    parser = argparse.ArgumentParser(description="AetherMaps release helper")
    sub = parser.add_subparsers(dest="command", required=True)

    p_verify = sub.add_parser("verify", help="Verify tag matches all manifest versions")
    p_verify.add_argument("tag", help="Release tag (e.g. v0.1.0)")
    p_verify.set_defaults(func=cmd_verify)

    p_notes = sub.add_parser("notes", help="Extract changelog notes for a release tag")
    p_notes.add_argument("tag", help="Release tag (e.g. v0.1.0)")
    p_notes.add_argument(
        "--with-install-notes",
        action="store_true",
        help="Append download formats and unsigned-build notes",
    )
    p_notes.set_defaults(func=cmd_notes)

    p_prepare = sub.add_parser("prepare", help="Bump versions, roll CHANGELOG, commit, and tag")
    p_prepare.add_argument("version", help="SemVer version (e.g. 0.1.0)")
    p_prepare.set_defaults(func=cmd_prepare)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    sys.exit(main())
