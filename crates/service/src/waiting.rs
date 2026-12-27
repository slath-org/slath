// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whose turn it is on a merge request, and review reminders.
//!
//! An open merge request that isn't a draft waits on its pending
//! reviewers (since they were asked, or asked again) and, while a request
//! for changes blocks it, on its author (since the newest one). An hourly
//! sweep reminds each of them once per age the repository sets: a
//! reviewer (or a team's members) and the author for a reviewer's wait,
//! the author alone for their own. Every reminder is a notification, so
//! read access is checked again when it's delivered.

use slath_core::authz::{Action, Subject};
use slath_core::ids::{MergeRequestId, UserId};
use slath_db::merge_requests::MergeRequest;
use time::OffsetDateTime;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::mr_reviews::Requirement;
use crate::repos::RepoAccess;

/// Most reminder ages a repository may set.
pub const MAX_AGES: usize = 3;
/// The longest reminder age, in days.
pub const MAX_AGE_DAYS: i16 = 60;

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

impl WaitingOn {
    /// What the reminder ledger calls it.
    #[must_use]
    pub fn entry(&self) -> String {
        match (self.kind, self.user, self.team) {
            ("author", _, _) => "author".to_owned(),
            (_, Some(u), _) => format!("user:{u}"),
            (_, _, Some(t)) => format!("team:{t}"),
            _ => "unknown".to_owned(),
        }
    }
}

/// Reminder ages from a setting's text, such as `2, 7`: ascending,
/// distinct, at most [`MAX_AGES`], each 1 to [`MAX_AGE_DAYS`]; empty
/// turns reminders off.
///
/// # Errors
///
/// What's wrong with the text, in words.
pub fn parse_ages(text: &str) -> std::result::Result<Vec<i16>, String> {
    let mut out = Vec::new();
    for part in text.split([',', ' ']).filter(|p| !p.trim().is_empty()) {
        let n: i16 = part
            .trim()
            .parse()
            .map_err(|_| format!("{} isn't a number of days.", part.trim()))?;
        out.push(n);
    }
    check_ages(&out)?;
    Ok(out)
}

/// Checks reminder ages as [`parse_ages`] describes them.
///
/// # Errors
///
/// What's wrong with them, in words.
pub fn check_ages(ages: &[i16]) -> std::result::Result<(), String> {
    if ages.len() > MAX_AGES {
        return Err(format!("Set at most {MAX_AGES} ages."));
    }
    if ages.iter().any(|d| !(1..=MAX_AGE_DAYS).contains(d)) {
        return Err(format!("Each age is 1 to {MAX_AGE_DAYS} days."));
    }
    if ages.windows(2).any(|w| w[0] >= w[1]) {
        return Err("List the ages from the shortest, each once.".to_owned());
    }
    Ok(())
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

/// The latest of `ages` that `since` has passed by `now`.
fn passed_age(ages: &[i16], since: OffsetDateTime, now: OffsetDateTime) -> Option<i16> {
    let days = (now - since).whole_days();
    ages.iter().rev().copied().find(|a| days >= i64::from(*a))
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

    /// Sends the review reminders that are due, before and after landing;
    /// returns how many parties were reminded.
    pub async fn sweep_review_reminders(&self) -> Result<usize> {
        let limit =
            i64::try_from(self.config.limits.review_reminders_per_sweep).unwrap_or(i64::MAX);
        let now = OffsetDateTime::now_utc();
        let mut sent = 0;
        for id in slath_db::waiting::candidates(&self.pool, limit).await? {
            match self.remind(id, now).await {
                Ok(n) => sent += n,
                Err(e) => tracing::warn!(error = %e, mr = %id, "a review reminder failed"),
            }
        }
        Ok(sent + self.remind_of_landings(limit).await?)
    }

    /// The reminders due on one merge request.
    async fn remind(&self, id: MergeRequestId, now: OffsetDateTime) -> Result<usize> {
        let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
            return Ok(0);
        };
        let ages = slath_db::waiting::days(&self.pool, m.repo_id).await?;
        let a = self
            .repo_access_by_id(&Subject::System, m.repo_id, Action::RepoRead)
            .await?;
        let mb = self.mr_mergeability(&a, &m).await?;
        let mut sent = 0;
        for w in &mb.waiting_on {
            let Some(age) = passed_age(&ages, w.since, now) else {
                continue;
            };
            // Recorded first: a reminder is sent at most once.
            if !slath_db::waiting::record(&self.pool, m.id, &w.entry(), w.since, age).await? {
                continue;
            }
            let wait = waited(w.since, now);
            let mut notices: Vec<(Vec<UserId>, String)> = Vec::new();
            match (w.kind, w.user, w.team) {
                ("author", Some(u), _) => {
                    notices.push((
                        vec![u],
                        format!("Waiting on you for {wait}: changes were requested."),
                    ));
                }
                (_, reviewer, team) => {
                    let asked = match (reviewer, team) {
                        (Some(u), _) => vec![u],
                        (_, Some(t)) => slath_db::waiting::team_members(&self.pool, t).await?,
                        _ => Vec::new(),
                    };
                    notices.push((asked, format!("Waiting for your review for {wait}.")));
                    if let Some(author) = m.author_id {
                        notices.push((
                            vec![author],
                            format!("Waiting on {}'s review for {wait}.", w.name),
                        ));
                    }
                }
            }
            for (users, summary) in notices {
                self.notify_mr(
                    None,
                    &m,
                    crate::notifications::MrActivity::Reminder { users, summary },
                )
                .await;
            }
            sent += 1;
        }
        Ok(sent)
    }

    /// A repository's reminder ages as their setting's text (`2, 7`).
    pub async fn review_reminder_text(&self, repo: slath_core::ids::RepoId) -> Result<String> {
        let days = slath_db::waiting::days(&self.pool, repo).await?;
        Ok(days
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "))
    }

    /// Sets a repository's reminder ages (those who change its
    /// settings); empty turns reminders off.
    pub async fn set_review_reminder_days(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        ages: &[i16],
    ) -> Result<()> {
        self.authorize(subject, a, Action::RepoSettings)?;
        check_ages(ages)
            .map_err(|e| ServiceError::invalid("review_reminder_days", "invalid", e))?;
        slath_db::waiting::set_days(&self.pool, a.repo.id, ages).await?;
        self.audit(
            subject,
            "repo.review_reminders",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({ "days": ages }),
        )
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_parse_and_are_checked() {
        assert_eq!(parse_ages("2, 7"), Ok(vec![2, 7]));
        assert_eq!(parse_ages(" 1 3 30 "), Ok(vec![1, 3, 30]));
        assert_eq!(parse_ages(""), Ok(vec![]));
        for bad in ["0", "61", "7, 2", "2, 2", "1, 2, 3, 4", "two", "-1"] {
            assert!(parse_ages(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_latest_passed_age_is_due() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100);
        let ago = |d: i64| now - time::Duration::days(d) - time::Duration::minutes(1);
        assert_eq!(passed_age(&[2, 7], ago(1), now), None);
        assert_eq!(passed_age(&[2, 7], ago(2), now), Some(2));
        assert_eq!(passed_age(&[2, 7], ago(9), now), Some(7));
        assert_eq!(passed_age(&[], ago(9), now), None);
    }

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
