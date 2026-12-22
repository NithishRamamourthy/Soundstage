#!/usr/bin/env python3
"""Writes latest.json, the manifest Tauri's updater reads for one-click updates (Python 3
standard library only).

The release job runs this when the build signed the installer (that is, when the
TAURI_SIGNING_PRIVATE_KEY secret and the public key in tauri.conf.json are both set; see
docs/releasing.md). The file goes on the GitHub release next to Soundstage-Setup.exe, and the
installed app fetches it from
https://github.com/NithishRamamourthy/Soundstage/releases/latest/download/latest.json.

Format (Tauri v2 static updater JSON):
  {"version": "0.8.0", "notes": "...", "pub_date": "2026-12-22T10:00:00Z",
   "platforms": {"windows-x86_64": {"signature": "<contents of the .sig file>",
                                     "url": "https://.../download/v0.8.0/Soundstage-Setup.exe"}}}

The signature is the .sig file the Tauri CLI wrote next to the installer; it holds only the
public signature, never the private key.

Usage:
  python3 tools/updater-manifest.py --version 0.8.0 --sig out/Soundstage-Setup.exe.sig
      --url https://github.com/OWNER/REPO/releases/download/v0.8.0/Soundstage-Setup.exe
      [--notes "text"] [--out out/latest.json]
"""

import argparse
import base64
import datetime
import json
import re
import sys


def check_signature(sig):
    """The .sig file is base64 of a minisign signature: 'untrusted comment:' then the rest."""
    try:
        text = base64.b64decode(sig, validate=True).decode("utf-8")
    except (ValueError, UnicodeDecodeError):
        return "is not base64 text"
    first = text.splitlines()[0] if text else ""
    # A Tauri .sig starts "untrusted comment: signature from tauri secret key"; a key file
    # (which must never be published) starts "untrusted comment: ... key" with no "signature".
    if not first.startswith("untrusted comment:") or "signature" not in first:
        return "is not a minisign signature"
    return None


def build(version, sig, url, notes, now=None):
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("version must look like 1.2.3, got %r" % version)
    if not url.startswith("https://"):
        raise ValueError("the download URL must be https")
    sig = sig.strip()
    problem = check_signature(sig)
    if problem:
        raise ValueError("the signature file " + problem)
    now = now or datetime.datetime.now(datetime.timezone.utc)
    return {
        "version": version,
        "notes": notes,
        "pub_date": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "platforms": {"windows-x86_64": {"signature": sig, "url": url}},
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--version", required=True)
    ap.add_argument("--sig", required=True, help="the installer's .sig file")
    ap.add_argument("--url", required=True, help="download URL of the installer on the release")
    ap.add_argument("--notes", default="")
    ap.add_argument("--out", default="-")
    a = ap.parse_args()
    with open(a.sig, encoding="utf-8") as f:
        sig = f.read()
    try:
        manifest = build(a.version, sig, a.url, a.notes or "Soundstage " + a.version)
    except ValueError as e:
        print("updater-manifest: " + str(e), file=sys.stderr)
        return 1
    text = json.dumps(manifest, indent=2) + "\n"
    if a.out == "-":
        sys.stdout.write(text)
    else:
        with open(a.out, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
