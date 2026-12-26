// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Whatever happens to reports on their way, the server ends up with the
//! same log and states.
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use slath_runner_protocol::report::{
    End, JobResult, MAX_ROW_BYTES, Outcome, Refused, Row, RowsLost, StepReport, StepState, Then,
};
use slath_runner_protocol::{Answer, Limits, Outbox, Progress, Report};

const STEPS: u32 = 4;

fn limits(report_bytes: u64) -> Limits {
    Limits {
        seconds: 60,
        log_bytes: 1024 * 1024,
        output_bytes: 1024,
        report_bytes,
    }
}

fn end() -> End {
    End {
        result: JobResult::Failure,
        message: None,
        outputs: [("a".to_owned(), "1".to_owned())].into(),
    }
}

/// What happens while a job runs.
#[derive(Debug, Clone)]
enum Event {
    Log(String),
    /// The current step finishes and the next one starts.
    NextStep,
    /// A report is sent; it or its answer may get lost.
    Send {
        arrives: bool,
        answered: bool,
    },
    /// A report sent before arrives, for the first time or again.
    Late(prop::sample::Index),
}

fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        4 => "[a-z\"\u{1b}ü]{0,12}".prop_map(Event::Log),
        2 => Just(Event::NextStep),
        3 => (any::<bool>(), any::<bool>())
            .prop_map(|(arrives, answered)| Event::Send { arrives, answered }),
        3 => any::<prop::sample::Index>().prop_map(Event::Late),
    ]
}

struct Server {
    progress: Progress,
    log: Vec<Row>,
}

impl Server {
    fn new() -> Self {
        Self {
            progress: Progress::new(STEPS as usize),
            log: Vec::new(),
        }
    }

    fn receive(&mut self, report: Report) -> Answer {
        let before = self.progress.clone();
        match self.progress.accept(report) {
            Ok(rows) => self.log.extend(rows),
            Err(refused) => {
                assert_eq!(refused, Refused::Gap);
                assert_eq!(self.progress, before);
            }
        }
        assert_eq!(self.progress.rows, self.log.len() as u64);
        Answer {
            next_row: self.progress.rows,
            then: Then::Continue,
        }
    }
}

proptest! {
    #[test]
    fn conf_ci_02_lost_late_and_repeated_reports_change_nothing(
        events in prop::collection::vec(event(), 0..60),
        late in prop::collection::vec(any::<prop::sample::Index>(), 0..5),
        report_bytes in 1_u64..400,
    ) {
        let mut outbox = Outbox::new(limits(report_bytes));
        let mut server = Server::new();
        let mut sent: Vec<Report> = Vec::new();
        // What sending everything once would give.
        let mut log = Vec::new();
        let mut steps = vec![StepState::Waiting; STEPS as usize];
        // How many rows came before each step's end.
        let mut finished_after = [u64::MAX; STEPS as usize];
        let mut step = 0;
        outbox.step(0, StepState::Running { started_ms: 0 });
        steps[0] = StepState::Running { started_ms: 0 };
        for (at_ms, event) in (0..).zip(events) {
            match event {
                Event::Log(text) => {
                    outbox.log(at_ms, Some(step), &text);
                    log.push(Row { at_ms, step: Some(step), text });
                }
                Event::NextStep if step + 1 < STEPS => {
                    let finished = StepState::Finished {
                        started_ms: 0,
                        took_ms: at_ms,
                        outcome: Outcome::Success,
                        exit_code: None,
                    };
                    let running = StepState::Running { started_ms: at_ms };
                    finished_after[step as usize] = log.len() as u64;
                    for (step, state) in [(step, finished), (step + 1, running)] {
                        outbox.step(step, state);
                        steps[step as usize] = state;
                    }
                    step += 1;
                }
                Event::NextStep => {}
                Event::Send { arrives, answered } => {
                    let report = outbox.report();
                    sent.push(report.clone());
                    if arrives {
                        let answer = server.receive(report.clone());
                        if answered {
                            outbox.answered(&report, &answer).unwrap();
                        }
                    }
                }
                Event::Late(index) if !sent.is_empty() => {
                    server.receive(index.get(&sent).clone());
                }
                Event::Late(_) => {}
            }
            // A step never seems finished while its log is incomplete.
            for (state, after) in server.progress.steps.iter().zip(finished_after) {
                let is_finished = matches!(state, StepState::Finished { .. });
                prop_assert!(!is_finished || server.progress.rows >= after);
            }
        }
        outbox.end(end());
        while !outbox.is_done() {
            prop_assert!(server.progress.end.is_none());
            let report = outbox.report();
            sent.push(report.clone());
            let answer = server.receive(report.clone());
            outbox.answered(&report, &answer).unwrap();
        }
        for index in late {
            server.receive(index.get(&sent).clone());
        }
        prop_assert_eq!(server.log, log);
        prop_assert_eq!(server.progress.steps, steps);
        prop_assert_eq!(server.progress.end, Some(end()));
    }
}

fn row(text: &str) -> Row {
    Row {
        at_ms: 0,
        step: None,
        text: text.into(),
    }
}

fn report(from: u64, rows: &[&str]) -> Report {
    Report {
        from,
        rows: rows.iter().map(|text| row(text)).collect(),
        steps: Vec::new(),
        end: None,
    }
}

#[test]
fn conf_ci_02_overlapping_reports_add_only_what_is_new() {
    let mut progress = Progress::new(1);
    let texts = |rows: Vec<Row>| rows.into_iter().map(|row| row.text).collect::<Vec<_>>();
    assert_eq!(
        texts(progress.accept(report(0, &["a", "b"])).unwrap()),
        ["a", "b"]
    );
    assert_eq!(
        texts(progress.accept(report(1, &["b", "c"])).unwrap()),
        ["c"]
    );
    assert!(progress.accept(report(0, &["a"])).unwrap().is_empty());
    assert_eq!(progress.accept(report(4, &["e"])), Err(Refused::Gap));
    let mut unknown = report(3, &["d"]);
    unknown.steps.push(StepReport {
        step: 1,
        state: StepState::Running { started_ms: 0 },
    });
    assert_eq!(progress.accept(unknown), Err(Refused::UnknownStep(1)));
    assert_eq!(progress.rows, 3);
}

#[test]
fn conf_ci_02_the_first_end_stays() {
    let mut progress = Progress::new(1);
    let mut last = report(0, &["a"]);
    last.end = Some(end());
    progress.accept(last).unwrap();
    let mut other = report(1, &["b"]);
    other.end = Some(End {
        result: JobResult::Success,
        ..end()
    });
    assert!(progress.accept(other).unwrap().is_empty());
    assert_eq!((progress.rows, progress.end), (1, Some(end())));
}

#[test]
fn a_server_that_lost_rows_is_noticed() {
    let mut outbox = Outbox::new(limits(1000));
    outbox.log(0, None, "a");
    let answer = |next_row| Answer {
        next_row,
        then: Then::Continue,
    };
    outbox.answered(&outbox.report(), &answer(1)).unwrap();
    outbox.log(0, None, "b");
    let report = outbox.report();
    assert_eq!(report.from, 1);
    assert_eq!(outbox.answered(&report, &answer(0)), Err(RowsLost));
}

#[test]
fn long_lines_are_split_and_a_long_log_ends_with_a_note() {
    let mut outbox = Outbox::new(limits(u64::MAX));
    outbox.log(0, None, &format!("a{}", "ü".repeat(MAX_ROW_BYTES / 2)));
    outbox.log(0, None, "");
    let lengths: Vec<_> = outbox
        .report()
        .rows
        .iter()
        .map(|row| row.text.len())
        .collect();
    assert_eq!(lengths, [MAX_ROW_BYTES - 1, 2, 0]);

    let mut outbox = Outbox::new(Limits {
        log_bytes: 5,
        ..limits(u64::MAX)
    });
    for line in ["ab", "", "", "c"] {
        outbox.log(0, None, line);
    }
    let texts: Vec<_> = outbox
        .report()
        .rows
        .into_iter()
        .map(|row| row.text)
        .collect();
    assert_eq!(texts[..3], ["ab", "", ""]);
    assert_eq!(texts.len(), 4);
    assert!(texts[3].contains("at most 5 bytes"));
}
