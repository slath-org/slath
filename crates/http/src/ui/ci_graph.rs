// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The diagram of a run: its jobs, connected by what they need, each with
//! its state. The jobs of one matrix are one box with a count.

use slath_db::ci_runs::{JobInfo, TaskInfo};
use slath_service::ci_run_access::task_id;
use time::OffsetDateTime;

use super::ci_runs::{RunLinks, StateView, Took, state_view};
use super::job_graph::{Cell, Line, columns};

pub(super) struct Graph {
    /// How many rows the highest column has.
    pub rows: usize,
    pub columns: Vec<Column>,
}

pub(super) struct Column {
    /// What the lines from the column before draw, as an SVG path. A row
    /// is 10 high, and the way from one column to the next is 10 wide.
    pub lines: String,
    /// One for each row; nothing where a line passes.
    pub cells: Vec<Option<Job>>,
}

pub(super) struct Job {
    pub name: String,
    pub href: String,
    pub state: StateView,
    pub is_skipped: bool,
    pub took: Took,
    /// How many of its jobs are over, if it has a matrix.
    pub count: Option<(usize, usize)>,
    /// The diagram in words.
    pub needs: String,
}

/// Nothing if no job needs another one: the list says all there is then.
pub(super) fn graph(jobs: &[(JobInfo, Vec<TaskInfo>)], links: &RunLinks) -> Option<Graph> {
    let of = |key: &String| jobs.iter().position(|(job, _)| job.key == *key);
    let needs = jobs
        .iter()
        .map(|(job, _)| job.needs.iter().map(of).collect());
    let needs = needs.collect::<Option<Vec<Vec<usize>>>>()?;
    let columns = columns(&needs)?;
    let now = OffsetDateTime::now_utc();
    let show = |cell: &Cell| match cell {
        Cell::Job(at) => jobs
            .get(*at)
            .map(|(job, tasks)| shown(job, tasks, links, now)),
        Cell::Pass(_) => None,
    };
    let columns = columns.iter().map(|column| Column {
        lines: column.lines.iter().map(path).collect(),
        cells: column.cells.iter().map(show).collect(),
    });
    let columns: Vec<Column> = columns.collect();
    let rows = columns.iter().map(|column| column.cells.len()).max();
    Some(Graph {
        rows: rows.unwrap_or(0),
        columns,
    })
}

/// It leaves and arrives level, so that lines into the same job join.
fn path(line: &Line) -> String {
    let [from, to] = [line.from, line.to].map(|row| row * 10 + 5);
    format!("M0 {from}C5 {from} 5 {to} 10 {to}")
}

fn shown(job: &JobInfo, tasks: &[TaskInfo], links: &RunLinks, now: OffsetDateTime) -> Job {
    let has_matrix = tasks.iter().any(|task| task.has_matrix);
    let is_over = |task: &&TaskInfo| task.finished_at.is_some();
    let started = tasks.iter().filter_map(|task| task.started_at).min();
    let ended = tasks.iter().map(|task| task.finished_at);
    let ended = ended.collect::<Option<Vec<_>>>();
    let ended = ended.and_then(|all| all.into_iter().max());
    let needs = match job.needs.is_empty() {
        true => String::new(),
        false => format!(", needs {}", job.needs.join(", ")),
    };
    let state = state(job, tasks);
    Job {
        // The row in the list below, which has all of a matrix.
        href: match tasks {
            [task] => links.job(&task_id(task)),
            _ => format!("#job-{}", job.key),
        },
        name: match tasks {
            [task] if !has_matrix => task.name.clone(),
            _ => job.key.clone(),
        },
        is_skipped: state == "skipped",
        state: state_view(state),
        took: Took::new((started, ended), now),
        count: has_matrix.then(|| (tasks.iter().filter(is_over).count(), tasks.len())),
        needs,
    }
}

/// The state of all its jobs together: the one that people have to know of
/// first. A failure shows as soon as it's there.
fn state<'a>(job: &'a JobInfo, tasks: &'a [TaskInfo]) -> &'a str {
    if let Some(outcome) = &job.outcome {
        return outcome;
    }
    let has = |state: &str| tasks.iter().any(|task| task.state == state);
    let first = ["failure", "error", "running", "queued", "cancelled"];
    match first.into_iter().find(|state| has(state)) {
        // Between two of its jobs it isn't waiting for its first runner.
        Some("queued") if has("success") => "running",
        Some(state) => state,
        None if tasks.is_empty() => "blocked",
        None => "running",
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const START: OffsetDateTime = datetime!(2026-12-26 10:00 UTC);

    fn links() -> RunLinks {
        RunLinks {
            run: "/a/b/runs/1".to_owned(),
            query: String::new(),
        }
    }

    fn job(key: &str, needs: &[&str], outcome: Option<&str>) -> JobInfo {
        JobInfo {
            key: key.to_owned(),
            needs: needs.iter().map(|need| (*need).to_owned()).collect(),
            outcome: outcome.map(str::to_owned),
            error: None,
        }
    }

    /// The state, and from when to when it ran, in seconds.
    fn task(key: &str, position: i32, state: &str, ran: (i64, Option<i64>)) -> TaskInfo {
        let at = |second: i64| START + time::Duration::seconds(second);
        TaskInfo {
            key: key.to_owned(),
            position,
            has_matrix: position > 0,
            matrix: None,
            name: format!("{key} here"),
            context: String::new(),
            labels: Vec::new(),
            state: state.to_owned(),
            message: None,
            step_names: Vec::new(),
            steps: serde_json::Value::Null,
            log_size: 0,
            run_attempt: 1,
            queued_at: START,
            started_at: (state != "queued").then(|| at(ran.0)),
            finished_at: ran.1.map(at),
        }
    }

    #[test]
    fn a_box_says_what_its_jobs_do() {
        let now = START + time::Duration::seconds(100);
        let seen = |outcome: Option<&str>, tasks: &[TaskInfo]| {
            let job = shown(&job("test", &["build"], outcome), tasks, &links(), now);
            (job.name, job.href, job.state.word, job.took.text, job.count)
        };
        let test = |state, ran| task("test", 0, state, ran);
        let part = |position, state, ran| task("test", position, state, ran);
        let link = "/a/b/runs/1/jobs/test".to_owned();
        let own = (
            "test here".to_owned(),
            link,
            "Running",
            "1 min 30 s".to_owned(),
            None,
        );
        assert_eq!(seen(None, &[test("running", (10, None))]), own);

        let group = |word, took: &str, count| {
            let row = "#job-test".to_owned();
            ("test".to_owned(), row, word, took.to_owned(), count)
        };
        let blocked = group("Waiting for other jobs", "", None);
        assert_eq!(seen(None, &[]), blocked);
        assert_eq!(seen(Some("skipped"), &[]), group("Skipped", "", None));
        // From the first start to the last end.
        let done = [
            part(1, "success", (10, Some(20))),
            part(2, "success", (15, Some(50))),
        ];
        let all = group("Succeeded", "40 s", Some((2, 2)));
        assert_eq!(seen(Some("success"), &done), all);
        let [first, _] = done;
        // One is over, and the next has no runner yet.
        let between = [first, part(2, "queued", (0, None))];
        let half = group("Running", "1 min 30 s", Some((1, 2)));
        assert_eq!(seen(None, &between), half);
        let bad = [
            part(1, "running", (10, None)),
            part(2, "failure", (10, Some(12))),
        ];
        let failed = group("Failed", "1 min 30 s", Some((1, 2)));
        assert_eq!(seen(None, &bad), failed);
    }

    #[test]
    fn a_diagram_shows_how_jobs_depend() {
        let jobs = [
            (job("build", &[], Some("success")), Vec::new()),
            (job("lint", &[], Some("success")), Vec::new()),
            (job("ship", &["build", "lint"], None), Vec::new()),
        ];
        let graph = graph(&jobs, &links()).map(|graph| {
            let last = graph.columns.last();
            let last = last.and_then(|column| column.cells.first()?.as_ref());
            let needs = last.map(|job| job.needs.clone()).unwrap_or_default();
            let lines: Vec<_> = graph.columns.iter().map(|c| c.lines.clone()).collect();
            (graph.rows, lines, needs)
        });
        let lines = vec![
            String::new(),
            "M0 5C5 5 5 5 10 5M0 15C5 15 5 5 10 5".to_owned(),
        ];
        let expected = (2, lines, ", needs build, lint".to_owned());
        assert_eq!(graph, Some(expected));
        assert!(super::graph(&jobs[..2], &links()).is_none());
    }
}
