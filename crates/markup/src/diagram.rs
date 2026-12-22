// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Mermaid diagrams in rendered documents, drawn on the server with merman.
//!
//! merman draws each diagram with its resvg-safe pipeline (labels as SVG
//! text, nothing from outside the file) under its `constrained` resource
//! profile and a deadline, once in Mermaid's default and once in its dark
//! theme; a document's `%%{init}%%` can't change the theme, add CSS, or
//! loosen merman's security level. Whatever merman promises, its SVG is
//! then rebuilt by Slath's own allowlist ([`crate::svg`]) and shown as an
//! image from a `data:` URL: an image document runs no scripts and loads
//! nothing, so even what the allowlist missed stays inert.
//!
//! The diagrams of a document are drawn while it's rendered, and each
//! takes the place of a placeholder after the document's HTML has been
//! sanitized (the sanitizer would drop `data:` URLs). The placeholder
//! carries a hash of the whole source, which the source can't contain.
//! A diagram that can't be drawn stays a code block, with a note saying
//! why.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use merman::svg::{RenderResourcePolicy, SvgPipeline};
use merman::{
    MermaidEngine, OperationControl, RenderError, RenderOutput, RenderRequest, Renderer,
    SourcePresentationConfig, SvgEnvironment, SvgRequest,
};
use sha2::{Digest, Sha256};

use crate::svg::{CleanSvg, clean_diagram};

/// How the diagrams of one document are drawn: the limits (`[limits]`)
/// and the icon sprite of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramOptions {
    /// The source of one diagram; larger ones stay code.
    pub max_source_bytes: usize,
    /// Diagrams drawn per document; the rest stay code.
    pub per_document: usize,
    /// Time for all diagrams of a document together.
    pub timeout: Duration,
    /// The page's icon sprite, for the source disclosure's chevron;
    /// empty for a page without one (the documentation), whose
    /// disclosure keeps the browser's own marker.
    pub icons_url: Arc<str>,
}

/// Drawn diagrams and failures that drawing again wouldn't change, by
/// source and renderer version. A diagram's HTML is tens of kilobytes.
static CACHE: LazyLock<crate::refs::Cache> = LazyLock::new(|| crate::refs::Cache::new(128));

/// Why a diagram stays code; the text follows "This diagram couldn't be
/// drawn: ".
#[derive(Debug, Clone, PartialEq, Eq)]
enum Failure {
    /// Says why; drawing it again gives the same answer, so it's cached.
    Lasting(String),
    /// Ran out of time, which another time may not.
    Time,
}

/// The diagrams of one document being rendered.
pub(crate) struct Diagrams {
    limits: DiagramOptions,
    deadline: Instant,
    /// Starts every placeholder of this document.
    nonce: String,
    /// The HTML of each placeholder, in order.
    fragments: Vec<Arc<str>>,
}

impl Diagrams {
    /// For the document `src`; its time starts now.
    pub(crate) fn new(limits: DiagramOptions, src: &str) -> Self {
        let digest = Sha256::new()
            .chain_update(b"slath-diagram\0")
            .chain_update(src.as_bytes())
            .finalize();
        let nonce = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
        Self {
            deadline: Instant::now() + limits.timeout,
            limits,
            nonce,
            fragments: Vec::new(),
        }
    }

    /// Draws the Mermaid `source`, returning the text to put in its place;
    /// [`Diagrams::fill`] replaces it with the diagram.
    pub(crate) fn placeholder(&mut self, source: &str) -> String {
        let html = self.draw(source);
        let token = format!("{}-{}", self.nonce, self.fragments.len());
        self.fragments.push(html);
        token
    }

    /// `html` (sanitized) with each placeholder replaced by its diagram,
    /// whether it stands in a paragraph of its own or, as in a tight list
    /// item, alone.
    pub(crate) fn fill(&self, mut html: String) -> String {
        for (i, fragment) in self.fragments.iter().enumerate() {
            let token = format!("{}-{i}", self.nonce);
            let in_paragraph = format!("<p>{token}</p>");
            html = if html.contains(&in_paragraph) {
                html.replacen(&in_paragraph, fragment, 1)
            } else {
                html.replacen(&token, fragment, 1)
            };
        }
        html
    }

    /// Why each diagram that couldn't be drawn wasn't, in order: the
    /// text of its note.
    pub(crate) fn failures(&self) -> Vec<String> {
        self.fragments
            .iter()
            .filter_map(|f| f.strip_prefix(FAILED_START))
            .map(|rest| {
                let note = rest.split_once(".</p>").map_or(rest, |(n, _)| n);
                // `&amp;` last, so an escaped entity stays itself.
                note.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&amp;", "&")
            })
            .collect()
    }

    fn draw(&mut self, source: &str) -> Arc<str> {
        let source = source.trim_end();
        let failed = |why: String| Arc::from(failed_html(source, &why));
        if source.len() > self.limits.max_source_bytes {
            return failed(format!(
                "its source is larger than {}",
                size(self.limits.max_source_bytes)
            ));
        }
        if self.fragments.len() >= self.limits.per_document {
            return failed(format!(
                "this document has more than {} diagrams",
                self.limits.per_document
            ));
        }
        let key: [u8; 32] = Sha256::new()
            .chain_update(crate::RENDERER_VERSION.to_be_bytes())
            .chain_update(self.limits.icons_url.as_bytes())
            .chain_update([0])
            .chain_update(source.as_bytes())
            .finalize()
            .into();
        if let Some(hit) = CACHE.get(&key) {
            return hit;
        }
        match drawn_html(source, self.deadline, &self.limits.icons_url) {
            Ok(html) => CACHE.insert(key, html),
            Err(Failure::Lasting(why)) => CACHE.insert(key, failed_html(source, &why)),
            Err(Failure::Time) => failed("drawing it took too long".to_owned()),
        }
    }
}

fn size(bytes: usize) -> String {
    if bytes >= 1024 && bytes.is_multiple_of(1024) {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{bytes} bytes")
    }
}

/// The diagram in both themes, as the diagram component.
fn drawn_html(source: &str, deadline: Instant, icons_url: &str) -> Result<String, Failure> {
    let light = draw_svg(source, "default", deadline)?;
    let dark = draw_svg(source, "dark", deadline)?;
    let label = light.label.clone().unwrap_or_else(|| "Diagram".to_owned());
    let mut out = String::with_capacity(light.svg.len() + dark.svg.len() + source.len() + 512);
    out.push_str(r#"<figure class="diagram" data-diagram><div class="diagram-view" tabindex="0" role="group" aria-label=""#);
    escape(&label, &mut out);
    out.push_str(r#"">"#);
    for (svg, theme) in [(&light, "light"), (&dark, "dark")] {
        image(svg, theme, &label, &mut out);
    }
    // The Weave disclosure, as its template macro writes it.
    out.push_str(r#"</div><details class="disclosure diagram-source"><summary>Diagram source"#);
    if !icons_url.is_empty() {
        out.push_str(r#"<span class="disclosure-indicator"><svg class="icon" aria-hidden="true" focusable="false"><use href=""#);
        escape(icons_url, &mut out);
        out.push_str(r##"#chevron-down"></use></svg></span>"##);
    }
    out.push_str(r#"</summary><div class="stack">"#);
    code_block(source, &mut out);
    out.push_str("</div></details></figure>");
    Ok(out)
}

/// An `<img>` of `svg` for the page's `theme`.
fn image(svg: &CleanSvg, theme: &str, label: &str, out: &mut String) {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    // What a data URL in a double-quoted attribute may hold as it is.
    const KEEP: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b'/')
        .remove(b':')
        .remove(b';')
        .remove(b',')
        .remove(b'=')
        .remove(b'(')
        .remove(b')')
        .remove(b'*')
        .remove(b'+')
        .remove(b'!');
    out.push_str(r#"<img class="diagram-"#);
    out.push_str(theme);
    out.push_str(r#"" src="data:image/svg+xml,"#);
    for piece in utf8_percent_encode(&svg.svg, KEEP) {
        out.push_str(piece);
    }
    // Rounded up, so the image never cuts off its drawing.
    out.push_str(&format!(
        r#"" width="{}" height="{}" alt=""#,
        svg.width.ceil(),
        svg.height.ceil()
    ));
    escape(label, out);
    out.push_str(r#"">"#);
}

/// A code block of the source, as Markdown writes one.
fn code_block(source: &str, out: &mut String) {
    out.push_str(r#"<pre tabindex="0"><code class="language-mermaid">"#);
    escape(source, out);
    out.push_str("</code></pre>");
}

/// How [`failed_html`] starts, up to the reason.
const FAILED_START: &str =
    r#"<div class="diagram-failed"><p class="diagram-note">This diagram couldn't be drawn: "#;

/// The source as code, after a note saying why it isn't a diagram.
fn failed_html(source: &str, why: &str) -> String {
    let mut out = String::with_capacity(source.len() + why.len() + 160);
    out.push_str(FAILED_START);
    escape(why, &mut out);
    out.push_str(".</p>");
    code_block(source, &mut out);
    out.push_str("</div>");
    out
}

/// One drawing of `source` in Mermaid's `theme`, sanitized.
fn draw_svg(source: &str, theme: &str, deadline: Instant) -> Result<CleanSvg, Failure> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(Failure::Time);
    }
    // The theme is Slath's, whatever the document's `%%{init}%%` says,
    // and the document can't add CSS; merman locks `securityLevel` itself.
    let site = SourcePresentationConfig::from_value(serde_json::json!({
        "theme": theme,
        "secure": ["theme", "darkMode", "themeCSS", "themeVariables", "fontFamily"],
    }));
    let renderer =
        Renderer::new().with_presentation_engine(MermaidEngine::new().with_site_config(site));
    let request = SvgRequest {
        environment: SvgEnvironment::deterministic()
            .with_resource_policy(RenderResourcePolicy::constrained()),
        ..renderer.default_svg_request()
    }
    .with_pipeline(SvgPipeline::resvg_safe());
    let control = OperationControl::new().with_deadline(left);
    let svg = match renderer.render(RenderRequest::svg(source, control, request)) {
        Ok(RenderOutput::Svg(Some(svg))) => svg,
        Ok(_) => return Err(Failure::Lasting("Mermaid drew nothing".to_owned())),
        Err(RenderError::Cancelled(_)) => return Err(Failure::Time),
        Err(RenderError::ResourceLimitExceeded(_)) => {
            return Err(Failure::Lasting("it's too large to draw here".to_owned()));
        }
        Err(e @ (RenderError::Parse(_) | RenderError::NoDiagram)) => {
            return Err(Failure::Lasting(format!(
                "Mermaid can't read it ({})",
                shortened(&e.to_string())
            )));
        }
        Err(e) => {
            return Err(Failure::Lasting(format!(
                "Mermaid can't draw it ({})",
                shortened(&e.to_string())
            )));
        }
    };
    clean_diagram(svg.svg())
        .ok_or_else(|| Failure::Lasting("its drawing didn't pass the safety check".to_owned()))
}

/// At most 200 characters of a message, on one line, without a final
/// period (the note adds its own).
fn shortened(message: &str) -> String {
    let line: String = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = line.chars().take(200).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short.trim_end_matches('.').to_owned()
}

/// Escapes text for HTML content and double-quoted attribute values.
fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MarkdownOptions, render_markdown, render_markdown_at, rst::render_rst_at};

    fn limits() -> DiagramOptions {
        DiagramOptions {
            max_source_bytes: 32 * 1024,
            per_document: 20,
            timeout: Duration::from_secs(10),
            icons_url: "/assets/icons.svg".into(),
        }
    }

    fn opts(limits: DiagramOptions) -> MarkdownOptions {
        MarkdownOptions {
            external_images: false,
            diagrams: Some(limits),
            ..MarkdownOptions::default()
        }
    }

    fn md(src: &str) -> String {
        render_markdown_at(src, opts(limits()), None)
    }

    /// The SVG documents of the page's diagram images, decoded.
    fn images(html: &str) -> Vec<String> {
        html.split(r#"src="data:image/svg+xml,"#)
            .skip(1)
            .map(|rest| {
                let url = &rest[..rest.find('"').unwrap()];
                percent_encoding::percent_decode_str(url)
                    .decode_utf8()
                    .unwrap()
                    .into_owned()
            })
            .collect()
    }

    const FLOW: &str = "flowchart LR\n  A[Start] --> B{Ok?}\n  B -->|yes| C[Done]\n";

    /// The same source draws the same bytes every time, cache aside, so
    /// the documentation built on two machines is the same.
    #[test]
    fn drawing_is_deterministic() {
        let source = "flowchart LR\n  classDef x fill:#6F8F7F14,stroke-dasharray:5 4\n  A(\"a\"):::x --> B[(\"b\")]\n  B -.->|c| C{d}\n";
        let deadline = || Instant::now() + Duration::from_secs(30);
        let first = drawn_html(source, deadline(), "").unwrap();
        let second = drawn_html(source, deadline(), "").unwrap();
        assert_eq!(first, second);
        assert!(!first.contains("<use href"), "no sprite, no chevron");
    }

    #[test]
    fn markdown_mermaid_becomes_a_diagram_in_both_themes() {
        let html = md(&format!("Intro\n\n```mermaid\n{FLOW}```\n\nAfter\n"));
        assert_eq!(
            html.matches(r#"<figure class="diagram" data-diagram>"#)
                .count(),
            1,
            "{html}"
        );
        assert!(html.contains(r#"<img class="diagram-light" src="data:image/svg+xml,"#));
        assert!(html.contains(r#"<img class="diagram-dark" src="data:image/svg+xml,"#));
        assert!(html.contains(r#"alt="Diagram""#));
        // The source, as code, behind the disclosure.
        // The Weave disclosure, its chevron from the page's sprite.
        assert!(html.contains(r#"<details class="disclosure diagram-source"><summary>Diagram source<span class="disclosure-indicator">"#), "{html}");
        assert!(
            html.contains(r##"<use href="/assets/icons.svg#chevron-down">"##),
            "{html}"
        );
        assert!(html.contains("A[Start] --&gt; B{Ok?}"));
        // No paragraph around the figure, and nothing else touched.
        assert!(!html.contains("<p><figure") && html.contains("<p>Intro</p>"));
        let svgs = images(&html);
        assert_eq!(svgs.len(), 2);
        assert_ne!(svgs[0], svgs[1], "the themes differ");
        for svg in &svgs {
            assert!(svg.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" width="#));
            assert!(
                svg.contains(">Start</text>") && svg.contains(">Done</text>"),
                "{svg}"
            );
        }
    }

    #[test]
    fn diagrams_in_lists_and_quotes_replace_their_block() {
        let src = format!(
            "- one\n- two\n\n  ```mermaid\n  {}  ```\n\n> ```mermaid\n> pie\n>   \"a\" : 1\n> ```\n",
            FLOW.replace('\n', "\n  ")
        );
        let html = md(&src);
        assert_eq!(
            html.matches("<figure class=\"diagram\"").count(),
            2,
            "{html}"
        );
        // Every placeholder was replaced.
        let nonce = Diagrams::new(limits(), &crate::reveal_hidden(&src)).nonce;
        assert!(!html.contains(&nonce), "{html}");
    }

    #[test]
    fn comments_keep_mermaid_as_code() {
        let html = render_markdown(
            &format!("```mermaid\n{FLOW}```\n"),
            MarkdownOptions::default(),
        );
        assert!(
            html.contains(r#"<code class="language-mermaid">"#),
            "{html}"
        );
        assert!(
            !html.contains("<figure") && !html.contains("data:"),
            "{html}"
        );
    }

    #[test]
    fn documents_cannot_loosen_the_theme_or_security() {
        let plain = md(&format!("```mermaid\n{FLOW}```\n"));
        let init = md(&format!(
            "```mermaid\n%%{{init: {{\"theme\": \"forest\", \"darkMode\": true, \"securityLevel\": \"loose\", \"themeCSS\": \"rect {{ fill: url(https://x.example/a) }}\", \"themeVariables\": {{\"primaryColor\": \"#ff0000\"}}}}}}%%\n{FLOW}  click A \"javascript:alert(1)\"\n  click C \"https://x.example/\"\n```\n"
        ));
        let (plain, init) = (images(&plain), images(&init));
        assert_eq!(plain.len(), 2);
        for (p, i) in plain.iter().zip(&init) {
            for gone in ["javascript", "x.example", "<a", "#ff0000", "forest"] {
                assert!(!i.contains(gone), "{gone} in {i}");
            }
            // Same colors as without the directive: the theme is Slath's.
            let style =
                |s: &str| s[s.find("<style>").unwrap()..s.find("</style>").unwrap()].to_owned();
            assert_eq!(style(p), style(i));
        }
    }

    #[test]
    fn hostile_labels_stay_text() {
        let html = md(
            "```mermaid\nflowchart LR\n  A[\"<img src=x onerror=alert(1)> <script>alert(2)</script>\"] --> B[\"<a href='javascript:alert(3)'>x</a>\"]\n```\n",
        );
        assert!(html.contains("<figure"), "{html}");
        for svg in images(&html) {
            for gone in [
                "<img",
                "onerror",
                "<script",
                "javascript",
                "<a ",
                "foreignObject",
            ] {
                assert!(!svg.contains(gone), "{gone} in {svg}");
            }
        }
    }

    #[test]
    fn failures_stay_code_with_a_note() {
        let note = |html: &str| {
            let start = html.find(r#"<p class="diagram-note">"#).expect(html);
            html[start..html[start..].find("</p>").unwrap() + start].to_owned()
        };
        let html = md("```mermaid\nnot a diagram ((\n```\n");
        assert!(
            note(&html).contains("This diagram couldn't be drawn: Mermaid can&#39;t read it"),
            "{html}"
        );
        assert!(
            html.contains(r#"<code class="language-mermaid">not a diagram ((</code>"#),
            "{html}"
        );
        assert!(!html.contains("<figure"));

        let small = DiagramOptions {
            max_source_bytes: 10,
            ..limits()
        };
        let html = render_markdown_at(&format!("```mermaid\n{FLOW}```\n"), opts(small), None);
        assert!(
            note(&html).contains("its source is larger than 10 bytes"),
            "{html}"
        );

        let one = DiagramOptions {
            per_document: 1,
            ..limits()
        };
        let html = render_markdown_at(
            &format!("```mermaid\n{FLOW}```\n\n```mermaid\npie\n  \"a\" : 1\n```\n"),
            opts(one),
            None,
        );
        assert_eq!(html.matches("<figure").count(), 1);
        assert!(
            note(&html).contains("this document has more than 1 diagrams"),
            "{html}"
        );

        let none = DiagramOptions {
            timeout: Duration::ZERO,
            ..limits()
        };
        let src = "```mermaid\nflowchart TB\n  only --> here_for_time\n```\n";
        let html = render_markdown_at(src, opts(none), None);
        assert!(note(&html).contains("drawing it took too long"), "{html}");
        // A timeout isn't remembered: with time, it's drawn.
        assert!(md(src).contains("<figure"));
    }

    #[test]
    fn placeholders_of_other_documents_stay_text() {
        let other = Diagrams::new(limits(), "another document").nonce;
        let src = format!("{other}-0\n\n```mermaid\n{FLOW}```\n\n{other}-1\n");
        let html = md(&src);
        assert_eq!(html.matches("<figure").count(), 1, "{html}");
        assert!(
            html.contains(&format!("<p>{other}-0</p>"))
                && html.contains(&format!("<p>{other}-1</p>"))
        );
    }

    #[test]
    fn restructuredtext_code_blocks_and_the_directive_become_diagrams() {
        let src = format!(
            "Title\n=====\n\n.. code-block:: mermaid\n\n   {}\n.. mermaid::\n   :caption: Pets\n\n   pie\n     \"Dogs\" : 3\n\n.. mermaid:: diagram.mmd\n",
            FLOW.trim_end().replace('\n', "\n   ")
        );
        let html = render_rst_at(&src, opts(limits()), None);
        assert_eq!(
            html.matches(r#"<figure class="diagram" data-diagram>"#)
                .count(),
            2,
            "{html}"
        );
        assert!(
            html.contains("A[Start] --&gt; B{Ok?}") && html.contains("&quot;Dogs&quot; : 3"),
            "{html}"
        );
        // A file named by the directive isn't read: no third diagram.
        // Without the option, code stays code.
        let plain = render_rst_at(&src, MarkdownOptions::default(), None);
        assert!(
            !plain.contains("<figure") && plain.contains("A[Start]"),
            "{plain}"
        );
    }

    #[test]
    fn accessible_titles_name_the_diagram() {
        let html = md(&format!(
            "```mermaid\n{}  accTitle: Login flow\n  accDescr: How a person signs in\n```\n",
            FLOW
        ));
        assert!(
            html.contains(r#"alt="Login flow: How a person signs in""#),
            "{html}"
        );
        assert!(
            html.contains(r#"aria-label="Login flow: How a person signs in""#),
            "{html}"
        );
    }
}
