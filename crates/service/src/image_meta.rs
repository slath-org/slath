// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Metadata in uploaded images: what to scan for secrets, and the image
//! without it.
//!
//! Removal works by an allowlist per container: the parts needed to show
//! the image are copied as they are, everything else is dropped, including
//! unknown chunks and bytes after the end marker. Pixels are never decoded
//! or encoded here, so the image data keeps its bytes. What is dropped, and
//! the text inside a kept color profile, is handed back for scanning.
//!
//! Animation is read from the container alone (a GIF with more than one
//! image, a PNG with `acTL`, a WebP with the animation flag or `ANIM`), so
//! no frame is decoded to find it. An animated image keeps its animation
//! chunks; it is offered as a download only.

use std::io::Read;

/// The most decompressed bytes read from one compressed chunk.
const MAX_INFLATE: u64 = 4 * 1024 * 1024;

/// An image container Slath shows inline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Gif,
    WebP,
}

impl Format {
    /// The format of a file, by its first bytes.
    #[must_use]
    pub fn detect(head: &[u8]) -> Option<Self> {
        if head.starts_with(PNG_SIG) {
            Some(Self::Png)
        } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
            Some(Self::WebP)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
        }
    }
}

/// Text found in an image's metadata, with where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// Where the text was, for people: "EXIF", "PNG text chunk", ….
    pub place: &'static str,
    pub text: Vec<u8>,
}

/// An image with its metadata removed.
#[derive(Debug)]
pub struct Stripped {
    pub format: Format,
    /// The dimensions the container declares (the first image's for GIF
    /// when it's larger than the screen).
    pub width: u32,
    pub height: u32,
    pub animated: bool,
    /// The image without metadata.
    pub bytes: Vec<u8>,
    /// The removed metadata and the text of kept color profiles.
    pub metadata: Vec<Metadata>,
}

/// The file starts like an image but isn't a well-formed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the image is malformed")]
pub struct Malformed;

type R<T> = std::result::Result<T, Malformed>;

/// Removes the metadata of an image (`None` for a file that isn't a PNG,
/// JPEG, GIF, or WebP image).
pub fn strip(data: &[u8]) -> R<Option<Stripped>> {
    let Some(format) = Format::detect(data) else {
        return Ok(None);
    };
    let s = match format {
        Format::Png => png(data)?,
        Format::Jpeg => jpeg(data)?,
        Format::Gif => gif(data)?,
        Format::WebP => webp(data)?,
    };
    if s.width == 0 || s.height == 0 {
        return Err(Malformed);
    }
    Ok(Some(s))
}

fn get(data: &[u8], at: usize, n: usize) -> R<&[u8]> {
    data.get(at..at.checked_add(n).ok_or(Malformed)?)
        .ok_or(Malformed)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn le16(b: &[u8]) -> u32 {
    u32::from(u16::from_le_bytes([b[0], b[1]]))
}

fn be16(b: &[u8]) -> u32 {
    u32::from(u16::from_be_bytes([b[0], b[1]]))
}

/// zlib data, decompressed up to [`MAX_INFLATE`] bytes; `None` when it is
/// broken or longer.
fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(MAX_INFLATE + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() as u64 <= MAX_INFLATE).then_some(out)
}

/// The text a color profile can carry: its bytes as they are (ASCII
/// `text` and `desc` tags), then its UTF-16 runs (`mluc` tags) as ASCII.
fn icc_text(profile: &[u8]) -> Vec<u8> {
    let mut out = profile.to_vec();
    for start in 0..2 {
        out.push(b'\n');
        for pair in profile.get(start..).unwrap_or(&[]).as_chunks::<2>().0 {
            match *pair {
                [0, c] if c.is_ascii_graphic() || c == b' ' => out.push(c),
                _ => {
                    if out.last() != Some(&b'\n') {
                        out.push(b'\n');
                    }
                }
            }
        }
    }
    out
}

const PNG_SIG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn png(data: &[u8]) -> R<Stripped> {
    // Every chunk up to IEND: (type, data, the whole chunk).
    let mut chunks: Vec<([u8; 4], &[u8], &[u8])> = Vec::new();
    let mut at = PNG_SIG.len();
    loop {
        let len = be32(get(data, at, 4)?) as usize;
        let kind: [u8; 4] = get(data, at + 4, 4)?.try_into().map_err(|_| Malformed)?;
        let whole = get(data, at, len.checked_add(12).ok_or(Malformed)?)?;
        chunks.push((kind, &whole[8..8 + len], whole));
        at += whole.len();
        if &kind == b"IEND" {
            break;
        }
    }
    let ihdr = match chunks.first() {
        Some((k, d, _)) if k == b"IHDR" && d.len() == 13 => *d,
        _ => return Err(Malformed),
    };
    let animated = chunks.iter().any(|(k, ..)| k == b"acTL");
    let mut out = PNG_SIG.to_vec();
    let mut metadata = Vec::new();
    for (kind, body, whole) in chunks {
        let keep = match &kind {
            b"IHDR" | b"PLTE" | b"IDAT" | b"IEND" | b"tRNS" | b"gAMA" | b"cHRM" | b"sRGB"
            | b"sBIT" | b"pHYs" => true,
            b"acTL" | b"fcTL" | b"fdAT" => animated,
            b"iCCP" => {
                // A profile name, a zero, the method, the profile. A profile
                // that can't be read is dropped like other metadata.
                let name_end = body.iter().position(|&b| b == 0);
                let profile = name_end.and_then(|n| inflate(body.get(n + 2..)?));
                match (name_end, profile) {
                    (Some(n), Some(p)) => {
                        let mut text = body[..n].to_vec();
                        text.push(b'\n');
                        text.extend(icc_text(&p));
                        metadata.push(Metadata {
                            place: "PNG color profile",
                            text,
                        });
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if keep {
            out.extend_from_slice(whole);
            continue;
        }
        let place = match &kind {
            b"tEXt" | b"zTXt" | b"iTXt" => "PNG text chunk",
            b"eXIf" => "EXIF",
            b"iCCP" => "PNG color profile",
            _ => "PNG chunk",
        };
        let mut text = body.to_vec();
        // Compressed text: zTXt after keyword, zero, and method; iTXt when
        // its compression flag is set, after the language and the
        // translated keyword.
        let packed = match &kind {
            b"zTXt" => body
                .iter()
                .position(|&b| b == 0)
                .and_then(|n| body.get(n + 2..)),
            b"iTXt" => itxt_compressed(body),
            _ => None,
        };
        if let Some(t) = packed.and_then(inflate) {
            text.push(b'\n');
            text.extend(t);
        }
        metadata.push(Metadata { place, text });
    }
    Ok(Stripped {
        format: Format::Png,
        width: be32(&ihdr[0..4]),
        height: be32(&ihdr[4..8]),
        animated,
        bytes: out,
        metadata,
    })
}

/// The compressed text of an iTXt chunk, if it is compressed.
fn itxt_compressed(body: &[u8]) -> Option<&[u8]> {
    let k = body.iter().position(|&b| b == 0)?;
    if *body.get(k + 1)? != 1 {
        return None;
    }
    let rest = body.get(k + 3..)?;
    let lang = rest.iter().position(|&b| b == 0)?;
    let rest = rest.get(lang + 1..)?;
    let tk = rest.iter().position(|&b| b == 0)?;
    rest.get(tk + 1..)
}

fn jpeg(data: &[u8]) -> R<Stripped> {
    let mut out = vec![0xFF, 0xD8];
    let mut metadata = Vec::new();
    let mut icc = Vec::new();
    let mut dims = None;
    let mut at = 2;
    loop {
        if get(data, at, 1)? != [0xFF] {
            return Err(Malformed);
        }
        // Fill bytes before a marker.
        while get(data, at + 1, 1)? == [0xFF] {
            at += 1;
        }
        let marker = get(data, at + 1, 1)?[0];
        match marker {
            0xD9 => {
                out.extend_from_slice(&[0xFF, 0xD9]);
                break;
            }
            0x01 | 0xD0..=0xD7 => {
                out.extend_from_slice(&[0xFF, marker]);
                at += 2;
                continue;
            }
            0x00 | 0xD8 => return Err(Malformed),
            _ => {}
        }
        let len = be16(get(data, at + 2, 2)?) as usize;
        if len < 2 {
            return Err(Malformed);
        }
        let seg = get(data, at, len + 2)?;
        let body = &seg[4..];
        at += seg.len();
        let keep = match marker {
            // Frames (C4 and CC are tables, C8 is reserved).
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let b = get(body, 1, 4)?;
                dims.get_or_insert((be16(&b[2..4]), be16(&b[0..2])));
                true
            }
            0xC4 | 0xCC | 0xDB | 0xDD | 0xDA => true,
            0xE0 => body.starts_with(b"JFIF\0"),
            0xE2 if body.starts_with(b"ICC_PROFILE\0") => {
                icc.extend_from_slice(body.get(14..).unwrap_or(&[]));
                true
            }
            0xEE => body.starts_with(b"Adobe"),
            _ => false,
        };
        if keep {
            out.extend_from_slice(seg);
        } else {
            let place = match marker {
                0xE1 if body.starts_with(b"Exif\0") => "EXIF",
                0xE1 => "XMP",
                0xFE => "JPEG comment",
                _ => "JPEG segment",
            };
            metadata.push(Metadata {
                place,
                text: body.to_vec(),
            });
        }
        if marker == 0xDA {
            // Entropy-coded data runs to the next marker that isn't a
            // stuffed zero or a restart.
            let start = at;
            loop {
                let b = get(data, at, 2)?;
                if b[0] == 0xFF && b[1] != 0x00 && !(0xD0..=0xD7).contains(&b[1]) {
                    break;
                }
                at += 1;
            }
            out.extend_from_slice(&data[start..at]);
        }
    }
    if !icc.is_empty() {
        metadata.push(Metadata {
            place: "JPEG color profile",
            text: icc_text(&icc),
        });
    }
    let (width, height) = dims.ok_or(Malformed)?;
    Ok(Stripped {
        format: Format::Jpeg,
        width,
        height,
        animated: false,
        bytes: out,
        metadata,
    })
}

/// GIF data sub-blocks from `at`: their end, after the terminator.
fn gif_blocks(data: &[u8], mut at: usize, text: Option<&mut Vec<u8>>) -> R<usize> {
    let mut text = text;
    loop {
        let n = get(data, at, 1)?[0] as usize;
        at += 1;
        if n == 0 {
            return Ok(at);
        }
        let block = get(data, at, n)?;
        if let Some(t) = text.as_deref_mut() {
            t.extend_from_slice(block);
        }
        at += n;
    }
}

fn gif(data: &[u8]) -> R<Stripped> {
    let screen = get(data, 6, 7)?;
    let mut at = 13;
    if screen[4] & 0x80 != 0 {
        at += 3 << ((screen[4] & 7) + 1);
    }
    let mut out = get(data, 0, at)?.to_vec();
    let mut metadata = Vec::new();
    let (mut width, mut height) = (le16(&screen[0..2]), le16(&screen[2..4]));
    let mut images = 0;
    loop {
        match get(data, at, 1)?[0] {
            0x3B => {
                out.push(0x3B);
                break;
            }
            0x2C => {
                let desc = get(data, at + 1, 9)?;
                if images == 0 {
                    width = width.max(le16(&desc[4..6]));
                    height = height.max(le16(&desc[6..8]));
                }
                images += 1;
                let mut end = at + 10;
                if desc[8] & 0x80 != 0 {
                    end += 3 << ((desc[8] & 7) + 1);
                }
                // The LZW code size, then the data.
                end = gif_blocks(data, end + 1, None)?;
                out.extend_from_slice(get(data, at, end - at)?);
                at = end;
            }
            0x21 => {
                let label = get(data, at + 1, 1)?[0];
                let mut text = Vec::new();
                let end = gif_blocks(data, at + 2, Some(&mut text))?;
                if label == 0xF9 {
                    out.extend_from_slice(&data[at..end]);
                } else {
                    let place = match label {
                        0xFE => "GIF comment",
                        0xFF => "GIF application extension",
                        _ => "GIF extension",
                    };
                    metadata.push(Metadata { place, text });
                }
                at = end;
            }
            _ => return Err(Malformed),
        }
    }
    if images == 0 {
        return Err(Malformed);
    }
    Ok(Stripped {
        format: Format::Gif,
        width,
        height,
        animated: images > 1,
        bytes: out,
        metadata,
    })
}

fn webp(data: &[u8]) -> R<Stripped> {
    let riff = le32(get(data, 4, 4)?) as usize;
    let data = get(data, 0, riff.checked_add(8).ok_or(Malformed)?)?;
    let mut chunks: Vec<([u8; 4], &[u8], &[u8])> = Vec::new();
    let mut at = 12;
    while at < data.len() {
        let kind: [u8; 4] = get(data, at, 4)?.try_into().map_err(|_| Malformed)?;
        let len = le32(get(data, at + 4, 4)?) as usize;
        let padded = len.checked_add(len & 1).ok_or(Malformed)?;
        // A missing pad byte at the very end is common; accept it.
        let take = padded.min(data.len().saturating_sub(at + 8)).max(len);
        let whole = get(data, at, 8 + take)?;
        chunks.push((kind, &whole[8..8 + len], whole));
        at += whole.len();
    }
    let vp8x = chunks.iter().find(|(k, ..)| k == b"VP8X").map(|c| c.1);
    let animated = vp8x.is_some_and(|d| d.first().is_some_and(|f| f & 0x02 != 0))
        || chunks.iter().any(|(k, ..)| k == b"ANIM");
    let mut body = Vec::new();
    let mut metadata = Vec::new();
    let mut dims = None;
    for (kind, d, whole) in chunks {
        match &kind {
            b"VP8X" => {
                let d = get(d, 0, 10)?;
                dims = Some((le24(&d[4..7]) + 1, le24(&d[7..10]) + 1));
                let mut c = whole.to_vec();
                // Clear the EXIF and XMP flags; nothing else changes.
                c[8] &= !0x0C;
                body.extend(c);
            }
            b"VP8 " => {
                let f = get(d, 3, 7)?;
                if f[..3] != [0x9D, 0x01, 0x2A] {
                    return Err(Malformed);
                }
                dims.get_or_insert((le16(&f[3..5]) & 0x3FFF, le16(&f[5..7]) & 0x3FFF));
                body.extend_from_slice(whole);
            }
            b"VP8L" => {
                let f = get(d, 0, 5)?;
                if f[0] != 0x2F {
                    return Err(Malformed);
                }
                let bits = le32(&f[1..5]);
                dims.get_or_insert(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1));
                body.extend_from_slice(whole);
            }
            b"ALPH" => body.extend_from_slice(whole),
            b"ANIM" | b"ANMF" if animated => body.extend_from_slice(whole),
            b"ICCP" => {
                metadata.push(Metadata {
                    place: "WebP color profile",
                    text: icc_text(d),
                });
                body.extend_from_slice(whole);
            }
            _ => metadata.push(Metadata {
                place: match &kind {
                    b"EXIF" => "EXIF",
                    b"XMP " => "XMP",
                    _ => "WebP chunk",
                },
                text: d.to_vec(),
            }),
        }
    }
    let (width, height) = dims.ok_or(Malformed)?;
    let mut out = b"RIFF".to_vec();
    out.extend(
        u32::try_from(body.len() + 4)
            .map_err(|_| Malformed)?
            .to_le_bytes(),
    );
    out.extend_from_slice(b"WEBP");
    out.extend(body);
    Ok(Stripped {
        format: Format::WebP,
        width,
        height,
        animated,
        bytes: out,
        metadata,
    })
}

fn le24(b: &[u8]) -> u32 {
    u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        // The CRC isn't checked here; the decoder in the upload path does.
        c.extend_from_slice(&[0; 4]);
        c
    }

    fn png_with(extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut ihdr = 3u32.to_be_bytes().to_vec();
        ihdr.extend(2u32.to_be_bytes());
        ihdr.extend([8, 6, 0, 0, 0]);
        let mut v = PNG_SIG.to_vec();
        v.extend(png_chunk(b"IHDR", &ihdr));
        for (k, d) in extra {
            v.extend(png_chunk(k, d));
        }
        v.extend(png_chunk(b"IDAT", b"pixels"));
        v.extend(png_chunk(b"IEND", b""));
        v
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn all_text(s: &Stripped) -> Vec<u8> {
        s.metadata.iter().flat_map(|m| m.text.clone()).collect()
    }

    #[test]
    fn png_keeps_the_allowlist_and_drops_the_rest() {
        let mut ztxt = b"Comment\0\0".to_vec();
        ztxt.extend(zlib(b"zipped words"));
        let mut file = png_with(&[
            (b"gAMA", b"\0\0\xb1\x8f"),
            (b"tEXt", b"Author\0plain words"),
            (b"zTXt", &ztxt),
            (b"eXIf", b"MM\0*exif words"),
            (b"abCd", b"unknown words"),
        ]);
        file.extend_from_slice(b"trailing words");
        let s = strip(&file).unwrap().unwrap();
        assert_eq!(
            (s.format, s.width, s.height, s.animated),
            (Format::Png, 3, 2, false)
        );
        assert_eq!(s.bytes, png_with(&[(b"gAMA", b"\0\0\xb1\x8f")]));
        let text = String::from_utf8_lossy(&all_text(&s)).into_owned();
        for w in ["plain words", "zipped words", "exif words", "unknown words"] {
            assert!(text.contains(w), "{w} in {text}");
        }
    }

    #[test]
    fn png_color_profiles_are_kept_and_their_text_scanned() {
        let mut profile = b"\0\0\0\0mntr".to_vec();
        profile.extend([0, b'h', 0, b'i', 0, b'!']);
        let mut iccp = b"my profile\0\0".to_vec();
        iccp.extend(zlib(&profile));
        let file = png_with(&[(b"iCCP", &iccp)]);
        let s = strip(&file).unwrap().unwrap();
        assert_eq!(s.bytes, file);
        let text = String::from_utf8_lossy(&all_text(&s)).into_owned();
        assert!(
            text.contains("my profile") && text.contains("hi!"),
            "{text}"
        );
        // A profile that can't be read goes.
        let broken = png_with(&[(b"iCCP", b"name\0\0not zlib")]);
        assert_eq!(strip(&broken).unwrap().unwrap().bytes, png_with(&[]));
    }

    #[test]
    fn apng_is_animated_and_keeps_its_frames() {
        let file = png_with(&[(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]), (b"fcTL", &[0; 26])]);
        let s = strip(&file).unwrap().unwrap();
        assert!(s.animated);
        assert_eq!(s.bytes, file);
    }

    #[test]
    fn truncated_and_unknown_files() {
        assert!(strip(b"plain text").unwrap().is_none());
        assert_eq!(strip(&png_with(&[])[..20]).unwrap_err(), Malformed);
        assert_eq!(strip(b"\xff\xd8\xff").unwrap_err(), Malformed);
        assert_eq!(strip(b"GIF89a").unwrap_err(), Malformed);
        assert_eq!(strip(b"RIFF\x04\0\0\0WEBP").unwrap_err(), Malformed);
    }

    fn jpeg_seg(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend(((body.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn jpeg_keeps_frames_tables_and_scans() {
        let jfif = jpeg_seg(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let dqt = jpeg_seg(0xDB, &[0; 65]);
        let sof = jpeg_seg(0xC0, &[8, 0, 2, 0, 3, 1, 1, 0x11, 0]);
        let mut icc = b"ICC_PROFILE\0\x01\x01".to_vec();
        icc.extend([0, b'c', 0, b'p']);
        let icc = jpeg_seg(0xE2, &icc);
        let sos = jpeg_seg(0xDA, &[1, 1, 0, 0, 0x3F, 0]);
        let entropy = [0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56];
        let mut keep = vec![0xFF, 0xD8];
        for s in [&jfif, &dqt, &icc, &sof, &sos] {
            keep.extend_from_slice(s);
        }
        keep.extend(entropy);
        keep.extend([0xFF, 0xD9]);

        let mut file = vec![0xFF, 0xD8];
        file.extend(&jfif);
        file.extend(jpeg_seg(0xE1, b"Exif\0\0exif words"));
        file.extend(jpeg_seg(0xE1, b"http://ns.adobe.com/xap/1.0/\0xmp words"));
        file.extend(&dqt);
        file.extend(&icc);
        file.extend(jpeg_seg(0xFE, b"comment words"));
        file.extend(jpeg_seg(0xED, b"Photoshop words"));
        file.extend(&sof);
        file.extend(&sos);
        file.extend(entropy);
        file.extend([0xFF, 0xD9]);
        file.extend(b"trailing words");
        let s = strip(&file).unwrap().unwrap();
        assert_eq!((s.width, s.height, s.animated), (3, 2, false));
        assert_eq!(s.bytes, keep);
        let text = String::from_utf8_lossy(&all_text(&s)).into_owned();
        for w in [
            "exif words",
            "xmp words",
            "comment words",
            "Photoshop words",
            "cp",
        ] {
            assert!(text.contains(w), "{w} in {text}");
        }
        assert!(
            s.metadata.iter().any(|m| m.place == "XMP")
                && s.metadata.iter().any(|m| m.place == "EXIF")
        );
    }

    fn gif_with(comment: bool, frames: usize) -> (Vec<u8>, Vec<u8>) {
        let head = b"GIF89a\x03\x00\x02\x00\x80\x00\x00\0\0\0\xff\xff\xff".to_vec();
        let gce = b"\x21\xf9\x04\x00\x00\x00\x00\x00".to_vec();
        let image = b"\x2c\0\0\0\0\x03\x00\x02\x00\x00\x02\x02\x44\x01\x00".to_vec();
        let (mut file, mut keep) = (head.clone(), head);
        file.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00");
        if comment {
            file.extend(b"\x21\xfe\x0dcomment words\x00");
        }
        for _ in 0..frames {
            file.extend(&gce);
            file.extend(&image);
            keep.extend(&gce);
            keep.extend(&image);
        }
        file.extend(b"\x3btrailing words");
        keep.push(0x3B);
        (file, keep)
    }

    #[test]
    fn gif_drops_comments_and_application_extensions() {
        let (file, keep) = gif_with(true, 1);
        let s = strip(&file).unwrap().unwrap();
        assert_eq!((s.width, s.height, s.animated), (3, 2, false));
        assert_eq!(s.bytes, keep);
        let places: Vec<_> = s.metadata.iter().map(|m| m.place).collect();
        assert_eq!(places, ["GIF application extension", "GIF comment"]);
        assert_eq!(s.metadata[1].text, b"comment words");
    }

    #[test]
    fn gif_with_many_frames_is_animated() {
        let (file, keep) = gif_with(false, 3);
        let s = strip(&file).unwrap().unwrap();
        assert!(s.animated);
        assert_eq!(s.bytes, keep);
    }

    fn webp_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut v = kind.to_vec();
        v.extend((data.len() as u32).to_le_bytes());
        v.extend_from_slice(data);
        if data.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = chunks.concat();
        let mut v = b"RIFF".to_vec();
        v.extend(((body.len() + 4) as u32).to_le_bytes());
        v.extend(b"WEBP");
        v.extend(body);
        v
    }

    #[test]
    fn webp_clears_metadata_flags_and_chunks() {
        let mut x = vec![0x2C, 0, 0, 0];
        x.extend([2, 0, 0, 1, 0, 0]);
        let vp8l = webp_chunk(b"VP8L", &[0x2F, 2, 0x40, 0, 0, 1]);
        let iccp = webp_chunk(b"ICCP", b"profile words");
        let file = riff(&[
            webp_chunk(b"VP8X", &x),
            iccp.clone(),
            vp8l.clone(),
            webp_chunk(b"EXIF", b"exif words"),
            webp_chunk(b"XMP ", b"xmp words"),
        ]);
        let mut cleared = x.clone();
        cleared[0] = 0x20;
        let s = strip(&file).unwrap().unwrap();
        assert_eq!((s.width, s.height, s.animated), (3, 2, false));
        assert_eq!(s.bytes, riff(&[webp_chunk(b"VP8X", &cleared), iccp, vp8l]));
        let places: Vec<_> = s.metadata.iter().map(|m| m.place).collect();
        assert_eq!(places, ["WebP color profile", "EXIF", "XMP"]);
    }

    #[test]
    fn webp_animation_is_found_from_the_flag_or_chunk() {
        let mut x = vec![0x02, 0, 0, 0];
        x.extend([2, 0, 0, 1, 0, 0]);
        let anim = webp_chunk(b"ANIM", &[0; 6]);
        let frame = webp_chunk(b"ANMF", &[0; 16]);
        let file = riff(&[webp_chunk(b"VP8X", &x), anim, frame]);
        let s = strip(&file).unwrap().unwrap();
        assert!(s.animated);
        assert_eq!(s.bytes, file);
    }

    #[test]
    fn data_after_the_riff_size_is_dropped() {
        let vp8l = webp_chunk(b"VP8L", &[0x2F, 2, 0x40, 0, 0, 1]);
        let mut file = riff(std::slice::from_ref(&vp8l));
        let clean = file.clone();
        file.extend(b"trailing words");
        assert_eq!(strip(&file).unwrap().unwrap().bytes, clean);
    }

    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(5, 4, |x, y| {
            image::Rgba([x as u8 * 40, y as u8 * 60, 9, 255])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        let img = if format == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(img).to_rgb8())
        } else {
            image::DynamicImage::ImageRgba8(img)
        };
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn real_images_decode_the_same_after_stripping() {
        use image::ImageFormat as F;
        for format in [F::Png, F::Jpeg, F::Gif, F::WebP] {
            let file = encoded(format);
            let s = strip(&file).unwrap().unwrap();
            assert_eq!((s.width, s.height, s.animated), (5, 4, false), "{format:?}");
            let a = image::load_from_memory_with_format(&file, format).unwrap();
            let b = image::load_from_memory_with_format(&s.bytes, format).unwrap();
            assert_eq!(a.to_rgba8(), b.to_rgba8(), "{format:?}");
        }
    }

    #[test]
    fn truncated_images_never_panic() {
        use image::ImageFormat as F;
        for format in [F::Png, F::Jpeg, F::Gif, F::WebP] {
            let file = encoded(format);
            for n in 0..file.len() {
                let _ = strip(&file[..n]);
                let mut flipped = file.clone();
                flipped[n] ^= 0xA5;
                let _ = strip(&flipped);
            }
        }
    }
}
