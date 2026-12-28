// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What requests bring along: Axum's `Json` and `Query`, whose errors name
//! the member or parameter that is wrong. Without that, a client only learns
//! that something is.

use std::error::Error;

use axum::body::HttpBody;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, OptionalFromRequest, Request};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{AppError, FieldError};

/// A JSON body, of a request or an answer.
pub struct Json<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Json<T> {
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, AppError> {
        let read = <axum::Json<T> as FromRequest<S>>::from_request(req, state).await;
        read.map(|axum::Json(body)| Self(body))
            .map_err(|e| body_error(&e))
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        axum::Json(self.0).into_response()
    }
}

/// A JSON body that may be left out. Many clients say `application/json`
/// with every request, so that alone doesn't make an empty one wrong.
pub struct OptionalJson<T>(pub Option<T>);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for OptionalJson<T> {
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, AppError> {
        if req.body().is_end_stream() {
            return Ok(Self(None));
        }
        let read = <axum::Json<T> as OptionalFromRequest<S>>::from_request(req, state).await;
        read.map(|body| Self(body.map(|axum::Json(body)| body)))
            .map_err(|e| body_error(&e))
    }
}

/// The parameter `field`, which is one of `values` or left out. Another value
/// is an error: the answer would look like the list that was asked for.
pub fn one_of(
    field: &str,
    given: Option<String>,
    values: &[&str],
) -> Result<Option<String>, AppError> {
    match given.filter(|v| !v.is_empty()) {
        Some(v) if !values.contains(&v.as_str()) => {
            let why = format!("Use one of these: {}.", values.join(", "));
            Err(slath_service::ServiceError::invalid(field, "invalid", why).into())
        }
        v => Ok(v),
    }
}

/// The parameters after the `?`.
pub struct Query<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for Query<T> {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        let read = axum::extract::Query::<T>::from_request_parts(parts, state).await;
        read.map(|axum::extract::Query(query)| Self(query))
            .map_err(|e| query_error(&e))
    }
}

fn body_error(e: &JsonRejection) -> AppError {
    match e {
        JsonRejection::JsonDataError(e) => AppError::validation(
            at::<serde_json::Error>(e)
                .map(|(path, why)| member_error(&path, &why, "body"))
                .into_iter()
                .collect(),
        ),
        JsonRejection::JsonSyntaxError(e) => {
            // Of what follows the value, Axum passes on the plain error.
            let after = || cause::<serde_json::Error>(e).map(ToString::to_string);
            let why = at::<serde_json::Error>(e)
                .map(|(_, why)| why)
                .or_else(after);
            let why = why.map_or_else(String::new, |why| format!(": {why}"));
            AppError::bad_request(format!("The body isn't valid JSON{why}."))
        }
        JsonRejection::MissingJsonContentType(_) => AppError::from_status(e.status())
            .detail("Send the body with \"Content-Type: application/json\"."),
        _ => AppError::from_status(e.status()),
    }
}

fn query_error(e: &QueryRejection) -> AppError {
    let mut error = AppError::bad_request("A parameter after the \"?\" can't be used.");
    if let Some((path, why)) = at::<serde::de::value::Error>(e) {
        error.0.errors = vec![member_error(&path, &why, "query")];
    }
    error
}

/// The first cause of a type.
fn cause<'a, T: Error + 'static>(e: &'a (dyn Error + 'static)) -> Option<&'a T> {
    std::iter::successors(Some(e), |&e| e.source()).find_map(|e| e.downcast_ref())
}

/// Where reading stopped, and why.
fn at<T: Error + 'static>(e: &(dyn Error + 'static)) -> Option<(String, String)> {
    let e = cause::<serde_path_to_error::Error<T>>(e)?;
    Some((e.path().to_string(), e.inner().to_string()))
}

/// Which member is wrong, and what it has to be. Never what it was: it may
/// be a secret in the wrong place.
pub(crate) fn member_error(path: &str, why: &str, whole: &str) -> FieldError {
    // Serde JSON adds where in the text it was.
    let why = why.rsplit_once(" at line ").map_or(why, |(why, _)| why);
    let (path, named) = match path {
        "." | "" => (None, None),
        path => (Some(path), path.rsplit('.').next()),
    };
    let quoted = |begin: &str| Some(why.strip_prefix(begin)?.split_once('`')?.0);
    let inside = |name: &str| match path {
        Some(path) if named != Some(name) => format!("{path}.{name}"),
        Some(path) => path.to_owned(),
        None => name.to_owned(),
    };
    if let Some(name) = quoted("missing field `") {
        return wrong(&inside(name), "required", "This is required.");
    }
    if let Some(name) = quoted("unknown field `") {
        let known = why.split_once("`, expected ").map(|(_, known)| known);
        let known = known.map(|known| known.trim_start_matches("one of "));
        let known = known.map_or_else(String::new, |known| format!(" Known here: {known}."));
        let says = format!("This is an unknown field `{name}`.{known}");
        return wrong(&inside(name), "invalid", &says);
    }
    let says = match why.split_once(", expected ") {
        Some((_, wanted)) => format!("Expected {}.", plain(wanted)),
        None => format!("This can't be used: {why}."),
    };
    wrong(path.unwrap_or(whole), "invalid", &says)
}

fn wrong(field: &str, code: &str, message: &str) -> FieldError {
    FieldError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

/// Rust's names of types in words that mean something to a client.
fn plain(wanted: &str) -> &str {
    const WHOLE: [&str; 10] = [
        "i8", "i16", "i32", "i64", "isize", "u8", "u16", "u32", "u64", "usize",
    ];
    match wanted {
        "f32" | "f64" => "a number",
        "a sequence" => "a list",
        "a map" => "an object",
        w if WHOLE.contains(&w) => "a whole number",
        w if w.starts_with("struct ") => "an object",
        w => w,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Part {
        key: String,
        days: Option<u16>,
    }

    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Body {
        name: String,
        parts: Option<Vec<Part>>,
    }

    fn body(text: &str) -> AppError {
        match axum::Json::<Body>::from_bytes(text.as_bytes()) {
            Ok(_) => panic!("read {text}"),
            Err(e) => body_error(&e),
        }
    }

    #[test]
    fn a_wrong_member_is_named_without_its_value() {
        for (text, field, code, says) in [
            ("{}", "name", "required", "This is required."),
            (r#"{"name":5}"#, "name", "invalid", "Expected a string."),
            ("[]", "body", "invalid", "Expected an object."),
            ("7", "body", "invalid", "Expected an object."),
            (
                r#"{"name":"a","parts":"hunter2"}"#,
                "parts",
                "invalid",
                "Expected a list.",
            ),
            (
                r#"{"name":"a","parts":[{"key":"a"},{"days":1}]}"#,
                "parts[1].key",
                "required",
                "This is required.",
            ),
            (
                r#"{"name":"a","parts":[{"key":"a","days":-1}]}"#,
                "parts[0].days",
                "invalid",
                "Expected a whole number.",
            ),
            (
                r#"{"name":"a","parts":[{"key":"a","day":1}]}"#,
                "parts[0].day",
                "invalid",
                "This is an unknown field `day`. Known here: `key` or `days`.",
            ),
        ] {
            let e = body(text);
            assert_eq!(e.status(), 422, "{text}");
            let errors = e.0.errors.iter();
            let errors = errors.map(|e| (e.field.as_str(), e.code.as_str(), e.message.as_str()));
            assert_eq!(errors.collect::<Vec<_>>(), [(field, code, says)], "{text}");
        }
    }

    #[test]
    fn a_body_that_is_no_json_says_where_it_breaks() {
        for (text, place) in [
            ("{\"name\": }", "line 1 column 10"),
            ("{\"name\": \"a\"} b", "line 1 column 15"),
        ] {
            let e = body(text);
            assert_eq!((e.status().as_u16(), e.code()), (400, "bad_request"));
            let says = e.0.detail.unwrap();
            assert!(says.contains(place), "{says}");
        }
    }

    #[test]
    fn a_wrong_parameter_is_named() {
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct Page {
            limit: Option<u32>,
        }
        let uri = "/items?limit=many".parse().unwrap();
        let Err(e) = axum::extract::Query::<Page>::try_from_uri(&uri) else {
            panic!("read it");
        };
        let e = query_error(&e);
        assert_eq!((e.status().as_u16(), e.code()), (400, "bad_request"));
        assert_eq!(e.0.errors[0].field, "limit");
        assert_eq!(e.0.errors[0].code, "invalid");
        assert!(!e.0.errors[0].message.contains("many"), "{e:?}");
    }
}
