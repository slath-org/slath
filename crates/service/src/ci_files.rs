// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The files of artifacts and of caches. Each kind has a store of its own,
//! which backups leave out, and what nothing names anymore goes at once.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use sqlx::PgExecutor;

use crate::Services;
use crate::blobs::{BlobStore as _, LocalBlobStore};
use crate::error::{Result, ServiceError};

/// A file without a row may belong to an upload that isn't done yet.
const RECENTLY: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Copy)]
pub(crate) enum Kind {
    Artifacts,
    Caches,
}

impl Kind {
    /// Which of these files nothing has.
    async fn unneeded(self, exec: impl PgExecutor<'_>, files: &[String]) -> Result<Vec<String>> {
        Ok(match self {
            Self::Artifacts => slath_db::ci_artifacts::unneeded(exec, files).await?,
            Self::Caches => slath_db::ci_caches::unneeded(exec, files).await?,
        })
    }
}

impl Services {
    const fn ci_store(&self, kind: Kind) -> &LocalBlobStore {
        match kind {
            Kind::Artifacts => &self.artifacts,
            Kind::Caches => &self.caches,
        }
    }

    pub(crate) async fn ci_file(&self, kind: Kind, sha256: &str) -> Result<tokio::fs::File> {
        let file = self.ci_store(kind).open(sha256).await;
        // It may just have made room for another one.
        file.map_err(ServiceError::internal)?
            .ok_or(ServiceError::NotFound)
    }

    /// Removes those of the files that nothing has.
    pub(crate) async fn remove_unneeded(
        &self,
        kind: Kind,
        files: impl IntoIterator<Item = String>,
    ) -> Result<()> {
        let files: BTreeSet<String> = files.into_iter().collect();
        for file in files {
            // Another upload may be about to need it.
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            slath_db::blobs::lock_blob(&mut tx, &file).await?;
            for file in kind.unneeded(&mut *tx, &[file]).await? {
                let removed = self.ci_store(kind).remove(&file).await;
                removed.map_err(ServiceError::internal)?;
            }
            tx.commit().await.map_err(ServiceError::internal)?;
        }
        Ok(())
    }

    /// Removes all files that nothing has, such as those of removed
    /// repositories.
    pub(crate) async fn sweep_ci_files(&self, kind: Kind) -> Result<()> {
        let files = self.ci_store(kind).scan().await;
        let before = SystemTime::now().checked_sub(RECENTLY);
        let old = files.map_err(ServiceError::internal)?.into_iter();
        let old = old.filter(|(_, changed)| before.is_some_and(|before| *changed < before));
        let old: Vec<String> = old.map(|(sha256, _)| sha256).collect();
        for some in old.chunks(1000) {
            let unneeded = kind.unneeded(&self.pool, some).await?;
            self.remove_unneeded(kind, unneeded).await?;
        }
        Ok(())
    }
}
