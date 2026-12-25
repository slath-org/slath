// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Schedules: `minute hour day month weekday`, in UTC.

/// The shortest time between two runs, in minutes.
pub const MIN_INTERVAL: u32 = 5;

/// The longest text of a schedule, in bytes: enough for a list of minutes
/// and hours.
const MAX_LEN: usize = 200;

/// When a schedule is due. Each field is a set of numbers, one bit each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    /// As it was written, with single spaces.
    pub text: String,
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// Both the day and the weekday are limited: then either is enough.
    either_day: bool,
}

/// A minute to compare with a schedule. Weekdays count from Sunday, 0.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    pub minute: u32,
    pub hour: u32,
    pub day: u32,
    pub month: u32,
    pub weekday: u32,
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

impl Cron {
    pub fn parse(text: &str) -> Result<Self, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err("a schedule has five fields: minute, hour, day, month, weekday".into());
        };
        let text = fields.join(" ");
        if text.len() > MAX_LEN {
            return Err(format!(
                "a schedule can't have more than {MAX_LEN} characters"
            ));
        }
        let cron = Self {
            text,
            minutes: field(minute, "minute", 0..=59, &[])?,
            hours: field(hour, "hour", 0..=23, &[])?,
            days: field(day, "day", 1..=31, &[])?,
            months: field(month, "month", 1..=12, &MONTHS)?,
            weekdays: field(weekday, "weekday", 0..=6, &WEEKDAYS)?,
            either_day: !day.starts_with('*') && !weekday.starts_with('*'),
        };
        if cron.shortest_interval() < MIN_INTERVAL {
            return Err(format!(
                "a schedule can't run more often than every {MIN_INTERVAL} minutes"
            ));
        }
        Ok(cron)
    }

    pub fn is_due(&self, at: Moment) -> bool {
        has(self.minutes, at.minute) && has(self.hours, at.hour) && self.is_due_on_day(at)
    }

    /// Whether it's due at some time of the moment's day.
    pub fn is_due_on_day(&self, at: Moment) -> bool {
        let day = has(self.days, at.day);
        let weekday = has(self.weekdays, at.weekday);
        has(self.months, at.month)
            && if self.either_day {
                day || weekday
            } else {
                day && weekday
            }
    }

    fn shortest_interval(&self) -> u32 {
        let minutes: Vec<u32> = (0..60).filter(|n| self.minutes & (1 << n) != 0).collect();
        let within = minutes.windows(2).map(|pair| pair[1] - pair[0]).min();
        // From the last minute of an hour to the first of the next, if it
        // runs in both.
        let next_hour = |h: u32| self.hours & (1 << ((h + 1) % 24)) != 0;
        let adjacent = (0..24).any(|h| self.hours & (1 << h) != 0 && next_hour(h));
        let across = match (minutes.first(), minutes.last()) {
            (Some(first), Some(last)) if adjacent => 60 + first - last,
            _ => 60,
        };
        within.unwrap_or(60).min(across)
    }
}

fn has(set: u64, n: u32) -> bool {
    n < 64 && set & (1 << n) != 0
}

/// `*`, `5`, `MON-FRI`, `*/15`, `10-50/20`, or several with commas.
fn field(
    text: &str,
    name: &str,
    range: std::ops::RangeInclusive<u32>,
    names: &[&str],
) -> Result<u64, String> {
    let (min, max) = (*range.start(), *range.end());
    let invalid = |part: &str| format!("`{part}` isn't a valid {name} ({min} to {max})");
    let number = |part: &str| {
        let named = names.iter().position(|n| n.eq_ignore_ascii_case(part));
        let number = match named.and_then(|i| u32::try_from(i).ok()) {
            Some(index) => Some(index + min),
            None if part.bytes().all(|b| b.is_ascii_digit()) => part.parse().ok(),
            None => None,
        };
        number
            .filter(|n| range.contains(n))
            .ok_or_else(|| invalid(part))
    };
    let mut set = 0;
    for part in text.split(',') {
        let (numbers, step) = match part.split_once('/') {
            Some((numbers, step)) => {
                let step = step.parse().ok().filter(|s| (1..=max).contains(s));
                (numbers, Some(step.ok_or_else(|| invalid(part))?))
            }
            None => (part, None),
        };
        let (from, to) = match numbers.split_once('-') {
            _ if numbers == "*" => (min, max),
            Some((from, to)) => (number(from)?, number(to)?),
            None if step.is_some() => (number(numbers)?, max),
            None => (number(numbers)?, number(numbers)?),
        };
        if from > to {
            return Err(format!("the range `{numbers}` is the wrong way round"));
        }
        for n in (from..=to).step_by(step.unwrap_or(1) as usize) {
            set |= 1 << n;
        }
    }
    Ok(set)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// 2026-12-22 is a Tuesday.
    fn due(cron: &str, hour: u32, minute: u32) -> bool {
        Cron::parse(cron).unwrap().is_due(Moment {
            minute,
            hour,
            day: 22,
            month: 12,
            weekday: 2,
        })
    }

    #[test]
    fn a_schedule_is_due_when_every_field_fits() {
        assert!(due("30 4 * * *", 4, 30));
        assert!(!due("30 4 * * *", 4, 31));
        assert!(due("*/15 * * * *", 7, 45));
        assert!(due("5/20 * * * *", 7, 45));
        assert!(!due("*/15 * * * *", 7, 40));
        assert!(due("0 0-6/3,12 * dec mon-fri", 12, 0));
        assert!(!due("0 0-6/3 * DEC MON-FRI", 5, 0));
        assert!(!due("0 0 * JAN *", 0, 0));
    }

    #[test]
    fn a_day_or_a_weekday_is_enough_if_both_are_limited() {
        assert!(due("0 0 1 * TUE", 0, 0));
        assert!(due("0 0 22 * SUN", 0, 0));
        assert!(!due("0 0 1 * SUN", 0, 0));
        assert!(!due("0 0 1 * *", 0, 0));
        assert!(!due("0 0 * * SUN", 0, 0));
    }

    #[test]
    fn mistakes_are_named() {
        for (cron, problem) in [
            ("* * *", "five fields"),
            ("60 * * * *", "`60` isn't a valid minute (0 to 59)"),
            ("0 0 0 * *", "`0` isn't a valid day (1 to 31)"),
            ("0 0 * * 7", "`7` isn't a valid weekday"),
            ("0 0 * FOO *", "`FOO` isn't a valid month"),
            ("0 5-3 * * *", "wrong way round"),
            ("*/0 * * * *", "`*/0` isn't a valid minute"),
            ("0 +3 * * *", "`+3` isn't a valid hour"),
            ("0 , * * *", "`` isn't"),
            (&format!("0 {}5 * * *", "5,".repeat(100)), "200 characters"),
        ] {
            let error = Cron::parse(cron).unwrap_err();
            assert!(error.contains(problem), "{cron}: {error}");
        }
    }

    #[test]
    fn a_schedule_runs_every_five_minutes_at_most() {
        for (cron, fits) in [
            ("* * * * *", false),
            ("*/4 * * * *", false),
            ("*/5 * * * *", true),
            ("*/7 * * * *", false), // from :56 to :00
            ("0,58 3 * * *", true),
            ("0,58 3,4 * * *", false),
            ("0,58 0,23 * * *", false),
        ] {
            assert_eq!(Cron::parse(cron).is_ok(), fits, "{cron}");
        }
    }
}
