#!/usr/bin/env python3
"""Release preparation, version verification, and changelog extraction helper."""

from __future__ import annotations

import argparse
import datetime as dt
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CARGO_TOML = ROOT / "Cargo.toml"
CHANGELOG = ROOT / "CHANGELOG.md"

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$")
WORKSPACE_SECTION_RE = re.compile(
    r"(^\[workspace\.package\]\s*\n(?:(?!\[).*\n)*?version\s*=\s*\")([^\"]+)(\")",
    re.MULTILINE,
)

INSTALL_NOTES = """\

---

### Downloads

- **macOS (Apple Silicon only):** `.dmg`
- **Windows (x64):** `.msi` or `.exe` (NSIS)
- **Linux (x86_64):** `.AppImage`, `.deb`, or `.rpm`

Intel Macs are not officially supported or tested, but you can try [building from source](https://github.com/opelgrin/aethermaps#building-from-source).

> **First launch:** Pre-1.0 installers are not signed with a verified developer certificate, so your system may block them once.
> - **macOS:** Try to open the app, then go to *System Settings → Privacy & Security* and click **Open Anyway**.
> - **Windows:** If SmartScreen warns, click **More info → Run anyway**.
"""


def run(cmd: list[str], *, check: bool = True, capture: bool = False) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=ROOT,
        check=check,
        text=True,
        capture_output=capture,
    )


def read_version() -> str:
    match = WORKSPACE_SECTION_RE.search(CARGO_TOML.read_text(encoding="utf-8"))
    if not match:
        raise SystemExit("Could not find [workspace.package] version in Cargo.toml")
    return match.group(2)


def validate_version(raw: str) -> str:
    version = raw.removeprefix("v")
    if not SEMVER_RE.match(version):
        raise SystemExit(f"Invalid SemVer version: {raw!r} (expected X.Y.Z)")
    return version


def update_version(version: str) -> None:
    text = CARGO_TOML.read_text(encoding="utf-8")
    new_text, count = WORKSPACE_SECTION_RE.subn(rf"\g<1>{version}\g<3>", text, count=1)
    if count != 1:
        raise SystemExit("Failed to update [workspace.package] version in Cargo.toml")
    CARGO_TOML.write_text(new_text, encoding="utf-8")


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


def extract_changelog_section(name: str) -> str:
    text = CHANGELOG.read_text(encoding="utf-8")
    pattern = re.compile(
        rf"^## \[{re.escape(name)}\](?: - [^\n]+)?\n(.*?)(?=^## \[|\Z)",
        re.MULTILINE | re.DOTALL,
    )
    match = pattern.search(text)
    if not match or not match.group(1).strip():
        raise SystemExit(f"CHANGELOG.md has no entries under [{name}]")
    return match.group(1).strip()


def cmd_verify(args: argparse.Namespace) -> None:
    expected = validate_version(args.tag)
    actual = read_version()
    if actual != expected:
        raise SystemExit(f"Version mismatch: tag {args.tag!r} but Cargo.toml has {actual}")
    print(f"Cargo.toml version matches {expected}")


def cmd_notes(args: argparse.Namespace) -> None:
    version = validate_version(args.tag)
    body = extract_changelog_section(version)
    if args.with_install_notes:
        body = f"{body}\n{INSTALL_NOTES}"
    print(body)


def require_synced_main() -> None:
    """Require a clean checkout of main that matches origin/main exactly."""
    if run(["git", "status", "--porcelain"], capture=True).stdout.strip():
        raise SystemExit("Working tree is not clean. Commit or stash changes first.")

    branch = run(["git", "branch", "--show-current"], capture=True).stdout.strip()
    if branch != "main":
        raise SystemExit(f"Run this from 'main' (currently on {branch!r}).")

    run(["git", "fetch", "--tags", "origin", "main"])
    head = run(["git", "rev-parse", "HEAD"], capture=True).stdout.strip()
    upstream = run(["git", "rev-parse", "origin/main"], capture=True).stdout.strip()
    if head != upstream:
        raise SystemExit("Local main does not match origin/main. Run: git pull --ff-only")


def require_new_tag(tag: str) -> None:
    if run(["git", "tag", "--list", tag], capture=True).stdout.strip():
        raise SystemExit(f"Tag {tag} already exists.")


def cmd_prepare(args: argparse.Namespace) -> None:
    version = validate_version(args.version)
    tag = f"v{version}"
    branch = f"release/{tag}"

    require_synced_main()
    require_new_tag(tag)
    extract_changelog_section("Unreleased")  # Fail before editing anything if there are no notes.

    run(["git", "switch", "-c", branch])
    update_version(version)
    roll_changelog(version, dt.date.today().isoformat())

    # Refresh Cargo.lock for workspace crates only (offline-friendly).
    run(["cargo", "update", "--workspace", "--offline"])

    run(["git", "add", "Cargo.toml", "Cargo.lock", "CHANGELOG.md"])
    run(["git", "commit", "-m", f"chore(release): {tag}"])

    print(f"Prepared release {tag} on {branch}. Review the commit, then open a PR:")
    print(f"  git push -u origin {branch}")
    print("  gh pr create --fill")
    print(f"After it is merged: git switch main && git pull --ff-only && just release-tag {version}")


def cmd_tag(args: argparse.Namespace) -> None:
    version = validate_version(args.version)
    tag = f"v{version}"

    require_synced_main()
    require_new_tag(tag)
    actual = read_version()
    if actual != version:
        raise SystemExit(f"Cargo.toml on main has {actual}, not {version}. Is the release PR merged?")
    extract_changelog_section(version)

    run(["git", "tag", "-a", tag, "-m", f"AetherMaps {tag}"])

    commit = run(["git", "log", "-1", "--format=%h %s"], capture=True).stdout.strip()
    print(f"Tagged {commit} as {tag}.")
    print(f"Publish it with: git push origin {tag}")


def main() -> None:
    parser = argparse.ArgumentParser(description="AetherMaps release helper")
    sub = parser.add_subparsers(dest="command", required=True)

    p_verify = sub.add_parser("verify", help="Verify tag matches the Cargo.toml version")
    p_verify.add_argument("tag", help="Release tag (e.g. v0.1.0)")
    p_verify.set_defaults(func=cmd_verify)

    p_notes = sub.add_parser("notes", help="Extract changelog notes for a release tag")
    p_notes.add_argument("tag", help="Release tag (e.g. v0.1.0)")
    p_notes.add_argument(
        "--with-install-notes",
        action="store_true",
        help="Append download formats and first-launch notes",
    )
    p_notes.set_defaults(func=cmd_notes)

    p_prepare = sub.add_parser("prepare", help="Bump version, roll CHANGELOG, and commit on a release branch")
    p_prepare.add_argument("version", help="SemVer version (e.g. 0.1.0)")
    p_prepare.set_defaults(func=cmd_prepare)

    p_tag = sub.add_parser("tag", help="Tag main after the release PR is merged")
    p_tag.add_argument("version", help="SemVer version (e.g. 0.1.0)")
    p_tag.set_defaults(func=cmd_tag)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    sys.exit(main())
