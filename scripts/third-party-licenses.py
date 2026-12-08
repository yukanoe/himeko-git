#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.md: every crate the app is built from (for the macOS and Windows
targets, normal dependencies only: build tools are not shipped), its license, and the license
texts it ships with; then the Lucide icons and the syntax definitions and themes bundled through
two-face. Run it from the repository root after changing dependencies:

    python3 scripts/third-party-licenses.py
"""

import json
import re
import struct
import subprocess
import zlib
from pathlib import Path

TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"]
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense)", re.I)
OUT = Path("THIRD-PARTY-LICENSES.md")
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software
and associated documentation files (the "Software"), to deal in the Software without
restriction, including without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def metadata(target):
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        check=True, capture_output=True, text=True,
    ).stdout
    return json.loads(out)


def shipped(meta):
    """The packages reachable from the workspace through normal dependencies."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen, todo = set(), list(meta["workspace_members"])
    while todo:
        id = todo.pop()
        if id in seen:
            continue
        seen.add(id)
        for dep in nodes[id]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    packages = {p["id"]: p for p in meta["packages"]}
    return {packages[id]["id"]: packages[id] for id in seen if packages[id]["source"]}


def license_texts(package):
    root = Path(package["manifest_path"]).parent
    files = sorted(f for f in root.iterdir() if f.is_file() and LICENSE_FILE.match(f.name))
    if package.get("license_file"):
        extra = root / package["license_file"]
        if extra.is_file() and extra not in files:
            files.append(extra)
    return [(f.name, f.read_text(errors="replace").strip()) for f in files]


def two_face_acknowledgements(package):
    """two-face's bundled list (syntect's dump: zlib, then bincode): (path, text) of each syntax
    and theme license that asks to be acknowledged."""
    data = (Path(package["manifest_path"]).parent / "generated/acknowledgements_full.bin").read_bytes()
    raw, at = zlib.decompress(data), 0

    def u32():
        nonlocal at
        at += 4
        return struct.unpack_from("<I", raw, at - 4)[0]

    def u64():
        nonlocal at
        at += 8
        return struct.unpack_from("<Q", raw, at - 8)[0]

    def string():
        nonlocal at
        n = u64()
        at += n
        return raw[at - n:at].decode()

    found = []
    for _ in range(2):  # syntaxes, themes
        for _ in range(u64()):
            u32()  # the license type
            text, path = string(), string()
            found.append((path, text.strip()))
    return found


def fence(text):
    ticks = "```"
    while ticks in text:
        ticks += "`"
    return f"{ticks}text\n{text}\n{ticks}"


def main():
    packages = {}
    for target in TARGETS:
        packages.update(shipped(metadata(target)))
    crates = sorted(packages.values(), key=lambda p: (p["name"], p["version"]))

    # Texts that differ only in spacing are one text.
    by_text, first, missing = {}, {}, []
    for p in crates:
        texts = license_texts(p)
        if not texts:
            missing.append(p)
        for _, text in texts:
            key = " ".join(text.split())
            first.setdefault(key, text)
            by_text.setdefault(key, []).append(f"{p['name']} {p['version']}")

    lines = [
        "# Third-party licenses",
        "",
        "HimekoGit is licensed under the Apache License 2.0 (see LICENSE). It is built from the",
        "open-source crates below, each under its own license, and bundles the Lucide icons and",
        "syntax definitions and themes listed after them.",
        "",
        "This file is generated by `scripts/third-party-licenses.py`; do not edit it by hand.",
        "",
        f"## Crates ({len(crates)})",
        "",
        "| Crate | Version | License | Source |",
        "|---|---|---|---|",
    ]
    for p in crates:
        source = p.get("repository") or f"https://crates.io/crates/{p['name']}"
        lines.append(f"| {p['name']} | {p['version']} | {p['license'] or 'see its license file'} | {source} |")

    lines += ["", "## License texts of the crates", ""]
    for key, users in sorted(by_text.items(), key=lambda kv: kv[1][0]):
        lines += [f"Used by: {', '.join(users)}", "", fence(first[key]), ""]
    # Crates published without a license file: those that offer Apache 2.0 are used under it
    # (its text is in LICENSE); the MIT-only ones get the MIT text with their authors.
    apache = [p for p in missing if "Apache-2.0" in (p["license"] or "")]
    mit = [p for p in missing if p not in apache]
    if apache:
        lines += [
            "These crates ship no license file and are used under the Apache License 2.0, whose",
            "text is in LICENSE: " + ", ".join(f"{p['name']} {p['version']}" for p in apache) + ".",
            "",
        ]
    for p in mit:
        authors = ", ".join(re.sub(r"\s*<[^>]*>", "", a) for a in p["authors"]) or f"the {p['name']} authors"
        lines += [f"### {p['name']} {p['version']} ({p['license']})", "", fence(f"Copyright (c) {authors}\n\n{MIT}"), ""]

    assets = next(p for p in crates if p["name"] == "gpui-kit-assets")
    lucide = (Path(assets["manifest_path"]).parent / "LICENSE-LUCIDE").read_text().strip()
    lines += ["## Lucide icons", "", "Icons from https://lucide.dev, bundled through gpui-kit-assets.", "", fence(lucide), ""]

    two_face = next(p for p in crates if p["name"] == "two-face")
    lines += [
        "## Syntax definitions and themes",
        "",
        "Syntax highlighting definitions and themes bundled through two-face (from bat,",
        "https://github.com/sharkdp/bat; bat is licensed under MIT or Apache 2.0, see above).",
        "",
    ]
    for path, text in two_face_acknowledgements(two_face):
        lines += [f"### {path}", "", fence(text), ""]

    OUT.write_text("\n".join(lines).rstrip() + "\n")
    print(f"{OUT}: {len(crates)} crates, {len(by_text)} distinct license texts, {len(missing)} without a license file")


if __name__ == "__main__":
    main()
