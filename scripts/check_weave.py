#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Weave rules for templates (part of scripts/guards.sh).

Template rules (crates/http/templates, every file but the catalog's):
  details-indicator  every <details> is a disclosure, menu, popover, or
                     reply box, or its summary ends with the turning chevron
                     (span.disclosure); never the browser's bare marker
  heading-skip       no heading more than one level below the one before it
                     in the same template
  field-group        a fieldset holding two or more fields is a group of
                     fields (class field-group)
  block-in-p         no block (div, details, list, form, another p, …) inside
                     a <p>: browsers end the paragraph before it, so the
                     rest falls out of its box
  inline-style       no style attributes (spacing comes from components)
  empty-state        an empty state is the empty state component (msg::empty
                     or p.empty-state) and a sentence with its full stop,
                     never a bare secondary paragraph ("None", "No one")
  head-actions       a page heading's actions show their words: no icon-only
                     button, a visible label of at most three words, and no
                     word the page already says: the object the page is
                     about (OBJECTS) goes in a visually hidden suffix
                     ("Close" + " merge request"); only a create action
                     names what it creates ("New issue")
  button-words       a form's or section's button doesn't repeat what its
                     heading names: no word of the nearest heading (h1-h3,
                     legend, details or frame title) after the button's verb;
                     the object goes in a visually hidden suffix ("Save" +
                     " assignees"); danger buttons name what goes
  path-line          a path between the context and the page heading is the
                     path line component (m::path_line); no template but
                     the component draws a nav named Path or breadcrumbs
  status-markup      a status is the status line component (m::status_line,
                     m::status_text); a tone's icon written out by hand only
                     in its list form (li.tone-*), a requirement's summary,
                     the readiness card's icon, a list row's readiness, and
                     a list group's heading
  apostrophe         one kind of apostrophe in the interface's texts: '
  macro-argument     a macro binds its parameters one after the other, so an
                     argument can't use a variable that has the name of an
                     earlier parameter: it would read that one's value

CSS rules (web/src, every file but the tokens):
  mono-ligatures     a rule that sets the code face (var(--font-mono)) turns
                     ligatures off in the same rule, so code reads as typed

  text-block         a value inside {% let x %}…{% endlet %} is escaped there,
                     and again where the text is shown ("&amp;amp;"): build
                     such a text with the format filter or in Rust

Catalog rules:
  catalog-class      every class a page template uses is shown in the design
                     catalog (crates/http/templates/design, the component
                     macros, and what they include)
  catalog-unused     every catalog entry is used by some page

Known violations, the pages not yet moved to the components, are listed in
scripts/weave-allowlist.txt as `<rule> <key>  # reason` (the key is the
template path for template rules, the class for catalog-class, the entry id
for catalog-unused). The list only shrinks: an entry that no longer
matches a violation is an error too.

Usage: check_weave.py ROOT   Exit status 1 on violations.
"""
import re
from html.parser import HTMLParser
import sys
from pathlib import Path

TEMPLATES = Path("crates/http/templates")
# The parts of base.html in templates of their own (crates/http/src/ui/frame.rs).
FRAME = ("icon", "head", "nav_end", "dialogs")
ALLOWLIST = Path("scripts/weave-allowlist.txt")
VALUE = re.compile(r"{{.*?}}", re.S)
LET_BLOCK = re.compile(r"{%-?\s*let (\w+)\s*-?%}(.*?){%-?\s*endlet", re.S)
BLOCK = re.compile(r"<(address|article|aside|blockquote|details|dialog|div|dl|fieldset|figure|footer|form|h[1-6]|header|hr|main|menu|nav|ol|p|pre|section|table|ul)\b")
EXPR = re.compile(r"{%.*?%}|{{.*?}}|{#.*?#}", re.S)

# Where each catalog entry shows up in page templates: markup or macro calls.
# "*" means the entry is always used (the frame draws it, or scripts do).
ENTRY_MARKERS = {
    "type": "*", "motion": "*", "code": r"<code", "buttons": r'class="button', "icons": r"m::icon\(",
    "global-bar": "*", "side-menu": r"m::side_menu\(", "context-header": r'class="repo-header|fr::context_header\(',
    "stack": r'class="(?:[^"]* )?stack(?:-inside|-groups|-sections)?[ "]', "cluster": r'class="(?:[^"]* )?cluster[ "]',
    "page": r'class="(?:[^"]* )?page-head[ "]', "section": r'class="(?:[^"]* )?section[ "]',
    "subsection": r'class="(?:[^"]* )?subsection[ "]', "frame": r'class="(?:[^"]* )?frame[ "]', "detail": r'class="detail"',
    "notice": r"msg::notice\(|class=\"notice", "saved": r"msg::saved\(|success-summary",
    "error-summary": r"msg::error_summary\(|error-summary", "notice-line": r"msg::notice_line\(|notice-line",
    "empty": r"msg::empty\(|empty-state", "busy": "*", "toast": "*",
    "form": r"form-layout", "field": r"f::field\(|class=\"field", "question": r"f::question\(|class=\"question", "option-follow-up": r"f::option_follow_up\(", "option-list": r"f::option_list\(", "option-row": r"f::option_row\(",
    "field-group": r"f::field_group\(|field-group", "form-buttons": r"f::buttons\(|form-buttons",
    "copy-value": r"f::copy_value\(|m::copy_field\(", "danger": r"f::danger\(",
    "disclosure": r"d::disclosure\(|details class=\"disclosure", "menu": r'class="menu[ "]|d::menu\(',
    "reply-box": r"d::reply_box\(", "choice": r'class="choice"',
    "rows": r"item-list", "groups": r"item-group-heading", "table": r"table-records", "facts": r'class="facts"', "pager": r"l::pager\(",
    "more": r"l::more\(", "readiness-bar": r"m::readiness_bar\(", "path-line": r"m::path_line\(", "role-ladder": r"m::role_ladder\(",
    "filter-bar": r'class="cluster filter-bar"',
    "run-rows": r'class="run-rows"', "job-graph": r'class="job-graph"', "log": r"log-table",
    "places": r"runs::places\(", "wait-graph": r"runs::wait_graph\(", "lanes": r'class="lanes"', "steps": r'class="steps"',
    "run-preview": r'class="run-preview"', "run-approval": r"Approve and run", "tries": r"\btries\(ctx", "ci-changes": r'class="ci-change"',
    "account": r"p::account\(", "avatar-upload": r"p::avatar_upload\(", "git-identity": r"p::git_identity\(", "avatar-group": r"p::avatar_group\(",
    "links": r"c::external\(", "tooltip": r"data-tip=", "time": r"c::time\(", "hash": r"c::hash\(",
    "cut": r"c::cut\(", "popover": r"c::popover\(", "password": r'type="password"', "count": r"maxlength=",
    "names": r"data-names", "name-field": r"data-suggest-single", "sort": r"m::view_menu\(ctx, \"Sort\"", "switches": r'type="checkbox"', "dialog": "*", "shortcuts": "*", "palette": "*",
    "status-line": r"m::tone_icon\(|m::status_line\(|m::status_text\(", "readiness": r"readiness_card", "timeline": r'class="timeline"',
    "thread": r"timeline-thread", "chips": r'class="badge', "brief-images": r"brief-images", "reported-text": r"reported-text",
    "code-toolbar": r"repo/ref_line\.html", "file-list": r"table file-list", "code-view": r"code-table",
    "readme": r"section readme", "commit-message": r"commit-body",
    # Drawn by the document renderer into rendered documents, not by templates.
    "diagram": r"readme-body", "commands": r"m::commands\(",
    "diff": r"diff_files\.html", "markdown": r'class="markdown', "editor": r"<slath-editor",
}


def strip(text: str) -> str:
    """The template with its expressions and comments blanked out."""
    return EXPR.sub(lambda m: " " * len(m.group(0)) if "\n" not in m.group(0) else "\n" * m.group(0).count("\n"), text)


def line_of(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


def check_template(path: str, text: str) -> list[tuple[str, str]]:
    """Template rule violations as (rule, message)."""
    out = []
    plain = strip(text)
    for m in re.finditer(r"<details\b([^>]*)>(.*?)</summary>", text, re.S):
        attrs, head = m.group(1), m.group(2)
        cls = re.search(r'class="([^"]*)"', attrs)
        kinds = set(cls.group(1).split()) if cls else set()
        if kinds & {"disclosure", "menu", "reply-box", "popover"} or 'class="disclosure"' in head:
            continue
        out.append(("details-indicator", f"{path}:{line_of(text, m.start())}: <details> without the disclosure or menu component"))
    prev = None
    for m in re.finditer(r"<h([1-6])\b", plain):
        level = int(m.group(1))
        if prev is not None and level > prev + 1:
            out.append(("heading-skip", f"{path}:{line_of(text, m.start())}: h{level} after h{prev}"))
        prev = level
    for m in re.finditer(r"<fieldset\b([^>]*)>(.*?)</fieldset>", text, re.S):
        cls = re.search(r'class="([^"]*)"', m.group(1))
        if cls and "field-group" in cls.group(1).split():
            continue
        inner = m.group(2)
        fields = len(re.findall(r'class="field[ "]', inner)) + len(re.findall(r"f::field\(", inner))
        if fields >= 2:
            out.append(("field-group", f"{path}:{line_of(text, m.start())}: a fieldset with {fields} fields isn't a group of fields"))
    for m in LET_BLOCK.finditer(text):
        for value in VALUE.findall(m.group(2)):
            # What's percent-encoded has nothing left to escape.
            if not value.rstrip("}- ").endswith("|urlencode"):
                out.append(("text-block", f"{path}:{line_of(text, m.start())}: {value} in the text `{m.group(1)}` is escaped twice; use |format"))
    for m in re.finditer(r"<p\b[^>]*>(.*?)</p>", plain, re.S):
        block = BLOCK.search(m.group(1))
        if block:
            out.append(("block-in-p", f"{path}:{line_of(text, m.start())}: <{block.group(1)}> inside a <p>; use a <div>"))
    for m in re.finditer(r"\sstyle=", plain):
        out.append(("inline-style", f"{path}:{line_of(text, m.start())}: style attribute"))
    for m in re.finditer("\u2019", text):
        out.append(("apostrophe", f"{path}:{line_of(text, m.start())}: a curly apostrophe; the other texts have '"))
    for m in re.finditer(r'msg::empty\("([^"]*)"\)', text):
        if not m.group(1).rstrip().endswith((".", "?", "!")):
            out.append(("empty-state", f"{path}:{line_of(text, m.start())}: empty state without its full stop"))
    for m in re.finditer(r'<p class="empty-state">(.*?)</p>', text, re.S):
        words = re.sub(r"<[^>]+>", "", EXPR.sub("", m.group(1))).rstrip()
        if words and not words.endswith((".", "?", "!")):
            out.append(("empty-state", f"{path}:{line_of(text, m.start())}: empty state without its full stop"))
    for m in re.finditer(r'<p class="text-secondary">\s*(No |None\b|Nothing\b)', plain):
        out.append(("empty-state", f"{path}:{line_of(text, m.start())}: empty state as a secondary paragraph; use msg::empty"))
    for line, words, head, word in button_words(text):
        out.append(("button-words", f"{path}:{line}: \"{words}\" repeats \"{word}\" of its heading \"{head}\"; put it in a hidden suffix"))
    for icon, words, line in head_actions(text):
        if icon:
            out.append(("head-actions", f"{path}:{line}: an icon-only action in a page heading; show its word"))
        elif len(words.split()) > 3:
            out.append(("head-actions", f"{path}:{line}: a heading action's label \"{words}\" is over three words; leave the object to a hidden suffix"))
        else:
            key = path.split("templates/", 1)[-1]
            said = [o for o in OBJECTS.get(key, []) if o in words.lower()]
            if said and not words.startswith("New "):
                out.append(("head-actions", f"{path}:{line}: \"{words}\" repeats \"{said[0]}\", which the page is about; put it in a hidden suffix"))
    if not path.endswith("macros.html"):
        for m in re.finditer(r'<nav\b[^>]*(?:aria-label="[^"]*(?:[Pp]ath|[Bb]readcrumb)[^"]*"|class="[^"]*(?:crumbs|path-line)\b)', text):
            out.append(("path-line", f"{path}:{line_of(text, m.start())}: a path written out; use m::path_line"))
    for m in re.finditer(r"m::tone_icon\(", text):
        before = EXPR.sub("", text[: m.start()])
        tags = re.findall(r"<[a-z][^>]*>", before)
        last = tags[-1] if tags else ""
        if re.match(r'<li\b[^>]*class="[^"]*tone-|<summary>|<span class="(?:readiness-icon|item-checks|item-group-tone)', last):
            continue
        out.append(("status-markup", f"{path}:{line_of(text, m.start())}: a status written out; use m::status_line or m::status_text"))
    return out


def classes(text: str) -> set[str]:
    out = set()
    for m in re.finditer(r'\bclass="([^"]*)"', text):
        value = re.sub(r"{{.*?}}", "{}", re.sub(r"{%.*?%}", " ", m.group(1)))
        for c in value.split():
            out.add(c)
    return out


def catalog_files(root: Path) -> list[Path]:
    """The catalog's templates, the component macros, and what they include."""
    base = root / TEMPLATES
    # Every catalog page is drawn in the frame (base.html and its parts), so
    # the global bar is shown there too.
    todo = sorted((base / "design").glob("*.html")) + sorted((base / "components").glob("*.html"))
    todo += [base / p for p in ("macros.html", "base.html", *(f"frame/{part}.html" for part in FRAME))]
    seen = []
    while todo:
        p = todo.pop()
        if p in seen or not p.exists():
            continue
        seen.append(p)
        for inc in re.findall(r'{%-?\s*include\s+"([^"]+)"', p.read_text(encoding="utf-8")):
            todo.append(base / inc)
    return seen


def page_files(root: Path, catalog: list[Path]) -> list[Path]:
    base = root / TEMPLATES
    design = base / "design"
    return [p for p in sorted(base.rglob("*.html")) if design not in p.parents and p not in catalog and p.name != "design.html"]


def matches(cls: str, shown: set[str]) -> bool:
    """A used class (maybe with a {} placeholder) is shown in the catalog."""
    if cls.endswith("-"):
        cls += "{}"
    if "{}" not in cls:
        return cls in shown
    rx = re.compile("^" + re.escape(cls).replace(r"\{\}", ".+") + "$")
    return any(rx.match(s) for s in shown)


def check_catalog(root: Path) -> list[tuple[str, str, str]]:
    """Catalog violations as (rule, key, message)."""
    cat = catalog_files(root)
    shown = set()
    for p in cat:
        shown |= classes(p.read_text(encoding="utf-8"))
    pages = page_files(root, cat)
    out = []
    used: dict[str, str] = {}
    for p in pages:
        for c in classes(p.read_text(encoding="utf-8")):
            used.setdefault(c, str(p.relative_to(root)))
    for c, where in sorted(used.items()):
        if not matches(c, shown):
            out.append(("catalog-class", c, f"class {c} (first in {where}) has no catalog entry"))
    texts = "\n".join(p.read_text(encoding="utf-8") for p in pages)
    entries = []
    for p in sorted((root / TEMPLATES / "design").glob("*.html")):
        entries += re.findall(r'cat::entry\("([^"]+)"', p.read_text(encoding="utf-8"))
    for e in entries:
        marker = ENTRY_MARKERS.get(e)
        if marker is None:
            out.append(("catalog-unused", e, f"catalog entry {e} has no marker in check_weave.py"))
        elif marker != "*" and not re.search(marker, texts):
            out.append(("catalog-unused", e, f"catalog entry {e} isn't used by any page"))
    return out


MACRO = re.compile(r"{%-?\s*macro (\w+)\(")
CALL = re.compile(r"{%-?\s*call (?:(\w+)::)?(\w+)\(")
IMPORT = re.compile(r'import "([^"]+)" as (\w+)')
# A variable: not a field, a method, a function, or a part of a path.
VARIABLE = re.compile(r"(?<![\w.:])[a-z_]\w*\b(?!::|\(|!)")


def arguments(text: str, start: int) -> list[str]:
    """What stands between the parenthesis before `start` and its partner,
    split at the commas, without what's in quotes."""
    parts, depth, quoted = [""], 1, False
    for ch in text[start:]:
        if ch == '"':
            quoted = not quoted
        elif quoted:
            continue
        elif ch in ")]}" and depth == 1:
            break
        elif ch == "," and depth == 1:
            parts.append("")
            continue
        else:
            depth += (ch in "([{") - (ch in ")]}")
        parts[-1] += ch
    return [p.strip() for p in parts]


def macro_arguments(files: dict[str, str]) -> list[tuple[str, str, str]]:
    """Checks every macro call in the templates, given by name."""
    macros = {(name, m.group(1)): [a.split("=")[0].strip() for a in arguments(text, m.end())]
              for name, text in files.items() for m in MACRO.finditer(text)}
    # A page inherits the imports of its layout; everywhere the same alias
    # stands for the same file.
    inherited = {alias: source for text in files.values() for source, alias in IMPORT.findall(text)}
    found = []
    for name, text in files.items():
        imports = inherited | {alias: source for source, alias in IMPORT.findall(text)}
        for m in CALL.finditer(text):
            params = macros.get((imports.get(m.group(1), name), m.group(2)), [])
            given = arguments(text, m.end())
            for i, arg in enumerate(given):
                for used in VARIABLE.findall(arg):
                    earlier = params[:i]
                    if used in earlier and given[earlier.index(used)] != used:
                        found.append(("macro-argument", name,
                                      f"{name}:{line_of(text, m.start())}: `{used}` in an argument of {m.group(2)} "
                                      "is the macro's own by then; rename the variable"))
    return found


def load_allowlist(root: Path) -> set[tuple[str, str]]:
    p = root / ALLOWLIST
    if not p.exists():
        return set()
    out = set()
    for line in p.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        rule, key, *_ = line.split()
        out.add((rule, key))
    return out


class _HeadActions(HTMLParser):
    """The buttons of a page heading's actions, outside their menus' panels:
    (is icon-only, visible words, line)."""

    VOID = {"input", "br", "img", "hr", "meta", "link", "use", "path"}

    def __init__(self) -> None:
        super().__init__()
        self.stack: list[tuple[str, bool, bool]] = []  # (tag, in panel, hidden)
        self.button: list | None = None
        self.found: list[tuple[bool, str, int]] = []

    def handle_starttag(self, tag, attrs):
        if tag in self.VOID:
            return
        cls = dict(attrs).get("class") or ""
        classes = cls.split()
        in_panel = (self.stack[-1][1] if self.stack else False) or "menu-panel" in classes
        hidden = (self.stack[-1][2] if self.stack else False) or "visually-hidden" in classes
        self.stack.append((tag, in_panel, hidden))
        if self.button is None and not in_panel and tag in ("a", "button", "summary") and "button" in classes:
            self.button = [tag, "button-icon" in classes, [], self.getpos()[0], len(self.stack)]

    def handle_endtag(self, tag):
        while self.stack:
            t, _, _ = self.stack.pop()
            if self.button is not None and len(self.stack) < self.button[4]:
                words = " ".join("".join(self.button[2]).split())
                self.found.append((self.button[1], words, self.button[3]))
                self.button = None
            if t == tag:
                break

    def handle_data(self, data):
        if self.button is not None and self.stack and not self.stack[-1][2]:
            self.button[2].append(data)


# What each page with heading actions is about, so its actions don't
# repeat it. A template with a page heading and actions belongs here.
OBJECTS = {
    "repo/mr_heading.html": ["merge request"],
    "repo/issue.html": ["issue"],
    "repo/issue_edit.html": ["issue"],
    "repo/issues.html": ["issue"],
    "repo/work_order.html": ["order"],
    "repo/project.html": ["project"],
    "webhooks/hook.html": ["webhook"],
    "webhooks/delivery.html": ["delivery", "webhook"],
    "notifications.html": ["notification"],
    "org_team.html": ["team"],
}


def _menus_as_panels(block: str) -> str:
    """Rewrites each d::menu call as its summary and a menu panel holding
    the call's body, matching nested call/endcall pairs."""
    out, depth, menus = [], 0, []
    pos = 0
    for m in re.finditer(r"\{%-?\s*(call\b[^%]*|endcall)\s*-?%\}", block):
        out.append(block[pos : m.start()])
        pos = m.end()
        stmt = m.group(1)
        if stmt.startswith("call"):
            depth += 1
            label = re.match(r'call d::menu\(ctx, "([^"]*)"', stmt)
            if label:
                menus.append(depth)
                out.append(f'<summary class="button">{label.group(1)}</summary><div class="menu-panel">')
        else:
            if menus and menus[-1] == depth:
                menus.pop()
                out.append("</div>")
            depth -= 1
    out.append(block[pos:])
    return "".join(out)


def head_actions(text: str) -> list[tuple[bool, str, int]]:
    """Each page heading's action buttons in a template (see _HeadActions)."""
    out = []
    for m in re.finditer(r'<div class="page-head-actions">', text):
        end = text.find("</header>", m.end())
        block = text[m.start() : end if end != -1 else len(text)]
        # Template code: a menu becomes its button and its panel, other
        # statements go, and an expression reads as one word.
        block = _menus_as_panels(block)
        block = re.sub(r"\{%.*?%\}", "", block, flags=re.S)
        block = re.sub(r"\{\{.*?\}\}", "X", block, flags=re.S)
        parser = _HeadActions()
        parser.feed(block)
        line = line_of(text, m.start())
        out += [(icon, words, line + n - 1) for icon, words, n in parser.found]
    return out


_STOP = {"a", "an", "the", "to", "of", "for", "in", "on", "and", "or", "as", "by", "with", "this", "that", "all", "your", "from", "into", "it", "x"}


def _word(w: str) -> str:
    w = w.lower().strip(".,:;!?…()\"'")
    return w[:-1] if w.endswith("s") and len(w) > 3 else w


def button_words(text: str) -> list[tuple[int, str, str, str]]:
    """Buttons whose visible label repeats a word of the nearest heading
    above them: (line, label, heading, word)."""
    t = _menus_as_panels(text)
    t = re.sub(r"\{%.*?%\}", lambda m: "\n" * m.group(0).count("\n"), t, flags=re.S)
    t = re.sub(r"\{\{.*?\}\}", "X", t, flags=re.S)
    heads = [
        (m.start(), " ".join(re.sub(r"<[^>]+>", " ", m.group(3)).split()))
        for m in re.finditer(r'<(h[1-3]|legend|p class="(?:details-heading|frame-title)"|span class="frame-title")\b[^>]*>(?:)()(.*?)</(?:h[1-3]|legend|p|span)>', t, re.S)
    ]
    out = []
    for m in re.finditer(r'<(a|button|summary)\b[^>]*class="([^"]*\bbutton\b[^"]*)"[^>]*>(.*?)</\1>', t, re.S):
        classes = m.group(2).split()
        if {"button-danger", "button-icon"} & set(classes):
            continue
        visible = re.sub(r'<span class="visually-hidden">.*?</span>', "", m.group(3), flags=re.S)
        words = " ".join(re.sub(r"<[^>]+>", " ", visible).split())
        if not words or words.startswith("New "):
            continue
        before = [h for p, h in heads if p < m.start()]
        if not before:
            continue
        head = before[-1]
        said = {_word(w) for w in head.split()} - _STOP
        rep = [w for w in words.split()[1:] if _word(w) not in _STOP and _word(w) in said]
        if rep:
            out.append((line_of(t, m.start()), words, head, rep[0]))
    return out


def check_css(path: str, text: str) -> list[tuple[str, str]]:
    """CSS rule violations as (rule, message)."""
    out = []
    for m in re.finditer(r"([^{}]+)\{([^{}]*)\}", text):
        body = m.group(2)
        if "var(--font-mono)" in body and not re.search(r"font-variant-ligatures:\s*none", body):
            sel = " ".join(m.group(1).split())[-60:]
            out.append(("mono-ligatures", f"{path}:{line_of(text, m.start(2))}: {sel} sets the code face with ligatures on"))
    return out


def run(root: Path) -> list[str]:
    allow = load_allowlist(root)
    found: set[tuple[str, str]] = set()
    errors = []
    base = root / TEMPLATES
    design = base / "design"
    for p in sorted(base.rglob("*.html")):
        if design in p.parents or p.name == "design.html":
            continue
        rel = str(p.relative_to(root))
        for rule, msg in check_template(rel, p.read_text(encoding="utf-8")):
            found.add((rule, rel))
            if (rule, rel) not in allow:
                errors.append(f"weave {rule}: {msg}")
    for p in sorted((root / "web" / "src").rglob("*.css")):
        if p.name == "tokens.css":
            continue
        rel = str(p.relative_to(root))
        for rule, msg in check_css(rel, p.read_text(encoding="utf-8")):
            found.add((rule, rel))
            if (rule, rel) not in allow:
                errors.append(f"weave {rule}: {msg}")
    templates = {str(p.relative_to(base)): p.read_text(encoding="utf-8") for p in sorted(base.rglob("*.html"))}
    for rule, key, msg in check_catalog(root) + macro_arguments(templates):
        found.add((rule, key))
        if (rule, key) not in allow:
            errors.append(f"weave {rule}: {msg}")
    for rule, key in sorted(allow - found):
        errors.append(f"weave allowlist: `{rule} {key}` no longer applies; remove it from {ALLOWLIST}")
    return errors


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    errors = run(root)
    for e in errors:
        print(e, file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
