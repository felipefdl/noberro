#!/usr/bin/env python3
"""Writes the GitHub Release body for a tag: its CHANGELOG.md section, then the conventional commits since the
previous release.

Usage: scripts/release_notes.py <tag> [<previous tag>] > notes.md

The section is the one headed `## <version> - <YYYY-MM-DD>`. A stable tag without one fails. A prerelease tag (one
with a "-", such as v0.2.0-rc1) uses its own section, else the section of the version it leads to, else none.

The publish workflow passes the tag of the latest published release as the previous tag, so tags that were never
published are covered too. Without it, a stable tag counts from the previous stable tag (covering what its release
candidates shipped), and a prerelease tag from the tag right before it. A tag that does not exist yet counts up to
HEAD, to preview the notes before `just release`.

Commit categories follow the release-notes order: Breaking changes, Security, Features, Fixes, Performance, Other.
Empty ones are left out, and so is the whole list when the changelog section is there and the only commits are
`chore(release)`.
"""

import re
import subprocess
import sys
from pathlib import Path

CATEGORIES = ["Breaking changes", "Security", "Features", "Fixes", "Performance", "Other"]
TYPES = {"feat": "Features", "fix": "Fixes", "perf": "Performance", "security": "Security"}
SUBJECT = re.compile(r"^(?P<type>[a-z]+)(?:\((?P<scope>[^)]*)\))?(?P<breaking>!)?:\s*(?P<text>.+)$")
CHANGELOG = Path(__file__).resolve().parent.parent / "CHANGELOG.md"


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def tag_exists(tag: str) -> bool:
    return subprocess.run(["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}"], capture_output=True).returncode == 0


def changelog_section(version: str) -> str | None:
    """The lines under `## <version> - `, up to the next `## ` heading, or None when there is no such heading."""
    heading = f"## {version} - "
    lines: list[str] | None = None
    for line in CHANGELOG.read_text().splitlines():
        if lines is None:
            if line.startswith(heading):
                lines = []
            continue
        if line.startswith("## "):
            break
        lines.append(line)
    return None if lines is None else "\n".join(lines).strip()


def previous_tag(rev: str, tag: str) -> str | None:
    """The release this one follows: the newest earlier v* tag, a stable one for a stable tag."""
    stable = "-" not in tag
    for candidate in git("tag", "--merged", rev, "--list", "v*", "--sort=-v:refname").split():
        if candidate == tag:
            continue
        if stable and "-" in candidate:
            continue
        return candidate
    return None


def commit_notes(rev: str, previous: str | None) -> list[str]:
    span = f"{previous}..{rev}" if previous else rev
    sections: dict[str, list[str]] = {name: [] for name in CATEGORIES}
    for subject in git("log", "--no-merges", "--reverse", "--format=%s", span).splitlines():
        subject = subject.strip()
        match = SUBJECT.match(subject)
        if match is None:
            sections["Other"].append(subject)
            continue
        if match["type"] == "chore" and match["scope"] == "release":
            continue
        if match["breaking"]:
            category = "Breaking changes"
        else:
            category = TYPES.get(match["type"], "Other")
        sections[category].append(match["text"].rstrip("."))
    body: list[str] = []
    for name in CATEGORIES:
        entries = sections[name]
        if not entries:
            continue
        body.append(f"### {name}")
        if name == "Breaking changes":
            body += ["", "> [!CAUTION]", "> Update before adopting this release.", ""]
        body += [f"- {entry}" for entry in entries]
        body.append("")
    return body


def notes(tag: str, previous: str | None) -> str:
    version = tag.removeprefix("v")
    section = changelog_section(version)
    if section is None and "-" in version:
        section = changelog_section(version.split("-", 1)[0])
    if section is None and "-" not in version:
        sys.exit(f"CHANGELOG.md has no '## {version} - <YYYY-MM-DD>' section")
    rev = tag if tag_exists(tag) else "HEAD"
    commits = commit_notes(rev, previous or previous_tag(rev, tag))
    body: list[str] = []
    if section:
        body += [section, ""]
    body += commits
    if not body:
        body = ["### Other", "- rebuild with no changes since the previous release", ""]
    return "\n".join(body)


def main() -> None:
    if len(sys.argv) not in (2, 3):
        sys.exit("usage: release_notes.py <tag> [<previous tag>]")
    previous = sys.argv[2] if len(sys.argv) == 3 and sys.argv[2] else None
    sys.stdout.write(notes(sys.argv[1], previous))


if __name__ == "__main__":
    main()
