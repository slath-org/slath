// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The runs that go on, for the page of a repository's runs.

use std::collections::HashMap;

use slath_service::ci_open_runs::{JobCounts, OpenRun};

use super::ci_left;
use super::ci_runs::RunRow;
use super::projects::ReadinessBar;

/// Shown at most. More change faster than anyone reads.
pub(super) const MOST: usize = 50;

#[derive(Default)]
pub(super) struct Running {
    pub rows: Vec<OpenRow>,
    pub has_more: bool,
}

pub(super) struct OpenRow {
    pub href: String,
    pub row: RunRow,
    /// How far its jobs are.
    pub jobs: ReadinessBar,
    /// The same in words.
    pub words: String,
    /// How long it may still run, if that's known.
    pub left: String,
}

impl Running {
    pub fn new(
        namespace: &str,
        (runs, has_more): (Vec<OpenRun>, bool),
        subjects: &HashMap<String, String>,
    ) -> Self {
        let rows = runs.into_iter().map(|open| {
            let jobs = jobs_bar(open.jobs);
            let words = jobs.segments.iter().map(|part| part.words.as_str());
            OpenRow {
                href: format!("/{namespace}/{}/runs/{}", open.repo, open.run.number),
                words: words.collect::<Vec<_>>().join(", "),
                left: open.left.map(ci_left::of_run).unwrap_or_default(),
                row: RunRow::new(open.run, subjects),
                jobs,
            }
        });
        Self {
            rows: rows.collect(),
            has_more,
        }
    }
}

fn jobs_bar(jobs: JobCounts) -> ReadinessBar {
    ReadinessBar::of(&[
        ("done", jobs.passed, "passed"),
        ("blocking", jobs.failed, "failed"),
        ("waiting", jobs.running, "running"),
        ("unknown", jobs.waiting, "waiting"),
    ])
}
