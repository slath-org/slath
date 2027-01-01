// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A repository's settings for merge requests. They are checked and saved
//! together, so that a mistake in one of them changes none.

use serde_json::{Value, json};
use slath_core::authz::{Action, Subject};
use slath_core::change_source::check_prefix;
use slath_db::outside::{Rules, Takes};

use crate::Services;
use crate::audit::Target;
use crate::change_sources::is_source;
use crate::error::{FieldError, Result, ServiceError};
use crate::involvement::DISCLOSURE_SETTINGS;
use crate::readiness::stalled_days;
use crate::repos::RepoAccess;
use crate::waiting::check_ages;

/// What somebody asks for. `None` leaves a setting as it is.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MrSettings<'a> {
    /// Days without activity that make a merge request stalled. Without a
    /// number, the organization's count, or the default.
    pub stalled_after_days: Option<Option<i64>>,
    /// At which ages reviewers and authors are reminded, or what's wrong
    /// with the text that was entered. None at all turns reminders off.
    pub review_reminder_days: Option<std::result::Result<Vec<i16>, String>>,
    /// Which branches open a merge request. Empty turns that off.
    pub change_source_prefix: Option<&'a str>,
    /// Which merge requests need a disclosure of AI involvement:
    /// `optional`, `outside`, or `everyone`.
    pub ai_disclosure: Option<&'a str>,
    /// Whose merge requests from outside it takes, and how many of one
    /// person at once.
    pub outside: Option<(&'a str, Option<i64>)>,
}

/// Settings that can be saved, without those that stay the same.
#[derive(Debug, Default)]
pub struct CheckedMrSettings {
    stalled_after_days: Option<Option<i16>>,
    review_reminder_days: Option<Vec<i16>>,
    change_source_prefix: Option<String>,
    ai_disclosure: Option<&'static str>,
    outside: Option<Rules>,
}

impl Services {
    /// Checks settings for somebody who may change them (administrators).
    /// The error names everything that's wrong.
    pub fn check_mr_settings(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        s: MrSettings<'_>,
    ) -> Result<CheckedMrSettings> {
        self.authorize(subject, a, Action::RepoSettings)?;
        let mut wrong: Vec<FieldError> = Vec::new();
        let mut checked = CheckedMrSettings::default();
        if let Some(days) = s.stalled_after_days {
            match days.map(stalled_days).transpose() {
                Ok(days) => checked.stalled_after_days = Some(days),
                Err(ServiceError::Invalid(errors)) => wrong.extend(errors),
                Err(e) => return Err(e),
            }
        }
        if let Some(ages) = s.review_reminder_days {
            match ages.and_then(|ages| check_ages(&ages).map(|()| ages)) {
                Ok(ages) => checked.review_reminder_days = Some(ages),
                Err(e) => wrong.push(FieldError::new("review_reminder_days", "invalid", e)),
            }
        }
        if let Some(prefix) = s.change_source_prefix.map(str::trim) {
            let field = "change_source_prefix";
            if let Err(e) = check_prefix(prefix) {
                wrong.push(FieldError::new(field, "invalid", e));
            } else if is_source(prefix, &a.repo.default_branch) {
                let why = "The default branch starts with this prefix; choose another.";
                wrong.push(FieldError::new(field, "default_branch", why));
            } else {
                checked.change_source_prefix = Some(prefix.to_owned());
            }
        }
        if let Some(value) = s.ai_disclosure {
            checked.ai_disclosure = DISCLOSURE_SETTINGS.iter().copied().find(|v| *v == value);
            if checked.ai_disclosure.is_none() {
                let why = "Choose optional, outside, or everyone.";
                wrong.push(FieldError::new("ai_disclosure", "invalid", why));
            }
        }
        if let Some((takes, most)) = s.outside {
            let takes = Takes::parse(takes);
            if takes.is_none() {
                let why = "Choose open, triage, or members.";
                wrong.push(FieldError::new("outside_merge_requests", "invalid", why));
            }
            let fits = |n: &i16| (1..=100).contains(n);
            let open_max = most.map(|n| i16::try_from(n).ok().filter(fits));
            if open_max == Some(None) {
                let why = "Enter a number from 1 to 100, or nothing for no limit.";
                wrong.push(FieldError::new("outside_open_max", "range", why));
            }
            checked.outside = takes.map(|takes| Rules {
                takes,
                open_max: open_max.flatten(),
            });
        }
        if wrong.is_empty() {
            Ok(checked.changes(a))
        } else {
            Err(ServiceError::Invalid(wrong))
        }
    }

    /// Saves settings that [`Services::check_mr_settings`] has checked.
    pub async fn save_mr_settings(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        s: CheckedMrSettings,
    ) -> Result<()> {
        self.authorize(subject, a, Action::RepoSettings)?;
        let id = a.repo.id;
        let mut changes: Vec<(&str, Value)> = Vec::new();
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        if let Some(days) = s.stalled_after_days {
            slath_db::repos::set_stalled_after_days(&mut *tx, id, days).await?;
            changes.push(("repo.stalled_after", json!({ "days": days })));
        }
        if let Some(days) = s.review_reminder_days {
            slath_db::waiting::set_days(&mut *tx, id, &days).await?;
            changes.push(("repo.review_reminders", json!({ "days": days })));
        }
        if let Some(prefix) = s.change_source_prefix {
            slath_db::repos::set_change_source_prefix(&mut *tx, id, &prefix).await?;
            changes.push(("repo.change_source_prefix", json!({ "prefix": prefix })));
        }
        if let Some(value) = s.ai_disclosure {
            slath_db::ai_disclosures::set_setting(&mut *tx, id, value).await?;
            changes.push(("repo.ai_disclosure", json!({ "ai_disclosure": value })));
        }
        if let Some(rules) = s.outside {
            slath_db::outside::set_rules(&mut *tx, id, rules).await?;
            let (takes, most) = (rules.takes.as_str(), rules.open_max);
            let details = json!({ "merge_requests": takes, "open_max": most });
            changes.push(("repo.outside", details));
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        for (event, details) in changes {
            let target = Target::repo(*id.as_uuid());
            self.audit(subject, event, target, details).await;
        }
        Ok(())
    }
}

impl CheckedMrSettings {
    /// Only what differs from the repository: a form sends all settings, and
    /// the audit log names those that somebody has changed.
    fn changes(self, a: &RepoAccess) -> Self {
        let r = &a.repo;
        Self {
            stalled_after_days: self
                .stalled_after_days
                .filter(|v| *v != r.stalled_after_days),
            review_reminder_days: self
                .review_reminder_days
                .filter(|v| *v != r.review_reminder_days),
            change_source_prefix: self
                .change_source_prefix
                .filter(|v| *v != r.change_source_prefix),
            ai_disclosure: self.ai_disclosure.filter(|v| *v != r.ai_disclosure),
            outside: self.outside.filter(|v| *v != Rules::of(r)),
        }
    }
}
