// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! When a workflow on a schedule is due next.

use slath_workflow::cron::{Cron, Moment};
use time::{Duration, OffsetDateTime, UtcOffset};

/// The longest that a date can take to come back: a 29 February does so
/// after eight years around 2100.
const MAX_DAYS: u32 = 8 * 366;

/// The first minute after `after` at which a schedule is due, in UTC. There
/// is none for a day that doesn't exist, such as 30 February.
pub fn next_due(cron: &Cron, after: OffsetDateTime) -> Option<OffsetDateTime> {
    let after = after.to_offset(UtcOffset::UTC);
    let mut date = after.date();
    for _ in 0..=MAX_DAYS {
        let midnight = date.midnight().assume_utc();
        if cron.is_due_on_day(moment(midnight)) {
            let minutes = (0..24 * 60).map(|minute| midnight + Duration::minutes(minute));
            let mut due = minutes.filter(|at| *at > after && cron.is_due(moment(*at)));
            if let Some(at) = due.next() {
                return Some(at);
            }
        }
        date = date.next_day()?;
    }
    None
}

fn moment(at: OffsetDateTime) -> Moment {
    Moment {
        minute: at.minute().into(),
        hour: at.hour().into(),
        day: at.day().into(),
        month: u8::from(at.month()).into(),
        weekday: at.weekday().number_days_from_sunday().into(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn conf_ci_01_schedule_finds_the_next_time_that_fits() {
        // A Friday.
        let after = datetime!(2026-12-25 04:30:20 UTC);
        for (cron, expected) in [
            ("*/5 * * * *", Some(datetime!(2026-12-25 04:35 UTC))),
            ("30 4 * * *", Some(datetime!(2026-12-26 04:30 UTC))),
            ("31 4 * * *", Some(datetime!(2026-12-25 04:31 UTC))),
            ("0 0 * * MON", Some(datetime!(2026-12-28 00:00 UTC))),
            ("0 0 1 * MON", Some(datetime!(2026-12-28 00:00 UTC))),
            ("0 12 1 1 *", Some(datetime!(2027-01-01 12:00 UTC))),
            ("0 0 29 2 *", Some(datetime!(2028-02-29 00:00 UTC))),
            ("0 0 30 2 *", None),
        ] {
            let parsed = Cron::parse(cron).unwrap();
            assert_eq!(next_due(&parsed, after), expected, "{cron}");
        }
        let leap = Cron::parse("0 0 29 2 *").unwrap();
        let next = next_due(&leap, datetime!(2096-02-29 00:00 UTC));
        assert_eq!(next, Some(datetime!(2104-02-29 00:00 UTC)));
    }

    #[test]
    fn a_time_is_never_due_twice() {
        let cron = Cron::parse("30 4 * * *").unwrap();
        let first = next_due(&cron, datetime!(2026-12-25 05:00 +02:00)).unwrap();
        assert_eq!(first, datetime!(2026-12-25 04:30 UTC));
        assert_eq!(
            next_due(&cron, first),
            Some(datetime!(2026-12-26 04:30 UTC))
        );
    }
}
