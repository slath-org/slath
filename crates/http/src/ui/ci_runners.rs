// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runners in the settings of CI: what each is doing, how long jobs wait
//! for one, which jobs can't get any, and the page of one runner.

use slath_core::ids::RunnerId;
use slath_db::runners::Listed;
use slath_runner_protocol::report::{Outcome, StepState};
use slath_runner_protocol::{Check, CheckStatus, Containers};
use slath_service::runner_about;
use slath_service::runner_health::{Health, RunnerJob, Stuck, Waits, Why};
use slath_service::runner_tests::{self, Setup};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::Time;
use super::ci_artifacts::size;
use super::ci_runs::{StateView, duration, in_words, part_of, state_view};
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
    /// It's on the server's machine, so it never does.
    pub is_next_to_server: bool,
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
            _ if r.is_next_to_server && r.mode == "host" => {
                ("blocking", "circle-x", "Gets no jobs".to_owned())
            }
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
            accepts_external: r.accepts_external && !r.is_next_to_server,
            is_next_to_server: r.is_next_to_server,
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
                Why::NoContainers => {
                    "They need containers, and the runners with these labels work without them."
                }
                Why::Isolated => {
                    "It’s bots’ code, which needs a runner for one job that accepts code from outside."
                }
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

/// What the page of a runner shows below its state.
pub(super) struct RunnerPage {
    pub row: RunnerRow,
    pub line: Option<TimeLine>,
    /// The last ones.
    pub jobs: Vec<JobRow>,
    /// The names and values that its configuration has.
    pub setup: Vec<(&'static str, String)>,
    pub checks: Vec<CheckRow>,
    pub passed: usize,
    pub checked: Option<Time>,
}

const JOBS_IN_WORDS: usize = 10;

impl RunnerPage {
    pub fn new(state: &AppState, listed: Listed, jobs: &[RunnerJob]) -> Self {
        let now = OffsetDateTime::now_utc();
        let about = runner_about::about(&listed);
        let mut setup = Vec::new();
        if let Some(about) = &about {
            let jobs = match about.jobs {
                1 => "1 job".to_owned(),
                n => format!("{n} jobs"),
            };
            setup.push(("At once", jobs));
            if let Some(containers) = &about.containers {
                setup.extend(limits(containers));
            }
        }
        let checks = runner_about::checks(&listed);
        let all = checks.len();
        let checks = checks.into_iter().filter(|c| c.status != CheckStatus::Ok);
        let checks: Vec<CheckRow> = checks.map(Into::into).collect();
        Self {
            line: TimeLine::new(jobs, now),
            jobs: jobs
                .iter()
                .take(JOBS_IN_WORDS)
                .map(|job| JobRow::new(job, now))
                .collect(),
            setup,
            passed: all - checks.len(),
            checks,
            checked: listed.checked_at.map(Into::into),
            row: RunnerRow::new(state, listed),
        }
    }
}

impl RunnerPage {
    pub fn passed_words(&self) -> String {
        match (self.checks.is_empty(), self.passed) {
            (true, n) => format!("All {n} checks passed"),
            (false, 1) => "1 other check passed".to_owned(),
            (false, n) => format!("{n} other checks passed"),
        }
    }
}

fn limits(containers: &Containers) -> [(&'static str, String); 5] {
    let bytes = |bytes: u64| size(i64::try_from(bytes).unwrap_or(i64::MAX));
    let c = containers;
    let root = match c.is_rootless {
        true => "without root’s rights",
        false => "with root’s rights",
    };
    [
        ("Engine", format!("{} {}, {root}", c.engine, c.version)),
        ("Usual image", c.image.clone()),
        ("Each container", {
            let memory = bytes(c.memory_bytes);
            let cpus = processors(c.cpu_millis);
            format!("{memory} of memory, {cpus}, {} processes", c.processes)
        }),
        ("Each job", format!("{} of disk space", bytes(c.disk_bytes))),
        ("Changing users", {
            let may = match (c.may_build_images, c.may_change_users) {
                (true, _) => "Allowed, and so is building images",
                (false, true) => "Allowed, so package managers and databases work",
                (false, false) => "Not allowed, so package managers and most databases don’t work",
            };
            may.to_owned()
        }),
    ]
}

fn processors(millis: u64) -> String {
    let (whole, tenths) = (millis / 1000, millis % 1000 / 100);
    match (whole, tenths) {
        (1, 0) => "1 processor".to_owned(),
        (n, 0) => format!("{n} processors"),
        (n, tenths) => format!("{n}.{tenths} processors"),
    }
}

/// Something that `slath-runner doctor` wasn't happy with.
pub(super) struct CheckRow {
    pub tone: &'static str,
    pub words: String,
    pub code: String,
}

impl From<Check> for CheckRow {
    fn from(check: Check) -> Self {
        let words = match check.code.as_str() {
            "config.valid" => "Its configuration can’t be read",
            "runner.private" => "Other users of the machine can read its credential",
            "git.works" => "Git doesn’t work",
            "host.user" => "Its jobs run as root",
            "limits.memory" => "Its jobs may use more memory than the machine can spare",
            "limits.disk" => "Its jobs may write more than is free",
            "engine.works" => "It has no container engine that works",
            "engine.rootless" => "Its container engine runs as root",
            "engine.container" => "It can’t start containers as it should",
            "engine.images" => "Its container engine can’t let jobs build images",
            "disk.low" => "Little disk space is left",
            "server.apart" => "A job that breaks out could reach Slath on its machine",
            // A newer runner has more.
            _ => "Something isn’t well",
        };
        Self {
            tone: match check.status {
                CheckStatus::Fail => "blocking",
                _ => "waiting",
            },
            words: words.to_owned(),
            code: check.code,
        }
    }
}

pub(super) struct JobRow {
    pub state: StateView,
    /// Its address, name, and repository, for whoever can see that.
    pub known: Option<(String, String, String)>,
    pub started: Time,
    pub took: String,
}

impl JobRow {
    fn new(job: &RunnerJob, now: OffsetDateTime) -> Self {
        let known = job.known.as_ref().map(|known| {
            let repo = format!("{}/{}", known.namespace, known.repo);
            let page = format!("/{repo}/runs/{}/jobs/{}", known.run, job.id);
            (page, known.name.clone(), repo)
        });
        Self {
            state: state_view(&job.state),
            known,
            started: job.started_at.into(),
            took: duration(Some(job.started_at), job.finished_at.unwrap_or(now)),
        }
    }
}

/// When a runner worked on its jobs: those side by side are in lanes above
/// each other.
#[derive(Debug, PartialEq)]
pub(super) struct TimeLine {
    pub from: String,
    pub lanes: usize,
    pub bars: Vec<LaneBar>,
}

/// In percent of the time, and which lane.
#[derive(Debug, PartialEq)]
pub(super) struct LaneBar {
    pub tone: &'static str,
    pub lane: usize,
    pub x: f64,
    pub width: f64,
    /// Which job it is, how it ended, and how long it took.
    pub words: String,
}

impl TimeLine {
    /// `jobs` are the last ones, the newest first. The time is long enough
    /// for all of them, but at least an hour and at most a day.
    fn new(jobs: &[RunnerJob], now: OffsetDateTime) -> Option<Self> {
        let first = jobs.last()?.started_at;
        let hours = (now - first).whole_minutes().max(0) / 60 + 1;
        let hours = hours.min(24);
        let whole = (now - Duration::hours(hours), now);
        // When each lane is free again.
        let mut lanes: Vec<OffsetDateTime> = Vec::new();
        let mut bars = Vec::with_capacity(jobs.len());
        for job in jobs.iter().rev() {
            let end = job.finished_at.unwrap_or(now).max(job.started_at);
            let lane = lanes.iter().position(|free| *free <= job.started_at);
            let lane = lane.unwrap_or_else(|| {
                lanes.push(end);
                lanes.len() - 1
            });
            lanes[lane] = end;
            let (x, to) = (part_of(whole, job.started_at), part_of(whole, end));
            // What was short is still seen.
            let width = (to - x).max(0.3);
            let state = state_view(&job.state);
            let took = in_words(end - job.started_at);
            let words = format!("{}, {took}", state.word);
            bars.push(LaneBar {
                words: match &job.known {
                    Some(known) => format!("{}: {words}", known.name),
                    None => words,
                },
                tone: state.tone,
                lane,
                x: x.min(100.0 - width),
                width,
            });
        }
        Some(Self {
            from: match hours {
                1 => "1 hour ago".to_owned(),
                n => format!("{n} hours ago"),
            },
            lanes: lanes.len(),
            bars,
        })
    }
}

/// A runner that somebody is setting up.
pub(super) struct NewRunner {
    /// What sets it up, shown once.
    pub command: Option<String>,
    /// Missing if the token can't be used anymore.
    pub expires: Option<Time>,
    pub steps: SetupSteps,
}

/// How far the setup of a runner is: it's registered, its machine is
/// checked, and it's connected.
pub(super) struct SetupSteps {
    /// Where to ask again.
    pub page: String,
    /// Each with its tone.
    pub steps: [(&'static str, &'static str); 3],
    pub problems: Vec<CheckRow>,
    /// Its page, name, and whether it can get a test job.
    pub runner: Option<(String, String, bool)>,
    /// Nothing more will happen.
    pub is_over: bool,
}

impl SetupSteps {
    /// `found` is missing for a new token.
    pub fn new(base: &str, registration: Uuid, found: Option<&Setup>) -> Self {
        let page = format!("{base}/runners/setup/{registration}");
        let (next, later) = ("waiting", "unknown");
        let words = ["Registered", "Machine checked", "Connected"];
        let steps = |tones: [&'static str; 3]| [0, 1, 2].map(|n| (tones[n], words[n]));
        let runner = match found {
            Some(Setup::Registered(runner)) => runner,
            _ => {
                return Self {
                    page,
                    steps: steps([next, later, later]),
                    problems: Vec::new(),
                    runner: None,
                    is_over: matches!(found, Some(Setup::Gone)),
                };
            }
        };
        let is_connected = runner.about.is_some();
        let checks = runner_about::checks(runner).into_iter();
        let problems = checks.filter(|check| check.status == CheckStatus::Fail);
        let problems: Vec<CheckRow> = problems.map(Into::into).collect();
        let checked = match (runner.checked_at.is_some(), is_connected) {
            _ if !problems.is_empty() => "blocking",
            (true, _) => "done",
            // It was started without a check.
            (false, true) => later,
            (false, false) => next,
        };
        let connected = match (is_connected, checked) {
            (true, _) => "done",
            (false, "done") => next,
            _ => later,
        };
        let r = &runner.runner;
        let own = format!("{base}/runners/{}", r.id);
        Self {
            page,
            steps: steps(["done", checked, connected]),
            problems,
            runner: Some((own, r.name.clone(), is_connected && !r.is_ephemeral)),
            is_over: is_connected,
        }
    }
}

/// The last test job of a runner.
pub(super) struct TestView {
    /// The runner's page.
    pub page: String,
    pub shown: Option<Test>,
}

pub(super) struct Test {
    pub state: StateView,
    pub is_over: bool,
    pub created: Time,
    pub took: String,
    pub steps: Vec<(StateView, &'static str)>,
    pub message: Option<String>,
    pub log: String,
}

impl TestView {
    pub fn is_running(&self) -> bool {
        self.shown.as_ref().is_some_and(|test| !test.is_over)
    }

    pub fn new(base: &str, id: RunnerId, test: Option<&runner_tests::Test>) -> Self {
        let now = OffsetDateTime::now_utc();
        let shown = test.map(|test| Test {
            state: state_view(&test.state),
            is_over: test.finished_at.is_some(),
            created: test.created_at.into(),
            took: duration(test.started_at, test.finished_at.unwrap_or(now)),
            steps: (runner_tests::steps(test).into_iter())
                .map(|(name, state)| (step_view(state), name))
                .collect(),
            message: test.message.clone(),
            log: test.log.trim_end().to_owned(),
        });
        Self {
            page: format!("{base}/runners/{id}"),
            shown,
        }
    }
}

fn step_view(state: StepState) -> StateView {
    state_view(match state {
        StepState::Waiting => "blocked",
        StepState::Running { .. } => "running",
        StepState::Finished { outcome, .. } => match outcome {
            Outcome::Success => "success",
            Outcome::Failure => "failure",
            Outcome::IgnoredFailure => "ignored_failure",
            Outcome::Cancelled => "cancelled",
            Outcome::Skipped => "skipped",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_side_by_side_get_lanes() {
        let now = OffsetDateTime::UNIX_EPOCH + Duration::days(100);
        let ago = |minutes| now - Duration::minutes(minutes);
        let job = |from, to: Option<i64>, state: &str| RunnerJob {
            id: Uuid::nil(),
            state: state.to_owned(),
            started_at: ago(from),
            finished_at: to.map(ago),
            known: None,
        };
        assert_eq!(TimeLine::new(&[], now), None);
        let jobs = [
            job(12, None, "running"),
            job(30, Some(30), "failure"),
            job(48, Some(12), "success"),
            job(60, Some(42), "success"),
        ];
        let line = TimeLine::new(&jobs, now).unwrap_or_else(|| panic!());
        assert_eq!((&*line.from, line.lanes), ("2 hours ago", 2));
        let bars: Vec<_> = line.bars.iter().map(|b| (b.lane, b.x, b.width)).collect();
        let expected = [
            (0, 50.0, 15.0),
            (1, 60.0, 30.0),
            (0, 75.0, 0.3),
            (0, 90.0, 10.0),
        ];
        assert_eq!(bars, expected);
        assert_eq!(line.bars[3].tone, "waiting");
        assert_eq!(line.bars[2].words, "Failed, 0 s");
    }

    #[test]
    fn halves_of_processors_are_shown() {
        for (millis, words) in [
            (1000, "1 processor"),
            (8000, "8 processors"),
            (1500, "1.5 processors"),
            (250, "0.2 processors"),
        ] {
            assert_eq!(processors(millis), words);
        }
    }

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
