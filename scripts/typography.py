#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Finds straight quotes and apostrophes in texts for people, and replaces them.

The guides and the interface use “quotes” and apostrophes like in “don’t”. Code
keeps the straight ones, since there they mean something: code blocks, inline
code, addresses, and the syntax of tags and templates.

Usage: typography.py [--fix] [file…]

Without files, it looks at all guides, templates, and scripts of the interface.
In Rust, only people can tell a text from code. There it only finds
apostrophes, and only in the crates whose texts end up on pages and in emails.
"""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

GUIDES = ["*.md", "docs/**/*.md"]
TEMPLATES = ["crates/*/templates/**/*.html", "crates/*/templates/**/*.txt", "docs/theme/*.html"]
SCRIPTS = ["web/src/**/*.ts"]
RUST = [f"crates/{name}/src/**/*.rs" for name in ("auth", "ci", "core", "http", "markup", "runner", "service", "workflow")]
# Texts by others.
NOT_OURS = {"CODE_OF_CONDUCT.md", "THIRD-PARTY-NOTICES.md"}

# Stands for something that isn't text but a part of the sentence, like code.
THING = "\ue000"
OPENS_AFTER = set(" \t\n([{“‘\u00a0")
# After these, it depends on whether one is open: “and/or”, “-”.
MAYBE_AFTER = set("—–-/=")


def quotes(text: str) -> str:
    """Replaces them in a text that has nothing else. Emphasis doesn't count."""
    out = []
    is_open = False
    for i, char in enumerate(text):
        if char == "\n" and out and out[-1] == "\n":
            is_open = False
        if char in "\"'":
            before = next((c for c in reversed(out) if c not in "*_~"), " ")
            after = text[i + 1] if i + 1 < len(text) else " "
            opens = before in OPENS_AFTER or before in MAYBE_AFTER and not is_open
            opens = opens and not after.isspace()
            if char == '"':
                char = "“" if opens else "”"
                is_open = opens
            else:
                char = "‘" if opens and not after.isdigit() else "’"
        out.append(char)
    return "".join(out)


def around(text: str, pattern: re.Pattern, other) -> str:
    """Replaces quotes outside of what the pattern finds, and lets `other`
    look at that."""
    found = [m.group() for m in pattern.finditer(text)]
    plain = quotes(pattern.sub(THING, text))
    parts = plain.split(THING)
    assert len(parts) == len(found) + 1
    return "".join(a + b for a, b in zip(parts, [*map(other, found), ""]))


def same(text: str) -> str:
    return text


NOT_PROSE = re.compile(
    r"""
    \A---\n.*?\n---\n                                   # settings of the page
    | ^(?P<indent>[ \t>]*(?:[-*+]|\d+\.)?[ \t]*)(?P<fence>`{3,}|~{3,}).*?^[ \t>]*(?P=fence)[`~]*[ \t]*$
    | (?P<ticks>`+)(?!`).+?(?<!`)(?P=ticks)(?!`)        # inline code
    | <!--.*?-->
    | </?[a-zA-Z][^<>]*>                                # a tag
    | <https?:[^>]*>
    | (?<=\])\([^()\s]*(?:\([^()]*\)[^()\s]*)*(?:\s+"[^"]*")?\)  # where a link leads, and its title
    | ^[ ]{0,3}\[[^\]]+\]:[ \t]*\S+(?:[ \t]+"[^"\n]*")?   # the same, further down
    | https?://[^\s)>\]]+
    """,
    re.X | re.S | re.M,
)
WORD = re.compile(r"(?<=[A-Za-z])'(?=[A-Za-z])")


TITLE = re.compile(r'(?<=\s")[^"]*(?="\)?$)')


def inside(text: str) -> str:
    """People read the words of a diagram and the title of a link or picture."""
    if re.match(r"[ \t>]*`{3,}mermaid\b", text):
        return WORD.sub("’", text)
    if text.startswith("(") or re.match(r" {0,3}\[", text):
        return TITLE.sub(lambda m: quotes(m.group()), text)
    return text


def markdown(text: str) -> str:
    return around(text, NOT_PROSE, inside)


SYNTAX = re.compile(r"\{#.*?#\}|\{%.*?%\}|\{\{.*?\}\}", re.S)
STRING = re.compile(r'"(?:[^"\\]|\\.)*"', re.S)
MARKUP = re.compile(
    r"<!--.*?-->|<(?P<name>script|style|code|pre|kbd|samp)\b[^>]*>.*?</(?P=name)>|<[/!]?[a-zA-Z][^<>]*>"
    # An attribute that a macro writes.
    r"|(?<![\w:-])[a-z][\w:-]*=\"[^\"]*\"",
    re.S,
)
SPOKEN = re.compile(r'(\b(?:title|alt|placeholder|aria-label|aria-description|data-tip|data-confirm|label)=")([^"]*)(")')


def html(text: str) -> str:
    def tag(found: str) -> str:
        return SPOKEN.sub(lambda m: m.group(1) + quotes(m.group(2)) + m.group(3), found)

    return around(text, MARKUP, tag)


def sentence(text: str) -> bool:
    """Whether a string is a text for people: it has several words, and isn't a
    bit of code."""
    return bool(re.search(r"[A-Za-z’'”“\"] [A-Za-z’'”“\"]", text))


def string(found: str) -> str:
    """A string in a template or a script, with its marks."""
    inner = found[1:-1]
    if not sentence(inner):
        return found
    return found[0] + html(inner.replace('\\"', '"')).replace('"', '\\"') + found[-1]


def template(text: str) -> str:
    """The syntax of a template stays, but its strings can be texts."""
    found = [m.group() for m in SYNTAX.finditer(text)]
    parts = html(SYNTAX.sub("\ue001", text)).split("\ue001")
    assert len(parts) == len(found) + 1
    inside = [f if f.startswith("{#") or "m::commands(" in f else STRING.sub(lambda m: string(m.group()), f) for f in found]
    return "".join(a + b for a, b in zip(parts, [*inside, ""]))


CONTRACTION = re.compile(r"(?<=[A-Za-z}])'(?=(?:s|t|re|ve|ll|d|m)\b)")
# Of several, such as “the users' names”.
OF_MANY = re.compile(r"(?<=[a-z]s)'(?= [a-z])")


def words(text: str) -> str:
    text = CONTRACTION.sub("’", text)
    return text if text.count("'") != 1 else OF_MANY.sub("’", text)


COMMENT_OR_STRING = re.compile(
    r"""//[^\n]*|/\*.*?\*/|"(?:[^"\\\n]|\\.)*"|`(?:[^`\\]|\\.)*`|'(?:[^'\\\n]|\\.)*'""", re.S
)


def script(text: str) -> str:
    def part(m: re.Match) -> str:
        found = m.group()
        if found.startswith("/") or not sentence(found[1:-1]):
            return found
        return words(found)

    return COMMENT_OR_STRING.sub(part, text)


RUST_PART = re.compile(
    r"""//[^\n]*|/\*.*?\*/|b?r(?P<hash>\#*)".*?"(?P=hash)|b?"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\[^\n']{1,10}|\\')'""",
    re.X | re.S,
)
# Only programmers read these.
INTERNAL = re.compile(
    r"(?:\b(?:debug|info|warn|error|trace|panic|assert\w*|unreachable|query\w*)!"
    r"|\b(?:expect|unwrap_or_else|internal|query\w*))\((?:[^()\"]|\([^()]*\))*$"
)

# The descriptions of the API and of the tools for agents are for programs. The
# page about the API gets the right characters when it's drawn.
API = re.compile(r"\b(?:description|summary)\b\"?\]?\s*[:=][\s\w!(]*$|\bINSTRUCTIONS\b[^=]*=\s*$")


def rust(text: str) -> str:
    """Apostrophes of strings, up to the tests at the end."""
    end = text.find("\n#[cfg(test)]")
    head, tail = (text, "") if end < 0 else (text[:end], text[end:])

    def part(m: re.Match) -> str:
        found = m.group()
        # A word that's put into one of several texts counts as well.
        if found[0] in "/'" or not (sentence(found) or re.fullmatch(r"\"[a-z]+n't\"", found)):
            return found
        before = head[max(0, m.start() - 200) : m.start()]
        if INTERNAL.search(before) or API.search(before):
            return found
        return words(found)

    return RUST_PART.sub(part, head) + tail


KINDS = [(GUIDES, markdown), (TEMPLATES, template), (SCRIPTS, script), (RUST, rust)]


def files() -> list[tuple[str, object]]:
    found = []
    for patterns, kind in KINDS:
        specs = [f":(glob){p}" for p in patterns]
        names = subprocess.run(
            ["git", "ls-files", "--", *specs], cwd=ROOT, capture_output=True, text=True, check=True
        ).stdout.split("\n")
        found += [(name, kind) for name in names if name and name not in NOT_OURS]
    return found


def main(argv: list[str]) -> int:
    fix = "--fix" in argv
    only = {str(Path(a).resolve().relative_to(ROOT)) for a in argv if a != "--fix"}
    wrong = 0
    for name, kind in files():
        if only and name not in only:
            continue
        path = ROOT / name
        text = path.read_text(encoding="utf-8")
        better = kind(text)
        assert len(better) <= len(text), name
        if better == text:
            continue
        if fix:
            path.write_text(better, encoding="utf-8")
            print(f"{name}: replaced")
            continue
        for number, (a, b) in enumerate(zip(text.split("\n"), better.split("\n")), 1):
            if a != b:
                wrong += 1
                print(f"{name}:{number}: {b.strip()[:120]}")
    if wrong:
        print(f"typography: {wrong} lines with straight quotes; scripts/typography.py --fix replaces them", file=sys.stderr)
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
