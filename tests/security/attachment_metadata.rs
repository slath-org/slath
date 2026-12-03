// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Image attachments lose their metadata (SEC-09): a secret in any kind of
//! metadata refuses the upload, everything not needed to show the image is
//! gone from the served bytes, animated images are only downloads, and
//! images over the pixel limit are refused.

use slath_core::secret_scan::samples;
use slath_tests::http::{Client, create_repo, create_token, multipart};
use slath_tests::server::{PASSWORD, TestServer};

fn sample(rule: &str) -> Vec<u8> {
    samples()
        .into_iter()
        .find(|(r, _)| *r == rule)
        .unwrap()
        .1
        .into_bytes()
}

fn encoded(format: image::ImageFormat, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 90]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
    c.extend_from_slice(kind);
    c.extend_from_slice(data);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    c.extend(crc.sum().to_be_bytes());
    c
}

/// A PNG with a chunk after its header, and bytes after its end.
fn png_with(kind: &[u8; 4], data: &[u8], trailing: &[u8]) -> Vec<u8> {
    let clean = encoded(image::ImageFormat::Png, 6, 4);
    let mut v = clean[..33].to_vec();
    v.extend(png_chunk(kind, data));
    v.extend_from_slice(&clean[33..]);
    v.extend_from_slice(trailing);
    v
}

fn jpeg_with(marker: u8, data: &[u8]) -> Vec<u8> {
    let clean = encoded(image::ImageFormat::Jpeg, 6, 4);
    let len = u16::try_from(data.len() + 2).unwrap().to_be_bytes();
    let mut v = clean[..2].to_vec();
    v.extend([0xFF, marker, len[0], len[1]]);
    v.extend_from_slice(data);
    v.extend_from_slice(&clean[2..]);
    v
}

/// A GIF with an extension before its trailer.
fn gif_with(label: u8, data: &[u8]) -> Vec<u8> {
    let clean = encoded(image::ImageFormat::Gif, 6, 4);
    let mut v = clean[..clean.len() - 1].to_vec();
    v.extend([0x21, label]);
    for block in data.chunks(255) {
        v.push(u8::try_from(block.len()).unwrap());
        v.extend_from_slice(block);
    }
    v.extend([0, 0x3B]);
    v
}

fn webp_with(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = encoded(image::ImageFormat::WebP, 6, 4);
    v.extend_from_slice(kind);
    v.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    v.extend_from_slice(data);
    if data.len() % 2 == 1 {
        v.push(0);
    }
    let size = u32::try_from(v.len() - 8).unwrap().to_le_bytes();
    v[4..8].copy_from_slice(&size);
    v
}

/// Every kind of metadata, with `text` in it: (what, file).
fn every_kind(text: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let cat = |a: &[u8], b: &[u8]| [a, b].concat();
    vec![
        ("PNG tEXt", png_with(b"tEXt", &cat(b"Comment\0", text), b"")),
        (
            "PNG zTXt",
            png_with(b"zTXt", &cat(b"Comment\0\0", &zlib(text)), b""),
        ),
        (
            "PNG iTXt",
            png_with(b"iTXt", &cat(b"Comment\0\x01\0en\0\0", &zlib(text)), b""),
        ),
        ("PNG eXIf", png_with(b"eXIf", &cat(b"MM\0*", text), b"")),
        (
            "PNG iCCP name",
            png_with(
                b"iCCP",
                &cat(text.split(|&b| b == b'\n').next().unwrap(), b""),
                b"",
            ),
        ),
        ("JPEG EXIF", jpeg_with(0xE1, &cat(b"Exif\0\0", text))),
        (
            "JPEG XMP",
            jpeg_with(0xE1, &cat(b"http://ns.adobe.com/xap/1.0/\0", text)),
        ),
        ("JPEG comment", jpeg_with(0xFE, text)),
        (
            "JPEG ICC",
            jpeg_with(0xE2, &cat(b"ICC_PROFILE\0\x01\x01", text)),
        ),
        ("GIF comment", gif_with(0xFE, text)),
        (
            "GIF application",
            gif_with(0xFF, &cat(b"XMP DataXMP", text)),
        ),
        ("WebP EXIF", webp_with(b"EXIF", text)),
        ("WebP XMP", webp_with(b"XMP ", text)),
    ]
}

fn upload(c: &mut Client, token: &str, name: &str, data: &[u8]) -> slath_tests::http::Resp {
    let (ct, body) = multipart(&[("file", Some(name), data)]);
    let auth = format!("Bearer {token}");
    c.request(
        "POST",
        "/api/v1/repos/alice/pub/attachments",
        &[("authorization", &auth), ("cookie", "")],
        Some((&ct, body)),
    )
}

fn setup() -> (TestServer, Client, String) {
    let s = TestServer::start_full(&[], "[limits]\nimage_max_pixels = 15000\n");
    s.create_user("alice", PASSWORD, false);
    let mut a = s.login("alice", PASSWORD);
    create_repo(&mut a, "alice", "pub", "public");
    let token = create_token(&mut a, "upload", &["issues:write", "repo:read"]);
    (s, a, token)
}

#[test]
fn conf_sec_09_a_secret_in_any_metadata_refuses_the_upload() {
    let (_s, mut a, token) = setup();
    let secret = sample("github-token");
    for (kind, file) in every_kind(&secret) {
        let r = upload(&mut a, &token, "x.img", &file);
        assert_eq!(r.status, 422, "{kind}: {}", r.body);
        let j = r.json();
        assert_eq!(j["errors"][0]["code"], "secret", "{kind}: {j}");
        let detail = j["errors"][0]["message"].as_str().unwrap();
        assert!(detail.contains("github-token"), "{kind}: {detail}");
        assert!(!r.body.contains("Zq3Rt7Lm"), "{kind}: the secret is echoed");
    }
    // A warn rule's finding is a warning; the upload goes through.
    let file = png_with(
        b"tEXt",
        &[b"Comment\0".as_slice(), &sample("generic-assignment")].concat(),
        b"",
    );
    let r = upload(&mut a, &token, "w.png", &file);
    assert_eq!(r.status, 201, "{}", r.body);
    let w = &r.json()["warnings"][0];
    assert_eq!(w["rule"], "generic-assignment", "{}", r.body);
    assert_eq!(w["place"], "PNG text chunk");
}

#[test]
fn conf_sec_09_other_metadata_is_gone_from_the_served_bytes() {
    let (s, mut a, token) = setup();
    let harmless = b"Camera: Example 1; GPS 48.1371 N 11.5754 E";
    for (kind, file) in every_kind(harmless) {
        if kind == "JPEG ICC" {
            // A color profile is kept; its text is only scanned.
            continue;
        }
        let r = upload(&mut a, &token, "x.img", &file);
        assert_eq!(r.status, 201, "{kind}: {}", r.body);
        let j = r.json();
        assert_eq!(j["warnings"], serde_json::json!([]), "{kind}");
        let got = s.client().get(j["url"].as_str().unwrap());
        assert_eq!(got.status, 200);
        let format = image::guess_format(&file).unwrap();
        assert_eq!(got.bytes, encoded(format, 6, 4), "{kind}");
        assert_eq!(j["size"], got.bytes.len());
    }
    // Unknown chunks and data after the end marker go too.
    let file = png_with(b"prVt", b"private words", b"trailing words");
    let r = upload(&mut a, &token, "p.png", &file);
    let got = s.client().get(r.json()["url"].as_str().unwrap());
    assert_eq!(got.bytes, encoded(image::ImageFormat::Png, 6, 4));
    // A file that only starts like an image is refused.
    let mut broken = encoded(image::ImageFormat::Png, 6, 4);
    broken.truncate(40);
    let r = upload(&mut a, &token, "b.png", &broken);
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.json()["errors"][0]["code"], "image");
}

#[test]
fn conf_sec_09_images_over_the_pixel_limit_are_refused() {
    let (_s, mut a, token) = setup();
    // 200 × 100 = 20,000 pixels, over the test limit of 15,000.
    for format in [
        image::ImageFormat::Png,
        image::ImageFormat::Jpeg,
        image::ImageFormat::Gif,
        image::ImageFormat::WebP,
    ] {
        let r = upload(&mut a, &token, "big", &encoded(format, 200, 100));
        assert_eq!(r.status, 422, "{format:?}: {}", r.body);
        let e = &r.json()["errors"][0];
        assert_eq!(e["code"], "image");
        assert!(e["message"].as_str().unwrap().contains("200×100"));
    }
}

fn animated_gif(frames: usize, side: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
        for i in 0..frames {
            let img =
                image::RgbaImage::from_pixel(side, side, image::Rgba([i as u8 * 30, 0, 0, 255]));
            enc.encode_frame(image::Frame::new(img)).unwrap();
        }
    }
    out
}

fn apng(frames: u32, side: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, side, side);
        enc.set_color(png::ColorType::Rgb);
        enc.set_animated(frames, 0).unwrap();
        let mut w = enc.write_header().unwrap();
        for i in 0..frames {
            w.write_image_data(&vec![i as u8 * 50; (side * side * 3) as usize])
                .unwrap();
        }
        w.finish().unwrap();
    }
    out
}

/// `frames` lossless `side × side` frames at x = `x` on a `side × side`
/// canvas.
fn animated_webp(frames: usize, side: u32, x: u32) -> Vec<u8> {
    let still = encoded(image::ImageFormat::WebP, side, side);
    let vp8l = &still[12..];
    let le24 = |v: u32| v.to_le_bytes()[..3].to_vec();
    let mut anmf = [le24(x / 2), le24(0), le24(side - 1), le24(side - 1)].concat();
    anmf.extend([100, 0, 0, 0]);
    anmf.extend_from_slice(vp8l);
    let chunk = |kind: &[u8; 4], data: &[u8]| {
        let mut c = kind.to_vec();
        c.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
        c.extend_from_slice(data);
        if data.len() % 2 == 1 {
            c.push(0);
        }
        c
    };
    let mut vp8x = vec![0x02, 0, 0, 0];
    vp8x.extend([le24(side - 1), le24(side - 1)].concat());
    let mut body = [chunk(b"VP8X", &vp8x), chunk(b"ANIM", &[0, 0, 0, 0, 0, 0])].concat();
    for _ in 0..frames {
        body.extend(chunk(b"ANMF", &anmf));
    }
    let mut v = b"RIFF".to_vec();
    v.extend(u32::try_from(body.len() + 4).unwrap().to_le_bytes());
    v.extend_from_slice(b"WEBP");
    v.extend(body);
    v
}

#[test]
fn conf_sec_09_animated_images_are_only_downloads() {
    let (s, mut a, token) = setup();
    // Three 50 × 50 frames: 7,500 pixels together, within the limit.
    for (name, file) in [
        ("a.gif", animated_gif(3, 50)),
        ("a.png", apng(3, 50)),
        ("a.webp", animated_webp(3, 50, 0)),
    ] {
        let r = upload(&mut a, &token, name, &file);
        assert_eq!(r.status, 201, "{name}: {}", r.body);
        let j = r.json();
        assert_eq!(j["animated"], true, "{name}");
        let md = j["markdown"].as_str().unwrap();
        assert!(
            md.starts_with("[Animated image (download): "),
            "{name}: {md}"
        );
        let got = s.client().get(j["url"].as_str().unwrap());
        assert_eq!(got.status, 200);
        assert_eq!(got.header("content-type"), Some("application/octet-stream"));
        assert!(
            got.header("content-disposition")
                .unwrap()
                .starts_with("attachment;"),
            "{name}"
        );
    }
    // A still image displays inline.
    let r = upload(&mut a, &token, "s.gif", &animated_gif(1, 100));
    assert_eq!(r.json()["animated"], false);
    assert!(
        r.json()["markdown"]
            .as_str()
            .unwrap()
            .starts_with("![s.gif](")
    );
}

#[test]
fn conf_sec_09_animations_over_the_pixel_limit_together_are_refused() {
    let (_s, mut a, token) = setup();
    // Three 100 × 100 frames: 30,000 pixels together, over the limit of
    // 15,000, though each frame is within it. A client decoding the whole
    // animation would pay for all of them.
    for (name, file) in [
        ("a.gif", animated_gif(3, 100)),
        ("a.png", apng(3, 100)),
        ("a.webp", animated_webp(3, 100, 0)),
    ] {
        let r = upload(&mut a, &token, name, &file);
        assert_eq!(r.status, 422, "{name}: {}", r.body);
        let e = &r.json()["errors"][0];
        assert_eq!(e["code"], "image", "{name}");
        assert!(
            e["message"]
                .as_str()
                .unwrap()
                .contains("frames have 30,000 pixels together; images may have at most 15,000"),
            "{name}: {e}"
        );
    }
    // A frame that doesn't fit its canvas can't be read.
    let r = upload(&mut a, &token, "off.webp", &animated_webp(2, 40, 2));
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.json()["errors"][0]["code"], "image");
}
