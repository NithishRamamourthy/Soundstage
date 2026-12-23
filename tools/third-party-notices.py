#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt: the licences of the Rust crates compiled into
soundstage-engine.exe (engine/Cargo.lock) and Soundstage.exe (app/src-tauri/Cargo.lock),
and of the .NET runtime inside soundstage-engine-classic.exe.

Python 3 standard library plus cargo-about (pinned below; install it with
`cargo install cargo-about --version <CARGO_ABOUT_VERSION> --locked --features cli`).
cargo-about resolves each crate's licence expression against the accepted list in
about.toml, for the x86_64-pc-windows-msvc target, and finds the licence files in the
crate sources. This script merges the two lockfiles' results and renders one text file.

Two things cargo-about does not do, done here:
  - Some crates ship their licence under a name cargo-about does not scan (windows-rs's
    `license-mit`, Tauri's `LICENSE_MIT`) or that it does not recognise, so it falls back
    to the licence's template text, whose copyright line is a placeholder. For those, this
    script looks for the crate's own licence file; if the crate has none for the chosen
    licence but has one for another licence it offers (and about.toml accepts), it uses
    that; failing both, it fills the copyright line from the crate's Cargo.toml authors
    and says so.
  - Apache-2.0 template text needs no copyright line, so it is used as it is.

Usage:
  python3 tools/third-party-notices.py            # rewrite THIRD-PARTY-NOTICES.txt
  python3 tools/third-party-notices.py --check    # exit 1 if it is out of date (CI)
  python3 tools/third-party-notices.py --append-dotnet-notices
      # release builds only: append the third-party notices of the .NET runtime pack
      # that `dotnet publish -r win-x64` bundled (after that publish has run)
"""

import argparse
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import textwrap

CARGO_ABOUT_VERSION = "0.9.3"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt")
CONFIG = os.path.join(ROOT, "about.toml")
TARGET = "x86_64-pc-windows-msvc"
PROGRAMS = [
    # (program, manifest, its own crate, which is Soundstage's code under LICENSE)
    ("soundstage-engine.exe", "engine/Cargo.toml", "soundstage-engine"),
    ("Soundstage.exe", "app/src-tauri/Cargo.toml", "soundstage"),
]
DOTNET_MARK = "D. Third-party notices of the .NET runtime"

# Text that identifies a licence file's licence (all lower case, whitespace collapsed).
SIGNATURES = {
    "MIT": ["permission is hereby granted, free of charge",
            "the above copyright notice and this permission notice shall be included"],
    "Apache-2.0": ["apache license", "version 2.0"],
    "BSD-3-Clause": ["redistribution and use in source and binary forms", "neither the name"],
    "ISC": ["permission to use, copy, modify, and/or distribute this software for any purpose"],
    "Zlib": ["provided 'as-is'", "altered source versions must be plainly marked"],
    "MPL-2.0": ["mozilla public license version 2.0"],
    "Unicode-3.0": ["unicode license v3"],
}
# Templates whose copyright line is a placeholder that must be filled in.
PLACEHOLDER = re.compile(r"^Copyright \(c\) <year> <(copyright holders|owner)>\.?$", re.M)
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|copyright|notice)", re.I)


def run(*args, cwd=ROOT):
    return subprocess.run(args, cwd=cwd, check=True, capture_output=True, text=True,
                          encoding="utf-8").stdout


def accepted_licences():
    """The `accepted` list of about.toml (read without tomllib, for Python 3.10)."""
    with open(CONFIG, encoding="utf-8") as f:
        m = re.search(r"^accepted\s*=\s*\[(.*?)\]", f.read(), re.S | re.M)
    return re.findall(r'"([^"]+)"', re.sub(r"#[^\n]*", "", m.group(1)))


def tidy(text):
    """Normalises a licence text: LF line ends, no common indent, no trailing spaces."""
    text = text.replace("\r\n", "\n").replace("\r", "\n").replace("\ufeff", "")
    text = textwrap.dedent(text)
    lines = [l.rstrip() for l in text.split("\n")]
    while lines and not lines[0]:
        lines.pop(0)
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines)


def identify(text):
    flat = " ".join(text.lower().split())
    return {lid for lid, sig in SIGNATURES.items() if all(s in flat for s in sig)}


def crate_files(crate_dir):
    """The crate's licence-like files (top level and one folder down), by relative path."""
    found = []
    for dirpath, dirnames, filenames in os.walk(crate_dir):
        rel = os.path.relpath(dirpath, crate_dir)
        depth = 0 if rel == "." else rel.count(os.sep) + 1
        dirnames[:] = sorted(d for d in dirnames if depth < 1 and d not in ("target", ".git"))
        for name in sorted(filenames):
            if LICENCE_FILE.match(name) and not name.lower().endswith(".spdx"):
                path = os.path.join(dirpath, name)
                try:
                    with open(path, encoding="utf-8") as f:
                        text = f.read()
                except (UnicodeDecodeError, OSError):
                    continue
                found.append((os.path.relpath(path, crate_dir).replace(os.sep, "/"), text))
    return found


def alternatives(expression, chosen):
    """The licences offered as alternatives to `chosen` in an SPDX expression (the
    operands of the OR group that contains it), in the order written."""
    expr = expression.replace("/", " OR ")
    for group in re.split(r"\bAND\b", expr):
        ids = [t for t in re.findall(r"[A-Za-z0-9.\-+]+", group) if t not in ("OR", "WITH")]
        if chosen in ids:
            return ids
    return [chosen]


def holders(package):
    names = [re.sub(r"\s*<[^>]*>", "", a).strip() for a in package.get("authors") or []]
    names = [n for n in names if n]
    return ", ".join(names) if names else f"the {package['name']} authors"


def scan(manifest):
    """cargo-about's JSON for one manifest."""
    out = run("cargo", "about", "generate", "--locked", "--fail", "-c", CONFIG,
              "--manifest-path", os.path.join(ROOT, manifest), "--target", TARGET,
              "--format", "json")
    return json.loads(out)


def collect():
    accepted = accepted_licences()
    crates = {}   # (name, version) -> info
    for program, manifest, own in PROGRAMS:
        data = scan(manifest)
        by_crate = {}
        for lic in data["licenses"]:
            for use in lic["used_by"]:
                pkg = use["crate"]
                by_crate.setdefault((pkg["name"], pkg["version"]), (pkg, []))[1].append(lic)
        for c in data["crates"]:
            pkg = c["package"]
            if pkg["name"] == own and pkg["source"] is None:
                continue
            key = (pkg["name"], pkg["version"])
            info = crates.setdefault(key, {"package": pkg, "programs": [], "texts": None})
            info["programs"].append(program)
            if info["texts"] is None:
                info["texts"] = resolve(pkg, by_crate.get(key, (pkg, []))[1], accepted)
    return crates, accepted


def resolve(pkg, lics, accepted):
    """[(licence id, licence name, text, where it came from)] for one crate."""
    crate_dir = os.path.dirname(pkg["manifest_path"])
    files = None
    texts = []
    for lic in lics:
        text = tidy(lic["text"])
        source = lic.get("source_path")
        if source:
            # cargo-about keeps one entry per distinct text, so the path can be another
            # crate's file with the same text; name this crate's own file instead.
            rel = os.path.relpath(source, crate_dir).replace(os.sep, "/")
            if rel.startswith("../"):
                if files is None:
                    files = [(r, tidy(t)) for r, t in crate_files(crate_dir)]
                same = [r for r, t in files if t == text]
                rel = same[0] if same else "licence text in the crate's sources"
            texts.append((lic["id"], lic["name"], text, rel))
            continue
        if not PLACEHOLDER.search(text):
            # A template with nothing to fill in (Apache-2.0): the licence text itself.
            texts.append((lic["id"], lic["name"], text, "standard text (no licence file in the crate)"))
            continue
        if files is None:
            files = [(rel, tidy(t)) for rel, t in crate_files(crate_dir)]
        own = [(rel, t) for rel, t in files if lic["id"] in identify(t)]
        if own:
            rel, t = own[0]
            texts.append((lic["id"], lic["name"], t, rel))
            continue
        other = None
        for alt in alternatives(pkg.get("license") or "", lic["id"]):
            if alt == lic["id"] or alt not in accepted:
                continue
            match = [(rel, t) for rel, t in files if alt in identify(t)]
            if match:
                other = (alt, match[0])
                break
        if other:
            alt, (rel, t) = other
            texts.append((alt, alt, t, rel))
            continue
        filled = PLACEHOLDER.sub(lambda m: f"Copyright (c) {holders(pkg)}", text, count=1)
        texts.append((lic["id"], lic["name"], filled,
                      "standard text; the crate has no licence file, so the copyright line "
                      "names the authors in its Cargo.toml"))
    # One entry per distinct text.
    seen, unique = set(), []
    for t in texts:
        if (t[0], t[2]) not in seen:
            seen.add((t[0], t[2]))
            unique.append(t)
    return unique


def render(crates, accepted):
    keys = sorted(crates, key=lambda k: (k[0].lower(), k[0], k[1]))
    counts = {}
    for k in keys:
        for lid in sorted({t[0] for t in crates[k]["texts"]}):
            counts[lid] = counts.get(lid, 0) + 1
    mpl = [f"{n} {v}" for n, v in keys if any(t[0] == "MPL-2.0" for t in crates[(n, v)]["texts"])]

    w = []
    w.append("Third-party notices for Soundstage")
    w.append("==================================")
    w.append("")
    w.append(textwrap.fill(
        "Soundstage's own code is under the MIT License (LICENSE). This file lists the "
        "licences of the third-party code compiled into the programs Soundstage ships: the "
        "Rust crates in soundstage-engine.exe (the Rust engine) and Soundstage.exe (the app), "
        "and the .NET runtime inside soundstage-engine-classic.exe (the classic engine). The "
        "data files, the bundled sony-head-tracker and the projects Soundstage learned from "
        "are covered in NOTICE.md.", 88))
    w.append("")
    w.append(textwrap.fill(
        f"Generated by tools/third-party-notices.py with cargo-about {CARGO_ABOUT_VERSION} from "
        f"engine/Cargo.lock and app/src-tauri/Cargo.lock, for the {TARGET} target, with "
        "normal and build dependencies (development-only dependencies are left out). Do not "
        "edit it by hand; CI checks that it is up to date.", 88))
    w.append("")
    w.append(textwrap.fill(
        "Where a crate offers a choice of licences, the first of these that it offers is "
        "used: " + ", ".join(accepted) + ". Each crate is used unmodified, as published on "
        "crates.io; its source code is at https://crates.io/crates/<name>/<version>.", 88))
    if mpl:
        w.append("")
        w.append(textwrap.fill(
            "Mozilla Public License 2.0: " + ", ".join(mpl) + " are covered by the MPL-2.0. "
            "They are used unmodified, and their source code is available from crates.io at "
            "the versions listed (the address above).", 88))
    w.append("")
    w.append("")
    w.append("A. Rust crates")
    w.append("--------------")
    w.append("")
    w.append(f"{len(keys)} crates. Licences used, with the number of crates under each:")
    w.append("")
    for lid in sorted(counts, key=lambda l: (-counts[l], l)):
        w.append(f"  {lid:<14} {counts[lid]}")
    w.append("")
    name_w = max(len(f"{n} {v}") for n, v in keys)
    lic_w = max(len(" AND ".join(sorted({t[0] for t in crates[k]["texts"]}))) for k in keys)
    for n, v in keys:
        info = crates[(n, v)]
        lids = " AND ".join(sorted({t[0] for t in info["texts"]}))
        progs = " + ".join(p for p, _, _ in PROGRAMS if p in info["programs"])
        w.append(f"  {n + ' ' + v:<{name_w}}  {lids:<{lic_w}}  {progs}")
    w.append("")
    w.append("")
    w.append("B. Licence texts")
    w.append("----------------")
    # Group crates by identical text.
    groups = {}
    for k in keys:
        for lid, lname, text, where in crates[k]["texts"]:
            g = groups.setdefault((lid, text), {"name": lname, "users": []})
            g["users"].append((k, where))
    order = sorted(groups, key=lambda g: (g[0], g[1]))
    for i, (lid, text) in enumerate(order, 1):
        g = groups[(lid, text)]
        w.append("")
        w.append("=" * 88)
        w.append(f"B.{i}  {g['name']} ({lid})")
        w.append("")
        for (n, v), where in g["users"]:
            w.append(textwrap.fill(f"{n} {v}: {where}", 88, initial_indent="  ",
                                   subsequent_indent="      "))
        w.append("-" * 88)
        w.append(text)
    w.append("")
    w.append("=" * 88)
    w.append("")
    w.append("")
    w.append("C. .NET runtime (soundstage-engine-classic.exe)")
    w.append("-----------------------------------------------")
    w.append("")
    w.append(textwrap.fill(
        "The classic engine is published self-contained, so soundstage-engine-classic.exe "
        "carries the .NET runtime (Microsoft.NETCore.App.Runtime.win-x64) and the .NET app "
        "host (Microsoft.NETCore.App.Host.win-x64). It references no other NuGet packages. "
        "The .NET runtime is under the MIT License:", 88))
    w.append("")
    w.append(DOTNET_MIT)
    w.append("")
    w.append(textwrap.fill(
        "The runtime contains third-party components with notices of their own, in the "
        "runtime pack's THIRD-PARTY-NOTICES.TXT "
        "(https://github.com/dotnet/runtime/blob/main/THIRD-PARTY-NOTICES.TXT). Release "
        "builds append that file, from the exact runtime version they bundle, at the end of "
        "this one.", 88))
    w.append("")
    return "\n".join(w)


DOTNET_MIT = """The MIT License (MIT)

Copyright (c) .NET Foundation and Contributors

All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def check_tool():
    try:
        version = run("cargo", "about", "--version").split()[-1]
    except (OSError, subprocess.CalledProcessError):
        sys.exit(f"cargo-about is not installed: cargo install cargo-about --version "
                 f"{CARGO_ABOUT_VERSION} --locked --features cli")
    if version != CARGO_ABOUT_VERSION:
        sys.exit(f"cargo-about {version} found; this file is made with {CARGO_ABOUT_VERSION} "
                 f"(cargo install cargo-about --version {CARGO_ABOUT_VERSION} --locked --features cli)")


def runtime_pack():
    """The folder of the Microsoft.NETCore.App.Runtime.win-x64 pack the classic engine's
    win-x64 publish restored, read from its project.assets.json."""
    assets = os.path.join(ROOT, "src", "Soundstage.Service", "obj", "project.assets.json")
    with open(assets, encoding="utf-8") as f:
        data = json.load(f)
    version = None
    for fw in data["project"]["frameworks"].values():
        for dep in fw.get("downloadDependencies", []):
            if dep["name"].lower() == "microsoft.netcore.app.runtime.win-x64":
                version = dep["version"].strip("[]").split(",")[0].strip()
    if not version:
        sys.exit("project.assets.json names no win-x64 runtime pack; run the win-x64 publish first")
    candidates = [os.path.join(folder, "microsoft.netcore.app.runtime.win-x64", version)
                  for folder in data.get("packageFolders", {})]
    # An SDK can also carry the pack in its own packs folder.
    dotnet = os.environ.get("DOTNET_ROOT") or os.path.dirname(os.path.realpath(shutil.which("dotnet") or ""))
    if dotnet:
        candidates.append(os.path.join(dotnet, "packs", "Microsoft.NETCore.App.Runtime.win-x64", version))
    for pack in candidates:
        if os.path.isfile(os.path.join(pack, "THIRD-PARTY-NOTICES.TXT")):
            return pack, version
    sys.exit(f"runtime pack {version} not found in: " + ", ".join(candidates))


def append_dotnet():
    pack, version = runtime_pack()
    with open(os.path.join(pack, "THIRD-PARTY-NOTICES.TXT"), encoding="utf-8-sig") as f:
        notices = tidy(f.read())
    with open(OUT, encoding="utf-8") as f:
        text = f.read()
    if DOTNET_MARK in text:
        sys.exit("THIRD-PARTY-NOTICES.txt already has the .NET runtime notices")
    title = f"{DOTNET_MARK} (Microsoft.NETCore.App.Runtime.win-x64 {version})"
    text = text.rstrip("\n") + "\n\n\n" + title + "\n" + "-" * len(title) + "\n\n" + notices + "\n"
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print(f"Appended the .NET runtime {version} third-party notices to {OUT}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--check", action="store_true", help="fail if the file is out of date")
    ap.add_argument("--append-dotnet-notices", action="store_true",
                    help="append the bundled .NET runtime's third-party notices (release builds)")
    args = ap.parse_args()
    if args.append_dotnet_notices:
        append_dotnet()
        return
    check_tool()
    text = render(*collect())
    if args.check:
        try:
            with open(OUT, encoding="utf-8") as f:
                current = f.read()
        except FileNotFoundError:
            current = ""
        if current != text:
            diff = difflib.unified_diff(current.splitlines(), text.splitlines(),
                                        "THIRD-PARTY-NOTICES.txt", "regenerated", lineterm="", n=1)
            print("\n".join(list(diff)[:200]))
            sys.exit("THIRD-PARTY-NOTICES.txt is out of date: run python3 tools/third-party-notices.py "
                     "and commit the result.")
        print("THIRD-PARTY-NOTICES.txt is up to date.")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print(f"Wrote {OUT}")


if __name__ == "__main__":
    main()
