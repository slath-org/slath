// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! reStructuredText, rendered with rstx: the Sphinx subset of directives
//! and roles, no file insertion, no `raw`, rstx's resource limits. A
//! transform resolves relative links and images against the document's
//! folder and turns other origins' images into links when they're off,
//! as Markdown does; the HTML then goes through the same sanitizer. Code
//! blocks are highlighted by rstx with rubricator's lexers. Mermaid blocks
//! (`code-block:: mermaid` and sphinxcontrib-mermaid's `mermaid`
//! directive) become diagrams when the options ask for them.

use std::sync::{Arc, Mutex};

use rstx::extension::{
    Directive, DirectiveContext, DirectiveError, DirectiveSpec, DocumentTransform, Extensions,
    TransformContext,
};
use rstx::{AttrValue, NodeId, NodeKind};

use crate::{MarkdownOptions, RelativeBase, is_document_relative, is_external, resolve_relative};

/// After docutils' and Sphinx's own transforms, which set the URIs.
const LINKS_PRIORITY: u32 = 990;

/// Resolves relative URIs, replaces external images when they're off, and
/// makes inline literals `<code>`.
struct Links {
    base: Option<RelativeBase>,
    external_images: bool,
}

/// `prefix` + the target of `url` from `dir`.
fn resolved(prefix: &str, dir: &str, url: &str) -> String {
    let target = resolve_relative(dir, url.trim_start());
    if target.is_empty() || target.starts_with(['?', '#']) {
        format!("{prefix}{target}")
    } else {
        format!("{prefix}/{target}")
    }
}

impl DocumentTransform for Links {
    fn priority(&self) -> u32 {
        LINKS_PRIORITY
    }

    fn apply(&self, cx: &mut TransformContext<'_>) {
        let doc = cx.document();
        let mut links: Vec<(NodeId, String)> = Vec::new();
        let mut images: Vec<(NodeId, String, String)> = Vec::new();
        let mut literals: Vec<NodeId> = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get(id) else {
                continue;
            };
            let str_attr = |name: &str| match node.attr(name) {
                Some(AttrValue::Str(s)) => Some(s.clone()),
                _ => None,
            };
            match node.kind() {
                // Inline literals as `<code>`, as Markdown's are: docutils
                // writes those with the class `code` that way (as the
                // `code` role does), others as unstyled spans.
                NodeKind::Literal => literals.push(id),
                NodeKind::Reference => {
                    if let Some(uri) = str_attr("refuri") {
                        links.push((id, uri));
                    }
                }
                NodeKind::Image => {
                    if let Some(uri) = str_attr("uri") {
                        images.push((id, uri, str_attr("alt").unwrap_or_default()));
                    }
                }
                _ => {}
            }
            stack.extend(doc.children(id));
        }
        for id in literals {
            // A second `code` (from the role) is harmless: the writer
            // takes one as the tag, the sanitizer drops the other.
            cx.add_class(id, "code");
        }
        for (id, uri) in links {
            if let Some(b) = &self.base
                && is_document_relative(&uri)
            {
                cx.set_attr(
                    id,
                    "refuri",
                    AttrValue::Str(resolved(&b.tree, &b.dir, &uri)),
                );
            }
        }
        for (id, uri, alt) in images {
            if !self.external_images && is_external(&uri) {
                // A link to the image in its place, as for Markdown.
                let Some(span) = cx.document().get(id).map(rstx::Node::span) else {
                    continue;
                };
                let label = if alt.is_empty() { uri.clone() } else { alt };
                let (Some(link), Some(text)) = (
                    cx.new_element(NodeKind::Reference, span),
                    cx.new_text(&label, span),
                ) else {
                    continue;
                };
                cx.set_attr(link, "refuri", AttrValue::Str(uri));
                cx.append_child(link, text);
                cx.insert_before(id, link);
                cx.remove(id);
            } else if let Some(b) = &self.base
                && is_document_relative(&uri)
            {
                cx.set_attr(id, "uri", AttrValue::Str(resolved(&b.raw, &b.dir, &uri)));
            }
        }
    }
}

/// sphinxcontrib-mermaid's `mermaid` directive: its content as a literal
/// block of the class `mermaid`, which [`Mermaid`] draws. Its options
/// (`alt`, `caption`, `zoom`, ...) are taken and left alone; a file named
/// as its argument isn't read.
struct MermaidDirective;

impl Directive for MermaidDirective {
    fn spec(&self) -> DirectiveSpec {
        DirectiveSpec::new()
            .arguments(0, 1)
            .content(true)
            .any_options(true)
    }

    fn run(&self, cx: &mut DirectiveContext<'_>) -> Result<Vec<NodeId>, DirectiveError> {
        if !cx.arguments().is_empty() {
            return Err(DirectiveError::new(
                rstx::Level::Warning,
                "Mermaid files aren't read: put the diagram in the directive's content.",
            ));
        }
        let text = cx.content().join("\n");
        let block = cx
            .new_element(NodeKind::LiteralBlock)
            .ok_or_else(|| DirectiveError::new(rstx::Level::Error, "Too many nodes."))?;
        cx.add_class(block, "mermaid");
        cx.append_text(block, &text);
        Ok(vec![block])
    }
}

/// Early, before other transforms see the literal blocks.
const MERMAID_PRIORITY: u32 = 100;

/// Replaces each literal block in Mermaid (`code`, `code-block`, and
/// `sourcecode` with the language, and the directive) with a paragraph of
/// its placeholder.
struct Mermaid {
    diagrams: Arc<Mutex<crate::diagram::Diagrams>>,
}

impl DocumentTransform for Mermaid {
    fn priority(&self) -> u32 {
        MERMAID_PRIORITY
    }

    fn apply(&self, cx: &mut TransformContext<'_>) {
        let doc = cx.document();
        let mut blocks: Vec<(NodeId, String)> = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get(id) else {
                continue;
            };
            // Sphinx's code blocks name their language; docutils' `code`
            // and the directive give it as a class.
            let mermaid = node.kind() == NodeKind::LiteralBlock
                && (matches!(node.attr("language"), Some(AttrValue::Str(l)) if l.eq_ignore_ascii_case("mermaid"))
                    || matches!(node.attr("classes"), Some(AttrValue::List(c)) if c.iter().any(|c| c == "mermaid")));
            if mermaid {
                let mut text = String::new();
                let mut inner = vec![id];
                while let Some(i) = inner.pop() {
                    if let Some(t) = doc.get(i).and_then(rstx::Node::text) {
                        text.push_str(t);
                    }
                    // Children in order: the stack takes the last first.
                    let mut kids: Vec<NodeId> = doc.children(i).collect();
                    kids.reverse();
                    inner.extend(kids);
                }
                blocks.push((id, text));
            } else {
                stack.extend(doc.children(id));
            }
        }
        // Document order, so placeholders count up as the diagrams appear.
        blocks.reverse();
        let Ok(mut diagrams) = self.diagrams.lock() else {
            return;
        };
        for (id, text) in blocks {
            let Some(span) = cx.document().get(id).map(rstx::Node::span) else {
                continue;
            };
            let token = diagrams.placeholder(&text);
            let (Some(para), Some(t)) = (
                cx.new_element(NodeKind::Paragraph, span),
                cx.new_text(&token, span),
            ) else {
                continue;
            };
            cx.append_child(para, t);
            cx.replace(id, &[para]);
        }
    }
}

/// A reStructuredText document as sanitized HTML: its title, bibliographic
/// fields, and body. Hidden characters are revealed in the source first.
/// A document over the limits is shown as its source.
#[must_use]
pub fn render_rst_at(src: &str, opts: MarkdownOptions, base: Option<&RelativeBase>) -> String {
    let src = crate::reveal_hidden(src);
    let mut parse = rstx::ParseOptions::default();
    parse.dialect = rstx::Dialect::SphinxSubset;
    parse.file_insertion_enabled = false;
    parse.raw_enabled = false;
    parse.limits.max_nesting_depth = u32::try_from(opts.limits.max_nesting).unwrap_or(u32::MAX);
    // Each node writes a few bytes at least.
    parse.limits.max_nodes = u32::try_from(opts.limits.max_html_bytes / 8).unwrap_or(u32::MAX);
    // Code blocks get Pygments' short token classes, which the sanitizer
    // keeps behind `hl-`, as the code view writes them.
    parse.syntax_highlight = rstx::SyntaxHighlight::Short;
    let mut extensions = Extensions::new();
    extensions.add_transform(Links {
        base: base.cloned(),
        external_images: opts.external_images,
    });
    let diagrams = opts
        .diagrams
        .map(|l| Arc::new(Mutex::new(crate::diagram::Diagrams::new(l, &src))));
    if let Some(d) = &diagrams {
        extensions.add_directive("mermaid", MermaidDirective);
        extensions.add_transform(Mermaid {
            diagrams: Arc::clone(d),
        });
    }
    let mut host = rstx::Host::default();
    host.extensions = Some(&extensions);
    let Ok(doc) = rstx::parse_with(&src, &parse, &host) else {
        return crate::bounds::source(&src);
    };
    // rstx leaves out what's beyond a limit and reports that.
    let cut = |d: &rstx::Diagnostic| d.level == rstx::Level::Severe && d.message.contains("limit");
    if doc.diagnostics().iter().any(cut) {
        return crate::bounds::source(&src);
    }
    let html = rstx::html::parts(&doc, &rstx::html::HtmlOptions::default());
    if html.html_body.len() > opts.limits.max_html_bytes {
        return crate::bounds::source(&src);
    }
    let html = crate::sanitizer().clean(&html.html_body).to_string();
    match diagrams.as_ref().and_then(|d| d.lock().ok()) {
        Some(d) => d.fill(html),
        None => html,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> RelativeBase {
        RelativeBase {
            tree: "/a/r/tree/main".into(),
            raw: "/a/r/raw/main".into(),
            dir: "docs".into(),
        }
    }

    #[test]
    fn renders_with_sphinx_directives_and_local_links() {
        let html = render_rst_at(
            "Title\n=====\n\nSee `the guide <guide.rst>`_ and `up <../README.rst>`_.\n\n\
             .. image:: img/logo.png\n   :alt: Logo\n\n.. note::\n\n   Careful.\n\n\
             .. code-block:: python\n\n   print(1)\n",
            MarkdownOptions::default(),
            Some(&base()),
        );
        for want in [
            ">Title</h1>",
            r#"href="/a/r/tree/main/docs/guide.rst""#,
            r#"href="/a/r/tree/main/README.rst""#,
            r#"src="/a/r/raw/main/docs/img/logo.png""#,
            "Careful.",
            r#"<span class="hl-nb">print</span><span class="hl-p">(</span>"#,
        ] {
            assert!(html.contains(want), "{want} in {html}");
        }
    }

    #[test]
    fn hostile_input_stays_inert() {
        let html = render_rst_at(
            ".. raw:: html\n\n   <script>alert(1)</script>\n\n\
             .. include:: /etc/passwd\n\n\
             `x <javascript:alert(1)>`_\n\n\
             .. image:: https://evil.example/track.png\n   :alt: tracker\n",
            MarkdownOptions {
                external_images: false,
                diagrams: None,
                ..MarkdownOptions::default()
            },
            Some(&base()),
        );
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("alert(1)</"), "{html}");
        assert!(!html.contains("root:"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(
            html.contains(r#"href="https://evil.example/track.png""#)
                && html.contains("tracker</a>"),
            "{html}"
        );
    }

    #[test]
    fn admonitions_keep_one_class_set_in_both_formats() {
        let rst = render_rst_at(
            ".. note::\n\n   A.\n\n.. danger:: B.\n\n.. admonition:: Own\n\n   C.\n",
            MarkdownOptions::default(),
            None,
        );
        for want in [
            r#"<aside class="admonition admonition-note">"#,
            r#"<aside class="admonition admonition-danger">"#,
            r#"<aside class="admonition">"#,
            r#"<p class="admonition-title">Own</p>"#,
        ] {
            assert!(rst.contains(want), "{want}: {rst}");
        }
        let md = crate::render_markdown("> [!WARNING]\n> Hot.\n", MarkdownOptions::default());
        assert!(
            md.contains(r#"<div class="admonition admonition-warning">"#)
                && md.contains(r#"<p class="admonition-title">"#),
            "{md}"
        );
        // Other classes go.
        let other = crate::sanitize_html(r#"<div class="evil">x</div><p class="x">y</p>"#);
        assert!(!other.contains("class"), "{other}");
    }

    #[test]
    fn code_is_highlighted_with_token_classes() {
        let html = render_rst_at(
            ".. code-block:: python\n\n   import os  # <x>\n\n\
             .. code:: rust\n\n   let s = \"a\";\n\n\
             .. sourcecode:: no-such-language\n\n   plain <i>\n\n\
             .. role:: py(code)\n   :language: python\n\n:py:`print(1)`\n",
            MarkdownOptions::default(),
            None,
        );
        for want in [
            r#"<span class="hl-kn">import</span>"#,
            r#"<span class="hl-c1"># &lt;x&gt;</span>"#,
            r#"<span class="hl-kd">let</span>"#,
            "plain &lt;i&gt;",
        ] {
            assert!(html.contains(want), "{want} in {html}");
        }
        // rstx highlights inline code only in its Sphinx flavor, which
        // Slath doesn't write: the role stays plain code.
        assert!(html.contains("<code>print(1)</code>"), "{html}");
        // Pygments' bare classes don't survive without the prefix.
        assert!(!html.contains(r#"class="kn""#), "{html}");
        // Languages beyond the most used ones are highlighted too.
        let more = render_rst_at(
            ".. code-block:: haskell\n\n   main = pure ()\n\n\
             .. code:: objective-c\n\n   @interface A : NSObject\n   @end\n",
            MarkdownOptions::default(),
            None,
        );
        assert!(more.matches("<span class=\"hl-").count() >= 4, "{more}");
        // As in Sphinx, `guess` highlights in the language the code looks
        // like.
        let guessed = render_rst_at(
            ".. code-block:: guess\n\n   #!/usr/bin/env python3\n   import os\n",
            MarkdownOptions::default(),
            None,
        );
        assert!(
            guessed.contains(r#"<span class="hl-kn">import</span>"#),
            "{guessed}"
        );
    }

    #[test]
    fn inline_literals_are_code_like_markdowns() {
        let html = render_rst_at(
            "Run ``total([1,  2])`` and ``x``.\n",
            MarkdownOptions::default(),
            None,
        );
        assert!(html.contains("<code>total([1,  2])</code>"), "{html}");
        assert!(html.contains("<code>x</code>"), "{html}");
        // docutils' word-wrapping spans and their class are gone.
        assert!(!html.contains("pre"), "{html}");
        // The same element as Markdown's inline code, so it looks the same.
        let md = crate::render_markdown("Run `total([1,  2])`.\n", MarkdownOptions::default());
        assert!(md.contains("<code>total([1,  2])</code>"), "{md}");
    }

    #[test]
    fn only_token_classes_survive_on_spans() {
        let html = render_rst_at(
            ".. role:: custom\n   :class: kd evil\n\n:custom:`text` and ``pre``\n",
            MarkdownOptions::default(),
            None,
        );
        assert!(
            html.contains(r#"<span class="hl-kd">text</span>"#),
            "{html}"
        );
        assert!(!html.contains("evil"), "{html}");
    }

    #[test]
    fn hidden_characters_are_revealed() {
        let html = render_rst_at("a\u{202e}b\n", MarkdownOptions::default(), None);
        assert!(html.contains("[U+202E]"), "{html}");
    }
}
