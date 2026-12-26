// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long jobs and runs are still going to take, guessed from how long
//! the same jobs took before. All times are in seconds.

/// With fewer times, a guess would claim more than anybody knows.
const FEWEST: usize = 3;

/// How long a job usually takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usual {
    /// Half of the times are between these two.
    pub from: i64,
    pub to: i64,
    pub median: i64,
}

impl Usual {
    /// From the times that it took, in any order.
    pub fn of(times: &[i64]) -> Option<Self> {
        if times.len() < FEWEST {
            return None;
        }
        let mut times = times.to_vec();
        times.sort_unstable();
        // In quarters of the way; between two times, the nearer one.
        let at = |quarters: usize| {
            let last = times.len() - 1;
            times.get((last * quarters + 2) / 4).copied()
        };
        Some(Self {
            from: at(1)?,
            to: at(3)?,
            median: at(2)?,
        })
    }
}

/// What is left of something that goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    About(i64),
    /// The times before differed a lot.
    Between(i64, i64),
    /// It has taken longer than usual already.
    Overdue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// It has ended, or never runs.
    Over,
    /// For so long.
    Running(i64),
    /// For other jobs, or for a runner.
    Waiting,
}

/// A job of a run.
#[derive(Debug, Clone)]
pub struct Job {
    pub phase: Phase,
    pub usual: Option<Usual>,
    /// The places of those that it needs.
    pub needs: Vec<usize>,
}

/// The way from now to the end of a job, through those that it waits for.
#[derive(Debug, Clone, Copy, Default)]
struct Way {
    /// What's left if it takes as long as usual. Below zero if it has taken
    /// longer.
    median: i64,
    from: i64,
    to: i64,
    /// Without what has passed, for how much the times differ.
    whole: i64,
    spread: i64,
}

impl Way {
    fn of(usual: Usual, passed: i64) -> Self {
        Self {
            median: usual.median - passed,
            from: usual.from - passed,
            to: usual.to - passed,
            whole: usual.median,
            spread: usual.to - usual.from,
        }
    }

    /// First the other one, then this.
    fn after(self, before: Self) -> Self {
        Self {
            // What takes longer than usual can end at any moment.
            median: self.median + before.median.max(0),
            from: self.from + before.from.max(0),
            to: self.to + before.to.max(0),
            whole: self.whole + before.whole,
            spread: self.spread + before.spread,
        }
    }

    fn left(self) -> Left {
        if self.spread * 2 > self.whole {
            match self.to > 0 {
                true => Left::Between(self.from.max(0), self.to),
                false => Left::Overdue,
            }
        } else if self.median > 0 {
            Left::About(self.median)
        } else {
            Left::Overdue
        }
    }
}

/// What's left of a job that has been running for so long.
pub fn of_job(usual: Usual, passed: i64) -> Left {
    Way::of(usual, passed).left()
}

/// What's left of a run: its longest way through jobs that need each other.
/// `wait` is how long a job usually waits for a runner. Nothing if the run
/// is over, or if it isn't known how long one of its jobs takes.
pub fn of_run(jobs: &[Job], wait: i64) -> Option<Left> {
    // For each job once all before it are known. One that has ended has no
    // way left.
    let mut ways: Vec<Option<Option<Way>>> = vec![None; jobs.len()];
    let mut open = jobs.len();
    while open > 0 {
        let was = open;
        for (at, job) in jobs.iter().enumerate() {
            if ways.get(at).is_none_or(Option::is_some) {
                continue;
            }
            let way = match job.phase {
                Phase::Over => None,
                Phase::Running(passed) => Some(Way::of(job.usual?, passed)),
                Phase::Waiting => {
                    let before = job.needs.iter().map(|need| ways.get(*need).copied()?);
                    let Some(before) = before.collect::<Option<Vec<_>>>() else {
                        continue;
                    };
                    let longest = longest(before.into_iter().flatten()).unwrap_or_default();
                    Some(Way::of(job.usual?, -wait).after(longest))
                }
            };
            if let Some(known) = ways.get_mut(at) {
                *known = Some(way);
                open -= 1;
            }
        }
        // They need each other in a circle, which the parser refuses.
        if open == was {
            return None;
        }
    }
    longest(ways.into_iter().flatten().flatten()).map(Way::left)
}

fn longest(ways: impl Iterator<Item = Way>) -> Option<Way> {
    ways.max_by_key(|way| (way.median, way.to))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn usual(from: i64, median: i64, to: i64) -> Usual {
        Usual { from, to, median }
    }

    #[test]
    fn conf_ci_23_the_estimate_is_the_median_of_at_least_three() {
        assert_eq!(Usual::of(&[]), None);
        assert_eq!(Usual::of(&[60, 60]), None);
        assert_eq!(Usual::of(&[90, 50, 60]), Some(usual(60, 60, 90)));
        // One that hung for an hour changes nothing.
        let times = [61, 59, 3600, 60, 62, 58, 60, 61, 57, 60];
        assert_eq!(Usual::of(&times), Some(usual(59, 60, 61)));
    }

    #[test]
    fn conf_ci_23_a_job_counts_down_and_never_below_zero() {
        let steady = usual(59, 60, 62);
        assert_eq!(of_job(steady, 0), Left::About(60));
        assert_eq!(of_job(steady, 45), Left::About(15));
        assert_eq!(of_job(steady, 60), Left::Overdue);
        assert_eq!(of_job(steady, 6000), Left::Overdue);
        // The middle half spans more than half of the median.
        let varies = usual(120, 200, 360);
        assert_eq!(of_job(varies, 0), Left::Between(120, 360));
        assert_eq!(of_job(varies, 150), Left::Between(0, 210));
        assert_eq!(of_job(varies, 360), Left::Overdue);
    }

    fn job(phase: Phase, median: i64, needs: &[usize]) -> Job {
        Job {
            phase,
            usual: Some(usual(median, median, median)),
            needs: needs.to_vec(),
        }
    }

    #[test]
    fn conf_ci_23_a_run_takes_its_longest_way() {
        use Phase::{Over, Running, Waiting};
        // Two at once, then one that needs both.
        let run = |build, lint| {
            let jobs = [
                job(build, 100, &[]),
                job(lint, 30, &[]),
                job(Waiting, 50, &[0, 1]),
            ];
            of_run(&jobs, 5)
        };
        assert_eq!(
            run(Running(20), Running(20)),
            Some(Left::About(80 + 5 + 50))
        );
        assert_eq!(run(Over, Running(20)), Some(Left::About(10 + 5 + 50)));
        assert_eq!(run(Waiting, Over), Some(Left::About(5 + 100 + 5 + 50)));
        // What is late doesn't make the rest shorter.
        assert_eq!(run(Running(500), Over), Some(Left::About(5 + 50)));
        // A long job on its own can be the longest way.
        let jobs = [job(Running(0), 10, &[]), job(Running(0), 99, &[])];
        assert_eq!(of_run(&jobs, 5), Some(Left::About(99)));
        assert_eq!(of_run(&[job(Running(7), 5, &[])], 5), Some(Left::Overdue));
        // Whatever the order in the file is.
        let jobs = [job(Waiting, 10, &[1]), job(Running(1), 4, &[])];
        assert_eq!(of_run(&jobs, 0), Some(Left::About(13)));
    }

    #[test]
    fn conf_ci_23_without_enough_times_there_is_no_estimate() {
        use Phase::{Over, Running, Waiting};
        let unknown = |phase| Job {
            usual: None,
            ..job(phase, 0, &[])
        };
        let known = job(Running(1), 10, &[]);
        assert_eq!(of_run(&[known.clone(), unknown(Waiting)], 0), None);
        // It doesn't matter for one that is over.
        let left = of_run(&[known, unknown(Over)], 0);
        assert_eq!(left, Some(Left::About(9)));
        assert_eq!(of_run(&[job(Over, 10, &[])], 0), None);
        assert_eq!(of_run(&[], 0), None);
        let circle = [job(Waiting, 1, &[1]), job(Waiting, 1, &[0])];
        assert_eq!(of_run(&circle, 0), None);
    }

    #[test]
    fn conf_ci_23_a_run_whose_jobs_differ_a_lot_gets_a_range() {
        let varies = Job {
            usual: Some(usual(60, 100, 180)),
            ..job(Phase::Running(30), 0, &[])
        };
        let jobs = [varies, job(Phase::Waiting, 40, &[0])];
        assert_eq!(of_run(&jobs, 0), Some(Left::Between(30 + 40, 150 + 40)));
        // A long steady part makes the difference small.
        let long = [jobs[0].clone(), job(Phase::Waiting, 900, &[0])];
        assert_eq!(of_run(&long, 0), Some(Left::About(70 + 900)));
    }
}
