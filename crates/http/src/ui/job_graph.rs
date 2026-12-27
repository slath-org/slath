// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the jobs of a workflow stand in its diagram: from left to right,
//! each to the right of everything it needs. That depends only on the
//! workflow, so no job moves while the run goes on.

/// What stands in a row of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    Job(usize),
    /// A line from this job to one further on passes here, so that it
    /// doesn't run behind another job.
    Pass(usize),
}

/// From a row of the column before to a row of this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Line {
    /// Where it begins.
    pub job: usize,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Column {
    pub cells: Vec<Cell>,
    /// What comes from the column before.
    pub lines: Vec<Line>,
}

/// A diagram, as its template draws it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Drawing<T> {
    /// How many rows the highest column has.
    pub rows: usize,
    pub columns: Vec<Drawn<T>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Drawn<T> {
    /// What the lines from the column before draw, as an SVG path. A row
    /// is 10 high, and the way from one column to the next is 10 wide.
    pub lines: String,
    /// One for each row; nothing where a line passes.
    pub cells: Vec<Option<T>>,
}

/// Draws the jobs, given those that each of them needs. Nothing if no job
/// needs another one.
pub(super) fn draw<T>(
    needs: &[Vec<usize>],
    show: impl Fn(usize) -> Option<T>,
) -> Option<Drawing<T>> {
    let columns = columns(needs)?;
    let cell = |cell: &Cell| match cell {
        Cell::Job(job) => show(*job),
        Cell::Pass(_) => None,
    };
    let columns = columns.iter().map(|column| Drawn {
        lines: column.lines.iter().map(path).collect(),
        cells: column.cells.iter().map(cell).collect(),
    });
    let columns: Vec<Drawn<T>> = columns.collect();
    let rows = columns.iter().map(|column| column.cells.len()).max();
    Some(Drawing {
        rows: rows.unwrap_or(0),
        columns,
    })
}

/// It leaves and arrives level, so that lines into the same job join.
fn path(line: &Line) -> String {
    let [from, to] = [line.from, line.to].map(|row| row * 10 + 5);
    format!("M0 {from}C5 {from} 5 {to} 10 {to}")
}

/// The columns for jobs, given the jobs that each of them needs. Nothing if
/// no job needs another one: a diagram wouldn't say anything then.
fn columns(needs: &[Vec<usize>]) -> Option<Vec<Column>> {
    if needs.iter().all(Vec::is_empty) {
        return None;
    }
    let before = everything_before(needs)?;
    // What a job needs anyway through another one gets no line.
    let direct: Vec<Vec<usize>> = needs
        .iter()
        .map(|needs| {
            let through = all_of(needs.iter().map(|need| &before[*need]), before.len());
            let mut direct = needs.clone();
            direct.retain(|need| !through[*need]);
            direct.sort_unstable();
            direct.dedup();
            direct
        })
        .collect();
    let place = places(&direct, &before);
    let last = place.iter().copied().max().unwrap_or(0);
    // How far the lines of each job go.
    let mut reach = place.clone();
    for (job, needs) in direct.iter().enumerate() {
        for need in needs {
            reach[*need] = reach[*need].max(place[job]);
        }
    }
    let mut columns: Vec<Column> = Vec::new();
    for at in 0..=last {
        let jobs = (0..needs.len()).filter(|job| place[*job] == at);
        let passing = (0..needs.len()).filter(|job| place[*job] < at && reach[*job] > at);
        let mut cells: Vec<Cell> = jobs.map(Cell::Job).chain(passing.map(Cell::Pass)).collect();
        // In the middle of what they come from, so that few lines cross.
        // Otherwise the order of the file stays.
        let row = |job: usize| {
            let cells = columns.last().map(|column| &column.cells);
            let mut cells = cells.into_iter().flatten();
            cells.position(|cell| matches!(cell, Cell::Job(j) | Cell::Pass(j) if *j == job))
        };
        let sources = |cell: &Cell| -> Vec<(usize, usize)> {
            let jobs = match cell {
                Cell::Job(job) => direct[*job].as_slice(),
                Cell::Pass(job) => std::slice::from_ref(job),
            };
            jobs.iter()
                .filter_map(|job| Some((*job, row(*job)?)))
                .collect()
        };
        cells.sort_by_cached_key(|cell| {
            let sources = sources(cell);
            let sum: usize = sources.iter().map(|(_, row)| row).sum();
            // In hundredths of a row.
            (sum * 100).checked_div(sources.len()).unwrap_or(0)
        });
        let ends = cells.iter().enumerate();
        let lines = ends.flat_map(|(to, cell)| {
            let sources = sources(cell).into_iter();
            sources.map(move |(job, from)| Line { job, from, to })
        });
        let lines = lines.collect();
        columns.push(Column { cells, lines });
    }
    Some(columns)
}

/// For each job which others it needs, also through others. Nothing if they
/// need each other in a circle, or one that doesn't exist.
fn everything_before(needs: &[Vec<usize>]) -> Option<Vec<Vec<bool>>> {
    let mut before: Vec<Option<Vec<bool>>> = vec![None; needs.len()];
    let mut left = needs.len();
    while left > 0 {
        let was = left;
        for (job, needs) in needs.iter().enumerate() {
            let theirs = needs.iter().map(|need| before.get(*need)?.as_ref());
            if before[job].is_none()
                && let Some(theirs) = theirs.collect::<Option<Vec<_>>>()
            {
                let mut all = all_of(theirs, before.len());
                needs.iter().for_each(|need| all[*need] = true);
                before[job] = Some(all);
                left -= 1;
            }
        }
        if left == was {
            return None;
        }
    }
    before.into_iter().collect()
}

/// The jobs that are in any of these.
fn all_of<'a>(many: impl IntoIterator<Item = &'a Vec<bool>>, count: usize) -> Vec<bool> {
    let mut all = vec![false; count];
    for one in many {
        all.iter_mut().zip(one).for_each(|(all, one)| *all |= one);
    }
    all
}

/// The column of each job: right after the last one that it needs.
fn places(direct: &[Vec<usize>], before: &[Vec<bool>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..direct.len()).collect();
    // Whoever needs another job has more before it than that one.
    order.sort_by_key(|job| before[*job].iter().filter(|is| **is).count());
    let mut place = vec![0; direct.len()];
    for job in order {
        let after = direct[job].iter().map(|need| place[*need] + 1);
        place[job] = after.max().unwrap_or(0);
    }
    place
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each column as its rows (`1` a job, `(1)` a line that passes), and
    /// its lines as rows.
    fn drawn(needs: &[&[usize]]) -> Vec<String> {
        let needs: Vec<Vec<usize>> = needs.iter().map(|needs| needs.to_vec()).collect();
        let columns = columns(&needs).unwrap_or_default();
        let column = |column: &Column| {
            let cells = column.cells.iter().map(|cell| match cell {
                Cell::Job(job) => job.to_string(),
                Cell::Pass(job) => format!("({job})"),
            });
            let lines = column.lines.iter();
            let lines = lines.map(|line| format!("{}-{}", line.from, line.to));
            let all: Vec<String> = cells.chain(lines).collect();
            all.join(" ")
        };
        columns.iter().map(column).collect()
    }

    #[test]
    fn jobs_stand_after_what_they_need() {
        assert_eq!(drawn(&[&[], &[0], &[1]]), ["0", "1 0-0", "2 0-0"]);
        // Apart and together again, whatever the order in the file is.
        let diamond = ["3", "1 2 0-0 0-1", "0 0-0 1-0"];
        assert_eq!(drawn(&[&[1, 2], &[3], &[3], &[]]), diamond);
        // One that needs nothing begins at the left.
        assert_eq!(drawn(&[&[], &[0], &[]]), ["0 2", "1 0-0"]);
    }

    #[test]
    fn what_is_needed_anyway_has_no_line() {
        assert_eq!(drawn(&[&[], &[0], &[0, 1]]), ["0", "1 0-0", "2 0-0"]);
        assert_eq!(drawn(&[&[], &[0, 0]]), ["0", "1 0-0"]);
    }

    #[test]
    fn a_long_line_has_a_row_of_its_own() {
        // 4 needs 3 and, further back, 1.
        let rows = drawn(&[&[], &[], &[0], &[2], &[3, 1]]);
        assert_eq!(rows, ["0 1", "2 (1) 0-0 1-1", "3 (1) 0-0 1-1", "4 1-0 0-0"]);
        // Two go to the same place on one line.
        let rows = drawn(&[&[], &[], &[0], &[2, 1], &[2, 1]]);
        assert_eq!(rows, ["0 1", "2 (1) 0-0 1-1", "3 4 1-0 0-0 1-1 0-1"]);
    }

    #[test]
    fn jobs_stand_beside_what_they_come_from() {
        let rows = drawn(&[&[], &[], &[1], &[0]]);
        assert_eq!(rows, ["0 1", "3 2 0-0 1-1"], "no lines cross");
    }

    #[test]
    fn there_is_nothing_to_draw_without_needs() {
        for needs in [vec![], vec![vec![]], vec![vec![], vec![]]] {
            assert_eq!(columns(&needs), None);
        }
        // The parser refuses these.
        assert_eq!(columns(&[vec![1], vec![0]]), None);
        assert_eq!(columns(&[vec![7]]), None);
    }

    #[test]
    fn many_jobs_are_laid_out_quickly() {
        // 16 columns of 16 jobs that each need all of the one before.
        let all: Vec<Vec<usize>> = (0..256).map(|job| (0..job / 16 * 16).collect()).collect();
        let start = std::time::Instant::now();
        let drawn = columns(&all).unwrap_or_default();
        assert_eq!(drawn.len(), 16);
        assert_eq!(drawn[15].lines.len(), 256);
        assert!(start.elapsed().as_millis() < 500, "{:?}", start.elapsed());
    }
}
