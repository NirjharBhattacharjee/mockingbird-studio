#!/usr/bin/env python3
"""Writes the licence notices that ship in the app bundle, into the folder
given as the argument: THIRD-PARTY-NOTICES.txt and licenses/fonts/.

The crates come from cargo metadata for this Mac's target, so the list
matches what's built. It fails, and bundle.sh with it, on a licence that
isn't on the AGPL-compatible list, a crate it has no licence text for, or
a font it doesn't know.
"""
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
APP = "mockingbird-studio"

# Licences that can ship inside an AGPL-3.0 app. Check a new one before
# adding it. Ubuntu-font-1.0 and CDLA-Permissive-2.0 (certificate data) have
# no FSF ruling on this; see the comment on issue #219.
COMPATIBLE = {
    "0BSD", "AGPL-3.0-only", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause",
    "CC0-1.0", "CDLA-Permissive-2.0", "ISC", "MIT", "OFL-1.1",
    "Ubuntu-font-1.0", "Unicode-3.0", "Unlicense", "Zlib",
}

# The fonts epaint_default_fonts builds into the binary: file name to the
# licence file beside it and the copyright line from the font's name table
# (or its licence file).
FONTS = {
    "Hack-Regular.ttf": ("Hack-Regular.txt", "Copyright (c) 2018 Source Foundry Authors. Copyright (c) 2003 Bitstream, Inc."),
    "NotoEmoji-Regular.ttf": ("OFL.txt", "Copyright 2013 Google Inc. All Rights Reserved."),
    "Ubuntu-Light.ttf": ("UFL.txt", "Copyright 2011 Canonical Ltd."),
    "emoji-icon-font.ttf": ("emoji-icon-font-mit-license.txt", "Copyright (c) 2014 John Slegers"),
}

LICENCE_FILE = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")


def compatible(expr):
    """Whether an SPDX expression can be met with COMPATIBLE licences only."""
    words = re.findall(r"[()/]|[^\s()/]+", re.sub(r"\s+WITH\s+[\w.-]+", "", expr))
    ops = {"(": "(", ")": ")", "AND": "and", "OR": "or", "/": "or"}
    return eval(" ".join(ops.get(w, str(w in COMPATIBLE)) for w in words))


assert compatible("(MIT OR GPL-2.0-only) AND Zlib")
assert not compatible("(MIT OR Apache-2.0) AND SSPL-1.0")
assert not compatible("GPL-2.0-only")


def read(path):
    return path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()


def crates():
    """Every crate the app is built from: normal and build dependencies."""
    host = re.search(r"^host: (\S+)", subprocess.check_output(["rustc", "-vV"], text=True), re.M)[1]
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host,
         "--manifest-path", REPO / "Cargo.toml"]))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo = [i for i in meta["workspace_members"] if packages[i]["name"] == APP]
    seen = set(todo)
    while todo:
        for dep in nodes[todo.pop()]["deps"]:
            if dep["pkg"] not in seen and any(k["kind"] != "dev" for k in dep["dep_kinds"]):
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    # No source means a crate of this repo.
    return sorted((packages[i] for i in seen if packages[i]["source"]),
                  key=lambda p: (p["name"], p["version"]))


def licence_files(root):
    for folder, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d != "tests")
        for f in sorted(files):
            if f.upper().startswith(LICENCE_FILE) and not f.endswith(".rs"):
                yield Path(folder, f)


def main(out):
    deps = crates()
    texts = {}  # licence text -> what it covers

    def add(text, covers):
        texts.setdefault(text, []).append(covers)

    missing = []
    fonts = None
    for p in deps:
        name = f"{p['name']} {p['version']}"
        expr = p["license"]
        if not expr or not compatible(expr):
            sys.exit(f"notices: {name} has licence {expr!r}, not on the AGPL-compatible list")
        root = Path(p["manifest_path"]).parent
        found = list(licence_files(root))
        for f in found:
            add(read(f), f"{name}: {f.relative_to(root)}")
        if p["name"] == "epaint_default_fonts":
            fonts = root / "fonts"
        if not found:
            missing.append(p)

    if fonts is None or {f.name for f in fonts.glob("*.[ot]tf")} != set(FONTS):
        sys.exit("notices: the fonts egui builds in have changed; update FONTS in scripts/notices.py")

    # Crates published without a licence file get the standard text.
    apache = next(t for p in deps for f in licence_files(Path(p["manifest_path"]).parent)
                  if f.name == "LICENSE-APACHE" and "TERMS AND CONDITIONS" in (t := read(f)))
    mit = read(REPO / "LICENSE-MIT")
    mit = "MIT License\n\n" + mit[mit.index("Permission is hereby granted"):]
    for p in missing:
        by = ", ".join(p["authors"]) or f"the {p['name']} authors"
        covers = f"{p['name']} {p['version']}, copyright {by}"
        ids = set(re.findall(r"[\w.-]+", p["license"]))
        if " AND " in p["license"] and p["name"] != "epaint_default_fonts":
            sys.exit(f"notices: {covers} ships no licence file and needs more than one licence")
        if "Apache-2.0" in ids:
            add(apache, covers)
        elif "MIT" in ids:
            add(mit, covers)
        elif ids != {"CC0-1.0"}:  # CC0 asks for no notice.
            sys.exit(f"notices: no licence text for {covers} ({p['license']})")

    add(read(REPO / "scripts/licenses/accesskit-LICENSE.chromium"),
        "code derived from Chromium in the accesskit crates")

    rule = "=" * 72
    lines = [
        "THIRD-PARTY NOTICES",
        "",
        "mockingbird studio is licensed under AGPL-3.0-only (the file LICENSE).",
        "It's built from the crates and fonts below, each under its own licence.",
        "The binary also links the Rust standard library (MIT OR Apache-2.0).",
        "A crate with no licence file gets the standard text, with its Cargo authors",
        "after 'copyright'. That field isn't a copyright notice the crate gave.",
        "", rule, "Fonts built into the app (from epaint_default_fonts)", rule, "",
    ]
    for font, (licence, owner) in FONTS.items():
        lines += [font, f"  {owner}", f"  Licence: licenses/fonts/{licence}, also below.", ""]
        add(read(fonts / licence), f"the font {font}. {owner}")
    lines += [rule, f"Crates ({len(deps)})", rule, ""]
    lines += [f"{p['name']} {p['version']}  {p['license']}  {p['repository'] or ''}".rstrip() for p in deps]
    lines += ["", rule, "Licence texts", rule]
    for text, covers in texts.items():
        lines += ["", "-" * 72, "Applies to:", *(f"  {c}" for c in covers), "-" * 72, "", text]

    out = Path(out)
    shutil.rmtree(out / "licenses/fonts", ignore_errors=True)
    (out / "licenses/fonts").mkdir(parents=True)
    for licence, _ in FONTS.values():
        shutil.copyfile(fonts / licence, out / "licenses/fonts" / licence)
    (out / "THIRD-PARTY-NOTICES.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"notices: {len(deps)} crates, {len(FONTS)} fonts", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1])
