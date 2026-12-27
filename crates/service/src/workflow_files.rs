// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workflow files of commits. Links aren't followed: they could name a
//! file outside the directory.

use std::collections::HashMap;

use slath_ci::start::{File, text};
use slath_core::ids::RepoId;
use slath_db::repos::Repo;
use slath_git::browse;
use slath_git::object::Blob;
use slath_git::{ObjectId, ObjectReader};
use slath_workflow::{DIRECTORY, GITHUB_DIRECTORY, select, yaml};

use crate::Services;
use crate::error::{Result, ServiceError};

/// A workflow file of a commit that the server would read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chosen {
    path: String,
    blob: ObjectId,
    /// Why it can't be used, whatever it says.
    problem: Option<String>,
}

/// The files in the directories for workflows, by path.
type Blobs = HashMap<String, ObjectId>;

impl Services {
    pub(crate) async fn object_reader(&self, repo: RepoId) -> Result<ObjectReader> {
        ObjectReader::open(&self.runner, &self.repo_path(repo))
            .await
            .map_err(ServiceError::internal)
    }

    /// The workflow files of a commit.
    pub(crate) async fn workflow_files(&self, repo: &Repo, commit: &ObjectId) -> Result<Vec<File>> {
        let mut reader = self.object_reader(repo.id).await?;
        let blobs = blobs(&mut reader, commit).await?;
        let is_githubs = |path: &String| path.starts_with(GITHUB_DIRECTORY);
        let with_github = blobs.keys().any(is_githubs)
            && slath_db::ci_settings::reads_github_workflows(&self.pool, repo.id).await?;
        read(&mut reader, choose(&blobs, with_github)).await
    }
}

/// Which files of a commit are its workflows.
pub(crate) async fn chosen(
    reader: &mut ObjectReader,
    commit: &ObjectId,
    with_github: bool,
) -> Result<Vec<Chosen>> {
    Ok(choose(&blobs(reader, commit).await?, with_github))
}

async fn blobs(reader: &mut ObjectReader, commit: &ObjectId) -> Result<Blobs> {
    let mut blobs = Blobs::new();
    for directory in [DIRECTORY, GITHUB_DIRECTORY] {
        let found = browse::files_in(reader, commit, directory).await;
        blobs.extend(found.map_err(ServiceError::internal)?);
    }
    Ok(blobs)
}

fn choose(blobs: &Blobs, with_github: bool) -> Vec<Chosen> {
    let found = select(blobs.keys().map(String::as_str), with_github);
    let chosen = found.into_iter().filter_map(|found| {
        Some(Chosen {
            path: found.path.to_owned(),
            blob: blobs.get(found.path)?.clone(),
            problem: found.problem,
        })
    });
    chosen.collect()
}

pub(crate) async fn read(reader: &mut ObjectReader, chosen: Vec<Chosen>) -> Result<Vec<File>> {
    let mut files = Vec::new();
    for Chosen {
        path,
        blob,
        problem,
    } in chosen
    {
        let text = match problem {
            Some(problem) => Err(problem),
            None => {
                let blob = reader.read_blob(&blob, yaml::MAX_BYTES).await;
                text(match blob.map_err(ServiceError::internal)? {
                    Blob::Data(data) => Some(data),
                    Blob::TooLarge { .. } => None,
                })
            }
        };
        files.push(File {
            path,
            blob: blob.as_str().to_owned(),
            text,
        });
    }
    Ok(files)
}
