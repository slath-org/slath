# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Tests for check_weave.py."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from check_weave import check_css, check_template, macro_arguments, matches, run  # noqa: E402


def rules(text):
    return [r for r, _ in check_template("t.html", text)]


class TemplateRules(unittest.TestCase):
    def test_a_text_block_escapes_its_values_twice(self):
        for bad in ("{%- let x %}Delete {{ a.name }}{% endlet %}", "{% let x %}{% if y %}{{ y }}{% endif %}{%- endlet -%}"):
            self.assertEqual(rules(bad), ["text-block"], bad)
        for ok in ("{%- let x %}{% if y %}It's open.{% endif %}{% endlet %}", "{% let x %}?q={{ q|urlencode }}{% endlet %}",
                   '{%- let x = "Delete {}"|format(a.name) %}{{ x }}{% let y %}No{% endlet %}'):
            self.assertEqual(rules(ok), [], ok)

    def test_disclosures_need_the_component(self):
        self.assertEqual(rules("<details><summary>More</summary></details>"), ["details-indicator"])
        self.assertEqual(rules('<details class="issue-filters"><summary>Filter</summary></details>'), ["details-indicator"])
        for ok in (
            '<details class="disclosure"><summary>More</summary></details>',
            '<details class="menu view-menu"><summary class="button">State</summary></details>',
            '<details class="reply-box"><summary>Reply…</summary></details>',
            '<details><summary>Rows<span class="disclosure">v</span></summary></details>',
        ):
            self.assertEqual(rules(ok), [], ok)

    def test_heading_levels_never_skip(self):
        self.assertEqual(rules("<h1>a</h1><h3>b</h3>"), ["heading-skip"])
        self.assertEqual(rules("<h1>a</h1><h2>b</h2><h3>c</h3><h2>d</h2>"), [])
        # Headings inside template expressions don't count.
        self.assertEqual(rules('<h1>a</h1>{{ "<h4>" }}<h2>b</h2>'), [])

    def test_one_kind_of_apostrophe(self):
        self.assertEqual(rules("<p>It\u2019s its turn.</p>"), ["apostrophe"])
        self.assertEqual(rules("<p>It's its turn.</p>"), [])

    def test_two_fields_make_a_group(self):
        two = '<div class="field"></div><div class="field"></div>'
        self.assertEqual(rules(f"<fieldset><legend>x</legend>{two}</fieldset>"), ["field-group"])
        self.assertEqual(rules(f'<fieldset class="field-group"><legend>x</legend>{two}</fieldset>'), [])
        self.assertEqual(rules('<fieldset class="question"><legend>x</legend><div class="option"></div></fieldset>'), [])

    def test_paragraphs_hold_no_blocks(self):
        for bad in ('<p class="ref-line">Branch <details class="menu"></details></p>', "<p>One<p>Two</p>", "<p>\n<ul></ul>\n</p>"):
            self.assertEqual(rules(bad), ["block-in-p"], bad)
        for ok in ("<p>One <code>x</code></p><div></div><p>Two</p>", '<path d="M0"/><div></div>', '<p>{{ "<div>" }}</p>'):
            self.assertEqual(rules(ok), [], ok)

    def test_no_inline_style(self):
        self.assertEqual(rules('<p style="margin:0">x</p>'), ["inline-style"])
        self.assertEqual(rules("<p>style=fine in text</p>"), [])


    def test_heading_actions_show_short_words(self):
        head = '<header class="page-head"><div class="page-head-row"><h1>T</h1><div class="page-head-actions">{}</div></div></header>'
        icon = '<a class="button button-icon" href="e">{% call m::icon(ctx, "pencil") %}{% endcall %}<span class="visually-hidden">Edit</span></a>'
        self.assertEqual(rules(head.format(icon)), ["head-actions"])
        long = '<button class="button">Close merge request now</button>'
        self.assertEqual(rules(head.format(long)), ["head-actions"])
        ok = ('<a class="button" href="e">Edit<span class="visually-hidden"> merge request</span></a>'
              '<form><button type="submit" class="button">Close<span class="visually-hidden"> merge request</span></button></form>'
              '{%- call d::menu(ctx, "More actions") %}<div class="menu-panel"><button class="button">A long action in the menu panel</button></div>{%- endcall %}')
        self.assertEqual(rules(head.format(ok)), [])
        said = '<button class="button">Close merge request</button>'
        mr = [r for r, _ in check_template("crates/http/templates/repo/mr_heading.html", head.format(said))]
        self.assertEqual(mr, ["head-actions"])
        new = '<a class="button" href="n">New issue</a>'
        self.assertEqual([r for r, _ in check_template("crates/http/templates/repo/issues.html", head.format(new))], [])

    def test_buttons_leave_out_what_their_heading_names(self):
        bad = '<h2>New token</h2><form><button type="submit" class="button">Create token</button></form>'
        self.assertEqual(rules(bad), ["button-words"])
        ok = '<h2>New token</h2><form><button type="submit" class="button">Create<span class="visually-hidden"> token</span></button></form>'
        self.assertEqual(rules(ok), [])
        danger = '<h2>Delete this repository</h2><button class="button button-danger">Delete repository</button>'
        self.assertEqual(rules(danger), [])
        elsewhere = '<h2>Branch protection</h2><button class="button">Save rule</button>'
        self.assertEqual(rules(elsewhere), [])

    def test_paths_use_the_component(self):
        for bad in (
            '<nav aria-label="Path" class="crumbs"><ol></ol></nav>',
            '<nav class="path-line" aria-label="Where"><ol></ol></nav>',
            '<nav aria-label="Breadcrumbs"><ol></ol></nav>',
        ):
            self.assertEqual(rules(bad), ["path-line"], bad)
        self.assertEqual(rules('{%- call m::path_line() %}{% endcall %}'), [])
        self.assertEqual(check_template("crates/http/templates/macros.html", '<nav class="path-line" aria-label="Path"></nav>'), [])

    def test_statuses_use_the_component(self):
        icon = '{% call m::tone_icon(ctx, "done") %}{% endcall %}'
        for bad in (f'<span class="tone-done">{icon}<span>ok</span></span>', f'<p class="tone-done">{icon}<span>ok</span></p>'):
            self.assertEqual(rules(bad), ["status-markup"], bad)
        for ok in (
            '{% call m::status_text(ctx, "done", "ok") %}{% endcall %}',
            f'<li class="tone-{{{{ t }}}}">{icon}<span>ok</span></li>',
            f'<li class="requirement tone-done"><details><summary>{icon}<span>ok<span class="disclosure">v</span></span></summary></details></li>',
            f'<span class="readiness-icon">{icon}</span>',
            f'<span class="item-checks tone-done" data-tip="Ready">{icon}<span class="visually-hidden">Ready</span></span>',
        ):
            self.assertEqual(rules(ok), [], ok)


class CssRules(unittest.TestCase):
    def test_code_face_turns_ligatures_off(self):
        bad = ".path {\n  font-family: var(--font-mono);\n}\n"
        self.assertEqual([r for r, _ in check_css("x.css", bad)], ["mono-ligatures"])
        ok = ".path {\n  font-family: var(--font-mono);\n  font-variant-ligatures: none;\n}\n"
        self.assertEqual(check_css("x.css", ok), [])
        self.assertEqual(check_css("x.css", ".a {\n  color: red;\n}\n"), [])


class Catalog(unittest.TestCase):
    def test_placeholders_match_as_prefixes(self):
        shown = {"item-state-open", "tone-done"}
        self.assertTrue(matches("item-state-{}", shown))
        self.assertTrue(matches("tone-", shown))
        self.assertFalse(matches("state-{}", shown))
        self.assertFalse(matches("other", shown))

    def test_allowlist_only_shrinks(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            t = root / "crates/http/templates"
            (t / "design").mkdir(parents=True)
            (root / "scripts").mkdir()
            (t / "design/d.html").write_text('<p class="shown">x</p>')
            (t / "page.html").write_text('<p class="shown">x</p><details><summary>x</summary></details>')
            self.assertEqual(len(run(root)), 1)
            (root / "scripts/weave-allowlist.txt").write_text("details-indicator crates/http/templates/page.html  # not yet\n")
            self.assertEqual(run(root), [])
            (t / "page.html").write_text('<p class="shown">x</p>')
            errors = run(root)
            self.assertEqual(len(errors), 1)
            self.assertIn("no longer applies", errors[0])



class MacroArguments(unittest.TestCase):
    FORMS = '{%- macro option(id, name, value, label = "", checked = false) -%}{%- endmacro -%}'

    def found(self, call):
        page = '{%- import "forms.html" as f -%}' + call
        return macro_arguments({"forms.html": self.FORMS, "page.html": page})

    def test_a_variable_named_like_an_earlier_parameter(self):
        for call in ('{% call f::option(x, "reason", value, name) %}',
                     '{%- call f::option(x, "reason", y, z, name == *y) %}',
                     '{%- call f::option(x, "a, b", g(y, name)) %}'):
            self.assertEqual(len(self.found(call)), 1, call)

    def test_a_page_inherits_the_imports_of_its_layout(self):
        layout = '{%- import "forms.html" as f -%}'
        page = '{% extends "base.html" %}{% call f::option(x, "reason", value, name) %}'
        files = {"forms.html": self.FORMS, "base.html": layout, "page.html": page}
        self.assertEqual(len(macro_arguments(files)), 1)

    def test_other_names(self):
        for call in ('{% call f::option(x, "reason", value, words) %}',
                     # The same value under the same name.
                     '{% call f::option(x, "reason", value, y, plan == *value) %}',
                     # Texts, fields, functions, and later parameters.
                     '{% call f::option(x, name, "name", a.name, name(y)) %}',
                     '{% call f::option(checked, value, y) %}',
                     '{% call other(x, "reason", name) %}'):
            self.assertEqual(self.found(call), [], call)

if __name__ == "__main__":
    unittest.main()
