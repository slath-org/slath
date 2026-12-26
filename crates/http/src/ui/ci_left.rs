// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long a job or a run may still take, in words that don't claim more
//! than is known.

use slath_service::ci_times::{Expected, Left};

/// What's left of a run.
pub(super) fn of_run(left: Left) -> String {
    match left {
        Left::About(seconds) => format!("about {} left", rough(seconds)),
        Left::Between(from, to) => between(from, to),
        Left::Overdue => "longer than usual".to_owned(),
    }
}

/// What's left of a job. The time that it has taken stands beside it.
pub(super) fn of_job(expected: Expected) -> String {
    match expected.left {
        Left::Overdue => format!("usually {}", rough(expected.usual)),
        left => of_run(left),
    }
}

/// When it ends at the latest, in seconds from now, as far as it's known.
pub(super) fn end(left: Left) -> i64 {
    match left {
        Left::About(seconds) | Left::Between(_, seconds) => seconds,
        Left::Overdue => 0,
    }
}

fn between(from: i64, to: i64) -> String {
    let (least, most) = (from / 60, minutes(to));
    if to < 90 || most > 90 || least >= most {
        return format!("up to {} left", rough(to));
    }
    match least {
        0 => format!("up to {most} min left"),
        _ => format!("{least} to {most} min left"),
    }
}

/// Never less than there is, so nobody waits for longer than it says.
fn minutes(seconds: i64) -> i64 {
    seconds.max(0).saturating_add(59) / 60
}

fn rough(seconds: i64) -> String {
    match minutes(seconds) {
        _ if seconds < 90 => format!("{} s", (seconds.max(1) + 9) / 10 * 10),
        few @ ..=90 => format!("{few} min"),
        // To ten minutes.
        many => match ((many + 9) / 10 * 10 / 60, (many + 9) / 10 * 10 % 60) {
            (hours, 0) => format!("{hours} h"),
            (hours, rest) => format!("{hours} h {rest} min"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_23_the_time_left_is_said_roughly() {
        for (seconds, text) in [
            (0, "about 10 s left"),
            (31, "about 40 s left"),
            (89, "about 90 s left"),
            (90, "about 2 min left"),
            (180, "about 3 min left"),
            (181, "about 4 min left"),
            (90 * 60, "about 90 min left"),
            (91 * 60, "about 1 h 40 min left"),
            (111 * 60, "about 2 h left"),
        ] {
            assert_eq!(of_run(Left::About(seconds)), text);
        }
        for ((from, to), text) in [
            ((0, 45), "up to 50 s left"),
            ((0, 200), "up to 4 min left"),
            ((130, 350), "2 to 6 min left"),
            ((600, 9000), "up to 2 h 30 min left"),
        ] {
            assert_eq!(of_run(Left::Between(from, to)), text);
        }
    }

    #[test]
    fn conf_ci_23_what_takes_longer_than_usual_says_so() {
        assert_eq!(of_run(Left::Overdue), "longer than usual");
        let late = Expected {
            left: Left::Overdue,
            usual: 170,
        };
        assert_eq!(of_job(late), "usually 3 min");
        assert_eq!(end(Left::Overdue), 0);
    }
}
