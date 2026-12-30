// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Mirrors of actions from other servers. An administrator fetches them,
//! so no job and no runner needs access to the internet.

use slath_core::authz::{RepoState, Subject, Visibility};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::imports::url_error;
use crate::net;
use crate::repos::{NewRepoInput, RepoAccess};

#[derive(Debug)]
pub struct Mirrored {
    /// `namespace/name` on this instance.
    pub repository: String,
    pub is_new: bool,
    pub branches: i32,
    pub tags: i32,
    /// Whether jobs look for actions there.
    pub is_source: bool,
}

impl Services {
    /// Copies a repository from another server, or brings the copy up to
    /// date: branches and tags follow, also if they were moved, and those
    /// that are gone there stay. Without a place, it goes into the first
    /// action source under its own name.
    pub async fn sync_actions_mirror(
        &self,
        url: &str,
        place: Option<&str>,
        visibility: Visibility,
    ) -> Result<Mirrored> {
        let config = &self.config;
        if !config.import.enabled {
            let why = "`[import] enabled = false` turns mirrors off, too.";
            return Err(ServiceError::conflict(why.to_owned()));
        }
        let url = net::parse(url.trim(), config.import.allow_http).map_err(|e| url_error(&e))?;
        let invalid = |why: &str| ServiceError::invalid("as", "invalid", why);
        let (namespace, name) = match place {
            Some(place) => place
                .split_once('/')
                .ok_or_else(|| invalid("It must be like `namespace/name`."))?,
            None => {
                let last = url.path().trim_end_matches('/').rsplit('/').next();
                let name = last.map(|name| name.strip_suffix(".git").unwrap_or(name));
                let source = config.ci.action_sources.first();
                let source = source.ok_or_else(|| {
                    invalid("Say where it goes, or set `action_sources` under `[ci]`.")
                })?;
                (&**source, name.unwrap_or_default())
            }
        };
        let mut made = None;
        let repo = match slath_db::repos::find(&self.pool, namespace, name).await? {
            Some(repo) => {
                let from = slath_db::imports::mirrored(&self.pool, repo.id).await?;
                if from.as_deref() != Some(url.as_str()) {
                    // Its branches would be overwritten.
                    let why = format!("{namespace}/{name} exists and isn't a mirror of {url}.");
                    return Err(ServiceError::conflict(why));
                }
                if repo.state != RepoState::Active {
                    let why = format!("{namespace}/{name} is archived or deleted.");
                    return Err(ServiceError::conflict(why));
                }
                repo
            }
            None => {
                let new = NewRepoInput {
                    namespace: namespace.to_owned(),
                    name: name.to_owned(),
                    description: format!("Mirror of {url}"),
                    visibility,
                    default_branch: "main".to_owned(),
                };
                let owner = self.acting_as_owner("as", namespace).await?;
                let access = self.create_repo(&owner, new).await?;
                let repo = access.repo.clone();
                slath_db::imports::insert_mirror(&self.pool, repo.id, url.as_str()).await?;
                made = Some((owner, access));
                repo
            }
        };
        slath_db::imports::set_running(&self.pool, repo.id).await?;
        let (branches, tags, size) = match self.fetch_all(&repo, url.as_str(), None).await {
            Ok(done) => done,
            Err(why) => {
                match made {
                    Some((owner, access)) => self.discard(&owner, &access).await?,
                    None => slath_db::imports::fail(&self.pool, repo.id, &why).await?,
                }
                return Err(ServiceError::conflict(why));
            }
        };
        slath_db::imports::finish(&self.pool, repo.id, branches, tags, size).await?;
        let is_new = made.is_some();
        let target = crate::audit::Target::repo(*repo.id.as_uuid());
        let details = serde_json::json!({"url": url.as_str(), "new": is_new});
        self.audit(&Subject::System, "repo.mirror_sync", target, details)
            .await;
        Ok(Mirrored {
            is_source: config.ci.has_actions(&repo.namespace, &repo.name),
            repository: format!("{}/{}", repo.namespace, repo.name),
            is_new,
            branches,
            tags,
        })
    }

    /// Removes a mirror that got nothing, at once and not into the trash:
    /// after a typo in the address, the right one needs the same name.
    async fn discard(&self, owner: &Subject, access: &RepoAccess) -> Result<()> {
        let id = access.repo.id;
        self.delete_repo(owner, true, access).await?;
        for path in [self.repo_path(id), self.trash_path(id)] {
            if let Err(e) = tokio::fs::remove_dir_all(&path).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(ServiceError::internal(e));
            }
        }
        Ok(slath_db::repos::purge(&self.pool, id).await?)
    }
}
