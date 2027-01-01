# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Tests for typography.py."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from typography import markdown, quotes, rust, script, template  # noqa: E402


class Typography(unittest.TestCase):
    def check(self, kind, pairs):
        for text, better in pairs.items():
            self.assertEqual(kind(text), better)
            self.assertEqual(kind(better), better, "a second time changes nothing")

    def unchanged(self, kind, *texts):
        for text in texts:
            self.assertEqual(kind(text), text)

    def test_quotes_open_and_close(self):
        self.check(quotes, {
            'Say "yes" or "no".': "Say “yes” or “no”.",
            "It's the users' choice in the '90s": "It’s the users’ choice in the ’90s",
            '("a", "b/c")': "(“a”, “b/c”)",
            'Letters, "_" and "-"; no more': "Letters, “_” and “-”; no more",
            'both—"one" and/or "two"': "both—“one” and/or “two”",
            '**"bold"** and *"slanted"*': "**“bold”** and *“slanted”*",
        })

    def test_guides_keep_their_code(self):
        self.check(markdown, {
            "Don't run `it's` or ``a ` 'b'``.": "Don’t run `it's` or ``a ` 'b'``.",
            "`serve`'s \"port\"": "`serve`’s “port”",
            'See ["A"](b.md).': "See [“A”](b.md).",
            '![It\'s](a.webp "Ada\'s page")': '![It’s](a.webp "Ada’s page")',
            '![A](a.webp\n"Ada\'s page")': '![A](a.webp\n"Ada’s page")',
            '[a]: https://example.org/it\'s "Ada\'s page"': '[a]: https://example.org/it\'s "Ada’s page"',
            "It's\n\n```sh\necho \"it's\"\n```\n\nit's": "It’s\n\n```sh\necho \"it's\"\n```\n\nit’s",
            "- a's\n\n  ```toml\n  x = \"y's\"\n  ```\n- b's": "- a’s\n\n  ```toml\n  x = \"y's\"\n  ```\n- b’s",
        })
        self.unchanged(
            markdown,
            '<!-- it\'s "hidden" -->',
            '<img src="a.png" alt="A page">',
            "<https://example.org/?a='b'>",
            "[a](https://example.org/it's)",
            "[a]: https://example.org/it's",
        )

    def test_a_diagram_has_words_but_keeps_its_syntax(self):
        self.check(markdown, {
            "```mermaid\nflowchart LR\n  a[\"it's here\"] --> b\n```": "```mermaid\nflowchart LR\n  a[\"it’s here\"] --> b\n```",
        })

    def test_templates_keep_their_syntax(self):
        self.check(template, {
            '<p class="hint">It\'s {{ name }}\'s.</p>': '<p class="hint">It’s {{ name }}’s.</p>',
            '{% call msg::empty("There\'s \\"nothing\\" here.") %}': '{% call msg::empty("There’s “nothing” here.") %}',
            '<a title="Bob\'s page" href="/it\'s">x</a>': '<a title="Bob’s page" href="/it\'s">x</a>',
            '{%- let x %}{% if y %}It\'s open.{% endif %}{% endlet %}': "{%- let x %}{% if y %}It’s open.{% endif %}{% endlet %}",
        })
        self.unchanged(
            template,
            '{%- if bad %} aria-invalid="true"{% endif %}',
            "{%- macro hx(nonce) -%}hx-nonce=\"{{ nonce }}\"{%- endmacro -%}",
            "hx-boost:inherited=\"target:#{{ id }} selectOOB:'#site-header:outerMorph'\"",
            "{# The list's order #}",
            "<code>it's</code>",
            '{% if kind == "it\'s" %}',
            '{% call m::commands(ctx, "git switch \'a b\' # it\'s") %}',
        )

    def test_scripts_and_rust_keep_comments_and_code(self):
        self.check(script, {
            '// it\'s\nshow("It didn\'t work.");': '// it\'s\nshow("It didn’t work.");',
            "const t = `${name} couldn't be read`;": "const t = `${name} couldn’t be read`;",
        })
        self.unchanged(script, "q(`a[href='${x}']`)", "const a = 'b', c = 'd';")
        self.check(rust, {
            'f("There\'s no {name}\'s team.")': 'f("There’s no {name}’s team.")',
            'let c = \'"\'; f("It\'s new.")': 'let c = \'"\'; f("It’s new.")',
            'f("the users\' names")': 'f("the users’ names")',
            'if one { "isn\'t" } else { "aren\'t" }': 'if one { "isn’t" } else { "aren’t" }',
            '#[error("it can\'t be reached: {0}")]': '#[error("it can’t be reached: {0}")]',
        })
        self.unchanged(
            rust,
            "/// It's a comment.",
            'tracing::warn!(error = %e, "can\'t read it");',
            'responses((status = 200, description = "It\'s for programs"))',
            'json!({"description": "The tool\'s key"})',
            '\n#[cfg(test)]\nmod tests { const A: &str = "it\'s a test"; }',
        )


if __name__ == "__main__":
    unittest.main()
