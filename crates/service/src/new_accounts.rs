// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Limits for accounts that strangers have made lately.
//!
//! They hold only among strangers: not where the account has a role, and not
//! for accounts that an administrator, an invitation, or the organization's
//! own sign-in has brought. What a bot makes counts for whose bot it is.

use slath_core::authz::Subject;
use slath_db::new_accounts::{self as db, Made};
use time::macros::format_description;
use time::{Duration, OffsetDateTime};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// Why something new was refused: a limit for accounts that are new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccountLimit {
    pub most: u32,
    made: Made,
    /// From then on the account isn't new.
    pub until: OffsetDateTime,
    /// Seconds until the next one is allowed.
    pub retry_after: u64,
}

impl std::fmt::Display for NewAccountLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = match self.made {
            Made::Item => "issues and merge requests",
            Made::Comment => "comments",
            Made::Repository => "repositories",
        };
        let minute = format_description!("[year]-[month]-[day] [hour]:[minute] UTC");
        let until = self.until.to_offset(time::UtcOffset::UTC).format(&minute);
        write!(f, "Your account is new. ")?;
        match (self.most, until) {
            (0, Ok(until)) => write!(f, "It can make {what} from {until} on."),
            (0, Err(_)) => write!(f, "It can’t make {what} yet."),
            (most, until) => {
                write!(f, "It can make {most} {what} a day")?;
                until.map_or(Ok(()), |until| write!(f, " until {until}"))?;
                write!(f, ". Try again later.")
            }
        }
    }
}

impl Services {
    /// Counts one more of what an account makes in a repository of
    /// somebody it has nothing to do with (or, without one, of the
    /// repositories it makes) while it's new, and refuses it past the limit.
    pub(crate) async fn count_new_account(
        &self,
        subject: &Subject,
        made: Made,
        at: Option<&RepoAccess>,
    ) -> Result<()> {
        let limits = &self.config.limits;
        let new_for = Duration::days(i64::from(limits.new_account_days));
        let Subject::User { id, .. } = subject else {
            return Ok(());
        };
        if new_for.is_zero() || at.is_some_and(|a| a.ctx.role.is_some()) {
            return Ok(());
        }
        let now = OffsetDateTime::now_utc();
        let Some((person, since)) = db::stranger(&self.pool, *id, now - new_for).await? else {
            return Ok(());
        };
        let most = match made {
            Made::Item => limits.new_account_items_per_day,
            Made::Comment => limits.new_account_comments_per_day,
            Made::Repository => limits.new_account_repositories_per_day,
        };
        let counted = db::count_one(&self.pool, person, made, i64::from(most)).await?;
        let Err(oldest) = counted else {
            return Ok(());
        };
        let until = since + new_for;
        let next = oldest.map_or(until, |oldest| until.min(oldest + Duration::DAY));
        let retry_after = u64::try_from((next - now).whole_seconds()).unwrap_or(0);
        Err(ServiceError::NewAccount(NewAccountLimit {
            most,
            made,
            until,
            retry_after: retry_after.max(1),
        }))
    }
}
