// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What runners report about their jobs, and what happens to jobs whose
//! runner says nothing anymore.

use std::fmt::Write as _;
use std::path::PathBuf;

use slath_core::ids::RunId;
use slath_db::ci_tasks::{self as db, Lost, Reported};
use slath_db::runners::Runner;
use slath_runner_protocol::report::{
    Answer, End, JobResult, MAX_ROW_BYTES, Progress, Refused, Report, Row, StepState, Then,
};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use uuid::Uuid;

use crate::Services;
use crate::ci_runs::continue_later;
use crate::error::{Result, ServiceError};

impl Services {
    /// Takes what's new in a report. A report may come twice, late, or for
    /// a job that isn't this runner's anymore.
    pub async fn report_task(&self, runner: &Runner, task: &str, report: Report) -> Result<Answer> {
        let gone = Answer {
            next_row: report.from,
            then: Then::Drop,
        };
        let Ok(task) = task.parse::<Uuid>() else {
            return Ok(gone);
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some(job) = db::lock(&mut tx, task, runner.id).await? else {
            return Ok(gone);
        };
        let mut progress = progress(&job)?;
        let answer = |rows| Answer {
            next_row: rows,
            then: match job.is_cancelled {
                true => Then::Cancel,
                false => Then::Continue,
            },
        };
        if job.is_finished {
            return Ok(answer(progress.rows));
        }
        let rows = match progress.accept(report) {
            Ok(rows) => rows,
            Err(Refused::Gap) => return Ok(answer(progress.rows)),
            Err(unknown @ Refused::UnknownStep(_)) => {
                let why = format!("This isn't possible: {unknown}.");
                return Err(ServiceError::invalid("steps", "unknown", why));
            }
        };
        let size = self.append_log(&job, &rows).await?;
        let steps = serde_json::to_value(&progress.steps).map_err(ServiceError::internal)?;
        let count = i64::try_from(progress.rows).unwrap_or(i64::MAX);
        db::store(&mut *tx, job.id, &steps, count, size).await?;
        let answer = answer(progress.rows);
        let has_ended = progress.end.is_some();
        if let Some(end) = progress.end {
            let most = self.config.limits.ci_output_bytes.0;
            let (state, message, outputs) = result(end, most)?;
            db::finish(&mut tx, job.id, state, message.as_deref(), &outputs).await?;
            continue_later(&mut tx, job.run_id).await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        if has_ended {
            // It has made room for another job.
            self.ci_news.spread();
        }
        Ok(answer)
    }

    /// Takes jobs away from runners that have gone silent. Run
    /// periodically, but only once runners have had time to report again
    /// after the server itself was away.
    pub async fn lose_silent_runners(&self) -> Result<()> {
        let idle = self.config.ci.task_idle_timeout.get().as_secs_f64();
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let is_waiting = lose(&mut tx, Lost::Silent(idle)).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        if is_waiting {
            self.ci_news.spread();
        }
        Ok(())
    }

    /// Where a job's log is.
    fn log_path(&self, run: RunId, job: Uuid) -> PathBuf {
        let logs = self.config.storage.data_dir.join("ci").join("logs");
        logs.join(run.to_string()).join(format!("{job}.log"))
    }

    /// Writes rows after those that are confirmed, and returns the log's
    /// size. They're on the disk before the runner forgets them.
    async fn append_log(&self, job: &Reported, rows: &[Row]) -> Result<i64> {
        let size = u64::try_from(job.log_size).unwrap_or(0);
        // The runner has cut it off already. This is for one that hasn't.
        if rows.is_empty() || size > self.config.limits.ci_log_bytes.0.saturating_mul(2) {
            return Ok(job.log_size);
        }
        let path = self.log_path(job.run_id, job.id);
        let written = async {
            if let Some(directory) = path.parent() {
                tokio::fs::create_dir_all(directory).await?;
            }
            let mut options = tokio::fs::OpenOptions::new();
            let options = options.create(true).truncate(false).write(true);
            let mut file = options.open(&path).await?;
            file.set_len(size).await?;
            let size = file.seek(std::io::SeekFrom::End(0)).await?;
            let lines = lines(rows);
            file.write_all(lines.as_bytes()).await?;
            file.sync_data().await?;
            Ok::<_, std::io::Error>(size + lines.len() as u64)
        };
        let size = written.await.map_err(ServiceError::internal)?;
        Ok(i64::try_from(size).unwrap_or(i64::MAX))
    }
}

/// Returns whether any of the lost jobs waits for a runner again.
pub(crate) async fn lose(tx: &mut sqlx::PgConnection, which: Lost) -> Result<bool> {
    let (ended, is_waiting) = db::lose(tx, which).await?;
    for run in ended {
        continue_later(tx, run).await?;
    }
    Ok(is_waiting)
}

fn progress(job: &Reported) -> Result<Progress> {
    let mut progress = Progress::new(usize::try_from(job.step_count).unwrap_or(0));
    progress.rows = u64::try_from(job.log_rows).unwrap_or(0);
    let steps: Vec<StepState> =
        serde_json::from_value(job.steps.clone()).map_err(ServiceError::internal)?;
    if !steps.is_empty() {
        progress.steps = steps;
    }
    Ok(progress)
}

/// Each row as a line: its step, if it has one, the milliseconds since the
/// start, and the text, with tabs between them.
fn lines(rows: &[Row]) -> String {
    let mut lines = String::new();
    for row in rows {
        let text = &row.text[..row.text.floor_char_boundary(MAX_ROW_BYTES)];
        let text = text.replace(['\n', '\r'], " ");
        let step = row.step.map(|step| step.to_string()).unwrap_or_default();
        // Writing to a string can't fail.
        let _ = writeln!(lines, "{step}\t{}\t{text}", row.at_ms);
    }
    lines
}

/// The state, message, and outputs of a job that has ended.
fn result(end: End, most: u64) -> Result<(&'static str, Option<String>, serde_json::Value)> {
    let size: usize = end.outputs.iter().map(|(k, v)| k.len() + v.len()).sum();
    if size as u64 > most {
        let message = format!("Its outputs have more than {most} bytes together.");
        return Ok(("error", Some(message), serde_json::json!({})));
    }
    let state = match end.result {
        JobResult::Success => "success",
        JobResult::Failure => "failure",
        JobResult::Cancelled => "cancelled",
        JobResult::Error => "error",
    };
    let message = end.message.map(|text| {
        let line = text.replace(char::is_control, " ");
        line.chars().take(1000).collect()
    });
    // The database can't store null characters.
    let clean = |text: String| text.replace('\0', "\u{fffd}");
    let outputs = end.outputs.into_iter();
    let outputs = outputs.map(|(name, value)| (clean(name), clean(value).into()));
    Ok((state, message, serde_json::Value::Object(outputs.collect())))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_always_one_line() {
        let row = |step, text: &str| Row {
            at_ms: 5,
            step,
            text: text.to_owned(),
        };
        let long = "ä".repeat(MAX_ROW_BYTES);
        let rows = [
            row(None, "a\tb"),
            row(Some(2), "x\r\ny"),
            row(Some(0), &long),
        ];
        let text = lines(&rows);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[..2], ["\t5\ta\tb", "2\t5\tx  y"]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2].len(), "0\t5\t".len() + MAX_ROW_BYTES);
    }

    #[test]
    fn outputs_that_are_too_large_fail_the_job() {
        let end = |value: &str| End {
            result: JobResult::Success,
            message: Some("a\nb".to_owned()),
            outputs: [("x".to_owned(), value.to_owned())].into(),
        };
        let (state, message, outputs) = result(end("1\0"), 3).unwrap();
        assert_eq!((state, message.as_deref()), ("success", Some("a b")));
        assert_eq!(outputs, serde_json::json!({"x": "1\u{fffd}"}));
        let (state, _, outputs) = result(end("123"), 3).unwrap();
        assert_eq!((state, outputs), ("error", serde_json::json!({})));
    }
}
