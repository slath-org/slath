// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Removing an attachment (`/{ns}/{repo}/-/attachments/{id}/remove`): a
//! page that shows what goes and asks once, for the uploader and
//! repository admins. "Remove image" next to an image in a comment leads
//! here; afterwards the page it came from shows "Image removed by @x".

use askama::Template;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_service::attachments::{AttachmentBytes, attachment_path};

use super::repos::RepoHeader;
use super::{PageCtx, Time, Who, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

#[derive(Template)]
#[template(path = "repo/attachment_remove.html")]
struct RemovePage {
    ctx: PageCtx,
    header: RepoHeader,
    filename: String,
    /// The attachment's URL when it's a still image that can be shown.
    image: Option<String>,
    uploader: Who,
    created: Time,
    /// Where the form posts, for those who may remove it.
    action: Option<String>,
    /// On a tombstone: who removed it, and when.
    removed: Option<(Who, Time)>,
    digest: String,
    /// The page to go back to.
    back: String,
}

/// A path inside the repository to return to, from a `Referer` URL or a
/// form field; anything else falls back to the repository.
fn back_path(ns: &str, repo: &str, from: Option<&str>) -> String {
    let path = from.map(|f| match f.find("://") {
        Some(i) => f[i + 3..].find('/').map_or("", |j| &f[i + 3 + j..]),
        None => f,
    });
    let prefix = format!("/{ns}/{repo}/");
    match path {
        Some(p)
            if p.starts_with(&prefix)
                && !p.contains("//")
                && !p.contains('\\')
                && !p.chars().any(char::is_control) =>
        {
            p.to_owned()
        }
        _ => format!("/{ns}/{repo}"),
    }
}

async fn show(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    headers: HeaderMap,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let id: uuid::Uuid = id.parse().map_err(|_| AppError::not_found())?;
    let svc = &state.services;
    let (a, att, bytes) = svc.attachment(&subject, &ns, &repo, id).await?;
    let removed = match (&bytes, &att.removed) {
        (AttachmentBytes::Removed { by }, Some(r)) => Some((Who::account(by.clone()), r.at.into())),
        _ => None,
    };
    let may = svc.may_remove_attachment(&subject, &a, &att);
    if removed.is_none() && !may {
        return Err(AppError::from(slath_service::ServiceError::Forbidden));
    }
    let url = attachment_path(&a.repo.namespace, &a.repo.name, &att);
    let uploader = match att.uploader_id {
        Some(u) => svc.user_name(Some(u)).await?,
        None => None,
    };
    let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok());
    let back = back_path(&a.repo.namespace, &a.repo.name, referer);
    // The tab of the page the image was shown on.
    let tab = ["merge-requests", "issues"]
        .into_iter()
        .find(|t| back.contains(&format!("/{t}")))
        .unwrap_or("code");
    let page = RemovePage {
        header: RepoHeader::load(&state, &a, &subject, tab).await,
        image: (removed.is_none() && att.content_type.starts_with("image/") && !att.animated)
            .then(|| url.clone()),
        filename: att.filename.clone(),
        uploader: Who::account(uploader),
        created: att.created_at.into(),
        action: (removed.is_none() && may).then(|| {
            format!(
                "/{}/{}/-/attachments/{id}/remove",
                a.repo.namespace, a.repo.name
            )
        }),
        digest: att
            .blob_sha256
            .clone()
            .or_else(|| att.removed.as_ref().map(|r| r.sha256.clone()))
            .unwrap_or_default(),
        back,
        removed,
        ctx,
    };
    Ok(render(&page))
}

#[derive(Deserialize)]
struct RemoveForm {
    #[serde(default)]
    back: Option<String>,
}

async fn remove(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Form(f): Form<RemoveForm>,
) -> Result<Response, AppError> {
    let id: uuid::Uuid = id.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .remove_attachment(&s.subject, &ns, &repo, id)
        .await?;
    Ok(Redirect::to(&back_path(&ns, &repo, f.back.as_deref())).into_response())
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/{ns}/{repo}/-/attachments/{id}/remove",
        Access::Resource,
        axum::routing::get(show).post(remove),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_stays_in_the_repository() {
        let b = |f| back_path("al", "re", f);
        assert_eq!(
            b(Some("https://h.example/al/re/issues/3#c")),
            "/al/re/issues/3#c"
        );
        assert_eq!(
            b(Some("/al/re/merge-requests/1")),
            "/al/re/merge-requests/1"
        );
        assert_eq!(b(Some("https://h.example/al/other/issues/3")), "/al/re");
        assert_eq!(b(Some("//evil.example/al/re/")), "/al/re");
        assert_eq!(b(Some("/al/re//evil.example")), "/al/re");
        assert_eq!(b(Some("/al/rex/issues")), "/al/re");
        assert_eq!(b(None), "/al/re");
    }
}
