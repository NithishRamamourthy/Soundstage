#!/usr/bin/env python3
"""Static checks for the app's plain HTML/JS interface (app/ui). Python 3 standard library only.

Checks:
  1. Every element id the scripts look up by a literal name exists in index.html:
     $("id") (app.js's getElementById shorthand), text("id", ...), getElementById("id"),
     and "#id" inside querySelector / querySelectorAll / $$ selector strings.
     Ids the scripts create themselves (el.id = "x") count as existing.
  2. index.html has no duplicate ids.
  3. Every local <script src> and <link href> in index.html points at a file that exists.
  4. Page modules (pages/<name>.js, loaded by shell.js): the name is one of the reserved
     section names, the file registers window.SoundstagePages["<name>"] with mount and
     unmount, and it looks up no ids except the ones it creates itself (pages build their
     own DOM and must not reach into the shell's). pages/preview-data.js must only act in
     the browser preview (it checks Bridge.preview).
  5. Page stylesheets (pages/<name>.css): every selector starts with .pg-<name>, the class
     the shell gives the page's container, or with a class the file declares on a line
     "/* check-ui: also .some-class */" (for elements a page adds outside its container,
     such as a dialog on <body>).

It does not run the scripts: syntax is checked separately with `node --check`.
Exit code 0 when everything passes, 1 otherwise.

Usage: python3 tools/check-ui.py [path/to/app/ui]
"""

import html.parser
import os
import re
import sys


class Page(html.parser.HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.ids = []
        self.refs = []  # (attribute, value) for local scripts and stylesheets

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if a.get("id"):
            self.ids.append(a["id"])
        if tag == "script" and a.get("src"):
            self.refs.append(("script src", a["src"]))
        if tag == "link" and a.get("href"):
            self.refs.append(("link href", a["href"]))

    handle_startendtag = handle_starttag


# $("x") but not $$("x"); the lookbehind keeps $$ and names like foo$( out.
DOLLAR = re.compile(r"""(?<![\w$])\$\(\s*(["'])([^"'`]+)\1\s*\)""")
TEXT = re.compile(r"""(?<![\w$.])text\(\s*(["'])([^"'`]+)\1\s*,""")
BY_ID = re.compile(r"""getElementById\(\s*(["'])([^"'`]+)\1\s*\)""")
SELECTOR_CALL = re.compile(r"""(?:querySelector(?:All)?|\$\$)\(\s*(["'`])(.*?)\1""")
HASH_ID = re.compile(r"#([A-Za-z][\w-]*)")
ASSIGNED_ID = re.compile(r"""\.id\s*=\s*(["'])([^"'`]+)\1""")


def literal_ids(js):
    """Element ids the script looks up by a literal name, with the line they are on."""
    found = []
    for lineno, line in enumerate(js.splitlines(), 1):
        stripped = line.strip()
        if stripped.startswith("//") or stripped.startswith("*"):
            continue
        for rx in (DOLLAR, TEXT, BY_ID):
            for m in rx.finditer(line):
                name = m.group(2)
                # A selector passed to $ by mistake would start with # or contain spaces.
                found.append((name, lineno))
        for m in SELECTOR_CALL.finditer(line):
            sel = m.group(2)
            if "${" in sel:
                # Template selectors: only the literal parts can be checked.
                sel = re.sub(r"\$\{[^}]*\}", "", sel)
            for h in HASH_ID.finditer(sel):
                found.append((h.group(1), lineno))
    return found


# The section names shell.js looks for (its MODULES list).
RESERVED_PAGES = ["dashboard", "speakers", "tracking", "eq", "mixer", "room", "devices", "hrtf", "calibration", "diagnostics", "profiles"]
REGISTER = re.compile(r"""SoundstagePages\[\s*(?:(["'])([\w-]+)\1|NAME)\s*\]\s*=""")
NAME_CONST = re.compile(r"""const\s+NAME\s*=\s*(["'])([\w-]+)\1""")
ALSO = re.compile(r"check-ui:\s*also\s+((?:\.[\w-]+[\s,]*)+)")


def css_selectors(css):
    """Top-level selectors of a stylesheet (inside @media too, not inside @keyframes)."""
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    out = []
    depth = 0
    buf = ""
    stack = []
    for ch in css:
        if ch == "{":
            head = buf.strip()
            if head.startswith("@"):
                stack.append(head.split()[0])
            else:
                if not any(a in ("@keyframes", "@-webkit-keyframes", "@font-face") for a in stack):
                    out.extend(x.strip() for x in head.split(",") if x.strip())
                stack.append("rule")
            depth += 1
            buf = ""
        elif ch == "}":
            depth -= 1
            if stack:
                stack.pop()
            buf = ""
        elif ch == ";" and (not stack or stack[-1] != "rule"):
            buf = ""
        else:
            buf += ch
    return out


def check_pages(root, problems):
    pages_dir = os.path.join(root, "pages")
    if not os.path.isdir(pages_dir):
        return 0
    count = 0
    for name in sorted(os.listdir(pages_dir)):
        path = os.path.join(pages_dir, name)
        stem, ext = os.path.splitext(name)
        if ext == ".js":
            with open(path, encoding="utf-8") as f:
                js = f.read()
            if stem == "preview-data":
                if "preview" not in js or "Bridge" not in js:
                    problems.append("pages/preview-data.js: must check window.Bridge.preview before doing anything")
                continue
            count += 1
            if stem not in RESERVED_PAGES:
                problems.append(f"pages/{name}: \"{stem}\" is not a section shell.js loads ({', '.join(RESERVED_PAGES)})")
            names = [m.group(2) for m in REGISTER.finditer(js) if m.group(2)]
            const = NAME_CONST.search(js)
            if const and any(m.group(2) is None for m in REGISTER.finditer(js)):
                names.append(const.group(2))
            if not names:
                problems.append(f"pages/{name}: does not register window.SoundstagePages[\"{stem}\"]")
            elif any(n != stem for n in names):
                problems.append(f"pages/{name}: registers {names}, expected \"{stem}\"")
            for fn in ("mount", "unmount"):
                if not re.search(r"\b" + fn + r"\s*(\(|:)", js):
                    problems.append(f"pages/{name}: has no {fn}()")
            own = set(m.group(2) for m in ASSIGNED_ID.finditer(js))
            for ident, lineno in literal_ids(js):
                if ident not in own:
                    problems.append(f"pages/{name}:{lineno}: looks up \"{ident}\", which it does not create (pages build their own DOM)")
        elif ext == ".css":
            with open(path, encoding="utf-8") as f:
                css = f.read()
            allowed = [".pg-" + stem]
            for m in ALSO.finditer(css):
                allowed.extend(re.findall(r"\.[\w-]+", m.group(1)))
            for sel in css_selectors(css):
                head = re.split(r"[\s>+~:\[]", sel, maxsplit=1)[0]
                if not any(head == a or head.startswith(a + ".") for a in allowed):
                    problems.append(f"pages/{name}: selector \"{sel}\" is not scoped under {' or '.join(allowed)}")
    return count


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "app", "ui")
    root = os.path.abspath(root)
    index = os.path.join(root, "index.html")
    problems = []

    page = Page()
    with open(index, encoding="utf-8") as f:
        page.feed(f.read())
    ids = set(page.ids)

    seen = set()
    for i in page.ids:
        if i in seen:
            problems.append(f"index.html: duplicate id \"{i}\"")
        seen.add(i)

    for kind, ref in page.refs:
        if re.match(r"^(?:[a-z]+:)?//", ref) or ref.startswith(("data:", "#")):
            continue
        path = os.path.join(root, ref.split("?")[0].split("#")[0])
        if not os.path.isfile(path):
            problems.append(f"index.html: {kind}=\"{ref}\" does not exist")

    scripts = sorted(n for n in os.listdir(root) if n.endswith(".js"))
    created = set()
    sources = {}
    for name in scripts:
        with open(os.path.join(root, name), encoding="utf-8") as f:
            sources[name] = f.read()
        created.update(m.group(2) for m in ASSIGNED_ID.finditer(sources[name]))

    checked = 0
    for name in scripts:
        for ident, lineno in literal_ids(sources[name]):
            checked += 1
            if ident.startswith("#") or " " in ident:
                problems.append(f"{name}:{lineno}: \"{ident}\" looks like a selector, not an id")
            elif ident not in ids and ident not in created:
                problems.append(f"{name}:{lineno}: no element with id \"{ident}\" in index.html")

    modules = check_pages(root, problems)

    print(f"check-ui: {len(ids)} ids in index.html, {checked} lookups in {len(scripts)} scripts, {len(page.refs)} local references, {modules} page modules")
    for p in problems:
        print("  " + p)
    if problems:
        print(f"check-ui: FAIL ({len(problems)} problem(s))")
        return 1
    print("check-ui: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
