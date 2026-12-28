// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attachments: upload (API with a token, pages with the session and the
//! CSRF header) and serving with the raw-content headers, plus uploaded
//! avatars.

use axum::body::Body;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::Serialize;
use slath_core::authz::Subject;
use slath_db::blobs::Attachment;
use slath_db::reports::File as ReportFile;
use slath_service::attachments::{AttachmentBytes, MetadataWarning, attachment_path};
use slath_service::blobs::{Staged, WriteError};
use utoipa::ToSchema;

use crate::AppState;
use crate::api::ApiUser;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// An uploaded attachment.
#[derive(Serialize, ToSchema)]
pub struct AttachmentJson {
    pub id: String,
    pub filename: String,
    /// The detected type: an image type, or `application/octet-stream`.
    pub content_type: String,
    /// Bytes as stored: an image's without its metadata.
    pub size: i64,
    /// An animated image: kept, but offered only as a download.
    pub animated: bool,
    /// Path of the file on this instance.
    pub url: String,
    /// Markdown that embeds (still images) or links (other files) the
    /// attachment.
    pub markdown: String,
    /// Secret-looking text found in the image's metadata that didn't
    /// refuse the upload. The metadata was removed either way; the pixels
    /// aren't checked.
    pub warnings: Vec<MetadataWarningJson>,
}

/// A finding in a removed part of an image's metadata.
#[derive(Serialize, ToSchema)]
pub struct MetadataWarningJson {
    /// The push protection rule.
    pub rule: String,
    pub description: String,
    /// Where in the image it was, such as `EXIF` or `PNG text chunk`.
    pub place: String,
}

/// A stored file: one of the texts of issues and merge requests, or one of a
/// private report.
pub(crate) struct Stored<'a> {
    id: uuid::Uuid,
    name: &'a str,
    content_type: &'a str,
    size: i64,
    is_animated: bool,
}

impl<'a> From<&'a Attachment> for Stored<'a> {
    fn from(a: &'a Attachment) -> Self {
        Self {
            id: a.id,
            name: &a.filename,
            content_type: &a.content_type,
            size: a.size_bytes,
            is_animated: a.animated,
        }
    }
}

impl<'a> From<&'a ReportFile> for Stored<'a> {
    fn from(f: &'a ReportFile) -> Self {
        Self {
            id: f.id,
            name: &f.filename,
            content_type: &f.content_type,
            size: f.size,
            is_animated: f.is_animated,
        }
    }
}

impl Stored<'_> {
    /// What an upload answers: `url` is where the file is now.
    pub(crate) fn json(&self, url: String, warnings: &[MetadataWarning]) -> AttachmentJson {
        let label: String = self
            .name
            .chars()
            .map(|c| if "[]\\".contains(c) { '_' } else { c })
            .collect();
        let markdown = if self.is_animated {
            format!("[Animated image (download): {label}]({url})")
        } else if self.content_type.starts_with("image/") {
            format!("![{label}]({url})")
        } else {
            format!("[{label}]({url})")
        };
        AttachmentJson {
            id: self.id.to_string(),
            filename: self.name.to_owned(),
            content_type: self.content_type.to_owned(),
            size: self.size,
            animated: self.is_animated,
            url,
            markdown,
            warnings: warnings
                .iter()
                .map(|w| MetadataWarningJson {
                    rule: w.rule.clone(),
                    description: w.description.clone(),
                    place: w.place.to_owned(),
                })
                .collect(),
        }
    }

    /// Answers with the file. Still images may show in a page; everything
    /// else is a download.
    pub(crate) fn send(&self, content: tokio::fs::File, cache: &'static str) -> Response {
        let inline = self.content_type.starts_with("image/") && !self.is_animated;
        let content_type = if inline {
            self.content_type
        } else {
            "application/octet-stream"
        };
        let mut res = Body::from_stream(tokio_util::io::ReaderStream::new(content)).into_response();
        let h = res.headers_mut();
        if let Ok(v) = HeaderValue::from_str(content_type) {
            h.insert(header::CONTENT_TYPE, v);
        }
        if let Ok(v) = HeaderValue::from_str(&self.size.to_string()) {
            h.insert(header::CONTENT_LENGTH, v);
        }
        if let Some(v) = disposition(if inline { "inline" } else { "attachment" }, self.name) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'"),
        );
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        res
    }
}

/// For files that only some people may see.
pub(crate) const NOT_CACHED: &str = "private, no-store";

/// Parts of an upload form looked at before giving up on finding `file`.
const MAX_PARTS: usize = 8;

fn too_large(state: &AppState) -> AppError {
    AppError::with_code(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "File too large").detail(
        format!(
            "Attachments may be at most {} MiB.",
            state.config.limits.attachment_max_bytes.0 / (1024 * 1024)
        ),
    )
}

/// Reads the `file` part of a multipart upload into the blob store, and says
/// what it's called. Only for a subject whose access was checked.
pub(crate) async fn receive_file(
    state: &AppState,
    req: Request,
) -> Result<(String, Staged), AppError> {
    let mut form = Multipart::from_request(req, state)
        .await
        .map_err(|_| AppError::bad_request("Send the file as multipart/form-data."))?;
    let missing = || {
        AppError::from(slath_service::ServiceError::invalid(
            "file",
            "required",
            "Choose a file.",
        ))
    };
    // Other parts are skipped, but only a few of them.
    for _ in 0..MAX_PARTS {
        let Some(mut field) = form
            .next_field()
            .await
            .map_err(|_| AppError::bad_request("The upload is not a valid multipart form."))?
        else {
            return Err(missing());
        };
        if field.name() != Some("file") {
            continue;
        }
        let filename = field.file_name().unwrap_or("file").to_owned();
        let mut w = state.services.attachment_writer().await?;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => w.write(&chunk).await.map_err(|e| match e {
                    WriteError::TooLarge => too_large(state),
                    WriteError::Io(e) => AppError::internal(&e),
                })?,
                Ok(None) => break,
                Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                    return Err(too_large(state));
                }
                Err(_) => return Err(AppError::bad_request("The upload was interrupted.")),
            }
        }
        let staged = w.finish().await.map_err(|e| AppError::internal(&e))?;
        return Ok((filename, staged));
    }
    Err(missing())
}

/// Stores a file for the texts of issues and merge requests.
async fn upload(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
    req: Request,
) -> Result<(StatusCode, Json<AttachmentJson>), AppError> {
    let services = &state.services;
    let a = services.attachment_upload_access(subject, ns, repo).await?;
    // The body is looked at only after the subject was authorized.
    let (name, staged) = receive_file(state, req).await?;
    let created = services.create_attachment(subject, &a, &name, staged);
    let (file, warnings) = created.await?;
    let url = attachment_path(&a.repo.namespace, &a.repo.name, &file);
    let json = Stored::from(&file).json(url, &warnings);
    Ok((StatusCode::CREATED, Json(json)))
}

/// Uploads a file (multipart field `file`) for use in issue and comment text.
///
/// A PNG, JPEG, GIF, or WebP image is stored without its metadata (EXIF,
/// XMP, comments, text chunks, and anything else not needed to show it).
/// That metadata is scanned with push protection's rules first: a block-rule
/// finding refuses the upload (422 `secret`), other findings come back as
/// `warnings`. Slath can't check what an image shows for secrets. An image
/// it can't read, or one over `limits.image_max_pixels`, is refused (422
/// `image`).
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/attachments", tag = "issues", security(("token" = ["issues:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    request_body(content_type = "multipart/form-data", description = "A `file` part."),
    responses((status = 201, body = AttachmentJson), (status = 404, body = crate::api::Problem), (status = 413, body = crate::api::Problem), (status = 422, body = crate::api::Problem)))]
pub async fn api_upload(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    req: Request,
) -> Result<(StatusCode, Json<AttachmentJson>), AppError> {
    upload(&state, &s, &ns, &repo, req).await
}

/// Removes an attachment: its bytes are deleted at once and its URL then
/// answers 410. For its uploader and repository admins; others who can
/// read the repository get 403.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/attachments/{id}", tag = "issues", security(("token" = ["issues:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204, description = "Removed (or removed before)"), (status = 403, body = crate::api::Problem), (status = 404, body = crate::api::Problem)))]
pub async fn api_remove(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let id: uuid::Uuid = id.parse().map_err(|_| AppError::not_found())?;
    state.services.remove_attachment(&s, &ns, &repo, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /{ns}/{repo}/-/attachments`: the same for the editor (session plus
/// the `X-CSRF-Token` header).
async fn ui_upload(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    req: Request,
) -> Result<Response, AppError> {
    let s = session.subject();
    if matches!(s, Subject::Anonymous) {
        return Err(AppError::unauthenticated());
    }
    Ok(upload(&state, &s, &ns, &repo, req).await?.into_response())
}

/// A file name for `Content-Disposition`: ASCII fallback plus the UTF-8 name.
pub(crate) fn disposition(kind: &str, name: &str) -> Option<HeaderValue> {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._- ".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"._-".contains(&b) {
            encoded.push(char::from(b));
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    HeaderValue::from_str(&format!(
        "{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"
    ))
    .ok()
}

/// `GET /{ns}/{repo}/attachments/{id}/{filename}`.
async fn serve(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, id, _name)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    serve_bytes(&state, &session.subject(), &ns, &repo, &id).await
}

/// An attachment's bytes, as on the pages: for tokens, such as an agent's
/// reading the images of a brief or a comment. A work order's task token
/// gets 404 for an image whose uploader stands below its content trust.
/// A removed attachment answers 410.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/attachments/{id}", tag = "issues", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 200, description = "The file, with the headers of raw content", content_type = "application/octet-stream"), (status = 404, body = crate::api::Problem), (status = 410, body = crate::api::Problem)))]
pub async fn api_serve(
    State(state): State<AppState>,
    crate::api::ApiSubject(s): crate::api::ApiSubject,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    serve_bytes(&state, &s, &ns, &repo, &id).await
}

async fn serve_bytes(
    state: &AppState,
    subject: &Subject,
    ns: &str,
    repo: &str,
    id: &str,
) -> Result<Response, AppError> {
    let id: uuid::Uuid = id.parse().map_err(|_| AppError::not_found())?;
    let (a, att, bytes) = state.services.attachment(subject, ns, repo, id).await?;
    let file = match bytes {
        AttachmentBytes::File(f) => f,
        AttachmentBytes::Removed { by } => {
            return Err(
                AppError::with_code(StatusCode::GONE, "removed", "Attachment removed").detail(
                    match by {
                        Some(name) => format!("Removed by @{name}."),
                        None => "Removed.".to_owned(),
                    },
                ),
            );
        }
    };
    let cache = if a.repo.visibility == slath_core::authz::Visibility::Public {
        "private, max-age=3600"
    } else {
        NOT_CACHED
    };
    Ok(Stored::from(&att).send(file, cache))
}

/// `GET /-/avatars/{sha256}.png`: an uploaded avatar (content-addressed, so
/// it never changes).
pub async fn avatar_png(state: &AppState, sha: &str) -> Result<Response, AppError> {
    let file = state.services.avatar_file(sha).await?;
    let mut res = Body::from_stream(tokio_util::io::ReaderStream::new(file)).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(res)
}

/// `GET /-/logos/{sha256}.{svg,png}`: an uploaded instance logo
/// (content-addressed, so it never changes). Served in a sandbox, like
/// avatars; an SVG was checked to hold only drawing.
async fn logo(
    State(state): State<AppState>,
    Path(file): Path<String>,
) -> Result<Response, AppError> {
    let (sha, ext) = file.rsplit_once('.').ok_or(AppError::not_found())?;
    let (f, content_type) = state.services.logo_file(sha).await?;
    let expected = match content_type.as_str() {
        "image/svg+xml" => "svg",
        _ => "png",
    };
    if ext != expected {
        return Err(AppError::not_found());
    }
    let mut res = Body::from_stream(tokio_util::io::ReaderStream::new(f)).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type).map_err(|e| AppError::internal(&e))?,
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(res)
}

/// The fields of an avatar form.
pub struct AvatarForm {
    /// The uploaded image, if a file was chosen.
    pub image: Option<Vec<u8>>,
    /// The "remove" button was used.
    pub remove: bool,
}

/// Why a form with files couldn't be read.
pub(crate) fn unreadable(e: &MultipartError) -> AppError {
    match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => AppError::from_status(StatusCode::PAYLOAD_TOO_LARGE),
        _ => AppError::bad_request("The upload was interrupted, or isn't a valid form."),
    }
}

/// Reads an avatar form (`avatar` file part, optional `remove` field), which
/// can have `limits.http_max_body_bytes`.
pub async fn avatar_form(mut form: Multipart) -> Result<AvatarForm, AppError> {
    let mut out = AvatarForm {
        image: None,
        remove: false,
    };
    while let Some(field) = form.next_field().await.map_err(|e| unreadable(&e))? {
        match field.name() {
            Some("avatar") => {
                let data = field.bytes().await.map_err(|e| unreadable(&e))?;
                if !data.is_empty() {
                    out.image = Some(data.to_vec());
                }
            }
            Some("remove") => out.remove = true,
            _ => {}
        }
    }
    Ok(out)
}

/// Attachment routes. The general body limit doesn't apply to uploads; the
/// blob writer enforces `attachment_max_bytes` while streaming.
pub fn ui_router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/{ns}/{repo}/-/attachments",
            Access::Resource,
            post(ui_upload).layer(DefaultBodyLimit::disable()),
        )
        .route_as(
            "/{ns}/{repo}/attachments/{id}/{name}",
            Access::Resource,
            get(serve),
        )
        .route_as("/-/logos/{file}", Access::Public, get(logo))
}

pub fn api_router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/attachments",
            Access::Resource,
            post(api_upload).layer(DefaultBodyLimit::disable()),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/attachments/{id}",
            Access::Resource,
            get(api_serve).delete(api_remove),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_is_safe() {
        let v = disposition("attachment", "a\"b;\r\nc ü.svg").unwrap();
        let s = v.to_str().unwrap();
        assert!(s.starts_with("attachment; filename=\"a_b___c _.svg\"; filename*=UTF-8''"));
        assert!(!s.contains('\n'));
    }
}
