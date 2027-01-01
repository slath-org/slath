// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Markdown rendering, sanitizing, and syntax highlighting.
//!
//! Untrusted text becomes HTML only here. Markdown is rendered by comrak
//! (GitHub-flavored, raw HTML disabled) and then sanitized by ammonia with a
//! strict allowlist: no scripts, no event handlers, no inline styles, no
//! `data-*` or `hx-*` attributes, and links only to http(s), mailto, and
//! relative URLs. Highlighted code uses CSS classes only, so pages keep a
//! strict CSP. Text-direction control characters are made visible, so code
//! and text can't look different from what they are.
#![forbid(unsafe_code)]

pub mod ansi;
mod bounds;
mod diagram;
pub mod docs;
mod highlight;
pub mod intraline;
pub mod refs;
pub mod rst;
pub mod suggestion;
pub mod svg;
mod title;

use std::collections::HashSet;

pub use bounds::DocumentLimits;
pub use diagram::DiagramOptions;
pub use highlight::{Highlighted, emphasize, highlight, plain, shell};
pub use slath_core::work_scope::shell_quote;
pub use title::title_html;

/// Bumped whenever rendering output changes, so cached renders are discarded.
pub const RENDERER_VERSION: u32 = 9;

/// How many leading bytes [`is_binary`] inspects.
pub const BINARY_SNIFF: usize = 8 * 1024;

/// True if `data` looks binary: a NUL byte in its first 8 KiB.
#[must_use]
pub fn is_binary(data: &[u8]) -> bool {
    data[..data.len().min(BINARY_SNIFF)].contains(&0)
}

/// Text with each hidden character (bidi controls, zero-width and tag
/// characters) written as a visible `[U+XXXX]`.
pub use slath_core::hidden_chars::reveal as reveal_hidden;

/// Options for [`render_markdown`].
#[derive(Debug, Clone)]
pub struct MarkdownOptions {
    /// Allow images from other origins (`ui.external_images`). When false,
    /// such images become links.
    pub external_images: bool,
    /// Draw Mermaid blocks as diagrams, within these limits; only
    /// repository documents set it, so comments keep them as code.
    pub diagrams: Option<DiagramOptions>,
    /// Curly quotes and apostrophes outside of code. What people wrote stays
    /// as they wrote it, so only Slath's own texts set it.
    pub typographic: bool,
    pub limits: DocumentLimits,
}

impl Default for MarkdownOptions {
    fn default() -> Self {
        Self {
            external_images: true,
            diagrams: None,
            typographic: false,
            limits: DocumentLimits::default(),
        }
    }
}

/// Where a document's relative links and images point: the document's
/// directory in a repository. Links go to `tree` (which shows a file or a
/// directory), images to `raw`; both are URL prefixes without a trailing
/// `/` (`/alice/demo/tree/main`), and `dir` is the directory from the
/// repository's root (`docs/api`, empty for the root).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelativeBase {
    pub tree: String,
    pub raw: String,
    pub dir: String,
}

/// Whether `url` is relative to the document: not absolute, not from the
/// site's root, not only a fragment or query.
pub(crate) fn is_document_relative(url: &str) -> bool {
    let u = url.trim_start();
    !(u.is_empty()
        || is_external(u)
        || u.starts_with('/')
        || u.starts_with('#')
        || u.starts_with('?'))
}

/// `dir` joined with `url`'s path, `.` and `..` resolved and never above
/// the root, with its query and fragment kept.
#[must_use]
pub fn resolve_relative(dir: &str, url: &str) -> String {
    let split = url.find(['?', '#']).unwrap_or(url.len());
    let (path, rest) = url.split_at(split);
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = parts.join("/");
    if path.ends_with('/') && !out.is_empty() {
        out.push('/');
    }
    out.push_str(rest);
    out
}

fn comrak_options() -> comrak::Options<'static> {
    let mut o = comrak::Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    // `> [!NOTE]` and its kinds, rendered like reStructuredText's
    // admonitions.
    o.extension.alerts = true;
    // Raw HTML is never passed through; it renders as an omission marker.
    o.render.r#unsafe = false;
    o
}

/// Highlights fenced code blocks that name a language, as the code view
/// highlights files; others stay as comrak writes them.
struct CodeBlocks;

impl comrak::adapters::SyntaxHighlighterAdapter for CodeBlocks {
    fn write_highlighted(
        &self,
        output: &mut dyn std::fmt::Write,
        block: &comrak::adapters::SyntaxHighlightMeta<'_>,
    ) -> std::fmt::Result {
        // A block without a language has an empty `lang`.
        let html = Some(block.lang)
            .filter(|l| !l.is_empty())
            .and_then(|l| highlight::code_block(l, block.code));
        match html {
            Some(html) => output.write_str(&html),
            None => comrak::html::escape(output, block.code),
        }
    }

    fn write_pre_tag(
        &self,
        output: &mut dyn std::fmt::Write,
        _block: &comrak::adapters::SyntaxHighlightMeta<'_>,
        attributes: std::collections::BTreeMap<&str, std::borrow::Cow<'_, str>>,
    ) -> std::fmt::Result {
        comrak::html::write_opening_tag(output, "pre", attributes)
    }

    fn write_code_tag(
        &self,
        output: &mut dyn std::fmt::Write,
        _block: &comrak::adapters::SyntaxHighlightMeta<'_>,
        attributes: std::collections::BTreeMap<&str, std::borrow::Cow<'_, str>>,
    ) -> std::fmt::Result {
        comrak::html::write_opening_tag(output, "code", attributes)
    }
}

/// comrak's HTML of a parsed document, code blocks highlighted; `None` if
/// it's longer than `max` bytes.
fn format_html<'a>(
    root: &'a comrak::nodes::AstNode<'a>,
    options: &comrak::Options<'_>,
    max: usize,
) -> Option<String> {
    let mut plugins = comrak::options::Plugins::default();
    plugins.render.codefence_syntax_highlighter = Some(&CodeBlocks);
    let mut out = bounds::Capped::new(max);
    comrak::format_html_with_plugins(root, options, &mut out, &plugins).ok()?;
    Some(out.html)
}

pub(crate) fn is_external(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    u.starts_with("//") || u.contains(':')
}

fn allowlist() -> ammonia::Builder<'static> {
    let tags: HashSet<&str> = [
        "a",
        "abbr",
        "aside",
        "b",
        "blockquote",
        "br",
        "code",
        "dd",
        "del",
        "details",
        "div",
        "dl",
        "dt",
        "em",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "hr",
        "i",
        "img",
        "input",
        "kbd",
        "li",
        "ol",
        "p",
        "picture",
        "pre",
        "s",
        "section",
        "source",
        "span",
        "strong",
        "sub",
        "summary",
        "sup",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "tr",
        "ul",
    ]
    .into_iter()
    .collect();
    let mut b = ammonia::Builder::new();
    b.tags(tags)
        .clean_content_tags(["script", "style"].into_iter().collect())
        .generic_attributes(["title"].into_iter().collect())
        .add_tag_attributes("a", ["href", "id"].iter())
        .add_tag_attributes("img", ["src", "alt", "width", "height"].iter())
        .add_tag_attributes("source", ["srcset", "media", "type"].iter())
        .add_tag_attributes(
            "input",
            ["type", "checked", "disabled", "aria-label"].iter(),
        )
        // Task list checkboxes need an accessible name.
        .set_tag_attribute_value("input", "aria-label", "Task")
        .add_tag_attributes("code", ["class"].iter())
        .add_tag_attributes("ol", ["start"].iter())
        .add_tag_attributes("td", ["align"].iter())
        .add_tag_attributes("th", ["align"].iter())
        .add_tag_attributes("li", ["id"].iter())
        .add_tag_attributes("sup", ["class"].iter())
        .add_tag_attributes("section", ["class"].iter())
        .add_tag_attributes("aside", ["class"].iter())
        .add_tag_attributes("div", ["class"].iter())
        .add_tag_attributes("p", ["class"].iter())
        .add_tag_attributes("h1", ["id"].iter())
        .add_tag_attributes("h2", ["id"].iter())
        .add_tag_attributes("h3", ["id"].iter())
        .add_tag_attributes("h4", ["id"].iter())
        .add_tag_attributes("h5", ["id"].iter())
        .add_tag_attributes("h6", ["id"].iter())
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .strip_comments(true);
    b
}

pub(crate) fn sanitizer() -> ammonia::Builder<'static> {
    let mut b = allowlist();
    b.link_rel(Some("nofollow noopener noreferrer"))
        // Highlighted code (the documentation site's code isn't).
        .add_tag_attributes("span", ["class"].iter())
        // A code block scrolls sideways when its lines are too long for
        // the screen: keyboard users reach it to scroll it.
        .set_tag_attribute_value("pre", "tabindex", "0")
        .attribute_filter(|element, attribute, value| match (element, attribute) {
            // Only "language-…" classes on code and footnote classes survive.
            ("code", "class") => valid_class(value, "language-").then(|| value.into()),
            ("sup" | "section", "class") => {
                matches!(value, "footnote-ref" | "footnotes").then(|| value.into())
            }
            ("aside" | "div", "class") => admonition_class(value).map(Into::into),
            // Highlighted code's tokens only.
            ("span", "class") => highlight::token_classes(value).map(Into::into),
            ("p", "class") => matches!(value, "admonition-title" | "markdown-alert-title")
                .then(|| "admonition-title".into()),
            // Task list checkboxes only, always disabled.
            ("input", "type") => (value == "checkbox").then(|| value.into()),
            // Fragment IDs from content are prefixed, so they can't collide with the page's.
            (_, "id") => value.starts_with("user-content-").then(|| value.into()),
            _ => Some(value.into()),
        });
    b
}

/// The Markdown allowlist, for the documentation site (which sets its own
/// attribute filter: its headings keep their plain anchors).
pub(crate) fn sanitizer_for_docs() -> ammonia::Builder<'static> {
    allowlist()
}

/// The kinds of admonitions, as reStructuredText names them; Markdown's
/// alerts (`note`, `tip`, `important`, `warning`, `caution`) are among
/// them.
const ADMONITIONS: [&str; 10] = [
    "attention",
    "caution",
    "danger",
    "error",
    "hint",
    "important",
    "note",
    "seealso",
    "tip",
    "warning",
];

/// The one class set an admonition keeps, from either format:
/// `admonition admonition-<kind>`, or `admonition` for one with its own
/// title. Anything else loses its class.
fn admonition_class(value: &str) -> Option<String> {
    let words: Vec<&str> = value.split_ascii_whitespace().collect();
    let kind = if words.contains(&"admonition") {
        words.iter().find(|w| ADMONITIONS.contains(w)).copied()
    } else if words.contains(&"markdown-alert") {
        words
            .iter()
            .filter_map(|w| w.strip_prefix("markdown-alert-"))
            .find(|k| ADMONITIONS.contains(k))
    } else {
        return None;
    };
    Some(kind.map_or_else(
        || "admonition".to_owned(),
        |k| format!("admonition admonition-{k}"),
    ))
}

fn valid_class(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 40
            && rest
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+#-_.".contains(&c))
    })
}

/// Sanitizes an HTML fragment with the Markdown allowlist. Rendering never
/// passes raw HTML through, so this is the second, independent layer.
#[must_use]
pub fn sanitize_html(html: &str) -> String {
    sanitizer().clean(html).to_string()
}

static CACHE: std::sync::LazyLock<refs::Cache> =
    std::sync::LazyLock::new(|| refs::Cache::new(4096));

/// Renders untrusted Markdown to sanitized HTML with reference markers
/// (see [`refs`]): the viewer-independent part, cached by source, context,
/// options, and renderer version. Pass the result through
/// [`refs::resolve`] for the viewer before showing it.
#[must_use]
pub fn render_with_refs(
    src: &str,
    opts: MarkdownOptions,
    ctx: Option<&refs::RefContext>,
) -> std::sync::Arc<str> {
    CACHE.get_or(cache_key(src, &opts, ctx), || render(src, opts, ctx))
}

/// What [`render_with_refs`] gives, if it's in the cache.
#[must_use]
pub fn rendered_with_refs(
    src: &str,
    opts: &MarkdownOptions,
    ctx: Option<&refs::RefContext>,
) -> Option<std::sync::Arc<str>> {
    CACHE.get(&cache_key(src, opts, ctx))
}

fn cache_key(src: &str, opts: &MarkdownOptions, ctx: Option<&refs::RefContext>) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(RENDERER_VERSION.to_be_bytes());
    h.update([u8::from(opts.external_images)]);
    h.update(opts.limits.max_nesting.to_be_bytes());
    h.update(opts.limits.max_html_bytes.to_be_bytes());
    if let Some(c) = ctx {
        h.update(c.ns.as_bytes());
        h.update([0]);
        h.update(c.repo.as_bytes());
    }
    h.update([1]);
    h.update(src.as_bytes());
    h.finalize().into()
}

fn render(src: &str, opts: MarkdownOptions, ctx: Option<&refs::RefContext>) -> String {
    let src = reveal_hidden(src);
    let options = comrak_options();
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, &src, &options);
    bounds::flatten(root, opts.limits.max_nesting);
    if !opts.external_images {
        for node in root.descendants() {
            let mut data = node.data_mut();
            if let comrak::nodes::NodeValue::Image(link) = &data.value
                && is_external(&link.url)
            {
                let link = link.clone();
                data.value = comrak::nodes::NodeValue::Link(link);
            }
        }
    }
    refs::mark(&arena, root, ctx);
    let Some(html) = format_html(root, &options, opts.limits.max_html_bytes) else {
        return bounds::source(&src);
    };
    sanitizer().clean(&html).to_string()
}

/// Renders untrusted Markdown to sanitized HTML.
#[must_use]
pub fn render_markdown(src: &str, opts: MarkdownOptions) -> String {
    render_markdown_at(src, opts, None)
}

/// [`render_markdown`] for a document in a repository: relative links and
/// images resolve against its directory (`base`).
#[must_use]
pub fn render_markdown_at(src: &str, opts: MarkdownOptions, base: Option<&RelativeBase>) -> String {
    let src = reveal_hidden(src);
    let mut options = comrak_options();
    options.parse.smart = opts.typographic;
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, &src, &options);
    bounds::flatten(root, opts.limits.max_nesting);
    if let Some(b) = base {
        for node in root.descendants() {
            let mut data = node.data_mut();
            let (link, prefix) = match &mut data.value {
                comrak::nodes::NodeValue::Link(l) => (l, &b.tree),
                comrak::nodes::NodeValue::Image(l) => (l, &b.raw),
                _ => continue,
            };
            if is_document_relative(&link.url) {
                let target = resolve_relative(&b.dir, link.url.trim_start());
                link.url = if target.is_empty() || target.starts_with(['?', '#']) {
                    format!("{prefix}{target}")
                } else {
                    format!("{prefix}/{target}")
                };
            }
        }
    }
    if !opts.external_images {
        for node in root.descendants() {
            let mut data = node.data_mut();
            if let comrak::nodes::NodeValue::Image(link) = &data.value
                && is_external(&link.url)
            {
                let link = link.clone();
                data.value = comrak::nodes::NodeValue::Link(link);
            }
        }
    }
    let mut diagrams = opts.diagrams.map(|l| diagram::Diagrams::new(l, &src));
    if let Some(d) = diagrams.as_mut() {
        mermaid_placeholders(&arena, root, d);
    }
    let Some(html) = format_html(root, &options, opts.limits.max_html_bytes) else {
        return bounds::source(&src);
    };
    let html = sanitizer().clean(&html).to_string();
    match diagrams {
        Some(d) => d.fill(html),
        None => html,
    }
}

/// Replaces each fenced block of the language `mermaid` with a paragraph
/// of its placeholder (see [`diagram`]).
fn mermaid_placeholders<'a>(
    arena: &'a comrak::Arena<'a>,
    root: &'a comrak::nodes::AstNode<'a>,
    diagrams: &mut diagram::Diagrams,
) {
    use comrak::nodes::NodeValue;
    let blocks: Vec<_> = root
        .descendants()
        .filter(|n| match &n.data.borrow().value {
            NodeValue::CodeBlock(cb) => {
                cb.fenced
                    && cb
                        .info
                        .split_ascii_whitespace()
                        .next()
                        .is_some_and(|l| l.eq_ignore_ascii_case("mermaid"))
            }
            _ => false,
        })
        .collect();
    for node in blocks {
        let source = match &node.data.borrow().value {
            NodeValue::CodeBlock(cb) => cb.literal.clone(),
            _ => continue,
        };
        let token = diagrams.placeholder(&source);
        node.data.borrow_mut().value = NodeValue::Paragraph;
        node.append(arena.alloc(NodeValue::Text(token.into()).into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_links_resolve_against_the_directory() {
        assert_eq!(
            resolve_relative("docs/api", "guide.md#top"),
            "docs/api/guide.md#top"
        );
        assert_eq!(
            resolve_relative("docs/api", "../img/a.png"),
            "docs/img/a.png"
        );
        assert_eq!(
            resolve_relative("docs", "../../../x"),
            "x",
            "never above the root"
        );
        assert_eq!(resolve_relative("", "./src/"), "src/");
        let base = RelativeBase {
            tree: "/a/r/tree/main".into(),
            raw: "/a/r/raw/main".into(),
            dir: "docs".into(),
        };
        let html = render_markdown_at(
            "[g](guide.md) [up](..) [abs](/x) [web](https://e.org) [f](#a) ![i](img/a.png)",
            MarkdownOptions::default(),
            Some(&base),
        );
        for want in [
            r#"href="/a/r/tree/main/docs/guide.md""#,
            r#"href="/a/r/tree/main""#,
            r#"href="/x""#,
            r#"href="https://e.org""#,
            r##"href="#a""##,
            r#"src="/a/r/raw/main/docs/img/a.png""#,
        ] {
            assert!(html.contains(want), "{want} in {html}");
        }
    }

    #[test]
    fn binary_detection() {
        assert!(is_binary(b"abc\0def"));
        assert!(!is_binary(b"plain text\n"));
        let mut late = vec![b'a'; BINARY_SNIFF];
        late.push(0);
        assert!(!is_binary(&late), "only the first 8 KiB count");
    }

    #[test]
    fn the_sanitizer_alone_strips_active_attributes() {
        let dirty = r#"<div hx-get="/x" hx-trigger="load" data-hx-post="/y" onclick="a()" style="x:y">t</div>
<a href="javascript:alert(1)" hx-nonce="n">l</a><img src="data:image/png;base64,AA" onerror="b()">
<svg><script>alert(1)</script></svg><form action="/z"><input type="text" name="q"></form>"#;
        let clean = sanitize_html(dirty);
        for bad in [
            "hx-",
            "data-",
            "onclick",
            "onerror",
            "style",
            "javascript",
            "data:",
            "<svg",
            "<script",
            "<form",
            "type=\"text\"",
        ] {
            assert!(!clean.contains(bad), "{bad} in {clean}");
        }
    }

    #[test]
    fn fenced_code_is_highlighted_with_token_classes() {
        let html = render_markdown(
            "```rust\nlet s = \"<b>\";\n```\n\n```\nplain <i>\n```\n\n\
             ```nosuchlanguage\nfn x\n```\n\n```py\n\nprint(1)\n```\n",
            MarkdownOptions::default(),
        );
        for want in [
            r#"<pre tabindex="0"><code class="language-rust"><span class="hl-kd">let</span>"#,
            r#"<span class="hl-s">"&lt;b&gt;"</span>"#,
            "<pre tabindex=\"0\"><code>plain &lt;i&gt;\n</code></pre>",
            r#"<code class="language-nosuchlanguage">fn x"#,
            // Blank lines at the start stay.
            "<code class=\"language-py\">\n<span class=\"hl-nb\">print</span>",
        ] {
            assert!(html.contains(want), "{want} in {html}");
        }
        // Comments and issues too, through the cached path.
        let refs = render_with_refs("```toml\n[a]\n```\n", MarkdownOptions::default(), None);
        assert!(refs.contains("hl-"), "{refs}");
        // Languages beyond the most used ones are highlighted too.
        let more = render_markdown(
            "```haskell\nmain = pure ()\n```\n\n```elixir\ndefmodule A do\nend\n```\n",
            MarkdownOptions::default(),
        );
        assert!(
            more.contains("<code class=\"language-haskell\"><span class=\"hl-"),
            "{more}"
        );
        assert!(
            more.contains("<code class=\"language-elixir\"><span class=\"hl-"),
            "{more}"
        );
    }

    #[test]
    fn code_blocks_take_focus_and_nothing_else_does() {
        let html = sanitize_html(r#"<pre tabindex="-1"><code>x</code></pre><p tabindex="0">y</p>"#);
        assert_eq!(html, r#"<pre tabindex="0"><code>x</code></pre><p>y</p>"#);
    }

    #[test]
    fn span_classes_are_token_classes_only() {
        let clean = sanitize_html(
            r#"<span class="k hl-s2 evil x-9 hidden-char">a</span><span class="nope">b</span><span class="m-Attribute">c</span>"#,
        );
        assert_eq!(
            clean,
            r#"<span class="hl-k hl-s2">a</span><span>b</span><span class="hl-m">c</span>"#
        );
    }

    #[test]
    fn hidden_characters_are_revealed() {
        assert_eq!(reveal_hidden("a\u{202e}b"), "a[U+202E]b");
        assert_eq!(reveal_hidden("plain"), "plain");
        assert_eq!(reveal_hidden("a\u{200b}b"), "a[U+200B]b");
    }

    #[test]
    fn external_images_can_become_links() {
        let md = "![badge](https://img.example/b.svg) ![local](/a/b.png)";
        let on = render_markdown(
            md,
            MarkdownOptions {
                external_images: true,
                diagrams: None,
                ..MarkdownOptions::default()
            },
        );
        assert!(
            on.contains("<img src=\"https://img.example/b.svg\""),
            "{on}"
        );
        let off = render_markdown(
            md,
            MarkdownOptions {
                external_images: false,
                diagrams: None,
                ..MarkdownOptions::default()
            },
        );
        assert!(!off.contains("img.example/b.svg\" alt"), "{off}");
        assert!(
            off.contains("<a href=\"https://img.example/b.svg\""),
            "{off}"
        );
        assert!(off.contains("<img src=\"/a/b.png\""), "{off}");
    }
}
