// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What happens in a concurrency group when another run arrives, or a job
//! with a group of its own. One runs and at most one waits, so a series of
//! pushes never leaves a queue of outdated runs behind.

/// Another run of the group that hasn't finished.
#[derive(Debug, Clone, Copy)]
pub struct Other<Id> {
    pub id: Id,
    /// Whether it runs. If not, it waits.
    pub is_running: bool,
    /// Whether what started it happened later. Runs don't always arrive in
    /// the order of their pushes.
    pub is_newer: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The group is free.
    Runs,
    /// Until the one that runs has really ended, also if it's cancelled:
    /// two deployments must never overlap.
    Waits,
    /// A newer one is already there, so this one is cancelled.
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival<Id> {
    pub place: Place,
    /// Those that waited and are cancelled, since this one is newer.
    pub replaced: Vec<Id>,
    /// Those that run and are asked to stop.
    pub stopped: Vec<Id>,
}

/// Decides about a run that arrives in its group.
pub fn arrive<Id: Copy>(others: &[Other<Id>], cancel_in_progress: bool) -> Arrival<Id> {
    let mut arrival = Arrival {
        place: Place::Superseded,
        replaced: Vec::new(),
        stopped: Vec::new(),
    };
    if others.iter().any(|other| other.is_newer) {
        return arrival;
    }
    let ids = |is_running: bool| {
        let those = others.iter().filter(move |o| o.is_running == is_running);
        those.map(|other| other.id).collect::<Vec<Id>>()
    };
    let running = ids(true);
    arrival.place = if running.is_empty() {
        Place::Runs
    } else {
        Place::Waits
    };
    arrival.replaced = ids(false);
    if cancel_in_progress {
        arrival.stopped = running;
    }
    arrival
}

/// A job of a group that hasn't finished.
#[derive(Debug, Clone, Copy)]
pub struct Member<Id, Run> {
    pub id: Id,
    /// Its run; a later one compares as greater.
    pub run: Run,
    /// Whether it has its turn: a runner has it, or can take it.
    pub has_turn: bool,
    /// Whether it has been asked to stop.
    pub is_stopping: bool,
    pub cancel_in_progress: bool,
}

/// What to do about the jobs of a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turns<Id> {
    /// The one whose turn it is now.
    pub next: Option<Id>,
    /// Those that are cancelled: a newer one waits, or this one is asked
    /// to make room.
    pub stopped: Vec<Id>,
}

/// Decides about all jobs of a group, sorted by run and place in it. Asking
/// again after nothing has changed changes nothing. As with runs, one has
/// its turn and at most one waits, and a job of an older run never comes
/// after one of a newer run.
pub fn take_turns<Id: Copy, Run: Copy + Ord>(jobs: &[Member<Id, Run>]) -> Turns<Id> {
    let mut turns = Turns {
        next: None,
        stopped: Vec::new(),
    };
    let current = jobs.iter().find(|job| job.has_turn);
    let waiting: Vec<_> = jobs.iter().filter(|job| !job.has_turn).collect();
    let Some(last) = waiting.last() else {
        return turns;
    };
    let mut kept = waiting.len() - 1;
    match current {
        Some(current) if last.run < current.run => kept = waiting.len(),
        Some(current) => {
            if last.cancel_in_progress && !current.is_stopping {
                turns.stopped.push(current.id);
            }
        }
        None => {
            // Jobs of one run come one after the other, as far as there's
            // room: the first has its turn, the last waits.
            let first = waiting.iter().position(|job| job.run == last.run);
            let next = first.filter(|_| !last.cancel_in_progress).unwrap_or(kept);
            turns.next = waiting.get(next).map(|job| job.id);
            let others = waiting.iter().enumerate();
            let others = others.filter(|(index, _)| *index != next && *index != kept);
            turns.stopped.extend(others.map(|(_, job)| job.id));
            return turns;
        }
    }
    let replaced = waiting.iter().take(kept);
    turns.stopped.extend(replaced.map(|job| job.id));
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: Other<u32> = Other {
        id: 1,
        is_running: true,
        is_newer: false,
    };
    const WAITING: Other<u32> = Other {
        id: 2,
        is_running: false,
        is_newer: false,
    };

    fn of(others: &[Other<u32>], cancel: bool) -> (Place, Vec<u32>, Vec<u32>) {
        let arrival = arrive(others, cancel);
        (arrival.place, arrival.replaced, arrival.stopped)
    }

    #[test]
    fn conf_ci_01_one_run_of_a_group_runs_and_one_waits() {
        assert_eq!(of(&[], false), (Place::Runs, vec![], vec![]));
        assert_eq!(of(&[RUNNING], false), (Place::Waits, vec![], vec![]));
        let both = [RUNNING, WAITING];
        assert_eq!(of(&both, false), (Place::Waits, vec![2], vec![]));
        // The one that waited hadn't started yet when the group got free.
        assert_eq!(of(&[WAITING], false), (Place::Runs, vec![2], vec![]));
    }

    #[test]
    fn conf_ci_01_a_cancelled_run_ends_before_the_next_one_starts() {
        assert_eq!(of(&[RUNNING], true), (Place::Waits, vec![], vec![1]));
        let both = [RUNNING, WAITING];
        assert_eq!(of(&both, true), (Place::Waits, vec![2], vec![1]));
    }

    #[test]
    fn conf_ci_01_the_run_of_an_older_push_never_replaces_a_newer_one() {
        for newer in [RUNNING, WAITING] {
            let newer = Other {
                is_newer: true,
                ..newer
            };
            for cancel in [false, true] {
                let expected = (Place::Superseded, vec![], vec![]);
                assert_eq!(of(&[newer], cancel), expected);
                assert_eq!(of(&[RUNNING, newer], cancel), expected);
            }
        }
    }

    /// Jobs as `<run><has turn: *, stopping: x, waits: .><cancels: !>`, named
    /// by their place.
    fn turns(jobs: &[&str]) -> (Option<usize>, Vec<usize>) {
        let members = jobs.iter().enumerate().map(|(id, job)| Member {
            id,
            run: job.chars().next(),
            has_turn: job.contains(['*', 'x']),
            is_stopping: job.contains('x'),
            cancel_in_progress: job.contains('!'),
        });
        let turns = take_turns(&members.collect::<Vec<_>>());
        (turns.next, turns.stopped)
    }

    #[test]
    fn conf_ci_01_jobs_of_a_group_take_turns() {
        for (jobs, next, stopped) in [
            (&["1."][..], Some(0), vec![]),
            (&["1*"], None, vec![]),
            (&["1*", "2."], None, vec![]),
            (&["1*", "2.", "3."], None, vec![1]),
            (&["1.", "2."], Some(1), vec![0]),
            // An older run arrives after a newer one.
            (&["1.", "2*"], None, vec![0]),
            (&["1.", "2*", "3."], None, vec![0]),
            // All combinations of a matrix.
            (&["1.", "1.", "1."], Some(0), vec![1]),
            (&["1*", "1.", "1."], None, vec![1]),
            // The one that runs makes room, but the next waits until it has.
            (&["1*", "2.!"], None, vec![0]),
            (&["1x", "2.!"], None, vec![]),
            (&["1x", "2.!", "3.!"], None, vec![1]),
            (&["1.!", "1.!"], Some(1), vec![0]),
        ] {
            assert_eq!(turns(jobs), (next, stopped), "{jobs:?}");
        }
        assert_eq!(turns(&[]), (None, vec![]));
    }
}
