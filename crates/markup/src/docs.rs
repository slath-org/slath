// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The documentation site: Slath's Markdown documents and its OpenAPI
//! reference rendered into static HTML pages.
//!
//! Each document is one page, titled by its first heading, with anchors
//! on every heading. Links between documents become links between pages
//! (`../user/webhooks.md#x` → `../user/webhooks.html#x`); a link to a
//! page, file, or anchor that doesn't exist is an error, so a broken link
//! fails the build. Mermaid blocks are drawn into the page as diagrams,
//! as in a repository's documents; one that can't be drawn fails the
//! build as well. Images are screenshots in the documentation's own
//! folders, shown in the color scheme they were taken in (see
//! [`render`]). `README.md` is the contents and the start page: the
//! navigation and the links to the previous and next page follow its
//! order, and a page it doesn't list fails the build. The output is
//! deterministic and uses only relative links, so it works under
//! `/-/docs/` of any instance and under `slath.org/docs/<version>/`
//! alike.

use std::collections::{BTreeMap, BTreeSet};

use comrak::nodes::NodeValue;

/// A source file, by its path below `docs/` (`user/webhooks.md`).
#[derive(Debug, Clone)]
pub struct Source {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// The theme: the page template and the files it uses (`_theme/…`).
///
/// The template's placeholders: `{{lang}}`, `{{title}}`, `{{root}}` (the
/// relative path to the site's root, `""` or `../`), `{{nav}}`,
/// `{{content}}`, `{{pager}}`, `{{version}}`, `{{switcher}}`, and
/// `{{scripts}}` (in `<head>`: the switcher's script on published pages,
/// and on an instance's own pages a `noindex` robots directive, so search
/// engines index only the published documentation).
#[derive(Debug, Clone)]
pub struct Theme {
    pub page: String,
    pub files: Vec<(String, Vec<u8>)>,
}

/// How the site is built.
#[derive(Debug, Clone)]
pub struct Options {
    /// The documented version, such as `0.3.0`.
    pub version: String,
    /// For slath.org: pages get the version switcher and may be indexed.
    /// An instance's own copy (`false`) asks search engines not to.
    pub published: bool,
}

/// The built site: files by path (`user/webhooks.html`, `_theme/docs.css`).
#[derive(Debug, Clone, Default)]
pub struct Site {
    pub files: BTreeMap<String, Vec<u8>>,
    /// Every page's anchors, for checking links into the site.
    pub anchors: BTreeMap<String, BTreeSet<String>>,
}

/// The folders whose files are published. Their order on the pages comes
/// from the contents (`README.md`), not from here.
pub const SECTIONS: &[&str] = &["start", "user", "admin", "ci", "cli", "dev", "api"];

/// The contents: the start page, which lists every page in order.
const CONTENTS: &str = "README.md";

/// An item of the contents that stands for every page of the API reference.
const API_SOURCE: &str = "api/openapi.json";

struct Page {
    /// Output path, `user/webhooks.html`.
    out: String,
    title: String,
    content: String,
}

/// HTML-escapes text.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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
    out
}

/// A document's output path: `x.md` → `x.html`, `README.md` → `index.html`.
fn out_path(source: &str) -> String {
    match source.strip_suffix("README.md") {
        Some(dir) => format!("{dir}index.html"),
        None => source
            .strip_suffix(".md")
            .map_or_else(|| source.to_owned(), |s| format!("{s}.html")),
    }
}

/// Resolves `rel` against the directory of `from` (both below `docs/`);
/// `None` if it leaves the documentation.
fn resolve(from: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for p in rel.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

fn is_external(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.starts_with("//") || u.contains(':')
}

fn options() -> comrak::Options<'static> {
    let mut o = comrak::Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o.extension.header_id_prefix = Some(String::new());
    o.render.r#unsafe = false;
    o
}

/// The documents' own sanitizer: the Markdown allowlist, with heading
/// anchors as they are and links without `rel`.
fn sanitizer() -> ammonia::Builder<'static> {
    let mut b = crate::sanitizer_for_docs();
    b.link_rel(None)
        .add_tag_attributes("a", ["aria-label", "class"].iter())
        .attribute_filter(|element, attribute, value| match (element, attribute) {
            ("code", "class") => value.starts_with("language-").then(|| value.into()),
            ("a", "class") => (value == "anchor").then(|| value.into()),
            ("input", "type") => (value == "checkbox").then(|| value.into()),
            _ => Some(value.into()),
        });
    b
}

/// A link to check: from a document to a page or file, maybe an anchor.
struct Link {
    from: String,
    target: String,
    anchor: Option<String>,
}

/// The pixel size of a PNG or WebP image, from its header.
fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let u16le = |at: usize| -> Option<u32> {
        Some(u32::from(u16::from_le_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let u24le = |at: usize| -> Option<u32> {
        let b = bytes.get(at..at + 3)?;
        Some(u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16))
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(12..16) == Some(b"IHDR") {
        let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        return Some((w, h));
    }
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
        return None;
    }
    let (w, h) = match bytes.get(12..16)? {
        // Lossy: the key frame's start code, then 14-bit sizes.
        b"VP8 " if bytes.get(23..26) == Some(&[0x9d, 0x01, 0x2a]) => {
            (u16le(26)? & 0x3fff, u16le(28)? & 0x3fff)
        }
        // Lossless: a signature byte, then two 14-bit sizes less one.
        b"VP8L" if bytes.get(20) == Some(&0x2f) => {
            let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
            ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        // Extended: the canvas size, 24 bits each, less one.
        b"VP8X" => (u24le(24)? + 1, u24le(27)? + 1),
        _ => return None,
    };
    Some((w, h))
}

/// One image of a document, as the page shows it.
fn figure(
    path: &str,
    url: &str,
    alt: &str,
    caption: &str,
    files: &BTreeMap<&str, &[u8]>,
    used: &mut BTreeSet<String>,
) -> Result<String, String> {
    let mut file = |url: &str| -> Result<(String, u32, u32), String> {
        let target = resolve(path, url)
            .ok_or_else(|| format!("{path}: the image {url} leaves the documentation"))?;
        let bytes = files
            .get(target.as_str())
            .ok_or_else(|| format!("{path}: the image {url} doesn't exist"))?;
        let (w, h) = image_size(bytes)
            .ok_or_else(|| format!("{path}: the image {url} isn't a PNG or WebP file"))?;
        used.insert(target);
        // Screenshots are taken at twice the pixel density.
        Ok((esc(url), w.div_ceil(2), h.div_ceil(2)))
    };
    let img = |(src, w, h): &(String, u32, u32), class: &str| {
        format!(
            "<a{class} href=\"{src}\"><img src=\"{src}\" alt=\"{}\" width=\"{w}\" height=\"{h}\" loading=\"lazy\" decoding=\"async\"></a>",
            esc(alt)
        )
    };
    let light = file(url)?;
    let dark_url = [".webp", ".png"].iter().find_map(|ext| {
        url.strip_suffix(&format!("-light{ext}"))
            .map(|stem| format!("{stem}-dark{ext}"))
    });
    let mut html = String::from("<figure class=\"shot\">");
    match dark_url {
        Some(dark_url) => {
            let dark = file(&dark_url)
                .map_err(|_| format!("{path}: the image {url} has no dark version {dark_url}"))?;
            html.push_str(&img(&light, " class=\"shot-light\""));
            html.push_str(&img(&dark, " class=\"shot-dark\""));
        }
        None => html.push_str(&img(&light, "")),
    }
    if !caption.is_empty() {
        html.push_str(&format!("<figcaption>{}</figcaption>", esc(caption)));
    }
    html.push_str("</figure>");
    Ok(html)
}

/// Renders one document: (title, HTML, anchors), and its links.
///
/// An image (`![The merge request](images/merge-request-light.webp
/// "Caption")`) stands in a paragraph of its own and is a file of the
/// documentation, taken at twice the pixel density: the page shows it as
/// a figure at its size, linked to the file, with the title as the
/// caption. One named `…-light.webp` (or `.png`) is shown in the light
/// color scheme and its twin `…-dark.webp` in the dark one, so Markdown
/// viewers without the generator still show the light one. An image that
/// is missing, outside, without alt text or a dark twin, or not PNG or
/// WebP fails the build; `used` collects every image file shown.
fn render(
    path: &str,
    text: &str,
    links: &mut Vec<Link>,
    files: &BTreeMap<&str, &[u8]>,
    used: &mut BTreeSet<String>,
) -> Result<(String, String, BTreeSet<String>), String> {
    // The SPDX header is an HTML comment: not part of the page.
    let mut text = text.trim_start();
    if let Some(rest) = text.strip_prefix("<!--") {
        text = rest.split_once("-->").map_or("", |(_, r)| r);
    }
    let opts = options();
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, text, &opts);
    let mut anchorizer = comrak::Anchorizer::new();
    let mut anchors = BTreeSet::new();
    let mut title = None;
    let mut images = Vec::new();
    for node in root.descendants() {
        let heading = matches!(node.data().value, NodeValue::Heading(_));
        if heading {
            let t = node.collect_text();
            anchors.insert(anchorizer.anchorize(&t));
            if title.is_none() {
                title = Some(t);
            }
            continue;
        }
        if matches!(node.data().value, NodeValue::Image(_)) {
            images.push(node);
            continue;
        }
        let mut data = node.data_mut();
        if let NodeValue::Link(link) = &mut data.value {
            let url = link.url.clone();
            if is_external(&url) {
                continue;
            }
            let (file, anchor) = match url.split_once('#') {
                Some((f, a)) => (f.to_owned(), Some(a.to_owned())),
                None => (url.clone(), None),
            };
            let target = if file.is_empty() {
                path.to_owned()
            } else {
                resolve(path, &file)
                    .ok_or_else(|| format!("{path}: the link {url} leaves the documentation"))?
            };
            links.push(Link {
                from: path.to_owned(),
                target: target.clone(),
                anchor: anchor.clone(),
            });
            // The contents' item for the API reference goes to its pages.
            if path == CONTENTS && target == API_SOURCE {
                link.url = "api/index.html".to_owned();
            }
            if file.ends_with(".md") {
                let page = match file.strip_suffix("README.md") {
                    Some(dir) => format!("{dir}index.html"),
                    None => format!("{}.html", file.trim_end_matches(".md")),
                };
                link.url = match anchor {
                    Some(a) => format!("{page}#{a}"),
                    None => page,
                };
            }
        }
    }
    let title = title.ok_or_else(|| format!("{path}: no heading for the title"))?;
    // Images go in after the sanitizer as well, as figures.
    let nonce: String = {
        use sha2::Digest;
        sha2::Sha256::digest(format!("slath-docs-image\0{text}").as_bytes())
            .iter()
            .take(12)
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let mut figures = Vec::new();
    for node in images {
        let (url, caption) = match &node.data().value {
            NodeValue::Image(link) => (link.url.clone(), link.title.clone()),
            _ => continue,
        };
        if is_external(&url) {
            return Err(format!(
                "{path}: the image {url} isn't a file of the documentation"
            ));
        }
        let alone = node.parent().is_some_and(|p| {
            matches!(p.data().value, NodeValue::Paragraph)
                && p.children().all(|c| {
                    c.same_node(node)
                        || matches!(&c.data().value, NodeValue::SoftBreak | NodeValue::LineBreak)
                        || matches!(&c.data().value, NodeValue::Text(t) if t.trim().is_empty())
                })
        });
        if !alone {
            return Err(format!(
                "{path}: the image {url} must stand in a paragraph of its own"
            ));
        }
        let alt = node.collect_text();
        if alt.trim().is_empty() {
            return Err(format!("{path}: the image {url} has no alt text"));
        }
        let token = format!("{nonce}-{}", figures.len());
        figures.push(figure(path, &url, alt.trim(), &caption, files, used)?);
        let children: Vec<_> = node.children().collect();
        for c in children {
            c.detach();
        }
        node.data_mut().value = NodeValue::Text(token.into());
    }
    let mut diagrams = crate::diagram::Diagrams::new(diagram_options(), text);
    crate::mermaid_placeholders(&arena, root, &mut diagrams);
    if let Some(why) = diagrams.failures().first() {
        return Err(format!("{path}: a diagram couldn't be drawn: {why}"));
    }
    let mut html = String::new();
    comrak::format_html(root, &opts, &mut html).map_err(|e| format!("{path}: {e}"))?;
    // Diagrams go in after the sanitizer, which would drop their `data:`
    // images. Code blocks and tables scroll sideways on narrow screens:
    // keyboard users reach them as regions.
    let mut html = diagrams.fill(sanitizer().clean(&html).to_string());
    for (i, fig) in figures.iter().enumerate() {
        let token = format!("{nonce}-{i}");
        let in_paragraph = format!("<p>{token}</p>");
        html = if html.contains(&in_paragraph) {
            html.replacen(&in_paragraph, fig, 1)
        } else {
            html.replacen(&token, fig, 1)
        };
    }
    let html = html
        .replace("<pre>", "<pre tabindex=\"0\">")
        .replace(
            "<table>",
            "<div class=\"docs-table\" tabindex=\"0\" role=\"region\" aria-label=\"Table\"><table>",
        )
        .replace("</table>", "</table></div>");
    Ok((title, html, anchors))
}

/// How the documents' Mermaid diagrams are drawn: the limits of rendered
/// documents, but time enough for a slow build machine, since a diagram
/// that can't be drawn fails the build. The theme has no icon sprite.
fn diagram_options() -> crate::DiagramOptions {
    crate::DiagramOptions {
        max_source_bytes: 32 * 1024,
        per_document: 20,
        timeout: std::time::Duration::from_secs(60),
        icons_url: "".into(),
    }
}

/// A text of the API's description, which is also for programs and so has
/// straight quotes and apostrophes, as people read it.
fn for_people(text: &str) -> String {
    crate::render_markdown(
        text,
        crate::MarkdownOptions {
            typographic: true,
            ..crate::MarkdownOptions::default()
        },
    )
}

/// [`for_people`] for a text within a line.
fn for_people_inline(text: &str) -> String {
    let html = for_people(text);
    html.trim()
        .strip_prefix("<p>")
        .and_then(|h| h.strip_suffix("</p>"))
        .filter(|h| !h.contains("<p>"))
        .map_or_else(|| esc(text), str::to_owned)
}

/// Slug of an OpenAPI tag or operation.
fn slug(s: &str) -> String {
    let mut a = comrak::Anchorizer::new();
    a.anchorize(s)
}

/// The API reference: an index and one page per tag of the OpenAPI
/// document.
fn api_pages(openapi: &[u8]) -> Result<Vec<Page>, String> {
    let doc: serde_json::Value =
        serde_json::from_slice(openapi).map_err(|e| format!("api/openapi.json: {e}"))?;
    let mut tags: Vec<(String, String)> = doc["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some((
                t["name"].as_str()?.to_owned(),
                t["description"].as_str().unwrap_or("").to_owned(),
            ))
        })
        .collect();
    // Operations by tag, in path order.
    let mut ops: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let empty = serde_json::Map::new();
    let paths = doc["paths"].as_object().unwrap_or(&empty);
    for (path, item) in paths {
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(op) = item.get(method) else { continue };
            let tag = op["tags"][0].as_str().unwrap_or("other").to_owned();
            if !tags.iter().any(|(t, _)| *t == tag) {
                tags.push((tag.clone(), String::new()));
            }
            let id = op["operationId"].as_str().unwrap_or(path).to_owned();
            let mut h = format!(
                "<section class=\"api-op\" aria-labelledby=\"{id}\">\n<h2 id=\"{id}\"><code>{} {}</code></h2>\n",
                method.to_uppercase(),
                esc(path),
                id = esc(&slug(&id))
            );
            if let Some(s) = op["summary"].as_str() {
                h.push_str(&for_people(s));
            }
            if let Some(d) = op["description"].as_str() {
                h.push_str(&for_people(d));
            }
            let scopes: Vec<String> = op["security"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s["token"].as_array())
                .flatten()
                .filter_map(|s| s.as_str().map(|s| format!("<code>{}</code>", esc(s))))
                .collect();
            if !scopes.is_empty() {
                h.push_str(&format!("<p>Token scopes: {}.</p>\n", scopes.join(", ")));
            }
            let params: Vec<&serde_json::Value> =
                op["parameters"].as_array().into_iter().flatten().collect();
            if !params.is_empty() {
                h.push_str("<div class=\"docs-table\" tabindex=\"0\" role=\"region\" aria-label=\"Parameters\"><table><thead><tr><th scope=\"col\">Parameter</th><th scope=\"col\">In</th><th scope=\"col\">Required</th></tr></thead><tbody>\n");
                for p in params {
                    h.push_str(&format!(
                        "<tr><td><code>{}</code></td><td>{}</td><td>{}</td></tr>\n",
                        esc(p["name"].as_str().unwrap_or("")),
                        esc(p["in"].as_str().unwrap_or("")),
                        if p["required"] == true { "yes" } else { "no" }
                    ));
                }
                h.push_str("</tbody></table></div>\n");
            }
            let body = &op["requestBody"]["content"]["application/json"]["schema"]["$ref"];
            if let Some(r) = body.as_str() {
                h.push_str(&format!(
                    "<p>Body: <code>{}</code></p>\n",
                    esc(r.rsplit('/').next().unwrap_or(r))
                ));
            }
            if let Some(rs) = op["responses"].as_object() {
                h.push_str("<dl class=\"api-responses\">\n");
                for (code, r) in rs {
                    h.push_str(&format!(
                        "<dt><code>{}</code></dt><dd>{}</dd>\n",
                        esc(code),
                        for_people_inline(r["description"].as_str().unwrap_or(""))
                    ));
                }
                h.push_str("</dl>\n");
            }
            h.push_str("</section>\n");
            ops.entry(tag).or_default().push(h);
        }
    }
    let mut pages = Vec::new();
    let mut index = String::from(
        "<h1 id=\"api-reference\">API reference</h1>\n<p>The REST API under <code>/api/v1</code>, by area. \
         The machine-readable description is <a href=\"openapi.json\">openapi.json</a> (OpenAPI 3.1).</p>\n<ul>\n",
    );
    for (tag, description) in &tags {
        let Some(list) = ops.get(tag) else { continue };
        let out = format!("api/{}.html", slug(tag));
        index.push_str(&format!(
            "<li><a href=\"{}.html\">{}</a>{}</li>\n",
            slug(tag),
            esc(tag),
            if description.is_empty() {
                String::new()
            } else {
                format!(": {}", for_people_inline(description))
            }
        ));
        let mut content = format!(
            "<h1 id=\"{}\">{}</h1>\n",
            esc(&slug(tag)),
            esc(&uppercase_first(tag))
        );
        if !description.is_empty() {
            content.push_str(&format!("<p>{}</p>\n", esc(description)));
        }
        content.push_str(&list.concat());
        pages.push(Page {
            out,
            title: uppercase_first(tag),
            content,
        });
    }
    index.push_str("</ul>\n");
    pages.insert(
        0,
        Page {
            out: "api/index.html".to_owned(),
            title: "API reference".to_owned(),
            content: index,
        },
    );
    Ok(pages)
}

fn uppercase_first(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The relative path from page `out` to the site's root.
fn root_of(out: &str) -> String {
    "../".repeat(out.matches('/').count())
}

/// The contents' groups: each `##` heading and the sources its list
/// items link to, in order (the first link of each item, resolved).
/// Mistakes go to `errors`.
fn contents_order(text: &str, errors: &mut Vec<String>) -> Vec<(String, Vec<String>)> {
    let opts = options();
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, text, &opts);
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for node in root.descendants() {
        match &node.data().value {
            NodeValue::Heading(h) if h.level == 2 => {
                groups.push((node.collect_text(), Vec::new()));
            }
            NodeValue::Item(_) => {
                let link = node.descendants().find_map(|n| match &n.data().value {
                    NodeValue::Link(l) => Some(l.url.clone()),
                    _ => None,
                });
                let Some(url) = link else {
                    errors.push(format!("{CONTENTS}: an item links to no page"));
                    continue;
                };
                let file = url.split('#').next().unwrap_or_default();
                let Some(target) = resolve(CONTENTS, file) else {
                    continue;
                };
                match groups.last_mut() {
                    Some((_, items)) => items.push(target),
                    None => errors.push(format!(
                        "{CONTENTS}: {target} comes before the first section heading"
                    )),
                }
            }
            _ => {}
        }
    }
    groups
}

/// Builds the site; the errors list every broken link and bad document.
pub fn build(sources: &[Source], theme: &Theme, opts: &Options) -> Result<Site, Vec<String>> {
    let mut errors = Vec::new();
    let mut links = Vec::new();
    let mut pages: BTreeMap<String, Page> = BTreeMap::new();
    let mut api_outs = Vec::new();
    let mut site = Site::default();
    let mut used = BTreeSet::new();
    let known: BTreeSet<&str> = sources.iter().map(|s| s.path.as_str()).collect();
    let published = |path: &str| {
        path == CONTENTS || SECTIONS.iter().any(|d| path.starts_with(&format!("{d}/")))
    };
    let files: BTreeMap<&str, &[u8]> = sources
        .iter()
        .filter(|s| published(&s.path))
        .map(|s| (s.path.as_str(), s.bytes.as_slice()))
        .collect();
    let mut contents = None;
    for s in sources {
        if !published(&s.path) {
            continue;
        }
        if s.path == API_SOURCE {
            match api_pages(&s.bytes) {
                Ok(p) => {
                    for page in p {
                        api_outs.push(page.out.clone());
                        pages.insert(page.out.clone(), page);
                    }
                }
                Err(e) => errors.push(e),
            }
            site.files.insert(s.path.clone(), s.bytes.clone());
            continue;
        }
        if !s.path.ends_with(".md") {
            site.files.insert(s.path.clone(), s.bytes.clone());
            continue;
        }
        let Ok(text) = std::str::from_utf8(&s.bytes) else {
            errors.push(format!("{}: not UTF-8", s.path));
            continue;
        };
        if s.path == CONTENTS {
            contents = Some(text);
        }
        match render(&s.path, text, &mut links, &files, &mut used) {
            Ok((title, content, anchors)) => {
                let out = out_path(&s.path);
                site.anchors.insert(out.clone(), anchors);
                pages.insert(
                    out.clone(),
                    Page {
                        out,
                        title,
                        content,
                    },
                );
            }
            Err(e) => errors.push(e),
        }
    }
    for l in &links {
        let page = out_path(&l.target);
        let exists = known.contains(l.target.as_str())
            || (l.target.ends_with('/')
                && known.contains(format!("{}README.md", l.target).as_str()));
        if !exists {
            errors.push(format!(
                "{}: the link to {} goes to no document",
                l.from, l.target
            ));
            continue;
        }
        if let Some(a) = &l.anchor
            && !site.anchors.get(&page).is_some_and(|ids| ids.contains(a))
        {
            errors.push(format!("{}: {} has no heading #{a}", l.from, l.target));
        }
    }
    // Every image in the documentation's folders is shown somewhere: the
    // binary carries no screenshot that no page uses.
    for path in files.keys() {
        let image = [".webp", ".png"].iter().any(|ext| path.ends_with(ext));
        if image && !used.contains(*path) {
            errors.push(format!("{path}: no page shows this image"));
        }
    }
    // The order: the contents' groups, each page once.
    let groups = match contents {
        Some(text) => contents_order(text, &mut errors),
        None => {
            errors.push(format!("{CONTENTS}: the contents are missing"));
            Vec::new()
        }
    };
    let mut nav_groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut listed = BTreeSet::new();
    for (name, items) in &groups {
        let mut outs = Vec::new();
        for target in items {
            let these = if target == API_SOURCE {
                api_outs.clone()
            } else if pages.contains_key(&out_path(target)) && target.ends_with(".md") {
                vec![out_path(target)]
            } else {
                // A missing document is already a broken link.
                if known.contains(target.as_str()) {
                    errors.push(format!("{CONTENTS}: {target} isn't a page"));
                }
                continue;
            };
            for out in these {
                if out == "index.html" {
                    errors.push(format!("{CONTENTS}: the contents list themselves"));
                } else if !listed.insert(out.clone()) {
                    errors.push(format!("{CONTENTS}: {out} is listed twice"));
                } else {
                    outs.push(out);
                }
            }
        }
        nav_groups.push((name.clone(), outs));
    }
    if contents.is_some() {
        for out in pages.keys() {
            if out != "index.html" && !listed.contains(out) {
                errors.push(format!("{CONTENTS}: {out} is missing from the contents"));
            }
        }
    }
    // The reading order: the start page, then the contents' pages.
    let order: Vec<&Page> = std::iter::once("index.html")
        .chain(
            nav_groups
                .iter()
                .flat_map(|(_, o)| o.iter().map(String::as_str)),
        )
        .filter_map(|out| pages.get(out))
        .collect();
    let render_nav = |current: &str| -> String {
        let root = root_of(current);
        let mut nav = String::from(
            "<nav class=\"docs-nav\" id=\"docs-nav\" aria-label=\"Documentation\">\n<ul>\n",
        );
        for (name, outs) in &nav_groups {
            if outs.is_empty() {
                continue;
            }
            nav.push_str(&format!(
                "<li><span class=\"docs-nav-section\">{}</span>\n<ul>\n",
                esc(name)
            ));
            for out in outs {
                let Some(p) = pages.get(out) else { continue };
                let here = if p.out == current {
                    " aria-current=\"page\""
                } else {
                    ""
                };
                nav.push_str(&format!(
                    "<li><a href=\"{root}{}\"{here}>{}</a></li>\n",
                    p.out,
                    esc(&p.title)
                ));
            }
            nav.push_str("</ul></li>\n");
        }
        nav.push_str("</ul>\n</nav>");
        nav
    };
    let switcher = |root: &str| {
        if opts.published {
            format!(
                "<p class=\"docs-version\"><a href=\"{root}../versions.html\" data-versions=\"{root}../versions.json\" data-current=\"{}\">Version {}: other versions</a></p>",
                esc(&opts.version),
                esc(&opts.version)
            )
        } else {
            format!(
                "<p class=\"docs-version\">The documentation of Slath {}, the version running here.</p>",
                esc(&opts.version)
            )
        }
    };
    let fill = |out: &str, title: &str, content: &str, pager: &str| {
        let root = root_of(out);
        theme
            .page
            .replace("{{lang}}", "en")
            .replace("{{title}}", &esc(title))
            .replace("{{version}}", &esc(&opts.version))
            .replace("{{switcher}}", &switcher(&root))
            .replace(
                "{{scripts}}",
                &if opts.published {
                    format!("<script src=\"{root}_theme/docs.js\" defer></script>")
                } else {
                    "<meta name=\"robots\" content=\"noindex\">".to_owned()
                },
            )
            .replace("{{nav}}", &render_nav(out))
            .replace("{{pager}}", pager)
            .replace("{{content}}", content)
            .replace("{{root}}", &root)
    };
    for (i, p) in order.iter().enumerate() {
        let root = root_of(&p.out);
        let mut pager =
            String::from("<nav class=\"docs-pager\" aria-label=\"Previous and next page\">");
        if let Some(prev) = i.checked_sub(1).and_then(|k| order.get(k)) {
            pager.push_str(&format!(
                "<a rel=\"prev\" href=\"{root}{}\">Previous: {}</a>",
                prev.out,
                esc(&prev.title)
            ));
        }
        if let Some(next) = order.get(i + 1) {
            pager.push_str(&format!(
                "<a rel=\"next\" href=\"{root}{}\">Next: {}</a>",
                next.out,
                esc(&next.title)
            ));
        }
        pager.push_str("</nav>");
        // The start page names the version below its heading.
        let content = if p.out == "index.html" {
            p.content.replacen(
                "</h1>",
                &format!("</h1>\n<p>Version {}.</p>", esc(&opts.version)),
                1,
            )
        } else {
            p.content.clone()
        };
        site.files.insert(
            p.out.clone(),
            fill(&p.out, &p.title, &content, &pager).into_bytes(),
        );
    }
    for (name, bytes) in &theme.files {
        site.files.insert(format!("_theme/{name}"), bytes.clone());
    }
    if errors.is_empty() {
        Ok(site)
    } else {
        errors.sort();
        errors.dedup();
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(path: &str, text: &str) -> Source {
        Source {
            path: path.to_owned(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    /// `sources` with contents that list their pages in the order given.
    fn listed(mut sources: Vec<Source>) -> Vec<Source> {
        let mut c = String::from("# Slath documentation\n\n## All\n\n");
        for s in &sources {
            let published = SECTIONS
                .iter()
                .any(|d| s.path.starts_with(&format!("{d}/")));
            if published && (s.path.ends_with(".md") || s.path == API_SOURCE) {
                c.push_str(&format!("- [{0}]({0})\n", s.path));
            }
        }
        sources.push(src(CONTENTS, &c));
        sources
    }

    /// A WebP file's header (extended format) of the given pixel size.
    fn webp(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        b.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
        b.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
        b
    }

    fn file(path: &str, bytes: Vec<u8>) -> Source {
        Source {
            path: path.to_owned(),
            bytes,
        }
    }

    fn theme() -> Theme {
        Theme {
            page: "<title>{{title}}</title><link href=\"{{root}}_theme/docs.css\">{{scripts}}{{switcher}}{{nav}}<main>{{content}}</main>{{pager}}".to_owned(),
            files: vec![("docs.css".to_owned(), b"body{}".to_vec())],
        }
    }

    fn opts() -> Options {
        Options {
            version: "9.9.9".to_owned(),
            published: false,
        }
    }

    const API: &str = r#"{"openapi":"3.1.0","tags":[{"name":"issues","description":"Issues and comments"}],
      "paths":{"/api/v1/repos/{ns}/{repo}/issues":{"get":{"tags":["issues"],"operationId":"list_issues","summary":"Lists a repository's issues (`repo:read`)","description":"It's the newest first; `it's` is code.",
      "parameters":[{"name":"ns","in":"path","required":true}],"security":[{"token":["repo:read"]}],
      "responses":{"200":{"description":"The issues"}}}}}}"#;

    /// A Mermaid block becomes a drawing per theme with its source below,
    /// without the chevron of a sprite the theme doesn't have; one merman
    /// refuses fails the build and names the page.
    #[test]
    fn mermaid_blocks_are_drawn_and_a_bad_one_fails_the_build() {
        let doc = "# Flow\n\n```mermaid\nflowchart LR\n  accTitle: Two steps\n  A --> B\n```\n";
        let site = build(&listed(vec![src("dev/flow.md", doc)]), &theme(), &opts()).unwrap();
        let page = String::from_utf8(site.files["dev/flow.html"].clone()).unwrap();
        for theme in ["light", "dark"] {
            assert!(
                page.contains(&format!(
                    r#"<img class="diagram-{theme}" src="data:image/svg+xml,"#
                )),
                "{page}"
            );
        }
        assert!(page.contains(r#"alt="Two steps""#), "{page}");
        assert!(page.contains("<summary>Diagram source</summary>"), "{page}");
        assert!(!page.contains("<use href"), "no sprite: {page}");
        assert!(page.contains("A --&gt; B"), "the source stays readable");
        assert!(!page.contains("couldn't be drawn"), "{page}");
        let again = build(&listed(vec![src("dev/flow.md", doc)]), &theme(), &opts()).unwrap();
        assert_eq!(site.files, again.files, "deterministic");

        let bad = "# Bad\n\n```mermaid\nflowchart LR\n  A --> \n  ][\n```\n";
        let errors = build(&listed(vec![src("dev/bad.md", bad)]), &theme(), &opts()).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.starts_with("dev/bad.md: a diagram couldn't be drawn: ")),
            "{errors:?}"
        );
    }

    #[test]
    fn documents_become_linked_pages() {
        let site = build(
            &listed(vec![
                src("user/a.md", "<!--\nSPDX\n-->\n\n# Alpha\n\n## Checking it\n\nSee [b](b.md#second-part), [admin](../admin/README.md), [here](#checking-it), [schema](../cli/x.schema.json), [web](https://example.org).\n"),
                src("user/b.md", "# Beta\n\n## Second part\n\n<script>alert(1)</script>\n"),
                src("admin/README.md", "# Admin\n"),
                src("cli/x.schema.json", "{}"),
                src("api/openapi.json", API),
                src("spec/secret.md", "# Not published\n"),
            ]),
            &theme(),
            &opts(),
        )
        .unwrap();
        let a = String::from_utf8(site.files["user/a.html"].clone()).unwrap();
        assert!(a.contains("<title>Alpha</title>"), "{a}");
        assert!(!a.contains("SPDX"), "the header comment is gone");
        assert!(a.contains(r#"<a href="b.html#second-part">b</a>"#), "{a}");
        assert!(a.contains(r#"href="../admin/index.html""#), "{a}");
        assert!(a.contains(r##"href="#checking-it""##), "{a}");
        assert!(a.contains(r#"id="checking-it""#), "{a}");
        assert!(a.contains(r#"href="../_theme/docs.css""#), "{a}");
        assert!(a.contains("the version running here"), "{a}");
        assert!(a.contains(r#"aria-current="page""#), "{a}");
        let b = String::from_utf8(site.files["user/b.html"].clone()).unwrap();
        assert!(!b.contains("<script>"), "{b}");
        assert!(b.contains("Previous: Alpha"), "{b}");
        let api = String::from_utf8(site.files["api/issues.html"].clone()).unwrap();
        assert!(
            api.contains("<code>GET /api/v1/repos/{ns}/{repo}/issues</code>"),
            "{api}"
        );
        assert!(api.contains("<code>repo:read</code>"), "{api}");
        assert!(
            api.contains("<p>Lists a repository’s issues (<code>repo:read</code>)</p>"),
            "{api}"
        );
        assert!(
            api.contains("It’s the newest first; <code>it's</code> is code."),
            "{api}"
        );
        assert!(site.files.contains_key("api/openapi.json"));
        assert!(site.files.contains_key("cli/x.schema.json"));
        assert!(site.files.contains_key("_theme/docs.css"));
        assert!(site.files.contains_key("index.html"));
        assert!(
            !site.files.keys().any(|k| k.starts_with("spec/")),
            "planning docs aren't published"
        );
    }

    #[test]
    fn broken_links_and_anchors_fail_the_build() {
        let errors = build(
            &listed(vec![
                src(
                    "user/a.md",
                    "# A\n\n[x](missing.md) [y](b.md#nope) [z](#nowhere) [w](../../PLAN.md)\n",
                ),
                src("user/b.md", "# B\n"),
                src("user/untitled.md", "no heading\n"),
            ]),
            &theme(),
            &opts(),
        )
        .unwrap_err();
        let all = errors.join("\n");
        for needle in [
            "missing.md goes to no document",
            "#nope",
            "#nowhere",
            "leaves the documentation",
            "no heading for the title",
        ] {
            assert!(all.contains(needle), "{needle} in {all}");
        }
    }

    #[test]
    fn published_pages_have_the_switcher_and_the_output_is_deterministic() {
        let sources = listed(vec![src("user/a.md", "# A\n"), src("user/b.md", "# B\n")]);
        let p = Options {
            version: "0.3.0".to_owned(),
            published: true,
        };
        let one = build(&sources, &theme(), &p).unwrap();
        let two = build(&sources, &theme(), &p).unwrap();
        assert_eq!(one.files, two.files);
        let a = String::from_utf8(one.files["user/a.html"].clone()).unwrap();
        assert!(a.contains(r#"href="../../versions.html""#), "{a}");
        assert!(a.contains("Version 0.3.0: other versions"), "{a}");
        assert!(
            !a.contains("noindex"),
            "published pages may be indexed: {a}"
        );
    }

    #[test]
    fn an_instances_own_pages_ask_not_to_be_indexed() {
        let site = build(&listed(vec![src("user/a.md", "# A\n")]), &theme(), &opts()).unwrap();
        for page in ["index.html", "user/a.html"] {
            let html = String::from_utf8(site.files[page].clone()).unwrap();
            assert!(
                html.contains(r#"<meta name="robots" content="noindex">"#),
                "{page}: {html}"
            );
        }
    }

    /// The navigation and the pager follow the contents, not the titles:
    /// its groups in order, the start page first. A page they don't list,
    /// or list twice, fails the build.
    #[test]
    fn the_navigation_and_pager_follow_the_contents() {
        let contents = "# Slath documentation\n\n## Evaluate\n\n- [Zeta](start/z.md): first\n\n## Use\n\n- [Alpha](user/a.md)\n- [API](api/openapi.json)\n";
        let site = build(
            &[
                src(CONTENTS, contents),
                src("start/z.md", "# Zeta\n"),
                src("user/a.md", "# Alpha\n"),
                src("api/openapi.json", API),
            ],
            &theme(),
            &opts(),
        )
        .unwrap();
        let a = String::from_utf8(site.files["user/a.html"].clone()).unwrap();
        let nav = &a[a.find("<nav class=\"docs-nav\"").unwrap()..];
        let (evaluate, use_, zeta, alpha) = (
            nav.find(">Evaluate<").unwrap(),
            nav.find(">Use<").unwrap(),
            nav.find(">Zeta<").unwrap(),
            nav.find(">Alpha<").unwrap(),
        );
        assert!(evaluate < zeta && zeta < use_ && use_ < alpha, "{a}");
        assert!(
            a.contains(">Issues<"),
            "the API pages follow their item: {a}"
        );
        assert!(a.contains("Previous: Zeta"), "{a}");
        assert!(a.contains("Next: API reference"), "{a}");
        let z = String::from_utf8(site.files["start/z.html"].clone()).unwrap();
        assert!(z.contains("Previous: Slath documentation"), "{z}");
        let start = String::from_utf8(site.files["index.html"].clone()).unwrap();
        assert!(start.contains("Next: Zeta"), "{start}");
        assert!(start.contains("<p>Version 9.9.9.</p>"), "{start}");
        assert!(
            start.contains(r#"<a href="start/z.html">Zeta</a>: first"#),
            "{start}"
        );
        assert!(
            start.contains(r#"<a href="api/index.html">API</a>"#),
            "{start}"
        );

        let errors = build(
            &[
                src(CONTENTS, "# Docs\n\n- [Early](user/a.md)\n\n## Use\n\n- [Alpha](user/a.md)\n- [Again](user/a.md)\n- [Schema](cli/x.json)\n- no link\n"),
                src("user/a.md", "# Alpha\n"),
                src("user/b.md", "# Beta\n"),
                src("cli/x.json", "{}"),
            ],
            &theme(),
            &opts(),
        )
        .unwrap_err();
        let all = errors.join("\n");
        for needle in [
            "README.md: user/a.md comes before the first section heading",
            "README.md: user/a.html is listed twice",
            "README.md: cli/x.json isn't a page",
            "README.md: an item links to no page",
            "README.md: user/b.html is missing from the contents",
        ] {
            assert!(all.contains(needle), "{needle} in {all}");
        }
        let errors = build(&[src("user/a.md", "# A\n")], &theme(), &opts()).unwrap_err();
        assert_eq!(errors, ["README.md: the contents are missing"]);
    }

    /// A light screenshot and its dark twin become one figure: each linked
    /// to its file, at half its pixel size, the title as the caption.
    #[test]
    fn screenshots_show_in_their_color_scheme() {
        let doc = "# Shots\n\nThe page:\n\n![The merge request page](images/mr-light.webp \"A merge request\")\n\nA diagram:\n\n![Steps](images/flow.webp)\n";
        let site = build(
            &listed(vec![
                src("user/shots.md", doc),
                file("user/images/mr-light.webp", webp(1600, 900)),
                file("user/images/mr-dark.webp", webp(1600, 902)),
                file("user/images/flow.webp", webp(801, 400)),
            ]),
            &theme(),
            &opts(),
        )
        .unwrap();
        let page = String::from_utf8(site.files["user/shots.html"].clone()).unwrap();
        assert!(
            page.contains(concat!(
                r#"<figure class="shot"><a class="shot-light" href="images/mr-light.webp"><img src="images/mr-light.webp" alt="The merge request page" width="800" height="450" loading="lazy" decoding="async"></a>"#,
                r#"<a class="shot-dark" href="images/mr-dark.webp"><img src="images/mr-dark.webp" alt="The merge request page" width="800" height="451" loading="lazy" decoding="async"></a>"#,
                "<figcaption>A merge request</figcaption></figure>"
            )),
            "{page}"
        );
        assert!(
            page.contains(r#"<figure class="shot"><a href="images/flow.webp"><img src="images/flow.webp" alt="Steps" width="401" height="200""#),
            "{page}"
        );
        assert!(
            !page.contains("<p><figure"),
            "not inside a paragraph: {page}"
        );
        for f in ["user/images/mr-light.webp", "user/images/mr-dark.webp"] {
            assert!(site.files.contains_key(f), "{f}");
        }
    }

    /// Every way an image can be wrong fails the build and names the page.
    #[test]
    fn bad_images_fail_the_build() {
        let cases: [(&str, &str); 7] = [
            (
                "![A](images/gone-light.webp)",
                "the image images/gone-light.webp doesn't exist",
            ),
            (
                "![A](images/lone-light.webp)",
                "has no dark version images/lone-dark.webp",
            ),
            (
                "![A](https://example.org/a.webp)",
                "isn't a file of the documentation",
            ),
            ("![](images/ok.webp)", "has no alt text"),
            (
                "Text ![A](images/ok.webp) inline",
                "must stand in a paragraph of its own",
            ),
            ("![A](images/text.webp)", "isn't a PNG or WebP file"),
            ("![A](../../x.webp)", "leaves the documentation"),
        ];
        for (markdown, needle) in cases {
            let errors = build(
                &listed(vec![
                    src("user/a.md", &format!("# A\n\n{markdown}\n")),
                    file("user/images/lone-light.webp", webp(10, 10)),
                    file("user/images/ok.webp", webp(10, 10)),
                    file("user/images/text.webp", b"not an image".to_vec()),
                ]),
                &theme(),
                &opts(),
            )
            .unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|e| e.starts_with("user/a.md: ") && e.contains(needle)),
                "{markdown}: {errors:?}"
            );
        }
        let errors = build(
            &listed(vec![
                src("user/a.md", "# A\n"),
                file("user/images/stale.webp", webp(10, 10)),
            ]),
            &theme(),
            &opts(),
        )
        .unwrap_err();
        assert_eq!(errors, ["user/images/stale.webp: no page shows this image"]);
    }

    #[test]
    fn image_sizes_come_from_the_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((640, 480)));
        assert_eq!(image_size(&webp(2732, 1530)), Some((2732, 1530)));
        let mut lossy = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        lossy.extend_from_slice(&1366u16.to_le_bytes());
        lossy.extend_from_slice(&(768u16 | 0x4000).to_le_bytes());
        assert_eq!(image_size(&lossy), Some((1366, 768)), "scale bits ignored");
        let bits: u32 = (100 - 1) | ((50 - 1) << 14);
        let mut lossless = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        lossless.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(image_size(&lossless), Some((100, 50)));
        assert_eq!(image_size(b"GIF89a"), None);
        assert_eq!(image_size(b"RIFF\0\0\0\0WEBPVP8 "), None, "truncated");
    }
}
