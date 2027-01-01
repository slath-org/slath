// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The log of a job. Every line passes through here before it leaves the
//! machine, so this is where secrets are hidden.

use std::time::Instant;

use slath_runner_protocol::report::{Answer, End, Outbox, Outcome, Report, RowsLost, StepState};
use slath_runner_protocol::{Identity, Limits, Task};
use slath_workflow::expr::Value;

use crate::command::{Annotation, Command, Level, Reader};
use crate::mask::Masker;

#[derive(Debug)]
pub struct Log {
    start: Instant,
    masker: Masker,
    outbox: Outbox,
    commands: Reader,
    has_debug: bool,
    /// The one that runs, and when it started.
    step: Option<(u32, u64)>,
}

/// Whether someone looks for a mistake and wants to see everything.
pub(crate) fn wants_debug(task: &Task) -> bool {
    let variables = task.contexts.get("vars");
    let wish = variables.and_then(|all| match all {
        Value::Object(all) => all.get("ACTIONS_STEP_DEBUG"),
        _ => None,
    });
    wish.is_some_and(|wish| &*wish.to_text() == "true")
}

impl Log {
    /// Hides the task's secrets and its token from the first line on.
    pub fn new(task: &Task) -> Self {
        let mut log = Self {
            start: Instant::now(),
            masker: Masker::default(),
            outbox: Outbox::new(Limits { ..task.limits }),
            commands: Reader::default(),
            has_debug: wants_debug(task),
            step: None,
        };
        log.masker.add([task.token.expose()]);
        match &task.identity {
            None => {}
            Some(Identity::Given { token, .. }) => {
                log.masker.add([token.expose()]);
                // Whoever finds one in the log could use it for minutes.
                log.masker.hide_signed_tokens();
            }
            Some(Identity::Refused { why }) => log.say(why),
        }
        let mut short = Vec::new();
        for (name, secret) in &task.secrets {
            if !secret.expose().trim().is_empty() && !log.masker.add([secret.expose()]) {
                short.push(name.as_str());
            }
        }
        if !short.is_empty() {
            log.say(&format!(
                "Too short to be hidden in this log: {}",
                short.join(", ")
            ));
        }
        log
    }

    fn now(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn add(&mut self, line: &str) {
        let (now, step) = (self.now(), self.step.map(|(step, _)| step));
        for line in line.split('\n') {
            self.outbox.log(now, step, &self.masker.mask(line));
        }
    }

    /// Something that the runner itself says.
    pub fn say(&mut self, line: &str) {
        self.add(line);
    }

    /// Why something went wrong.
    pub fn error(&mut self, why: &str) {
        self.add(&format!("##[error]{why}"));
    }

    /// A line that a step has printed. It may be a command.
    pub fn printed(&mut self, line: &str) {
        let Some(command) = self.commands.read(line) else {
            self.add(line);
            return;
        };
        match command {
            Command::StartGroup(name) => self.add(&format!("##[group]{}", one_line(&name))),
            Command::EndGroup => self.add("##[endgroup]"),
            Command::Debug(text) if self.has_debug => self.add(&format!("##[debug]{text}")),
            Command::Annotate(found) => {
                let place = place(&found);
                self.add(&format!("##[{place}]{}", one_line(&found.message)));
            }
            // The line itself has the secret in it.
            Command::Mask(secret) => {
                if !self.masker.add([secret.as_str()]) {
                    self.say("`::add-mask::` can’t hide something so short.");
                }
            }
            Command::Debug(_) | Command::Switched => {}
            Command::Refused(why) => self.error(why),
        }
    }

    /// Whether a text has a secret in it.
    pub fn is_secret(&self, text: &str) -> bool {
        self.masker.mask(text) != text
    }

    /// A program has turned off commands only for itself.
    pub fn start_program(&mut self) {
        self.commands = Reader::default();
    }

    pub fn start_step(&mut self, step: u32) {
        let started_ms = self.now();
        self.step = Some((step, started_ms));
        self.outbox.step(step, StepState::Running { started_ms });
    }

    pub fn finish_step(&mut self, step: u32, outcome: Outcome, exit_code: Option<i32>) {
        let now = self.now();
        let started = self.step.take().filter(|(of, _)| *of == step);
        let started_ms = started.map_or(now, |(_, started)| started);
        let finished = StepState::Finished {
            started_ms,
            took_ms: now - started_ms,
            outcome,
            exit_code,
        };
        self.outbox.step(step, finished);
    }

    pub fn end(&mut self, mut end: End) {
        end.message = end.message.map(|message| self.masker.mask(&message));
        self.outbox.end(end);
    }

    /// What to send to the server now.
    pub fn report(&self) -> Report {
        self.outbox.report()
    }

    pub fn answered(&mut self, report: &Report, answer: &Answer) -> Result<(), RowsLost> {
        self.outbox.answered(report, answer)
    }

    /// Whether the server has all of it.
    pub fn is_done(&self) -> bool {
        self.outbox.is_done()
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// Such as `warning file=src/a.rs,line=3`.
fn place(found: &Annotation) -> String {
    let level = match found.level {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Notice => "notice",
    };
    let line = found.line.map(|line| line.to_string());
    let end = found.end_line.map(|line| line.to_string());
    let all = [
        ("file", found.file.as_deref()),
        ("line", line.as_deref()),
        ("endLine", end.as_deref()),
        ("title", found.title.as_deref()),
    ];
    let set = all.into_iter().filter_map(|(name, value)| {
        let value = value?.replace('%', "%25").replace(['\r', '\n'], " ");
        let value = value.replace(',', "%2C").replace(']', "%5D");
        Some(format!("{name}={value}"))
    });
    let set = set.collect::<Vec<_>>().join(",");
    format!("{level} {set}").trim_end().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;
    use slath_runner_protocol::report::JobResult;

    use super::*;

    fn log() -> Log {
        let task = json!({
            "id": "1", "trust": "trusted", "token": "the token", "contexts": {},
            "secrets": {"KEY": "it's secret", "PIN": "123", "NONE": ""},
            "job": {"id": "a", "name": "a", "steps": []},
            "limits": {"seconds": 1, "log_bytes": 9999, "output_bytes": 1, "report_bytes": 9999},
            "script_inputs": [],
        });
        Log::new(&serde_json::from_value(task).unwrap())
    }

    fn lines(log: &Log) -> Vec<String> {
        log.report().rows.into_iter().map(|row| row.text).collect()
    }

    #[test]
    fn conf_ci_04_no_line_leaves_with_a_secret() {
        let mut log = log();
        assert_eq!(lines(&log), ["Too short to be hidden in this log: PIN"]);
        log.start_step(0);
        log.printed("the token, it's secret");
        log.printed("::add-mask::hunter22");
        log.printed("::warning file=hunter22::it's secret, hunter22");
        log.say("Run hunter22");
        log.error("hunter22");
        assert!(log.is_secret("a hunter22 b") && !log.is_secret("a"));
        log.end(End {
            result: JobResult::Failure,
            message: Some("no hunter22".to_owned()),
            outputs: std::collections::BTreeMap::new(),
        });
        let expected = [
            "***, ***",
            "##[warning file=***]***, ***",
            "Run ***",
            "##[error]***",
        ];
        assert_eq!(lines(&log)[1..], expected);
        let end = log.report().end.unwrap();
        assert_eq!(end.message.as_deref(), Some("no ***"));
    }

    #[test]
    fn conf_ci_10_commands_change_what_the_log_looks_like() {
        let mut log = log();
        log.start_step(0);
        for line in [
            "::group::a%0Ab",
            "x",
            "::endgroup::",
            "::error file=a%2Cb,line=2,title=T::no%0Ano",
            "::notice::n",
            "::set-output name=a::b",
            "::stop-commands::word",
            "::group::plain",
        ] {
            log.printed(line);
        }
        // Another program starts with commands on.
        log.finish_step(0, Outcome::Success, None);
        log.start_step(1);
        log.start_program();
        log.printed("::endgroup::");
        let expected = [
            "##[group]a b",
            "x",
            "##[endgroup]",
            "##[error file=a%2Cb,line=2,title=T]no no",
            "##[notice]n",
            "##[error]`::set-output` has no effect. Write to `$GITHUB_OUTPUT` instead.",
            "::group::plain",
            "##[endgroup]",
        ];
        assert_eq!(lines(&log)[1..], expected);
        let steps: Vec<_> = log.report().rows.iter().map(|row| row.step).collect();
        assert_eq!(steps[1..], [vec![Some(0); 7], vec![Some(1)]].concat());
    }
}
