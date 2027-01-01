// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The derived ref snapshot (`git_refs`) and push history. Git is the
//! source of truth; these tables are rebuilt by the reconciler.

use slath_core::ids::{RepoId, UserId};
use slath_git::ipc::RefUpdate;
use sqlx::PgExecutor;

use crate::DbError;

fn oid(s: &str) -> Option<&str> {
    (!s.bytes().all(|b| b == b'0')).then_some(s)
}

/// How refs moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause<'a> {
    /// Someone pushed (`http` or `ssh`), or the reconciler found it
    /// (`reconcile`).
    Push(&'a str),
    /// A CI job pushed with its token.
    Job(uuid::Uuid),
    /// Slath did it for someone who stands behind the result, as when
    /// merging.
    Vouched,
    /// Slath did it for someone, but the code stays that of whoever pushed
    /// the branch before, as when updating it from its target.
    Relayed,
}

/// Inserts a push event with its updates and applies them to the snapshot.
/// Returns the push ID. Run in a transaction.
pub async fn record_push(
    tx: &mut sqlx::PgConnection,
    repo: RepoId,
    pusher: Option<UserId>,
    cause: Cause<'_>,
    updates: &[RefUpdate],
) -> Result<uuid::Uuid, DbError> {
    let push_id = uuid::Uuid::now_v7();
    let (transport, relayed) = match cause {
        Cause::Push(transport) => (transport, None),
        Cause::Job(_) => ("http", None),
        Cause::Vouched => ("internal", Some(false)),
        Cause::Relayed => ("internal", Some(true)),
    };
    let job = match cause {
        Cause::Job(job) => Some(job),
        _ => None,
    };
    sqlx::query!(
        "INSERT INTO push_events (id, repo_id, pusher_id, transport, relayed, ci_job_id)
         VALUES ($1, $2, $3, $4, $5, $6)",
        push_id,
        repo.as_uuid(),
        pusher.map(|p| *p.as_uuid()),
        transport,
        relayed,
        job
    )
    .execute(&mut *tx)
    .await?;
    for (seq, u) in updates.iter().enumerate() {
        let seq = i32::try_from(seq).map_err(|_| DbError::Invalid("too many ref updates"))?;
        sqlx::query!(
            "INSERT INTO ref_updates (push_id, seq, name, old_oid, new_oid) VALUES ($1, $2, $3, $4, $5)",
            push_id,
            seq,
            &u.name,
            oid(&u.old),
            oid(&u.new)
        )
        .execute(&mut *tx)
        .await?;
        match oid(&u.new) {
            Some(new) => {
                sqlx::query!(
                    "INSERT INTO git_refs (repo_id, name, oid) VALUES ($1, $2, $3)
                     ON CONFLICT (repo_id, name) DO UPDATE SET oid = EXCLUDED.oid, updated_at = now()",
                    repo.as_uuid(),
                    &u.name,
                    new
                )
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query!(
                    "DELETE FROM git_refs WHERE repo_id = $1 AND name = $2",
                    repo.as_uuid(),
                    &u.name
                )
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    sqlx::query!(
        "UPDATE repositories SET pushed_at = now() WHERE id = $1",
        repo.as_uuid()
    )
    .execute(&mut *tx)
    .await?;
    Ok(push_id)
}

/// The snapshot of a repository's refs as `(name, oid)`.
pub async fn snapshot(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<(Vec<u8>, String)>, DbError> {
    let rows = sqlx::query!(
        "SELECT name, oid FROM git_refs WHERE repo_id = $1 ORDER BY name",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.name, r.oid)).collect())
}

/// Whether the repository's default branch is in the snapshot.
pub async fn has_default_branch(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM repositories r JOIN git_refs g ON g.repo_id = r.id
               AND g.name = convert_to('refs/heads/' || r.default_branch, 'UTF8')
           WHERE r.id = $1) AS "there!""#,
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// Pushes recorded for a repository (newest first).
pub async fn push_count(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    transport: Option<&str>,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM push_events WHERE repo_id = $1 AND ($2::text IS NULL OR transport = $2)"#,
        repo.as_uuid(),
        transport
    )
    .fetch_one(exec)
    .await?)
}

/// When a push was recorded.
pub async fn pushed_at(
    exec: impl PgExecutor<'_>,
    push: uuid::Uuid,
) -> Result<Option<time::OffsetDateTime>, DbError> {
    let at = sqlx::query_scalar!("SELECT created_at FROM push_events WHERE id = $1", push);
    Ok(at.fetch_optional(exec).await?)
}

/// The pusher and ref updates of one recorded push.
pub async fn push_updates(
    exec: impl PgExecutor<'_> + Copy,
    push: uuid::Uuid,
) -> Result<Option<(Option<UserId>, Vec<RefUpdate>)>, DbError> {
    let Some(pusher) = sqlx::query_scalar!("SELECT pusher_id FROM push_events WHERE id = $1", push)
        .fetch_optional(exec)
        .await?
    else {
        return Ok(None);
    };
    const ZERO: &str = "0000000000000000000000000000000000000000";
    let rows = sqlx::query!(
        "SELECT name, old_oid, new_oid FROM ref_updates WHERE push_id = $1 ORDER BY seq",
        push
    )
    .fetch_all(exec)
    .await?;
    Ok(Some((
        pusher.map(UserId::from_uuid),
        rows.into_iter()
            .map(|r| RefUpdate {
                name: r.name,
                old: r.old_oid.unwrap_or_else(|| ZERO.to_owned()),
                new: r.new_oid.unwrap_or_else(|| ZERO.to_owned()),
            })
            .collect(),
    )))
}

/// Where the ref last pointed to when `push` was made, and who had moved it
/// there, whatever became of it since. `None` if no push knows it.
pub async fn last_moved_to(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    name: &[u8],
    push: uuid::Uuid,
) -> Result<Option<(String, Option<UserId>)>, DbError> {
    let row = sqlx::query!(
        r#"SELECT u.new_oid AS "oid!", p.pusher_id
             FROM push_events p JOIN ref_updates u ON u.push_id = p.id
            WHERE p.repo_id = $1 AND u.name = $2 AND u.new_oid IS NOT NULL
              AND p.created_at <= (SELECT created_at FROM push_events WHERE id = $3)
            ORDER BY p.created_at DESC, u.seq DESC LIMIT 1"#,
        repo.as_uuid(),
        name,
        push
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| (r.oid, r.pusher_id.map(UserId::from_uuid))))
}

/// Branches `pusher` pushed to `repo` over Git (HTTP or SSH) since `since`,
/// newest first; merges and other updates Slath made for them aren't pushes.
pub async fn recent_branch_pushes(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    pusher: UserId,
    since: time::OffsetDateTime,
) -> Result<Vec<Vec<u8>>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT u.name AS "name!", max(p.created_at) AS "at!"
           FROM push_events p JOIN ref_updates u ON u.push_id = p.id
           WHERE p.repo_id = $1 AND p.pusher_id = $2 AND p.created_at > $3
             AND p.transport IN ('http', 'ssh')
             AND u.new_oid IS NOT NULL AND u.name LIKE 'refs/heads/%'
           GROUP BY u.name ORDER BY 2 DESC LIMIT 20"#,
        repo.as_uuid(),
        pusher.as_uuid(),
        since
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| r.name).collect())
}

/// Whether a CI job pushed this.
pub async fn is_by_job(exec: impl PgExecutor<'_>, push: uuid::Uuid) -> Result<bool, DbError> {
    let by_job = sqlx::query_scalar!(
        r#"SELECT ci_job_id IS NOT NULL AS "by_job!" FROM push_events WHERE id = $1"#,
        push
    );
    Ok(by_job.fetch_optional(exec).await?.unwrap_or(false))
}

/// How a push arrived: `http`, `ssh`, `internal`, or `reconcile`.
pub async fn push_transport(
    exec: impl PgExecutor<'_>,
    push: uuid::Uuid,
) -> Result<Option<String>, DbError> {
    Ok(
        sqlx::query_scalar!("SELECT transport FROM push_events WHERE id = $1", push)
            .fetch_optional(exec)
            .await?,
    )
}

/// Everyone who has had a part in the head of a branch or tag: the last who
/// stood behind it, by a push or a merge, and those for whom Slath has
/// updated it since. An entry is `None` for a deploy key or a deleted
/// account. `None` as a whole if the log doesn't tell: it doesn't know the
/// head, nobody stood behind it, or there are more than `most`.
pub async fn pushers_of_head(
    exec: impl PgExecutor<'_> + Copy,
    repo: RepoId,
    name: &[u8],
    head: &str,
    most: i64,
) -> Result<Option<Vec<Option<UserId>>>, DbError> {
    let last = sqlx::query!(
        "SELECT p.id, p.created_at FROM push_events p JOIN ref_updates u ON u.push_id = p.id
         WHERE p.repo_id = $1 AND u.name = $2 AND u.new_oid = $3
         ORDER BY p.created_at DESC, p.id DESC LIMIT 1",
        repo.as_uuid(),
        name,
        head
    )
    .fetch_optional(exec)
    .await?;
    let Some(last) = last else {
        return Ok(None);
    };
    let vouched = sqlx::query!(
        "SELECT p.id, p.created_at FROM push_events p JOIN ref_updates u ON u.push_id = p.id
         WHERE p.repo_id = $1 AND u.name = $2 AND u.new_oid IS NOT NULL
             AND (p.transport <> 'internal' OR p.relayed IS FALSE)
             AND (p.created_at, p.id) <= ($3, $4)
         ORDER BY p.created_at DESC, p.id DESC LIMIT 1",
        repo.as_uuid(),
        name,
        last.created_at,
        last.id
    )
    .fetch_optional(exec)
    .await?;
    let Some(vouched) = vouched else {
        return Ok(None);
    };
    let pushers = sqlx::query_scalar!(
        "SELECT p.pusher_id FROM push_events p JOIN ref_updates u ON u.push_id = p.id
         WHERE p.repo_id = $1 AND u.name = $2 AND u.new_oid IS NOT NULL
             AND (p.created_at, p.id) BETWEEN ($3, $4) AND ($5, $6)
         LIMIT $7",
        repo.as_uuid(),
        name,
        vouched.created_at,
        vouched.id,
        last.created_at,
        last.id,
        most.saturating_add(1)
    )
    .fetch_all(exec)
    .await?;
    if i64::try_from(pushers.len()).unwrap_or(i64::MAX) > most {
        return Ok(None);
    }
    let pushers = pushers.into_iter().map(|id| id.map(UserId::from_uuid));
    Ok(Some(pushers.collect()))
}
