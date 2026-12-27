// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whether something moved that a waiting request could show. The signals
//! only tell that it's worth reading again, not what changed.

use sqlx::PgExecutor;
use uuid::Uuid;

use crate::DbError;

/// The counter that triggers raise with everything a merge request's
/// readiness depends on: revisions, statuses, threads, reviews, its target
/// branch, protections, and who has access. With it, whether it's open, its
/// entry in a merge queue, and the signals of its work order, whose number
/// is in the name of its source branch.
pub async fn merge_requests(
    exec: impl PgExecutor<'_>,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, String)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.mr_id, concat_ws(' ', r.generation::text, m.state, o.xmin::text,
             (o.expires_at <= now())::text,
             (SELECT count(*) || '/' || count(p.approved_at) FROM work_order_plans p
              WHERE p.order_id = o.id),
             (SELECT 'queued ' || q.xmin FROM merge_queue_entries q WHERE q.mr_id = r.mr_id)
           ) AS "signal!"
           FROM mr_readiness r JOIN merge_requests m ON m.id = r.mr_id
           LEFT JOIN work_orders o ON o.repo_id = m.repo_id AND m.source_repo_id = m.repo_id
             AND o.number = substring(encode(m.source_ref, 'escape')
                                      FROM '^refs/heads/wo/([0-9]{1,9})/')::int
           WHERE r.mr_id = ANY($1)"#,
        ids
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.mr_id, r.signal)).collect())
}

/// The same for work orders: each write to the order's row changes its
/// `xmin`. Then its plans, whether its time is over, and its open merge
/// requests, whose source branches are below `wo/<number>/` (`0` is the
/// character after `/`).
pub async fn work_orders(
    exec: impl PgExecutor<'_>,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, String)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT o.id, concat_ws(' ', o.xmin::text, (o.expires_at <= now())::text,
             (SELECT count(*) || '/' || count(p.approved_at) FROM work_order_plans p
              WHERE p.order_id = o.id),
             (SELECT string_agg(m.number || ':' || r.generation, ',' ORDER BY m.number)
              FROM merge_requests m JOIN mr_readiness r ON r.mr_id = m.id
              WHERE m.source_repo_id = o.repo_id AND m.repo_id = o.repo_id AND m.state = 'open'
                AND m.source_ref > convert_to('refs/heads/wo/' || o.number || '/', 'UTF8')
                AND m.source_ref < convert_to('refs/heads/wo/' || o.number || '0', 'UTF8'))
           ) AS "signal!"
           FROM work_orders o WHERE o.id = ANY($1)"#,
        ids
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.signal)).collect())
}
