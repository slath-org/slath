// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The logs of CI jobs.
//!
//! A log is two files: the text as it was printed, which is just what
//! readers get, and an index with one entry of a fixed size for each line.
//! So the last lines, or those of one step, are found without reading the
//! rest, however long the log is.

use std::io::{ErrorKind, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};

use slath_core::authz::{Action, Subject, Visibility};
use slath_core::ids::RunId;
use slath_db::ci_tasks::Reported;
use slath_runner_protocol::report::{MAX_ROW_BYTES, Row};
use tokio::fs::{File, OpenOptions};
use tokio::io::{self, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use uuid::Uuid;

use crate::Services;
use crate::ci_run_access::place_of;
use crate::error::{Result, ServiceError};

/// The size of an entry in the index: where its line starts, the
/// milliseconds since the start of the job, and the step.
const ENTRY: u64 = 16;
const NO_STEP: u32 = u32::MAX;

/// How many entries are read at once.
const MANY: u64 = 4096;

/// Which part of a log to read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogQuery {
    /// Only what this step has printed; from 0.
    pub step: Option<u32>,
    /// Only the last lines, at most so many.
    pub tail: Option<u64>,
    /// Only what comes after the line with this number.
    pub after: Option<u64>,
}

/// A part of a log, to be read from the file.
#[derive(Debug)]
pub struct Log {
    /// Nothing was printed so far if it's missing.
    pub file: Option<File>,
    /// Where the part is in the file.
    pub bytes: Range<u64>,
    pub visibility: Visibility,
}

impl Services {
    /// Where a job's log is.
    fn log_path(&self, run: RunId, job: Uuid) -> PathBuf {
        let logs = self.config.storage.data_dir.join("ci").join("logs");
        logs.join(run.to_string()).join(format!("{job}.log"))
    }

    /// Writes rows after those that are confirmed, and returns the size of
    /// the text. They're on the disk before the runner forgets them.
    pub(crate) async fn append_log(&self, job: &Reported, rows: &[Row]) -> Result<i64> {
        let [size, lines] = [job.log_size, job.log_rows].map(|n| u64::try_from(n).unwrap_or(0));
        let kept = size.saturating_add(lines.saturating_mul(ENTRY));
        // The runner has cut it off already. This is for one that hasn't.
        if rows.is_empty() || kept > self.config.limits.ci_log_bytes.0.saturating_mul(2) {
            return Ok(job.log_size);
        }
        let path = self.log_path(job.run_id, job.id);
        let index_path = index_of(&path);
        let (text, index) = written(rows, size);
        let written = async {
            if let Some(directory) = path.parent() {
                tokio::fs::create_dir_all(directory).await?;
            }
            tokio::try_join!(
                append(&path, size, text.as_bytes()),
                append(&index_path, lines.saturating_mul(ENTRY), &index),
            )
        };
        written.await.map_err(ServiceError::internal)?;
        Ok(i64::try_from(size + text.len() as u64).unwrap_or(i64::MAX))
    }

    /// The log of a job, or a part of it. It's as visible as its run. The
    /// job is named as in [`crate::ci_run_access::task_id`].
    pub async fn ci_log(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        (run, job): (i32, &str),
        query: LogQuery,
    ) -> Result<Log> {
        let (path, (size, lines), visibility) =
            self.readable_log(subject, (ns, repo), (run, job)).await?;
        let mut log = Log {
            file: None,
            bytes: 0..0,
            visibility,
        };
        let file = match File::open(&path).await {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(log),
            Err(e) => return Err(ServiceError::internal(e)),
        };
        log.bytes = if query != LogQuery::default() {
            let found = part(&index_of(&path), (size, lines), query).await;
            found.map_err(ServiceError::internal)?
        } else {
            0..size
        };
        log.file = Some(file);
        Ok(log)
    }

    /// Where the log of a job is and how many bytes and lines it has, if the
    /// caller may read it.
    async fn readable_log(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        (run, job): (i32, &str),
    ) -> Result<(PathBuf, (u64, u64), Visibility)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let run = self.visible_run(subject, a.repo.id, run).await?;
        let place = place_of(job).ok_or(ServiceError::NotFound)?;
        let known = slath_db::ci_tasks::log_size(&self.pool, run.id, place).await?;
        // A job has one address: `a.1` isn't `a`.
        let known = known.filter(|known| slath_db::ci_runs::job_id(place, known.has_matrix) == job);
        let known = known.ok_or(ServiceError::NotFound)?;
        let [size, lines] = [known.bytes, known.rows].map(|n| u64::try_from(n).unwrap_or(0));
        let path = self.log_path(run.id, known.job);
        Ok((path, (size, lines), a.repo.visibility))
    }
}

fn index_of(log: &Path) -> PathBuf {
    log.with_extension("index")
}

/// The text and the index entries of rows, for a log that has `size` bytes
/// so far.
fn written(rows: &[Row], size: u64) -> (String, Vec<u8>) {
    let (mut text, mut index) = (String::new(), Vec::new());
    for row in rows {
        let start = size + text.len() as u64;
        let at = u32::try_from(row.at_ms).unwrap_or(u32::MAX);
        index.extend(start.to_le_bytes());
        index.extend(at.to_le_bytes());
        index.extend(row.step.unwrap_or(NO_STEP).to_le_bytes());
        let line = &row.text[..row.text.floor_char_boundary(MAX_ROW_BYTES)];
        text.push_str(&line.replace(['\n', '\r'], " "));
        text.push('\n');
    }
    (text, index)
}

/// Writes after the first `size` bytes. What's there after them was never
/// confirmed.
async fn append(path: &Path, size: u64, data: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    let options = options.create(true).truncate(false).write(true);
    let mut file = options.open(path).await?;
    file.set_len(size).await?;
    file.seek(SeekFrom::Start(size)).await?;
    file.write_all(data).await?;
    file.sync_data().await
}

/// Where a part of a log is in the text, which has so many bytes and lines.
async fn part(index: &Path, (size, lines): (u64, u64), query: LogQuery) -> io::Result<Range<u64>> {
    let mut index = File::open(index).await?;
    // A runner may have sent more than was kept.
    let lines = lines.min(index.metadata().await?.len() / ENTRY);
    let (found, _) = find(&mut index, lines, query).await?;
    let mut start_of = async |line: u64| {
        if line >= lines {
            return Ok(size);
        }
        index.seek(SeekFrom::Start(line * ENTRY)).await?;
        index.read_u64_le().await
    };
    let start = start_of(found.start).await?;
    let end = start_of(found.end).await?;
    Ok(start..end.max(start))
}

/// Which lines a query means, from 0, and how many `tail` leaves out.
async fn find(index: &mut File, lines: u64, query: LogQuery) -> io::Result<(Range<u64>, u64)> {
    let mut found = match query.step {
        Some(step) => lines_of(index, lines, step).await?,
        None => 0..lines,
    };
    if let Some(after) = query.after {
        found.start = found.start.max(after).min(found.end);
    }
    let first = found.start;
    if let Some(tail) = query.tail {
        found.start = first.max(found.end.saturating_sub(tail));
    }
    let left_out = found.start - first;
    Ok((found, left_out))
}

/// Where a line starts, when it was printed, and its step.
fn entry(entry: &[u8; ENTRY as usize]) -> (u64, u32, u32) {
    let all = u128::from_le_bytes(*entry);
    (all as u64, (all >> 64) as u32, (all >> 96) as u32)
}

/// The lines of a step. They stand together, since steps run one after the
/// other.
async fn lines_of(index: &mut File, lines: u64, step: u32) -> io::Result<Range<u64>> {
    let mut found: Option<u64> = None;
    let mut line = 0;
    index.seek(SeekFrom::Start(0)).await?;
    while line < lines {
        let count = MANY.min(lines - line);
        let mut entries = Vec::new();
        let mut part = (&mut *index).take(count * ENTRY);
        part.read_to_end(&mut entries).await?;
        for found_entry in entries.as_chunks().0 {
            let is_its = entry(found_entry).2 == step;
            match found {
                None if is_its => found = Some(line),
                Some(start) if !is_its => return Ok(start..line),
                _ => {}
            }
            line += 1;
        }
        if entries.len() < 16 {
            break;
        }
    }
    Ok(found.map_or(0..0, |start| start..line))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn row(step: Option<u32>, text: &str) -> Row {
        Row {
            at_ms: 7,
            step,
            text: text.to_owned(),
        }
    }

    /// Writes a log in two parts, as reports do.
    async fn log(rows: &[Row]) -> (tempfile::TempDir, String) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.log");
        let mut size = 0;
        let (first, second) = rows.split_at(rows.len() / 2);
        for (lines, rows) in [(0, first), (first.len() as u64, second)] {
            let (text, index) = written(rows, size);
            append(&path, size, text.as_bytes()).await.unwrap();
            append(&index_of(&path), lines * ENTRY, &index)
                .await
                .unwrap();
            size += text.len() as u64;
        }
        let text = std::fs::read_to_string(path).unwrap();
        (directory, text)
    }

    #[tokio::test]
    async fn a_part_of_a_log_is_found_through_its_index() {
        let mut rows = vec![row(None, "before"), row(Some(0), "ä\nb"), row(Some(0), "")];
        // More than are read at once.
        rows.extend((0..9000).map(|n| row(Some(2), &format!("line {n}"))));
        rows.push(row(None, "after"));
        let (directory, text) = log(&rows).await;
        assert!(text.starts_with("before\nä b\n\nline 0\n") && text.ends_with("\nafter\n"));
        let index = directory.path().join("a.index");
        let read = async |step, tail, known: u64| {
            let query = LogQuery {
                step,
                tail,
                after: None,
            };
            let size = text
                .lines()
                .take(known as usize)
                .map(|l| l.len() + 1)
                .sum::<usize>();
            let found = part(&index, (size as u64, known), query).await.unwrap();
            text[found.start as usize..found.end as usize].to_owned()
        };
        let all = rows.len() as u64;
        assert_eq!(read(Some(0), None, all).await, "ä b\n\n");
        assert_eq!(read(Some(0), Some(1), all).await, "\n");
        assert_eq!(read(Some(1), None, all).await, "");
        assert_eq!(read(Some(2), None, all).await.lines().count(), 9000);
        let last = "line 8998\nline 8999\n";
        assert_eq!(read(Some(2), Some(2), all).await, last);
        assert_eq!(read(None, Some(2), all).await, "line 8999\nafter\n");
        assert_eq!(read(None, Some(0), all).await, "");
        assert_eq!(read(None, Some(u64::MAX), all).await, text);
        // What isn't confirmed is no part of it.
        assert_eq!(read(None, Some(1), 5).await, "line 1\n");
        assert_eq!(read(Some(2), None, 5).await, "line 0\nline 1\n");
    }

    #[test]
    fn a_row_is_always_one_line() {
        let long = "ä".repeat(MAX_ROW_BYTES);
        let rows = [row(None, "a\tb"), row(Some(2), "x\r\ny"), row(None, &long)];
        let (text, index) = written(&rows, 10);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[..2], ["a\tb", "x  y"]);
        assert_eq!((lines.len(), lines[2].len()), (3, MAX_ROW_BYTES));
        let entries: Vec<_> = index.as_chunks().0.iter().map(entry).collect();
        assert_eq!(entries, [(10, 7, NO_STEP), (14, 7, 2), (19, 7, NO_STEP)]);
    }

    #[tokio::test]
    async fn rows_that_were_never_confirmed_are_written_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.log");
        append(&path, 0, b"one\ntwo\n").await.unwrap();
        append(&path, 4, b"2\n").await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"one\n2\n");
    }
}
