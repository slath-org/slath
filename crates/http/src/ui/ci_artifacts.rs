// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the jobs of a CI run have kept: to download, to look at if it's an
//! image, and to delete.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_db::ci_artifacts::{Artifact, Picture};
use slath_service::attachments::percent_encode;
use uuid::Uuid;

use super::Time;
use super::ci_runs::RunLinks;
use crate::AppState;
use crate::api::ci_artifacts::{download, saved_as};
use crate::api::ci_runs::AttemptQuery;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::ranges::Served;
use crate::routes::{Access, RouteExt};

/// An image that shows an artifact, as large as a page shows it.
pub(super) struct Preview {
    pub href: String,
    pub width: i32,
    pub height: i32,
}

/// How high an image is at most, in pixels.
const HIGHEST: i32 = 192;

impl Preview {
    fn new(picture: &Picture, (artifact, query): (&str, &str)) -> Self {
        let height = picture.height.clamp(1, HIGHEST);
        let width = i64::from(picture.width) * i64::from(height);
        let width = width / i64::from(picture.height.max(1));
        Self {
            href: format!("{artifact}/preview{query}"),
            width: i32::try_from(width).unwrap_or(i32::MAX).max(1),
            height,
        }
    }
}

pub(super) struct ArtifactRow {
    pub id: Uuid,
    pub name: String,
    /// What it's saved as.
    pub file: String,
    pub is_archive: bool,
    pub icon: &'static str,
    /// Without the query, which says of which attempt it is.
    pub href: String,
    pub query: String,
    pub preview: Option<Preview>,
    pub size: String,
    pub job: String,
    pub job_href: String,
    pub expires: Time,
}

impl ArtifactRow {
    pub(super) fn new(artifact: Artifact, links: &RunLinks) -> Self {
        let RunLinks { run, query } = links;
        let href = format!("{run}/artifacts/{}", percent_encode(&artifact.name));
        Self {
            id: artifact.id,
            file: saved_as(&artifact),
            is_archive: artifact.file.is_none(),
            icon: if artifact.file.is_none() {
                "archive"
            } else {
                "file"
            },
            preview: artifact
                .preview
                .map(|picture| Preview::new(&picture, (&href, query))),
            href,
            query: query.clone(),
            size: size(artifact.size),
            name: artifact.name,
            job_href: links.job(&percent_encode(&artifact.job)),
            job: artifact.job_name,
            expires: artifact.expires_at.into(),
        }
    }
}

/// So many bytes, for people.
pub(super) fn size(bytes: i64) -> String {
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    let mut unit = None;
    // In tenths, which are enough.
    let mut tenths = bytes.max(0).saturating_mul(10);
    for name in UNITS {
        if tenths < 10_240 {
            break;
        }
        tenths /= 1024;
        unit = Some(name);
    }
    match unit {
        None => format!("{bytes} B"),
        Some(unit) if tenths < 100 => format!("{}.{} {unit}", tenths / 10, tenths % 10),
        Some(unit) => format!("{} {unit}", tenths / 10),
    }
}

type At = Path<(String, String, i32, String)>;

async fn get(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, number, name)): At,
    Query(q): Query<AttemptQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let services = &state.services;
    let content = services.ci_artifact(&subject, (&ns, &repo), (q.of(number), &name));
    download(content.await?, &headers).await
}

async fn preview(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, number, name)): At,
    Query(q): Query<AttemptQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let services = &state.services;
    let found = services.ci_artifact_preview(&subject, (&ns, &repo), (q.of(number), &name));
    let found = found.await?;
    let about = found.file.metadata().await;
    let about = about.map_err(|e| AppError::internal(&e))?;
    let served = Served {
        bytes: 0..about.len(),
        content_type: found.content_type,
        file: Some(found.file),
        download: None,
        visibility: found.visibility,
        digest: None,
    };
    served.respond(&headers).await
}

/// A form without fields of its own.
#[derive(Deserialize)]
struct Pressed {}

async fn delete(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, number, name)): At,
    Query(q): Query<AttemptQuery>,
    Form(Pressed {}): Form<Pressed>,
) -> Result<Response, AppError> {
    let services = &state.services;
    services
        .remove_ci_artifact(&s.subject, (&ns, &repo), (q.of(number), &name))
        .await?;
    let query = q
        .attempt
        .map(|n| format!("?attempt={n}"))
        .unwrap_or_default();
    Ok(Redirect::to(&format!("/{ns}/{repo}/runs/{number}{query}")).into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/{ns}/{repo}/runs/{number}/artifacts/{name}",
            Access::Resource,
            axum::routing::get(get),
        )
        .route_as(
            "/{ns}/{repo}/runs/{number}/artifacts/{name}/preview",
            Access::Resource,
            axum::routing::get(preview),
        )
        .route_as(
            "/{ns}/{repo}/runs/{number}/artifacts/{name}/delete",
            Access::Resource,
            axum::routing::post(delete),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_keeps_its_proportions() {
        for (size, expected) in [
            ((640, 360), (341, 192)),
            ((100, 50), (100, 50)),
            ((3, 100_000), (1, 192)),
            ((i32::MAX, 1), (i32::MAX, 1)),
        ] {
            let picture = Picture {
                sha256: String::new(),
                width: size.0,
                height: size.1,
            };
            let shown = Preview::new(&picture, ("x", "?attempt=1"));
            assert_eq!((shown.width, shown.height), expected);
        }
    }

    #[test]
    fn sizes_are_short() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1_500_000, "1.4 MiB"),
            (150 * 1024 * 1024, "150 MiB"),
            (5 * 1024 * 1024 * 1024, "5.0 GiB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }
}
