// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Finds and ends what the programs of a job have left running.
//!
//! On Linux, a process that has lost its parent becomes a child of the
//! helper, so nothing gets away. macOS has nothing like that. There, three
//! signs count: who has started a process, its group, and a mark in its
//! environment. A process that has none of them left is missed. That can be
//! a program of macOS itself that has gone to the background with a session
//! of its own, since macOS doesn't show the environment of those.

use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};

/// How long it goes on ending processes. Some can't be ended, such as those
/// of another user.
const LONGEST: Duration = Duration::from_secs(5);

pub struct Leftovers {
    /// A variable and its value. Nothing where the system itself keeps track.
    mark: Option<String>,
    /// Those of all programs that have been started. Only used with a mark.
    groups: Mutex<HashSet<i32>>,
}

#[derive(Debug, PartialEq)]
struct Process {
    id: i32,
    parent: i32,
    group: i32,
    has_ended: bool,
    is_marked: bool,
}

impl Leftovers {
    /// From here on, what loses its parent becomes a child of this process,
    /// where the system can do that. In a container it's that anyway.
    #[cfg(target_os = "linux")]
    pub fn new() -> Self {
        let _ = rustix::process::set_child_subreaper(Some(rustix::process::getpid()));
        Self {
            mark: None,
            groups: Mutex::default(),
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new() -> Self {
        Self::by_signs()
    }

    #[cfg(any(test, not(target_os = "linux")))]
    fn by_signs() -> Self {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        Self {
            mark: Some(format!("SLATH_JOB_PROCESS={}-{}", own_id(), now.as_nanos())),
            groups: Mutex::default(),
        }
    }

    /// Marks a program that is about to start.
    pub fn mark(&self, command: &mut Command) {
        if let Some((name, value)) = self.mark.as_ref().and_then(|mark| mark.split_once('=')) {
            command.env(name, value);
        }
    }

    /// Remembers a program that has a group of its own.
    pub fn has_started(&self, group: Pid) {
        if self.mark.is_some() {
            self.groups().insert(group.as_raw_nonzero().get());
        }
    }

    /// Whether a child of this process has ended that nobody has let go of.
    /// That can also be a program that isn't left over.
    #[cfg(target_os = "linux")]
    pub fn may_have_ended() -> bool {
        use rustix::process::{WaitId, WaitIdOptions, waitid};
        let how = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        matches!(waitid(WaitId::All, how), Ok(Some(_)))
    }

    /// Here the system itself lets go of what has lost its parent.
    #[cfg(not(target_os = "linux"))]
    pub fn may_have_ended() -> bool {
        false
    }

    /// Lets go of what has been left running and has ended since. Until then
    /// it's still there for a step that waits for its end, and counts as a
    /// process, and there's a limit for those. A group whose
    /// processes are all gone is forgotten, since the system can give its
    /// number to another one.
    pub fn tidy(&self, running: &[Pid]) {
        if self.mark.is_some() {
            self.groups().retain(|group| {
                let group = Pid::from_raw(*group);
                group.is_some_and(|group| {
                    running.contains(&group)
                        || rustix::process::test_kill_process_group(group).is_ok()
                })
            });
            return;
        }
        let me = own_id();
        for process in from_proc().iter().filter(|p| p.parent == me && p.has_ended) {
            if let Some(id) = Pid::from_raw(process.id)
                && !running.contains(&id)
            {
                let _ = rustix::process::waitpid(Some(id), rustix::process::WaitOptions::NOHANG);
            }
        }
    }

    /// Kills everything that this process has started, directly or not.
    /// Since a process can start others meanwhile, it goes on until there
    /// are none.
    pub fn end_all(&self) {
        // This works even if no other program can be started anymore.
        for group in self.groups().iter().copied().filter_map(Pid::from_raw) {
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
        let start = Instant::now();
        while start.elapsed() < LONGEST {
            let left = self.left();
            if left.is_empty() {
                return;
            }
            for process in left {
                let _ = rustix::process::kill_process(process, Signal::KILL);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// What still runs.
    fn left(&self) -> Vec<Pid> {
        let all = match &self.mark {
            Some(mark) => from_ps(mark),
            None => from_proc(),
        };
        let left = belonging(&all, own_id(), &self.groups());
        left.into_iter().filter_map(Pid::from_raw).collect()
    }

    fn groups(&self) -> MutexGuard<'_, HashSet<i32>> {
        self.groups.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn own_id() -> i32 {
    rustix::process::getpid().as_raw_nonzero().get()
}

/// Every process below this one, in one of the groups, or with the mark, and
/// everything below those. Without those that have ended.
fn belonging(all: &[Process], me: i32, groups: &HashSet<i32>) -> Vec<i32> {
    let has_sign = |p: &&Process| p.is_marked || groups.contains(&p.group);
    let mut next: Vec<i32> = all.iter().filter(has_sign).map(|p| p.id).collect();
    next.push(me);
    let mut seen: HashSet<i32> = next.iter().copied().collect();
    while let Some(parent) = next.pop() {
        for process in all.iter().filter(|process| process.parent == parent) {
            if seen.insert(process.id) {
                next.push(process.id);
            }
        }
    }
    let is_left = |p: &&Process| p.id != me && !p.has_ended && seen.contains(&p.id);
    all.iter().filter(is_left).map(|p| p.id).collect()
}

/// The processes as Linux shows them.
fn from_proc() -> Vec<Process> {
    let mut found = Vec::new();
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    for process in all {
        let Ok(id) = process.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(process.path().join("stat")) else {
            continue;
        };
        // The name before it can contain anything, also parentheses.
        let Some((_, after_name)) = stat.rsplit_once(") ") else {
            continue;
        };
        let mut fields = after_name.split(' ');
        let state = fields.next();
        let mut number = || fields.next().and_then(|number| number.parse().ok());
        if let (Some(state), Some(parent), Some(group)) = (state, number(), number()) {
            found.push(Process {
                id,
                parent,
                group,
                has_ended: matches!(state, "Z" | "X"),
                is_marked: false,
            });
        }
    }
    found
}

/// The processes as `ps` shows them, with their environment. None if it
/// can't be started.
fn from_ps(mark: &str) -> Vec<Process> {
    let mut command = Command::new("/bin/ps");
    // Each system has its own word for the environment.
    if cfg!(target_os = "macos") {
        command.args(["-A", "-E", "-ww"]);
    } else {
        command.arg("axeww");
    }
    for field in ["pid=", "ppid=", "pgid=", "stat=", "command="] {
        command.args(["-o", field]);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped());
    let Ok(ps) = command.stderr(Stdio::null()).spawn() else {
        return Vec::new();
    };
    let own = i32::try_from(ps.id()).unwrap_or_default();
    let Ok(output) = ps.wait_with_output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let all = text.lines().filter_map(|line| read(line, mark));
    // It lists itself, too.
    all.filter(|process| process.id != own).collect()
}

/// One line of `ps`.
fn read(line: &str, mark: &str) -> Option<Process> {
    let mut fields = line.split_whitespace();
    let mut number = || fields.next()?.parse().ok();
    let (id, parent, group) = (number()?, number()?, number()?);
    let has_ended = fields.next()?.starts_with('Z');
    Some(Process {
        id,
        parent,
        group,
        has_ended,
        is_marked: fields.any(|word| word == mark),
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;

    use super::*;

    fn process((id, parent, group): (i32, i32, i32)) -> Process {
        Process {
            id,
            parent,
            group,
            has_ended: false,
            is_marked: false,
        }
    }

    #[test]
    fn a_line_of_ps_is_read() {
        let mark = "SLATH_JOB_PROCESS=7-1";
        let line = "  812     1   812 Ss   node server.js PATH=/bin SLATH_JOB_PROCESS=7-1 A=b";
        let expected = Process {
            is_marked: true,
            ..process((812, 1, 812))
        };
        assert_eq!(read(line, mark), Some(expected));
        // Another job on the same machine.
        let other = read(line, "SLATH_JOB_PROCESS=7-12").unwrap();
        assert!(!other.is_marked);
        let ended = read("9 7 9 Z+ (sh)", mark).unwrap();
        assert!(ended.has_ended);
        assert_eq!(read("", mark), None);
        // Variables can contain lines, so not every line is a process.
        assert_eq!(read("some text of a variable", mark), None);
    }

    #[test]
    fn each_sign_is_enough_and_goes_on_to_children() {
        let marked = Process {
            is_marked: true,
            ..process((30, 1, 30))
        };
        let ended = Process {
            has_ended: true,
            ..process((12, 7, 12))
        };
        let all = [
            process((1, 0, 1)),
            process((7, 3, 7)),
            process((10, 7, 10)),
            process((11, 10, 11)),
            ended,
            process((13, 12, 13)),
            process((20, 1, 5)),
            process((21, 20, 21)),
            marked,
            process((31, 30, 31)),
            process((40, 1, 40)),
        ];
        let left = belonging(&all, 7, &HashSet::from([5]));
        assert_eq!(left, [10, 11, 13, 20, 21, 30, 31]);
        assert_eq!(belonging(&all, 40, &HashSet::new()), [30, 31]);
    }

    /// Whether a process still runs. Nobody here lets go of it once it has
    /// ended.
    fn runs(id: i32) -> bool {
        from_ps("").iter().any(|p| p.id == id && !p.has_ended)
    }

    /// It ends every program that its process has started, and so those of
    /// tests beside it. That's why it runs in a process of its own.
    #[test]
    fn signs_find_what_has_lost_its_parent() {
        if std::env::var_os("SLATH_TEST_ALONE").is_none() {
            let name = "leftovers::tests::signs_find_what_has_lost_its_parent";
            let mut alone = Command::new(std::env::current_exe().unwrap());
            alone.args(["--exact", name]).env("SLATH_TEST_ALONE", "1");
            let output = alone.output().unwrap();
            let said = String::from_utf8_lossy(&output.stdout);
            assert!(said.contains(" 1 passed; 0 failed"), "{said}");
            return;
        }
        let leftovers = Leftovers::by_signs();
        let other = Leftovers::by_signs();
        // One stays in the group, the other gets a session of its own. Perl
        // is on every Mac, `setsid` isn't.
        let script = "$| = 1; for my $alone (0, 1) { next if fork; \
            POSIX::setsid() if $alone; print \"$$\\n\"; sleep 60; exit }";
        let mut command = Command::new("perl");
        command.args(["-MPOSIX", "-e", script]).process_group(0);
        command.stdout(Stdio::piped());
        leftovers.mark(&mut command);
        let mut perl = command.spawn().unwrap();
        let group = Pid::from_child(&perl);
        leftovers.has_started(group);
        let lines = BufReader::new(perl.stdout.take().unwrap()).lines();
        let found: Vec<i32> = lines
            .take(2)
            .map(|line| line.unwrap().parse().unwrap())
            .collect();
        perl.wait().unwrap();

        // Its group still has a process, so its number isn't free.
        leftovers.tidy(&[]);
        assert_eq!(leftovers.groups().len(), 1);
        assert!(found.iter().all(|id| runs(*id)));
        other.end_all();
        assert!(found.iter().all(|id| runs(*id)));

        leftovers.end_all();
        assert!(!found.iter().any(|id| runs(*id)));
        assert_eq!(leftovers.left(), []);
        // Whoever has taken the two over has to let go of them first.
        let start = Instant::now();
        while !leftovers.groups().is_empty() && start.elapsed() < LONGEST {
            thread::sleep(Duration::from_millis(10));
            leftovers.tidy(&[]);
        }
        assert!(leftovers.groups().is_empty());
    }
}
