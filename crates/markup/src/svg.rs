// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Checking SVG images before they're shown: an uploaded instance logo,
//! and the diagrams drawn for rendered documents.
//!
//! Only drawing survives: an allowlist of shape, gradient, and grouping
//! elements and their presentation attributes. Scripts, event handlers,
//! foreign content, animation, links, and any reference outside the file
//! (`href`s and `url()`s that aren't `#fragment`s) never get through, nor
//! do DTDs and entities. A logo is refused whole rather than rewritten, so
//! what's served is exactly what was checked; a diagram is rebuilt from
//! what the allowlist keeps.

/// Elements a logo may use.
const ELEMENTS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "symbol",
    "use",
    "title",
    "desc",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "text",
    "tspan",
];

/// Attributes a logo may use (without a namespace, besides `href`).
const ATTRIBUTES: &[&str] = &[
    "id",
    "class",
    "version",
    "width",
    "height",
    "viewBox",
    "preserveAspectRatio",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "fx",
    "fy",
    "d",
    "points",
    "transform",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "clip-path",
    "clip-rule",
    "mask",
    "color",
    "offset",
    "stop-color",
    "stop-opacity",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "clipPathUnits",
    "maskUnits",
    "maskContentUnits",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "text-anchor",
    "dominant-baseline",
    "letter-spacing",
    "dx",
    "dy",
    "role",
    "aria-label",
    "aria-hidden",
    "focusable",
    "shape-rendering",
    "vector-effect",
    "paint-order",
    "visibility",
    "display",
];

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// A value that refers only inside the file: no `url(...)` but `url(#id)`.
fn local_refs_only(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("url(") {
        let inner = rest[i + 4..].trim_start().trim_start_matches(['"', '\'']);
        if !inner.starts_with('#') {
            return false;
        }
        rest = &rest[i + 4..];
    }
    !lower.contains("javascript:") && !lower.contains("data:")
}

/// Checks an SVG file; `Err` says what isn't allowed.
pub fn check_logo(data: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|_| "The SVG isn't UTF-8 text.".to_owned())?;
    if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
        return Err("The SVG has a DOCTYPE or entities.".into());
    }
    let doc =
        roxmltree::Document::parse(text).map_err(|e| format!("The SVG isn't valid XML: {e}."))?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NS) {
        return Err("The file isn't an SVG image.".into());
    }
    for node in doc.descendants() {
        if node.is_pi() {
            return Err("The SVG has processing instructions.".into());
        }
        if !node.is_element() {
            continue;
        }
        let name = node.tag_name();
        if name.namespace() != Some(SVG_NS) || !ELEMENTS.contains(&name.name()) {
            return Err(format!("<{}> isn't allowed in a logo.", name.name()));
        }
        for a in node.attributes() {
            let (ns, an) = (a.namespace(), a.name());
            let href = an == "href" && (ns.is_none() || ns == Some(XLINK_NS));
            if href {
                if !a.value().starts_with('#') {
                    return Err("Links and references to other files aren't allowed.".into());
                }
                continue;
            }
            if an == "style" && ns.is_none() {
                let v = a.value();
                if v.contains('@') || v.contains('\\') || !local_refs_only(v) {
                    return Err("The style attribute refers outside the file.".into());
                }
                continue;
            }
            if ns.is_some() || !ATTRIBUTES.contains(&an) {
                return Err(format!("The attribute {an} isn't allowed in a logo."));
            }
            if !local_refs_only(a.value()) {
                return Err("References to other files aren't allowed.".into());
            }
        }
    }
    Ok(())
}

/// Elements a diagram keeps besides a logo's: markers, patterns, filters
/// (without `feImage`, which loads), and style sheets that pass
/// [`css_is_local`].
const DIAGRAM_ELEMENTS: &[&str] = &[
    "style",
    "marker",
    "pattern",
    "textPath",
    "filter",
    "feBlend",
    "feColorMatrix",
    "feComposite",
    "feDropShadow",
    "feFlood",
    "feGaussianBlur",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
];

/// Elements whose children a diagram keeps without them: links (which an
/// image can't follow anyway) and conditional groups.
const UNWRAPPED: &[&str] = &["a", "switch"];

/// Attributes a diagram keeps besides a logo's.
const DIAGRAM_ATTRIBUTES: &[&str] = &[
    "alignment-baseline",
    "direction",
    "writing-mode",
    "text-decoration",
    "font-variant",
    "textLength",
    "lengthAdjust",
    "startOffset",
    "marker-start",
    "marker-mid",
    "marker-end",
    "markerWidth",
    "markerHeight",
    "markerUnits",
    "orient",
    "refX",
    "refY",
    "overflow",
    "transform-origin",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "filter",
    "filterUnits",
    "primitiveUnits",
    "in",
    "in2",
    "result",
    "operator",
    "mode",
    "type",
    "values",
    "radius",
    "k1",
    "k2",
    "k3",
    "k4",
    "stdDeviation",
    "flood-color",
    "flood-opacity",
    "aria-roledescription",
    "aria-labelledby",
    "aria-describedby",
];

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// CSS that refers only inside the file and can't hide that: no `@` rules
/// (imports, fonts), no escapes, no `url()` but `url(#id)`, and none of
/// the functions that load an image from a string.
fn css_is_local(css: &str) -> bool {
    let lower = css.to_ascii_lowercase();
    !css.contains(['@', '\\'])
        && local_refs_only(css)
        && ![
            "image(",
            "image-set(",
            "cross-fade(",
            "element(",
            "src(",
            "expression(",
        ]
        .iter()
        .any(|f| lower.contains(f))
}

/// A diagram's SVG as it's safe to show, with its size and its accessible
/// name.
#[derive(Debug, Clone, PartialEq)]
pub struct CleanSvg {
    /// The rebuilt document, `width` and `height` set from its `viewBox`.
    pub svg: String,
    pub width: f64,
    pub height: f64,
    /// The text of the diagram's `<title>` and `<desc>` (Mermaid's
    /// `accTitle` and `accDescr`), if it has them.
    pub label: Option<String>,
}

/// Rebuilds a diagram's SVG from what the allowlist keeps: elements and
/// attributes outside it are left out (`<a>` and `<switch>` keep their
/// children), as is a `<style>` or `style` whose CSS isn't
/// [`css_is_local`], and every `href` that isn't a `#fragment`. `None`
/// for anything but a well-formed SVG document with a usable `viewBox`.
#[must_use]
pub fn clean_diagram(text: &str) -> Option<CleanSvg> {
    // roxmltree refuses DTDs (and so entities) by default.
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NS) {
        return None;
    }
    let (width, height) = view_box_size(root.attribute("viewBox")?)?;
    let mut out = String::with_capacity(text.len());
    out.push_str(r#"<svg xmlns="http://www.w3.org/2000/svg""#);
    push_attr(&mut out, "width", &format!("{width}"));
    push_attr(&mut out, "height", &format!("{height}"));
    write_attributes(root, &mut out, &["width", "height", "style"]);
    out.push('>');
    for child in root.children() {
        write_node(child, &mut out, 1);
    }
    out.push_str("</svg>");
    let text_of = |name: &str| {
        root.children()
            .find(|c| c.is_element() && c.tag_name().name() == name)
            .and_then(|c| c.text())
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    let label = match (text_of("title"), text_of("desc")) {
        (Some(t), Some(d)) => Some(format!("{t}: {d}")),
        (t, d) => t.or(d).map(str::to_owned),
    };
    Some(CleanSvg {
        svg: out,
        width,
        height,
        label,
    })
}

/// Width and height of a `viewBox` ("min-x min-y width height"), both
/// positive and finite.
fn view_box_size(value: &str) -> Option<(f64, f64)> {
    let nums: Vec<f64> = value
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let &[_, _, w, h] = nums.as_slice() else {
        return None;
    };
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

/// Deeper nesting than this is left out (merman's own cap is 256).
const MAX_DEPTH: usize = 200;

fn write_node(node: roxmltree::Node<'_, '_>, out: &mut String, depth: usize) {
    if node.is_text() {
        if let Some(t) = node.text() {
            escape_into(t, out);
        }
        return;
    }
    if !node.is_element() || depth > MAX_DEPTH {
        return;
    }
    let tag = node.tag_name();
    if tag.namespace() != Some(SVG_NS) {
        return;
    }
    let name = tag.name();
    if UNWRAPPED.contains(&name) {
        for child in node.children() {
            write_node(child, out, depth + 1);
        }
        return;
    }
    if name == "style" {
        let css: String = node.children().filter_map(|c| c.text()).collect();
        if css_is_local(&css) {
            out.push_str("<style>");
            escape_into(&css, out);
            out.push_str("</style>");
        }
        return;
    }
    if !ELEMENTS.contains(&name) && !DIAGRAM_ELEMENTS.contains(&name) {
        return;
    }
    out.push('<');
    out.push_str(name);
    write_attributes(node, out, &[]);
    out.push('>');
    for child in node.children() {
        write_node(child, out, depth + 1);
    }
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

/// The attributes of `node` the allowlist keeps, but those in `skip`.
fn write_attributes(node: roxmltree::Node<'_, '_>, out: &mut String, skip: &[&str]) {
    for a in node.attributes() {
        let (ns, name, value) = (a.namespace(), a.name(), a.value());
        match ns {
            None if skip.contains(&name) => {}
            // References within the file only, written as SVG 2's href.
            None | Some(XLINK_NS) if name == "href" => {
                if value.starts_with('#') && !value.contains(['(', ':']) {
                    push_attr(out, "href", value);
                }
            }
            Some(XML_NS) if name == "space" => push_attr(out, "xml:space", value),
            None if name == "style" => {
                if css_is_local(value) {
                    push_attr(out, "style", value);
                }
            }
            None if (ATTRIBUTES.contains(&name) || DIAGRAM_ATTRIBUTES.contains(&name))
                && local_refs_only(value) =>
            {
                push_attr(out, name, value);
            }
            _ => {}
        }
    }
}

fn push_attr(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape_into(value, out);
    out.push('"');
}

/// Escapes text for XML content and double-quoted attribute values.
fn escape_into(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{check_logo, clean_diagram};

    const OK: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" width="24" height="24">
  <title>Acme</title>
  <defs><linearGradient id="g"><stop offset="0" stop-color="#f00"/></linearGradient></defs>
  <g fill="url(#g)"><path d="M0 0h24v24H0z"/><circle cx="12" cy="12" r="4"/></g>
  <use xlink:href="#g"/><use href="#g"/>
</svg>"##;

    fn wrap(inner: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 1 1">{inner}</svg>"#
        )
    }

    #[test]
    fn plain_drawings_pass() {
        assert_eq!(check_logo(OK.as_bytes()), Ok(()));
        let styled = wrap(r#"<path d="M0 0" style="fill:#123456;stroke:url(#g)"/>"#);
        assert_eq!(check_logo(styled.as_bytes()), Ok(()));
        for bundled in ["logo-light.svg", "logo-dark.svg"] {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/brand/");
            let svg = std::fs::read(format!("{path}{bundled}")).unwrap();
            assert_eq!(check_logo(&svg), Ok(()), "{bundled}");
        }
    }

    #[test]
    fn scripts_handlers_and_outside_references_are_refused() {
        for bad in [
            "<script>alert(1)</script>",
            r#"<path d="M0 0" onload="alert(1)"/>"#,
            r#"<g onclick="alert(1)"/>"#,
            "<style>@import url(https://x.example/a.css)</style>",
            r#"<foreignObject><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject>"#,
            r#"<image href="https://x.example/a.png"/>"#,
            r#"<use href="https://x.example/a.svg#x"/>"#,
            r#"<use xlink:href="data:image/svg+xml,&lt;svg/&gt;"/>"#,
            r#"<a href="javascript:alert(1)"><path d="M0 0"/></a>"#,
            r#"<path d="M0 0" fill="url(https://x.example/#g)"/>"#,
            r#"<path d="M0 0" style="fill:url(https://x.example/#g)"/>"#,
            r#"<path d="M0 0" style="background:u\72l(https://x.example)"/>"#,
            r#"<path d="M0 0" style="@import 'https://x.example'"/>"#,
            r#"<animate attributeName="href" to="javascript:alert(1)"/>"#,
            r#"<set attributeName="onmouseover" to="alert(1)"/>"#,
            r#"<iframe src="https://x.example"/>"#,
            "<?xml-stylesheet href=\"https://x.example/a.css\"?>",
        ] {
            assert!(check_logo(wrap(bad).as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn entities_html_and_garbage_are_refused() {
        for bad in [
            r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg xmlns="http://www.w3.org/2000/svg">&x;</svg>"#,
            "<html><body>x</body></html>",
            "<svg>no namespace</svg>",
            "not xml at all",
            "<svg xmlns=\"http://www.w3.org/2000/svg\">",
        ] {
            assert!(check_logo(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(check_logo(&[0xff, 0xfe, 0x00]).is_err());
    }

    fn diagram(inner: &str) -> String {
        clean_diagram(&format!(
            r#"<svg id="merman" width="100%" style="max-width:10px" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 120.5 40">{inner}</svg>"#
        ))
        .expect("an SVG document")
        .svg
    }

    #[test]
    fn diagrams_keep_their_drawing() {
        let svg = diagram(
            r##"<title>Login</title><desc>Who talks to whom</desc><style>#merman .node rect{fill:#eee;stroke:url(#g)}</style><defs><marker id="m" refX="5" refY="5" markerWidth="8" markerHeight="8" orient="auto"><path d="M0 0L10 5z"/></marker><filter id="f"><feDropShadow dx="1" dy="1" stdDeviation="2" flood-color="#000" flood-opacity="0.2"/></filter></defs><g class="node" filter="url(#f)"><rect x="0" y="0" width="10" height="10" style="fill:#fff"/><path d="M0 0L5 5" marker-end="url(#m)"/><text x="1" y="2" text-anchor="middle" xml:space="preserve">A &amp; &lt;B&gt;</text><use xlink:href="#m"/></g>"##,
        );
        for kept in [
            r#"width="120.5" height="40""#,
            "<style>#merman .node rect{fill:#eee;stroke:url(#g)}</style>",
            r#"<marker id="m" refX="5" refY="5" markerWidth="8" markerHeight="8" orient="auto">"#,
            r##"<feDropShadow dx="1" dy="1" stdDeviation="2" flood-color="#000" flood-opacity="0.2">"##,
            r#"filter="url(#f)""#,
            r#"style="fill:#fff""#,
            r#"marker-end="url(#m)""#,
            r#"xml:space="preserve">A &amp; &lt;B&gt;</text>"#,
            r##"<use href="#m">"##,
        ] {
            assert!(svg.contains(kept), "{kept} in {svg}");
        }
        // The root's own size and style give way to the viewBox's size.
        assert!(!svg.contains("100%") && !svg.contains("max-width"), "{svg}");
        let clean = clean_diagram(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><title>Login</title><desc>Who talks to whom</desc></svg>"#,
        )
        .unwrap();
        assert_eq!(clean.label.as_deref(), Some("Login: Who talks to whom"));
        assert_eq!((clean.width, clean.height), (1.0, 1.0));
    }

    #[test]
    fn diagrams_lose_everything_active_or_outside() {
        for bad in [
            "<script>alert(1)</script>",
            r#"<path d="M0 0" onload="alert(1)"/>"#,
            r#"<g onclick="alert(1)"><path d="M0 0"/></g>"#,
            "<style>@import url(https://x.example/a.css)</style>",
            "<style>@font-face{font-family:x;src:url(https://x.example/f.woff)}</style>",
            "<style>a{background:u\\72l(https://x.example)}</style>",
            "<style>a{background-image:image-set('https://x.example/a.png' 1x)}</style>",
            "<style>a{fill:url(https://x.example/#g)}</style>",
            r#"<foreignObject><div xmlns="http://www.w3.org/1999/xhtml"><img src="https://x.example/a.png"/></div></foreignObject>"#,
            r#"<image href="https://x.example/a.png"/>"#,
            r#"<image href="data:image/png;base64,AAAA"/>"#,
            r#"<use href="https://x.example/a.svg#x"/>"#,
            r#"<use xlink:href="data:image/svg+xml,&lt;svg/&gt;"/>"#,
            r#"<path d="M0 0" fill="url(https://x.example/#g)"/>"#,
            r#"<path d="M0 0" style="fill:url(https://x.example/#g)"/>"#,
            r#"<path d="M0 0" style="background:u\72l(https://x.example)"/>"#,
            r#"<animate attributeName="href" to="javascript:alert(1)"/>"#,
            r#"<set attributeName="onmouseover" to="alert(1)"/>"#,
            r#"<animateMotion dur="1s" path="M0 0L9 9"/>"#,
            r#"<filter><feImage href="https://x.example/a.png"/></filter>"#,
            r#"<iframe src="https://x.example"/>"#,
            r#"<path d="M0 0" data-x="https://x.example"/>"#,
            r#"<path d="M0 0" xlink:arcrole="https://x.example"/>"#,
        ] {
            let svg = diagram(bad);
            for gone in [
                "script",
                "alert",
                "x.example",
                "foreignObject",
                "image",
                "data:",
                "animate",
                "<set",
                "feImage",
                "iframe",
                "@",
                "\\",
                "data-x",
                "arcrole",
            ] {
                assert!(!svg.contains(gone), "{gone} survived {bad}: {svg}");
            }
        }
    }

    #[test]
    fn links_keep_only_their_content() {
        let svg = diagram(
            r#"<a href="javascript:alert(1)" target="_top"><rect width="1" height="1"/><text>Go</text></a>"#,
        );
        assert!(
            svg.contains(r#"<rect width="1" height="1"></rect><text>Go</text>"#),
            "{svg}"
        );
        assert!(!svg.contains("<a") && !svg.contains("javascript") && !svg.contains("_top"));
    }

    #[test]
    fn diagrams_need_an_svg_document_with_a_size() {
        for bad in [
            r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1">&x;</svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg"><rect/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 0 5"/>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 inf 5"/>"#,
            r#"<svg viewBox="0 0 1 1"/>"#,
            r#"<html xmlns="http://www.w3.org/1999/xhtml"/>"#,
            "not xml",
        ] {
            assert!(clean_diagram(bad).is_none(), "{bad}");
        }
    }
}
