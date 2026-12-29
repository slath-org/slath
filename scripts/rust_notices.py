#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""The licenses and notices of everything from others in a program of Slath.

Their licenses let us pass their code on if their notices come with it. This
collects the texts that each Rust crate has in its files, for all systems
that releases are built for. A crate without one gets the text of the license
that it names, from LICENSES/, together with its authors. It fails if there's
none, so a new dependency can't be passed on without its license.

Usage: rust_notices.py (slath|slath-runner) [--out FILE]
Without --out it only checks.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSES = ROOT / "LICENSES"
TARGETS = {
    "slath": ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"],
    "slath-runner": [
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
        "aarch64-apple-darwin",
    ],
}
NOTICE = re.compile(r"(UN)?LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|AUTHORS$", re.IGNORECASE)
# Not text of a license, although its name begins like one.
CODE = {".rs", ".py", ".c", ".h", ".go", ".html", ".json", ".toml", ".pl", ".sh", ".yml"}
# What the compiler adds to the programs, both under the MIT license.
RUST = "Rust standard library, copyright The Rust Project contributors"
MUSL = "musl libc, copyright © 2005-2020 Rich Felker, et al."
BUILT_IN = {"slath": [RUST], "slath-runner": [RUST, MUSL]}
LINE = "=" * 78


def cargo(*args: str) -> str:
    done = subprocess.run(["cargo", *args], cwd=ROOT, capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"rust-notices: cargo {args[0]} failed:\n{done.stderr}")
    return done.stdout


def in_program(program: str) -> set[tuple[str, str]]:
    """Names and versions of the crates that are linked into it."""
    found = set()
    for target in TARGETS[program]:
        tree = cargo("tree", "--locked", "-p", program, "-e", "normal,no-proc-macro",
                     "--target", target, "--prefix", "none", "-f", "{p}")
        for line in tree.splitlines():
            if line:
                name, version = line.split(" ")[:2]
                found.add((name, version.removeprefix("v")))
    return found


def own_texts(folder: Path) -> list[str]:
    """What a crate brings, also of the libraries in other languages in it."""
    texts = []
    for path in sorted(folder.rglob("*")):
        if NOTICE.match(path.name) and path.suffix.lower() not in CODE and path.is_file():
            text = path.read_text(encoding="utf-8", errors="replace").strip()
            if text and text not in texts:
                texts.append(text)
    return texts


def standard_text(expression: str, folder: Path = LICENSES) -> str | None:
    """The text of one of the licenses to choose from, if we have it."""
    if " AND " in expression or " WITH " in expression:
        return None
    for name in re.split(r"\s+OR\s+|/", expression):
        path = folder / f"{name.strip('() ')}.txt"
        if path.is_file():
            return path.read_text(encoding="utf-8").strip()
    return None


def notices(program: str, crates: list[dict]) -> tuple[str, list[str]]:
    """The file, and the crates whose license is missing. Texts that several
    crates have in common are there once."""
    of_text: dict[str, list[str]] = {}
    missing = []
    for crate in crates:
        title = f"{crate['name']} {crate['version']}"
        texts = own_texts(Path(crate["manifest_path"]).parent)
        if not texts:
            text = standard_text(crate["license"] or "")
            if text is None:
                missing.append(f"{title} ({crate['license']})")
                continue
            texts = [text]
            title += f", by {', '.join(crate['authors']) or 'its contributors'}"
        for text in texts:
            of_text.setdefault(text, []).append(title)
    of_text.setdefault(standard_text("MIT"), []).extend(BUILT_IN[program])
    out = [
        f"{program} contains the Rust crates below, unchanged. The source code of each,",
        "in exactly this version, is at https://crates.io/crates/<name>/<version>.",
        "",
        *(f"{c['name']} {c['version']}: {c['license']}" for c in crates),
        *(built_in for built_in in BUILT_IN[program]),
    ]
    for text, names in of_text.items():
        out += ["", LINE, *names, LINE, "", text]
    return "\n".join(out) + "\n", missing


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("program", choices=sorted(TARGETS))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    linked = in_program(args.program)
    # Without the crates that only other systems need.
    platforms = [f"--filter-platform={target}" for target in TARGETS[args.program]]
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1", *platforms))
    crates = [
        package for package in metadata["packages"]
        # Crates of this repository have no source.
        if package["source"] and (package["name"], package["version"]) in linked
    ]
    crates.sort(key=lambda package: (package["name"], package["version"]))
    text, missing = notices(args.program, crates)
    if missing:
        sys.exit("rust-notices: no license text in these crates, and none in LICENSES/:\n  "
                 + "\n  ".join(missing))
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text, encoding="utf-8")
    print(f"rust-notices: {args.program}: {len(crates)} crates, {len(text) // 1024} KiB")


if __name__ == "__main__":
    main()
