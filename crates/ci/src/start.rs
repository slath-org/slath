// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which workflows of a commit an event starts.

use slath_workflow::event::{Effect, Event, Files};
use slath_workflow::{Options, Problem, Severity, Workflow, parse, yaml};

use crate::context::workflow_names;

/// The most problems of a file that its run lists. `slath ci lint` shows
/// all of them.
const MAX_LISTED: usize = 20;

/// A workflow file of a commit.
#[derive(Debug, Clone)]
pub struct File {
    pub path: String,
    /// The object ID of its content.
    pub blob: String,
    /// Its text, or why it can't be read.
    pub text: Result<String, String>,
}

/// A run to create.
#[derive(Debug)]
pub struct Start {
    pub path: String,
    pub blob: String,
    /// What the names of statuses call the workflow.
    pub name: String,
    /// The workflow, or what's wrong with its file.
    pub workflow: Result<Workflow, String>,
    /// Whether it doesn't run, since none of its files has changed.
    pub is_left_out: bool,
    /// Whether the event is known to change the workflow file itself.
    pub is_changed: bool,
}

/// The runs that an event starts or leaves out, in the order of the files.
/// A file with errors starts one that says so: nobody can tell which events
/// it's for, and a check that silently doesn't run looks like one that
/// isn't needed.
pub fn starts(files: Vec<File>, options: &Options, event: &Event<'_>) -> Vec<Start> {
    let read: Vec<(File, Result<Workflow, String>)> = files
        .into_iter()
        .map(|mut file| {
            let text = std::mem::replace(&mut file.text, Ok(String::new()));
            let workflow = text.and_then(|text| workflow(&text, options));
            (file, workflow)
        })
        .collect();
    // All files count for the names, so that a workflow's statuses are
    // called the same whatever else an event starts.
    let given: Vec<(&str, Option<&str>)> = read
        .iter()
        .map(|(file, workflow)| {
            let name = workflow.as_ref().ok().and_then(|w| w.name.as_deref());
            (file_name(&file.path), name)
        })
        .collect();
    let names = workflow_names(&given);
    let changed = match event {
        Event::PushedBranch { files, .. } | Event::MergeRequest { files, .. } => *files,
        _ => Files::Unknown,
    };
    let is_changed = |path: &str| match changed {
        Files::Known(files) => files.contains(&path),
        Files::Unknown => false,
    };
    let start = |((file, workflow), name): ((File, Result<Workflow, String>), String)| {
        let effect = workflow.as_ref().map(|w| w.on.effect_of(event));
        let effect = effect.unwrap_or(Effect::Starts);
        (effect != Effect::Nothing).then(|| Start {
            is_left_out: effect == Effect::LeavesOut,
            is_changed: is_changed(&file.path),
            path: file.path,
            blob: file.blob,
            name,
            workflow,
        })
    };
    read.into_iter().zip(names).filter_map(start).collect()
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// The text of a file, or why it can't be read. No content means that it's
/// larger than [`yaml::MAX_BYTES`].
pub fn text(content: Option<Vec<u8>>) -> Result<String, String> {
    let Some(content) = content else {
        let most = yaml::MAX_BYTES / 1024;
        return Err(format!("the file is larger than {most} KiB"));
    };
    String::from_utf8(content).map_err(|_| "the file isn’t text in UTF-8".to_owned())
}

/// Reads the text of a file. If it has errors, they are listed with their
/// lines.
pub fn workflow(text: &str, options: &Options) -> Result<Workflow, String> {
    let parsed = parse(text, options);
    parsed.workflow.ok_or_else(|| {
        let is_error = |severity| severity == Severity::Error;
        let errors = parsed.problems.iter().filter(|p| is_error(p.severity));
        let line = |p: &Problem| format!("Line {}: {}", p.at.line, p.message);
        let mut lines: Vec<String> = errors.map(line).collect();
        let more = lines.len().saturating_sub(MAX_LISTED);
        if more > 0 {
            lines.truncate(MAX_LISTED);
            lines.push(format!("and {more} more"));
        }
        lines.join("\n")
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_workflow::event::Files;

    use super::*;

    #[test]
    fn a_file_that_is_not_read_says_why() {
        assert_eq!(text(Some(b"on: push".to_vec())), Ok("on: push".to_owned()));
        assert!(text(Some(vec![0xff])).unwrap_err().contains("UTF-8"));
        assert!(text(None).unwrap_err().contains("512 KiB"));
    }

    const JOBS: &str = "jobs: {a: {runs-on: x, steps: [{run: x}]}}";

    fn file(name: &str, text: &str) -> File {
        File {
            path: format!(".slath/workflows/{name}"),
            blob: name.repeat(2),
            text: Ok(text.to_owned()),
        }
    }

    fn push(files: Vec<File>) -> Vec<Start> {
        let event = Event::PushedBranch {
            name: "main",
            files: Files::Known(&["docs/a.md", ".slath/workflows/f.yml"]),
        };
        starts(files, &Options::default(), &event)
    }

    #[test]
    fn conf_ci_01_a_push_starts_the_workflows_meant_for_it() {
        let started = push(vec![
            file("a.yml", &format!("name: Tests\non: push\n{JOBS}\n")),
            file(
                "b.yml",
                &format!("on: {{push: {{paths: [src/**]}}}}\n{JOBS}\n"),
            ),
            file("c.yml", &format!("name: Tests\non: schedule: x\n{JOBS}\n")),
            file("d.yml", &format!("name: Tests\non: pull_request\n{JOBS}\n")),
            file("e.yml", &format!("on: push\n{JOBS}\n")),
            file(
                "f.yml",
                &format!("on: {{push: {{paths-ignore: ['**']}}}}\n{JOBS}\n"),
            ),
        ]);
        let (left_out, started): (Vec<_>, Vec<_>) =
            started.into_iter().partition(|s| s.is_left_out);
        let left_out = left_out.iter().map(|s| (s.name.as_str(), s.is_changed));
        // Only what's about the files is left out; the rest isn't meant.
        assert_eq!(
            left_out.collect::<Vec<_>>(),
            [("b.yml", false), ("f.yml", true)]
        );
        let found: Vec<_> = started
            .iter()
            .map(|s| (s.path.as_str(), s.name.as_str(), s.workflow.is_ok()))
            .collect();
        assert_eq!(
            found,
            [
                // `d.yml` has the same name, though this push doesn't start it.
                (".slath/workflows/a.yml", "a.yml Tests", true),
                (".slath/workflows/c.yml", "c.yml", false),
                (".slath/workflows/e.yml", "e.yml", true),
            ]
        );
        assert_eq!(started[0].blob, "a.ymla.yml");
    }

    #[test]
    fn conf_ci_05_a_broken_file_says_what_is_wrong() {
        let mut unreadable = file("b.yml", "");
        unreadable.text = Err("the file is larger than 512 KiB".to_owned());
        let many: String = (0..25).map(|n| format!("k{n}: 1\n")).collect();
        let started = push(vec![
            file("a.yml", &format!("on: push\non: push\n{JOBS}\n")),
            unreadable,
            file("c.yml", &format!("on: push\n{many}{JOBS}\n")),
        ]);
        let errors: Vec<&String> = started
            .iter()
            .map(|s| s.workflow.as_ref().unwrap_err())
            .collect();
        assert_eq!(errors[0], "Line 2: `on` is already given in line 1");
        assert_eq!(errors[1], "the file is larger than 512 KiB");
        assert_eq!(errors[2].lines().count(), MAX_LISTED + 1);
        assert!(errors[2].ends_with("\nand 5 more"), "{}", errors[2]);
    }
}
