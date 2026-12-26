// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What a runner reports about a task, and the rules for reports that
//! come twice, late, or not at all.
//!
//! The runner keeps in its [`Outbox`] what the server hasn't confirmed
//! and sends all of it with each report. The server's [`Progress`] takes
//! what's new. So a report can be repeated without harm, and what a lost
//! one said comes with the next.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Limits;

/// The longest text of a row, in bytes. A longer line becomes several rows.
pub const MAX_ROW_BYTES: usize = 16 * 1024;

/// `POST /tasks/{id}/report`: everything the server hasn't confirmed, up
/// to the size limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The number of the first row here, or of the next one if there are
    /// none; from 0.
    pub from: u64,
    #[serde(default)]
    pub rows: Vec<Row>,
    /// As of the last row here, never later.
    #[serde(default)]
    pub steps: Vec<StepReport>,
    /// Only once all rows before it are here or confirmed.
    pub end: Option<End>,
}

/// A line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// Since the runner got the task, by its own clock, as are all times
    /// here.
    pub at_ms: u64,
    /// From 0; missing before the first step and after the last.
    pub step: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepReport {
    /// From 0.
    pub step: u32,
    pub state: StepState,
}

/// A step only goes forward through these.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    #[default]
    Waiting,
    Running {
        started_ms: u64,
    },
    Finished {
        started_ms: u64,
        took_ms: u64,
        outcome: Outcome,
        /// With which its program failed, if that's why the step did. For
        /// an action, that of its step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
    /// It failed, but has `continue-on-error`.
    IgnoredFailure,
    Cancelled,
    Skipped,
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub result: JobResult,
    /// Why, if no step says it.
    pub message: Option<String>,
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobResult {
    Success,
    Failure,
    Cancelled,
    /// The runner couldn't run it, which says nothing about the code.
    Error,
}

/// The answer to a [`Report`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The row the server expects next; it has all before. If that's less
    /// than the report's `from`, it took nothing of the report.
    pub next_row: u64,
    pub then: Then,
}

/// What the runner does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Then {
    Continue,
    /// Stop the job, run what always runs, and report the end.
    Cancel,
    /// The task isn't this runner's anymore: stop, clean up, and report
    /// nothing more.
    Drop,
}

/// What the server knows about a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// How many rows it has.
    pub rows: u64,
    pub steps: Vec<StepState>,
    pub end: Option<End>,
}

/// Why a report was refused as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Rows are missing before it.
    Gap,
    /// The job has no such step.
    UnknownStep(u32),
}

impl Progress {
    /// Before the first report of a job with so many steps.
    pub fn new(steps: usize) -> Self {
        Self {
            rows: 0,
            steps: vec![StepState::Waiting; steps],
            end: None,
        }
    }

    /// Takes what's new in a report and returns the rows to append to the
    /// log. After the end nothing is new.
    pub fn accept(&mut self, report: Report) -> Result<Vec<Row>, Refused> {
        if report.from > self.rows {
            return Err(Refused::Gap);
        }
        let named = report.rows.iter().filter_map(|row| row.step);
        let mut named = named.chain(report.steps.iter().map(|step| step.step));
        if let Some(step) = named.find(|step| self.steps.get(*step as usize).is_none()) {
            return Err(Refused::UnknownStep(step));
        }
        if self.end.is_some() {
            return Ok(Vec::new());
        }
        let known = usize::try_from(self.rows - report.from).unwrap_or(usize::MAX);
        let new: Vec<_> = report.rows.into_iter().skip(known).collect();
        self.rows += new.len() as u64;
        for StepReport { step, state } in report.steps {
            if let Some(known) = self.steps.get_mut(step as usize)
                && state.is_after(known)
            {
                *known = state;
            }
        }
        self.end = report.end;
        Ok(new)
    }
}

impl StepState {
    fn is_after(&self, other: &Self) -> bool {
        let place = |state: &Self| match state {
            Self::Waiting => 0,
            Self::Running { .. } => 1,
            Self::Finished { .. } => 2,
        };
        place(self) > place(other)
    }
}

/// What the runner has to say and the server hasn't confirmed.
#[derive(Debug)]
pub struct Outbox {
    limits: Limits,
    /// The number of the first row in `rows`.
    from: u64,
    /// With their size as JSON.
    rows: VecDeque<(Row, u64)>,
    /// How large the log is, with what's confirmed.
    log_bytes: u64,
    is_log_full: bool,
    /// Each with the number of rows before it, in order.
    steps: Vec<(u64, StepReport)>,
    end: Option<End>,
    is_done: bool,
}

/// The server has forgotten rows that it had confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowsLost;

impl Outbox {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            from: 0,
            rows: VecDeque::new(),
            log_bytes: 0,
            is_log_full: false,
            steps: Vec::new(),
            end: None,
            is_done: false,
        }
    }

    /// Adds a line to the log, without its line break. At the limit the
    /// log ends with a note.
    pub fn log(&mut self, at_ms: u64, step: Option<u32>, line: &str) {
        let mut rest = line;
        while !self.is_log_full {
            let (text, more) = rest.split_at(rest.floor_char_boundary(MAX_ROW_BYTES));
            // As a file has it, with the line break.
            self.log_bytes += text.len() as u64 + 1;
            self.is_log_full = self.log_bytes > self.limits.log_bytes;
            let text = if self.is_log_full {
                let limit = self.limits.log_bytes;
                format!("The log ends here, since it can have at most {limit} bytes.")
            } else {
                text.to_owned()
            };
            let row = Row { at_ms, step, text };
            let size = json_size(&row);
            self.rows.push_back((row, size));
            rest = more;
            if rest.is_empty() {
                break;
            }
        }
    }

    /// Notes that a step has started or finished, after all rows so far.
    pub fn step(&mut self, step: u32, state: StepState) {
        let rows = self.from + self.rows.len() as u64;
        self.steps.push((rows, StepReport { step, state }));
    }

    /// Notes the end of the job. Nothing comes after it.
    pub fn end(&mut self, end: End) {
        self.end = Some(end);
    }

    /// What to send now. It may be sent as often as needed, until there's
    /// an answer for [`answered`](Self::answered).
    pub fn report(&self) -> Report {
        let mut room = self.limits.report_bytes;
        let mut rows = Vec::new();
        for (row, size) in &self.rows {
            // One row always goes, or nothing ever would.
            if *size > room && !rows.is_empty() {
                break;
            }
            room = room.saturating_sub(*size);
            rows.push(row.clone());
        }
        let next = self.from + rows.len() as u64;
        let steps = self.steps.iter().take_while(|(after, _)| *after <= next);
        // Of each step the latest.
        let steps: BTreeMap<_, _> = steps.map(|(_, step)| (step.step, *step)).collect();
        let is_all = rows.len() == self.rows.len();
        Report {
            from: self.from,
            rows,
            steps: steps.into_values().collect(),
            end: self.end.clone().filter(|_| is_all),
        }
    }

    /// Forgets what the server has confirmed with its answer to a report.
    pub fn answered(&mut self, report: &Report, answer: &Answer) -> Result<(), RowsLost> {
        if answer.next_row < report.from {
            return Err(RowsLost);
        }
        let confirmed = answer.next_row.saturating_sub(self.from);
        let confirmed = usize::try_from(confirmed).unwrap_or(usize::MAX);
        let confirmed = confirmed.min(self.rows.len());
        self.rows.drain(..confirmed);
        self.from += confirmed as u64;
        self.steps.retain(|(_, step)| {
            let mut sent = report.steps.iter().filter(|sent| sent.step == step.step);
            sent.all(|sent| step.state.is_after(&sent.state))
        });
        self.is_done |= report.end.is_some();
        Ok(())
    }

    /// Whether the server knows everything, the end included.
    pub fn is_done(&self) -> bool {
        self.is_done
    }
}

fn json_size(row: &Row) -> u64 {
    struct Counter(u64);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut size = Counter(1); // the comma
    // Neither the row nor the counter can fail.
    let _ = serde_json::to_writer(&mut size, row);
    size.0
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gap => f.write_str("rows are missing before this report"),
            Self::UnknownStep(step) => write!(f, "the job has no step {step}"),
        }
    }
}

impl std::error::Error for Refused {}

impl fmt::Display for RowsLost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the server has lost a part of the log that it had confirmed")
    }
}

impl std::error::Error for RowsLost {}
