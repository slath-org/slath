// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The projects and path classes that a change touches, for workflows: a job
//! can ask for them instead of fetching the history and comparing.

use slath_ci::own::Affected;
use slath_ci::start::File;
use slath_db::repos::Repo;

use crate::Services;
use crate::error::Result;

/// Whether a workflow may ask for it. Finding out costs time, so it's only
/// done for those.
fn asks(files: &[File]) -> bool {
    let asks = |file: &File| {
        file.text
            .as_ref()
            .is_ok_and(|text| text.contains("affected"))
    };
    files.iter().any(asks)
}

impl Services {
    /// What the changed paths touch, by the projects and classes of the
    /// default branch, so that no change decides about itself. `changed` is
    /// None if nobody can tell: then all count as touched, since a job that's
    /// left out by mistake looks like one that wasn't needed. None if no
    /// workflow asks.
    pub(crate) async fn affected(
        &self,
        repo: &Repo,
        files: &[File],
        changed: Option<&[String]>,
    ) -> Result<Option<Affected>> {
        if !asks(files) {
            return Ok(None);
        }
        let loaded = self.projects_of(repo).await?;
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        Ok(Some(Affected::new(&loaded.projects, &classes, changed)))
    }
}
