#!/usr/bin/env python3
"""Writes the notes for a GitHub release (Python 3 standard library and git only).

The notes are:
  1. the hand-written text in .github/release-notes.md (install steps, what is new);
  2. "Changes since vX.Y.Z": what landed on the branch since the previous release tag,
     one line per first-parent commit (a merged pull request shows its title and number);
  3. the SHA-256 of every download, read from SHA256SUMS.txt, so the published page itself
     says what the files should hash to.

Usage:
  python3 tools/release-notes.py --version 0.5.1 [--static .github/release-notes.md]
      [--sums out/SHA256SUMS.txt] [--ref HEAD] [--out notes.md]

The previous tag is the newest v* tag that is an ancestor of --ref and is not v<version>.
The repository must have full history and tags (actions/checkout with fetch-depth: 0).
"""

import argparse
import os
import re
import subprocess
import sys

MERGE = re.compile(r"^Merge pull request #(\d+) from \S+$")


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout


def version_key(tag):
    nums = re.findall(r"\d+", tag)
    return tuple(int(n) for n in nums[:3])


def previous_tag(ref, version):
    tags = [t for t in git("tag", "--list", "v*", "--merged", ref).split() if t != "v" + version]
    tags = [t for t in tags if re.fullmatch(r"v\d+\.\d+\.\d+", t)]
    return max(tags, key=version_key) if tags else None


def changes(ref, since):
    rng = f"{since}..{ref}" if since else ref
    # %x1f separates fields and %x1e records, so subjects and bodies may contain anything.
    raw = git("log", "--first-parent", "--format=%h%x1f%s%x1f%b%x1e", rng)
    lines = []
    for rec in raw.split("\x1e"):
        rec = rec.strip("\n")
        if not rec:
            continue
        sha, subject, body = (rec.split("\x1f") + ["", ""])[:3]
        m = MERGE.match(subject)
        if m:
            title = next((l.strip() for l in body.splitlines() if l.strip()), subject)
            lines.append(f"- {title} (#{m.group(1)})")
        elif subject.startswith("Merge "):
            continue  # merge commits that are not pull requests carry no news
        else:
            lines.append(f"- {subject} ({sha})")
    return lines


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--version", required=True)
    ap.add_argument("--static", default=".github/release-notes.md")
    ap.add_argument("--sums")
    ap.add_argument("--ref", default="HEAD")
    ap.add_argument("--out")
    args = ap.parse_args()

    parts = []
    if os.path.exists(args.static):
        with open(args.static, encoding="utf-8") as f:
            parts.append(f.read().strip())

    prev = previous_tag(args.ref, args.version)
    items = changes(args.ref, prev)
    heading = f"### Changes since {prev}" if prev else "### Changes"
    parts.append(heading + "\n\n" + ("\n".join(items) if items else "- No commits."))

    if args.sums:
        with open(args.sums, encoding="utf-8") as f:
            sums = [l.strip() for l in f if l.strip()]
        rows = []
        for line in sums:
            digest, name = line.split(None, 1)
            if not re.fullmatch(r"[0-9a-f]{64}", digest):
                sys.exit(f"release-notes: not a SHA-256 line in {args.sums}: {line!r}")
            rows.append(f"| `{name.lstrip('*')}` | `{digest}` |")
        parts.append("### Checksums (SHA-256)\n\n| File | SHA-256 |\n|---|---|\n" + "\n".join(rows) +
                     "\n\nThe same list is attached as `SHA256SUMS.txt`. In PowerShell: "
                     "`Get-FileHash .\\Soundstage-Setup.exe -Algorithm SHA256`.")

    text = "\n\n".join(parts) + "\n"
    if args.out:
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(text)
    else:
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
