// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whose turn it is on a merge request: an open merge request that isn't
//! a draft waits on its pending reviewers (since they were asked, or asked
//! again) and, while a request for changes blocks it, on its author
//! (since the newest one).

use slath_core::ids::UserId;
use slath_db::merge_requests::MergeRequest;
use time::OffsetDateTime;

use crate::Services;
use crate::error::Result;
use crate::mr_reviews::Requirement;

/// One party a merge request waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingOn {
    /// `reviewer` or `author`.
    pub kind: &'static str,
    pub user: Option<UserId>,
    pub team: Option<uuid::Uuid>,
    /// The user's name or `org/team`.
    pub name: String,
    pub since: OffsetDateTime,
}

/// "3 days", "1 day", "5 hours", or "less than an hour".
#[must_use]
pub fn waited(since: OffsetDateTime, now: OffsetDateTime) -> String {
    let d = now - since;
    match (d.whole_days(), d.whole_hours()) {
        (1, _) => "1 day".to_owned(),
        (n, _) if n > 1 => format!("{n} days"),
        (_, 1) => "1 hour".to_owned(),
        (_, h) if h > 1 => format!("{h} hours"),
        _ => "less than an hour".to_owned(),
    }
}

impl Services {
    /// Whom `m` waits on, oldest first, given its requirements.
    pub(crate) async fn waiting_on(
        &self,
        m: &MergeRequest,
        requirements: &[Requirement],
    ) -> Result<Vec<WaitingOn>> {
        if m.state != "open" || m.draft {
            return Ok(Vec::new());
        }
        let mut out: Vec<WaitingOn> = slath_db::waiting::pending(&self.pool, m.id)
            .await?
            .into_iter()
            .map(|p| WaitingOn {
                kind: "reviewer",
                user: p.user,
                team: p.team,
                name: p.name,
                since: p.since,
            })
            .collect();
        let changes_block = requirements
            .iter()
            .any(|r| r.key == "changes_requested" && r.state != "met");
        if changes_block
            && let Some(author) = m.author_id
            && let Some(since) = slath_db::waiting::newest_change_request(&self.pool, m.id).await?
            && let Some(u) = slath_db::users::get(&self.pool, author).await?
        {
            out.push(WaitingOn {
                kind: "author",
                user: Some(author),
                team: None,
                name: u.name,
                since,
            });
        }
        out.sort_by_key(|w| w.since);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_read_in_days_or_hours() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100);
        assert_eq!(waited(now - time::Duration::days(3), now), "3 days");
        assert_eq!(waited(now - time::Duration::hours(25), now), "1 day");
        assert_eq!(waited(now - time::Duration::hours(5), now), "5 hours");
        assert_eq!(
            waited(now - time::Duration::minutes(5), now),
            "less than an hour"
        );
    }
}
