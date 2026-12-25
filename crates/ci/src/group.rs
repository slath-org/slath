// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What happens in a concurrency group when another run arrives. One runs
//! and at most one waits, so a series of pushes never leaves a queue of
//! outdated runs behind.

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
}
