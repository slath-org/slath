// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a local run prints: lines for people, or an object per line for
//! programs (schema: `docs/cli/ci-run.schema.json`).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{IsTerminal, Write};
use std::time::Instant;

use serde_json::{Value, json};
use slath_ci::here::{Idle, Started, Why};
use slath_ci::progress::Skipped;
use slath_runner_protocol::report::{End, JobResult, Outcome, Report, Row, StepReport, StepState};

use crate::output::OutputFormat;

pub struct Show {
    format: OutputFormat,
    start: Instant,
    has_colors: bool,
    /// The width of the names of jobs.
    width: usize,
    /// Whether there are several workflows, so that jobs name theirs.
    has_many: bool,
    jobs: BTreeMap<usize, Shown>,
    /// The table at the end.
    ended: Vec<Ended>,
    is_gone: bool,
    /// What may help if a job doesn't work at all.
    pub hint: Option<&'static str>,
    has_error: bool,
}

/// A job that has started.
struct Shown {
    name: String,
    /// What its steps are called.
    steps: BTreeMap<u32, String>,
    /// The step that the last row was from.
    at: Option<u32>,
    /// Whether the rows repeat what the step does, which is in the file.
    is_in_head: bool,
    failed: Option<String>,
    start: Instant,
}

struct Ended {
    mark: char,
    name: String,
    says: String,
}

const PASSED: char = '\u{2713}';
const FAILED: char = '\u{2717}';
const STOPPED: char = '\u{25cb}';

impl Show {
    pub fn new(format: OutputFormat, names: &[&str], has_many: bool) -> Self {
        let widths = names.iter().map(|name| name.chars().count());
        Self {
            format,
            start: Instant::now(),
            has_colors: std::io::stdout().is_terminal(),
            width: widths.max().unwrap_or_default().clamp(4, 30),
            has_many,
            jobs: BTreeMap::new(),
            ended: Vec::new(),
            is_gone: false,
            hint: None,
            has_error: false,
        }
    }

    /// Whether nobody reads the output anymore.
    pub fn is_gone(&self) -> bool {
        self.is_gone
    }

    fn print(&mut self, line: &str) {
        let mut out = std::io::stdout().lock();
        self.is_gone |= writeln!(out, "{line}").is_err();
    }

    fn json(&mut self, value: &Value) {
        if self.format == OutputFormat::Json {
            self.print(&value.to_string());
        }
    }

    fn text(&mut self, line: &str) {
        if self.format == OutputFormat::Text {
            self.print(line);
        }
    }

    /// A line of a job.
    fn line(&mut self, number: usize, sign: char, text: &str) {
        let name = self.jobs.get(&number).map_or("", |job| job.name.as_str());
        let line = format!("{name:width$} {sign} {text}", width = self.width);
        self.text(&line);
    }

    pub fn plan(&mut self, text: &str, notes: &[String]) {
        self.text(text);
        for note in notes {
            self.text(&format!("! {note}"));
            self.json(&json!({"type": "note", "text": note}));
        }
        if !notes.is_empty() {
            self.text("");
        }
    }

    fn full_name(&self, workflow: &str, job: &str) -> String {
        let name = if self.has_many {
            format!("{workflow} / {job}")
        } else {
            job.to_owned()
        };
        plain(&name, false)
    }

    pub fn start(&mut self, number: usize, workflow: &str, job: &Started) {
        let steps: Vec<String> = job.payload.steps.iter().map(|step| step.title()).collect();
        let shown = Shown {
            name: self.full_name(workflow, &job.name),
            steps: (0..).zip(steps.iter().cloned()).collect(),
            at: None,
            is_in_head: false,
            failed: None,
            start: Instant::now(),
        };
        self.jobs.insert(number, shown);
        self.json(&json!({
            "type": "job", "job": number, "workflow": workflow, "name": job.name,
            "state": "running", "steps": steps,
        }));
    }

    /// A job that nobody runs.
    pub fn idle(&mut self, workflow: &str, idle: &Idle) {
        let (state, says) = match &idle.why {
            Why::Skipped(Skipped::Condition) => ("skipped", "its condition doesn't hold"),
            Why::Skipped(Skipped::Before) => ("skipped", "a job before it didn't run"),
            Why::Skipped(Skipped::Failure) => ("skipped", "a job before it failed"),
            Why::Cancelled => ("cancelled", "the run was stopped"),
            Why::Failed(why) => ("error", why.as_str()),
        };
        let mark = if state == "error" { FAILED } else { STOPPED };
        self.ended.push(Ended {
            mark,
            name: self.full_name(workflow, &idle.job),
            says: format!("{state}: {}", plain(says, false)),
        });
        self.json(&json!({
            "type": "job", "job": null, "workflow": workflow, "name": idle.job,
            "state": state, "message": says,
        }));
    }

    pub fn report(&mut self, number: usize, report: &Report) {
        for row in &report.rows {
            if self.format == OutputFormat::Json {
                self.json(&json!({
                    "type": "log", "job": number, "step": row.step, "at_ms": row.at_ms,
                    "text": row.text,
                }));
                continue;
            }
            if self.is_head(number, row) {
                continue;
            }
            if let Some(text) = marked(&row.text) {
                let text = plain(&text, self.has_colors);
                self.line(number, '\u{2502}', &text);
            }
        }
        for step in &report.steps {
            self.step(number, step);
        }
    }

    /// Whether a row belongs to the first ones of a step, which say what it
    /// does. Of them, only its name is shown. The runner has computed it.
    fn is_head(&mut self, number: usize, row: &Row) -> bool {
        let (Some(job), Some(step)) = (self.jobs.get_mut(&number), row.step) else {
            return false;
        };
        if job.at == Some(step) {
            let is_head = job.is_in_head;
            job.is_in_head &= row.text != "##[endgroup]";
            return is_head;
        }
        job.at = Some(step);
        let group = row.text.strip_prefix("##[group]");
        job.is_in_head = group.is_some();
        let name = group.or_else(|| (!row.text.starts_with("##[")).then_some(&*row.text));
        if let Some(name) = name {
            job.steps.insert(step, name.to_owned());
        }
        self.name_step(number, step);
        name.is_some()
    }

    fn name_step(&mut self, number: usize, step: u32) {
        if let Some(job) = self.jobs.get(&number) {
            let title = title(job, step);
            self.line(number, '\u{25b8}', &title);
        }
    }

    fn step(&mut self, number: usize, report: &StepReport) {
        let mut found = json!({"type": "step", "job": number, "step": report.step});
        match report.state {
            StepState::Waiting => return,
            StepState::Running { .. } => found["state"] = "running".into(),
            StepState::Finished {
                took_ms,
                outcome,
                exit_code,
                ..
            } => {
                found["state"] = json!(outcome);
                found["exit_code"] = json!(exit_code);
                found["took_ms"] = took_ms.into();
                if outcome == Outcome::Failure
                    && let Some(job) = self.jobs.get_mut(&number)
                {
                    let mut says = format!("`{}` failed", title(job, report.step));
                    if let Some(code) = exit_code {
                        let _ = write!(says, " with exit code {code}");
                    }
                    job.failed.get_or_insert(says);
                }
            }
        }
        self.json(&found);
    }

    pub fn end(&mut self, number: usize, end: &End) {
        let Some(job) = self.jobs.get(&number) else {
            return;
        };
        let seconds = job.start.elapsed().as_secs_f64();
        let name = job.name.clone();
        let why = end.message.as_deref().map(|why| plain(why, false));
        let why = why.or_else(|| job.failed.clone());
        let (mark, state) = match end.result {
            JobResult::Success => (PASSED, "passed"),
            JobResult::Failure => (FAILED, "failed"),
            JobResult::Cancelled => (STOPPED, "cancelled"),
            JobResult::Error => (FAILED, "didn't work"),
        };
        self.has_error |= end.result == JobResult::Error;
        let mut says = format!("{state} after {}", time(seconds));
        if let Some(why) = why.filter(|_| end.result != JobResult::Success) {
            let _ = write!(says, ": {why}");
        }
        self.line(number, mark, &says);
        self.json(&json!({
            "type": "job", "job": number, "state": end.result, "message": end.message,
            "outputs": end.outputs, "took_ms": (seconds * 1000.0).round(),
        }));
        self.ended.push(Ended { mark, name, says });
    }

    pub fn stopping(&mut self, is_second: bool) {
        self.text(if is_second {
            "Ending everything at once"
        } else {
            "Stopping; what always runs still does. Ctrl+C again ends that, too"
        });
    }

    /// The table of all jobs, and how the run ended.
    pub fn finish(&mut self, is_fine: bool, artifacts: Option<&str>) {
        let ended = std::mem::take(&mut self.ended);
        let widths = ended.iter().map(|job| job.name.chars().count());
        let width = widths.max().unwrap_or_default().min(60);
        self.text("");
        for job in &ended {
            let Ended { mark, name, says } = job;
            self.text(&format!("  {mark} {name:width$}  {says}"));
        }
        let seconds = self.start.elapsed().as_secs_f64();
        let result = if is_fine { "Passed" } else { "Didn't pass" };
        self.text(&format!("\n{result} after {}", time(seconds)));
        if let Some(artifacts) = artifacts {
            self.text(&format!("Artifacts are in {artifacts}"));
        }
        if let Some(hint) = self.hint.filter(|_| self.has_error) {
            self.text(hint);
        }
        self.json(&json!({
            "type": "end", "ok": is_fine, "took_ms": (seconds * 1000.0).round(),
        }));
    }
}

fn title(job: &Shown, step: u32) -> String {
    let title = job.steps.get(&step);
    plain(title.map_or("a step", String::as_str), false)
}

fn time(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else {
        format!(
            "{} min {:.0} s",
            (seconds / 60.0).floor(),
            (seconds % 60.0).floor()
        )
    }
}

/// The text of a row whose start may say what it is; none if there's
/// nothing to show.
fn marked(text: &str) -> Option<String> {
    let Some((mark, rest)) = text.strip_prefix("##[").and_then(|t| t.split_once(']')) else {
        return Some(text.to_owned());
    };
    let (kind, place) = mark.split_once(' ').unwrap_or((mark, ""));
    match kind {
        "endgroup" => None,
        "group" => Some(format!("{rest}:")),
        "error" | "warning" | "notice" | "debug" => {
            let of = |name: &str| {
                let mut all = place.split(',').filter_map(|part| part.split_once('='));
                all.find(|(known, _)| *known == name)
                    .map(|(_, value)| value)
            };
            let at = of("file").map(|file| {
                let line = of("line").map(|line| format!(":{line}"));
                format!("{file}{}: ", line.unwrap_or_default())
            });
            Some(format!("{kind}: {}{rest}", at.unwrap_or_default()))
        }
        _ => Some(text.to_owned()),
    }
}

/// A line of somebody's program without anything that could move the
/// cursor, change the terminal, or hide other lines. Colors may stay.
fn plain(line: &str, keeps_colors: bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut has_color = false;
    while let Some(at) = rest.find(|c: char| c.is_control() && c != '\t') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(code) = rest.strip_prefix("\u{1b}[") else {
            let mut chars = rest.chars();
            chars.next();
            rest = chars.as_str();
            continue;
        };
        let end = code.find(|c: char| !matches!(c, '0'..='9' | ';' | ':' | '?'));
        let Some(end) = end else {
            // It has no end.
            rest = "";
            break;
        };
        let last = code[end..].chars().next().unwrap_or_default();
        if last == 'm' && keeps_colors && !code[..end].contains('?') {
            has_color = true;
            let _ = write!(out, "\u{1b}[{}m", &code[..end]);
        }
        rest = &code[end + last.len_utf8()..];
    }
    out.push_str(rest);
    if has_color {
        out.push_str("\u{1b}[0m");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_21_a_program_cannot_change_the_terminal() {
        let red = "\u{1b}[31mred\u{1b}[0m";
        assert_eq!(plain(red, false), "red");
        assert_eq!(plain(red, true), format!("{red}\u{1b}[0m"));
        for (line, expected) in [
            ("a\u{1b}[2J\u{1b}[1;1Hb", "ab"),
            ("a\u{1b}]0;title\u{7}b", "a]0;titleb"),
            ("50 %\r100 %", "50 %100 %"),
            ("tab\there", "tab\there"),
            ("cut \u{1b}[31", "cut "),
        ] {
            assert_eq!(plain(line, true), expected);
        }
    }

    #[test]
    fn conf_ci_21_messages_say_where_something_is() {
        let marked = |text| marked(text).unwrap_or_default();
        assert_eq!(
            marked("##[error file=a.rs,line=3]wrong"),
            "error: a.rs:3: wrong"
        );
        assert_eq!(marked("##[warning]careful"), "warning: careful");
        assert_eq!(marked("##[group]Tests"), "Tests:");
        assert_eq!(marked("##[endgroup]"), "");
        assert_eq!(marked("[x] ##[error]"), "[x] ##[error]");
    }

    #[test]
    fn times_are_short() {
        assert_eq!(time(0.44), "0.4 s");
        assert_eq!(time(125.9), "2 min 5 s");
    }
}
