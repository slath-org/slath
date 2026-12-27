// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runners in the settings of CI: what each is doing, how long jobs wait
//! for one, and which jobs can't get any.

use slath_db::runners::Listed;
use slath_service::runner_about;
use slath_service::runner_health::{Health, Stuck, Waits, Why};
use time::Duration;

use super::Time;
use super::ci_runs::in_words;
use crate::AppState;

pub(super) struct RunnerRow {
    pub id: String,
    pub name: String,
    pub labels: Vec<String>,
    pub system: String,
    /// The names of a tone and an icon, and the state in words.
    pub state: (&'static str, &'static str, String),
    /// How many of its places have a job; missing until it has said how
    /// many there are.
    pub places: Option<Places>,
    pub seen: Option<Time>,
    pub version: String,
    pub is_outdated: bool,
    /// Its jobs run in containers, so it may get code from outside.
    pub is_apart: bool,
    pub is_ephemeral: bool,
    pub accepts_external: bool,
    pub is_disabled: bool,
}

impl RunnerRow {
    pub fn new(state: &AppState, listed: Listed) -> Self {
        let is_online = state.services.is_online(&listed.runner);
        let about = runner_about::about(&listed);
        let running = listed.running_jobs;
        let r = listed.runner;
        let shown = match running {
            _ if r.is_disabled => ("unknown", "circle-dashed", "Gets no jobs".to_owned()),
            _ if !is_online => ("blocking", "circle-x", "Offline".to_owned()),
            0 => ("done", "circle-check", "Ready".to_owned()),
            1 => ("waiting", "activity", "Running 1 job".to_owned()),
            n => ("waiting", "activity", format!("Running {n} jobs")),
        };
        // One job isn't worth a drawing.
        let places = about.filter(|about| about.jobs > 1 && is_online);
        Self {
            id: r.id.to_string(),
            name: r.name,
            labels: r.labels,
            system: format!("{} {}", r.os, r.arch),
            state: shown,
            places: places.map(|about| Places::new(running, about.jobs.into())),
            seen: r.last_seen_at.filter(|_| !is_online).map(Into::into),
            is_outdated: slath_service::updates::is_outdated(&r.version),
            version: r.version,
            is_apart: r.mode != "host",
            is_ephemeral: r.is_ephemeral,
            accepts_external: r.accepts_external,
            is_disabled: r.is_disabled,
        }
    }
}

/// The places of a runner for jobs, drawn as squares: those with a job are
/// filled. Too many for that are one bar.
#[derive(Debug, PartialEq)]
pub(super) struct Places {
    pub words: String,
    pub width: i64,
    pub squares: Vec<Square>,
}

/// Where it starts, how wide it is, and whether it's filled.
#[derive(Debug, PartialEq)]
pub(super) struct Square {
    pub x: i64,
    pub width: i64,
    pub is_used: bool,
}

const SQUARE: i64 = 8;
const GAP: i64 = 2;
const MOST_SQUARES: i64 = 12;

impl Places {
    pub fn new(used: i64, all: i64) -> Self {
        // It may have been started again with fewer.
        let all = all.max(used);
        let words = format!("{used} of {all} places in use");
        let square = |x, width, is_used| Square { x, width, is_used };
        if all <= MOST_SQUARES {
            let squares = (0..all).map(|n| square(n * (SQUARE + GAP), SQUARE, n < used));
            return Self {
                words,
                width: all * (SQUARE + GAP) - GAP,
                squares: squares.collect(),
            };
        }
        let width = MOST_SQUARES * (SQUARE + GAP) - GAP;
        // Something is never shown as nothing or all.
        let filled = (width * used + all / 2) / all;
        let filled = match used {
            0 => 0,
            _ if used == all => width,
            _ => filled.clamp(SQUARE / 2, width - SQUARE / 2),
        };
        let mut squares = Vec::new();
        if filled > 0 {
            squares.push(square(0, filled, true));
        }
        if filled < width {
            squares.push(square(filled, width - filled, false));
        }
        Self {
            words,
            width,
            squares,
        }
    }
}

/// Jobs that no runner can take.
pub(super) struct StuckRow {
    pub labels: Vec<String>,
    pub jobs: i64,
    pub since: Time,
    pub why: &'static str,
}

impl From<Stuck> for StuckRow {
    fn from(stuck: Stuck) -> Self {
        Self {
            labels: stuck.labels,
            jobs: stuck.jobs,
            since: stuck.since.into(),
            why: match stuck.why {
                Why::NoLabels => "No runner has these labels.",
                Why::Disabled => "The runners with these labels get no jobs.",
                Why::External => "The runners with these labels refuse code from outside.",
            },
        }
    }
}

/// How long jobs waited in each of the last 24 hours, as columns, the
/// newest at the right.
#[derive(Debug, PartialEq)]
pub(super) struct WaitGraph {
    pub jobs: i64,
    pub typical: String,
    /// Empty if it's the same.
    pub longest: String,
    pub columns: Vec<Column>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Column {
    pub x: i32,
    pub height: i64,
    pub words: String,
}

impl WaitGraph {
    pub const HEIGHT: i64 = 40;
    pub const COLUMN: i32 = 10;
    /// Shorter waits fill only a part of the height, so that a few seconds
    /// don't look like much.
    const LEAST: f64 = 60.0;

    /// Nothing if no job has started.
    pub fn new(health: &Health) -> Option<Self> {
        let day = health.day;
        if day.jobs == 0 {
            return None;
        }
        let most = day.longest.max(Self::LEAST);
        let column = |(ago, waits): &(i32, Waits)| Column {
            x: (23 - ago) * Self::COLUMN,
            // At least a line where there were jobs.
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            height: ((waits.longest / most * Self::HEIGHT as f64).round() as i64).max(2),
            words: format!(
                "{}: {}, the longest wait {}",
                match ago {
                    0 => "The last hour".to_owned(),
                    1 => "1 to 2 hours ago".to_owned(),
                    n => format!("{n} to {} hours ago", n + 1),
                },
                match waits.jobs {
                    1 => "1 job".to_owned(),
                    n => format!("{n} jobs"),
                },
                wait(waits.longest)
            ),
        };
        let (typical, longest) = (wait(day.typical), wait(day.longest));
        Some(Self {
            jobs: day.jobs,
            columns: health.hours.iter().map(column).collect(),
            longest: if longest == typical {
                String::new()
            } else {
                longest
            },
            typical,
        })
    }
}

fn wait(seconds: f64) -> String {
    if seconds < 1.0 {
        "less than 1 s".to_owned()
    } else {
        in_words(Duration::seconds_f64(seconds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(used: i64, all: i64) -> (String, Vec<(i64, i64, bool)>) {
        let places = Places::new(used, all);
        let squares = places.squares.iter();
        let squares = squares.map(|s| (s.x, s.width, s.is_used)).collect();
        let last = places.squares.last();
        assert_eq!(last.map(|s| s.x + s.width), Some(places.width));
        (places.words, squares)
    }

    #[test]
    fn places_are_squares_or_a_bar() {
        let (words, squares) = drawn(1, 3);
        assert_eq!(words, "1 of 3 places in use");
        assert_eq!(squares, [(0, 8, true), (10, 8, false), (20, 8, false)]);
        // Started again with fewer while jobs run.
        assert_eq!(drawn(3, 2).0, "3 of 3 places in use");
        for (used, filled) in [(0, 0), (1, 4), (500, 59), (999, 114), (1000, 118)] {
            let (_, bar) = drawn(used, 1000);
            let is_used = bar.iter().filter(|part| part.2);
            assert_eq!(is_used.map(|part| part.1).sum::<i64>(), filled, "{used}");
        }
    }

    #[test]
    fn short_waits_look_short() {
        let waits = |jobs, typical, longest| Waits {
            jobs,
            typical,
            longest,
        };
        let health = |day, hours| Health {
            day,
            hours,
            stuck: Vec::new(),
        };
        assert_eq!(WaitGraph::new(&health(Waits::default(), Vec::new())), None);
        let one = waits(1, 0.4, 0.4);
        let graph = WaitGraph::new(&health(one, vec![(0, one)])).unwrap_or_else(|| panic!());
        assert_eq!((&*graph.typical, &*graph.longest), ("less than 1 s", ""));
        assert_eq!((graph.columns[0].x, graph.columns[0].height), (230, 2));
        let hours = vec![(1, waits(1, 3.0, 3.0)), (23, waits(4, 2.0, 120.0))];
        let graph = WaitGraph::new(&health(waits(5, 2.0, 120.0), hours));
        let graph = graph.unwrap_or_else(|| panic!());
        assert_eq!((&*graph.typical, &*graph.longest), ("2 s", "2 min 0 s"));
        let drawn: Vec<_> = graph.columns.iter().map(|c| (c.x, c.height)).collect();
        assert_eq!(drawn, [(220, 2), (0, 40)]);
        assert_eq!(
            graph.columns[1].words,
            "23 to 24 hours ago: 4 jobs, the longest wait 2 min 0 s"
        );
    }
}
