// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files that are read in parts: what a CI job has printed or kept, and what
//! belongs to a release.

use std::io::SeekFrom;
use std::ops::Range;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use slath_core::authz::Visibility;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::attachments::disposition;
use crate::error::AppError;

/// How much of a file is read at once.
const CHUNK: usize = 64 * 1024;

/// A file, or the part of it that somebody may see.
pub struct Served {
    /// Nothing if it's empty.
    pub file: Option<File>,
    pub bytes: Range<u64>,
    pub content_type: &'static str,
    /// The name to save it as. Without one, browsers show it.
    pub download: Option<String>,
    /// Of the repository.
    pub visibility: Visibility,
    /// The SHA-256 of the file, if it's known and all of it is served.
    pub digest: Option<String>,
}

impl Served {
    pub async fn respond(self, headers: &HeaderMap) -> Result<Response, AppError> {
        let value = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let tag = self.digest.map(|digest| format!("\"{digest}\""));
        let cache = match self.visibility {
            Visibility::Public => "no-cache",
            _ => "private, no-store",
        };
        if let (Some(tag), Some(known)) = (&tag, value(header::IF_NONE_MATCH))
            && has_tag(known, tag)
        {
            let mut res = StatusCode::NOT_MODIFIED.into_response();
            set(&mut res, header::ETAG, tag)?;
            set(&mut res, header::CACHE_CONTROL, cache)?;
            return Ok(res);
        }
        // Whoever has the first part of another file starts again.
        let is_same = value(header::IF_RANGE).is_none_or(|of| Some(of) == tag.as_deref());
        let range = value(header::RANGE).filter(|_| is_same);
        let size = self.bytes.end - self.bytes.start;
        let (status, part) = match range.map_or(Wanted::All, |range| wanted(range, size)) {
            Wanted::All => (StatusCode::OK, 0..size),
            Wanted::Part(part) => (StatusCode::PARTIAL_CONTENT, part),
            Wanted::Nothing => {
                let status = StatusCode::RANGE_NOT_SATISFIABLE;
                let e = AppError::with_code(
                    status,
                    "range_not_satisfiable",
                    "There’s nothing at that place",
                );
                let mut res = e.into_response();
                set(&mut res, header::CONTENT_RANGE, &format!("bytes */{size}"))?;
                return Ok(res);
            }
        };
        let count = part.end - part.start;
        let body = match self.file {
            Some(mut file) if count > 0 => {
                let from = SeekFrom::Start(self.bytes.start + part.start);
                file.seek(from).await.map_err(|e| AppError::internal(&e))?;
                Body::from_stream(ReaderStream::with_capacity(file.take(count), CHUNK))
            }
            _ => Body::empty(),
        };
        let mut res = (status, body).into_response();
        if status == StatusCode::PARTIAL_CONTENT {
            let place = format!("bytes {}-{}/{size}", part.start, part.end - 1);
            set(&mut res, header::CONTENT_RANGE, &place)?;
        }
        set(&mut res, header::CONTENT_LENGTH, &count.to_string())?;
        if let Some(tag) = &tag {
            set(&mut res, header::ETAG, tag)?;
        }
        for (name, value) in [
            (header::CONTENT_TYPE, self.content_type),
            (header::ACCEPT_RANGES, "bytes"),
            (header::CACHE_CONTROL, cache),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox; default-src 'none'",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ] {
            res.headers_mut()
                .insert(name, HeaderValue::from_static(value));
        }
        if let Some(name) = &self.download
            && let Some(value) = disposition("attachment", name)
        {
            res.headers_mut().insert(header::CONTENT_DISPOSITION, value);
        }
        Ok(res)
    }
}

/// Whether an `If-None-Match` header names this tag.
fn has_tag(known: &str, tag: &str) -> bool {
    let mut known = known.split(',').map(str::trim);
    known.any(|known| known == "*" || known.strip_prefix("W/").unwrap_or(known) == tag)
}

fn set(res: &mut Response, name: header::HeaderName, value: &str) -> Result<(), AppError> {
    let value = HeaderValue::from_str(value).map_err(|e| AppError::internal(&e))?;
    res.headers_mut().insert(name, value);
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    All,
    Part(Range<u64>),
    /// It starts after the end.
    Nothing,
}

/// What a `Range` header asks for. As the standard allows, everything but a
/// single range of bytes is taken as if it weren't there.
fn wanted(range: &str, size: u64) -> Wanted {
    let Some((first, last)) = range
        .strip_prefix("bytes=")
        .and_then(|range| range.trim().split_once('-'))
    else {
        return Wanted::All;
    };
    let number = |text: &str| -> Option<u64> {
        let is_number = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        // One that's too large is after every end.
        is_number.then(|| text.parse().unwrap_or(u64::MAX))
    };
    let part = match (number(first), number(last)) {
        (Some(first), Some(last)) if first <= last => first..last.saturating_add(1).min(size),
        (Some(first), None) if last.is_empty() => first..size,
        (None, Some(count)) if first.is_empty() => size.saturating_sub(count)..size,
        _ => return Wanted::All,
    };
    if part.is_empty() {
        Wanted::Nothing
    } else {
        Wanted::Part(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_one_part_or_ignored() {
        for (range, part) in [
            ("bytes=0-", 0..10),
            ("bytes=4-", 4..10),
            ("bytes=2-4", 2..5),
            ("bytes=9-9", 9..10),
            ("bytes=5-99999999999999999999999", 5..10),
            ("bytes=-3", 7..10),
            ("bytes=-30", 0..10),
        ] {
            assert_eq!(wanted(range, 10), Wanted::Part(part), "{range}");
        }
        for range in [
            "bytes=10-",
            "bytes=10-20",
            "bytes=-0",
            "bytes=99999999999999999999-",
        ] {
            assert_eq!(wanted(range, 10), Wanted::Nothing, "{range}");
        }
        assert_eq!(wanted("bytes=0-", 0), Wanted::Nothing);
        for range in [
            "",
            "bytes",
            "bytes=",
            "bytes=-",
            "bytes=4-2",
            "bytes=a-b",
            "bytes=+1-2",
            "bytes=0-1,3-4",
            "lines=0-1",
        ] {
            assert_eq!(wanted(range, 10), Wanted::All, "{range}");
        }
    }
}
