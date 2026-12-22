// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a document may cost. Parsing takes time in proportion to the text,
//! but the HTML can grow much faster (a table fills up its short rows, each
//! reference to a footnote gets a link back), and the sanitizer looks
//! through every open element for each new one, so deep nesting takes
//! quadratic time. Markup nested too deeply is taken off, its text kept,
//! and a document with too much HTML is shown as its source.

use std::fmt;

use comrak::nodes::{AstNode, NodeValue};

/// Limits on one document (`[limits] markdown_max_nesting` and
/// `markdown_max_html_bytes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentLimits {
    /// Quotes, lists, admonitions, and inline markup inside each other.
    pub max_nesting: usize,
    pub max_html_bytes: usize,
}

impl Default for DocumentLimits {
    fn default() -> Self {
        Self {
            max_nesting: 100,
            max_html_bytes: 4 * 1024 * 1024,
        }
    }
}

/// HTML up to a size; writing more fails.
pub(crate) struct Capped {
    pub html: String,
    max: usize,
}

impl Capped {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            html: String::new(),
            max,
        }
    }
}

impl fmt::Write for Capped {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.html.len() + s.len() > self.max {
            return Err(fmt::Error);
        }
        self.html.push_str(s);
        Ok(())
    }
}

/// Takes off markup nested more than `max` deep and keeps its text.
pub(crate) fn flatten<'a>(root: &'a AstNode<'a>, max: usize) {
    // Each with the number of nesting elements around it.
    let mut todo = vec![(root, 0)];
    while let Some((node, depth)) = todo.pop() {
        let depth = depth + usize::from(nests(node));
        if depth <= max {
            todo.extend(node.children().map(|c| (c, depth)));
            continue;
        }
        // Everything in it moves out at once, in order: step by step, the
        // innermost text would move as often as it's nested.
        let mut inside = vec![node];
        while let Some(n) = inside.pop() {
            if nests(n) || is_item(n) {
                inside.extend(n.reverse_children());
            } else {
                node.insert_before(n);
                todo.push((n, max));
            }
        }
        // A tight list writes its paragraphs without anything between them,
        // so the texts would run together.
        if let Some(list) = node.parent().and_then(AstNode::parent)
            && let NodeValue::List(l) = &mut list.data_mut().value
        {
            l.tight = false;
        }
        node.detach();
    }
}

/// Whether elements of this kind can contain each other without end. A
/// list counts once, not again with its items.
fn nests<'a>(node: &'a AstNode<'a>) -> bool {
    matches!(
        node.data().value,
        NodeValue::BlockQuote
            | NodeValue::List(_)
            | NodeValue::Alert(_)
            | NodeValue::Emph(_)
            | NodeValue::Strong(_)
            | NodeValue::Strikethrough(_)
            | NodeValue::Link(_)
            | NodeValue::Image(_)
    )
}

fn is_item<'a>(node: &'a AstNode<'a>) -> bool {
    matches!(
        node.data().value,
        NodeValue::Item(_) | NodeValue::TaskItem(_)
    )
}

/// Before a text that isn't rendered.
const NOT_RENDERED: &str =
    "<p><em>This text is too large or too complex to render; showing its source.</em></p>\n";

/// The source of a text that isn't rendered, as HTML, after a note that
/// says so.
pub(crate) fn source(src: &str) -> String {
    let mut html = String::with_capacity(src.len() + 128);
    html.push_str(NOT_RENDERED);
    html.push_str("<pre><code>");
    // Writing to a string can't fail.
    let _ = comrak::html::escape(&mut html, src);
    html.push_str("</code></pre>\n");
    crate::sanitize_html(&html)
}

#[cfg(test)]
mod tests {
    use crate::rst::render_rst_at;
    use crate::{DocumentLimits, MarkdownOptions, render_markdown};

    fn within(max_nesting: usize, max_html_bytes: usize) -> MarkdownOptions {
        MarkdownOptions {
            limits: DocumentLimits {
                max_nesting,
                max_html_bytes,
            },
            ..MarkdownOptions::default()
        }
    }

    /// The source shown in place of the rendered text, which comes after a
    /// note that says so.
    fn source(html: &str) -> &str {
        html.strip_prefix(super::NOT_RENDERED)
            .unwrap_or_else(|| panic!("no note: {html}"))
    }

    fn md(src: &str, max_nesting: usize) -> String {
        render_markdown(src, within(max_nesting, 10_000)).replace('\n', "")
    }

    #[test]
    fn markup_nested_too_deeply_keeps_its_text() {
        assert_eq!(
            md(">>> a\n>>>\n>>> b\n>\n> c", 2),
            "<blockquote><blockquote><p>a</p><p>b</p></blockquote><p>c</p></blockquote>"
        );
        assert_eq!(
            md("- a\n  - b\n    - c\n    - d\n  - e", 2),
            "<ul><li>a<ul><li><p>b</p><p>c</p><p>d</p></li><li><p>e</p></li></ul></li></ul>"
        );
        assert_eq!(
            md("*a **b ~~c~~ d** e*", 2),
            "<p><em>a <strong>b c d</strong> e</em></p>"
        );
        // Inline markup in what moved out is as deep as before.
        assert_eq!(
            md("> > > *a*", 2),
            "<blockquote><blockquote><p>a</p></blockquote></blockquote>"
        );
        assert_eq!(md("> > *a*", 3), md("> > *a*", 100));
    }

    #[test]
    fn a_document_with_too_much_html_is_shown_as_its_source() {
        let row = "|a\n".repeat(50);
        let table = format!("{}|\n{}|\n{row}", "|<b>".repeat(20), "|-".repeat(20));
        let html = render_markdown(&table, within(100, 10_000));
        assert!(
            source(&html).starts_with("<pre tabindex=\"0\"><code>|&lt;b&gt;|"),
            "{html}"
        );
        assert!(!html.contains("<table"));
        assert!(html.len() < 2 * table.len(), "{html}");
        assert!(render_markdown(&table, within(100, 50_000)).contains("<table"));
        // Links back to the references are counted, too.
        let notes = "[^a] ".repeat(200) + "\n\n[^a]: x";
        let html = render_markdown(&notes, within(100, 20_000));
        assert!(source(&html).starts_with("<pre"), "{html}");
        assert!(render_markdown(&notes, within(100, 100_000)).contains("footnote-ref"));
    }

    #[test]
    fn restructuredtext_has_the_same_limits() {
        // Nothing is left out without a word.
        let nested = "- ".repeat(50) + "a\n";
        let html = render_rst_at(&nested, within(10, 10_000), None);
        assert!(
            source(&html).starts_with("<pre") && html.contains("- a"),
            "{html}"
        );
        let many = "a\n\n".repeat(3000);
        let html = render_rst_at(&many, within(100, 10_000), None);
        assert!(
            source(&html).starts_with("<pre tabindex=\"0\"><code>a"),
            "{html}"
        );
        assert!(render_rst_at(&many, within(100, 100_000), None).contains("<p>a</p>"));
    }
}
