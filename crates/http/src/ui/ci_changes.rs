// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a merge request changes in CI, on its page: for each workflow what
//! matters for trust in a few words, and a diagram of the jobs with those
//! marked that are new, changed, or gone.

use std::collections::BTreeSet;

use slath_git::ObjectId;
use slath_service::ci_changes::{
    Access, Change, Changes, JobDifference, Permissions, Side, WorkflowDifference,
};

use super::browse::pct;
use super::job_graph::{Drawing, Drawn, draw};
use super::{MarkupHtml, title_html};

/// The first of them; the rest is in the list of files.
const SHOWN: usize = 10;

/// More jobs than these are only counted. The diagram has them all.
const NAMED_JOBS: usize = 3;

pub(super) struct CiChanges {
    pub workflows: Vec<Workflow>,
    /// How many aren't shown.
    pub more: usize,
}

pub(super) struct Workflow {
    /// What it calls itself, or its path.
    pub name: String,
    pub path: String,
    /// The file as the merge request leaves it, or as it was.
    pub href: String,
    pub mark: Mark,
    /// What's wrong with the new version, line by line.
    pub problems: Vec<MarkupHtml>,
    pub rows: Vec<Row>,
    pub graph: Option<Drawing<Job>>,
}

/// How something is marked: never only by its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Mark {
    pub class: &'static str,
    pub icon: &'static str,
    pub word: &'static str,
}

const NEW: Mark = Mark {
    class: "is-new",
    icon: "plus",
    word: "New",
};
const GONE: Mark = Mark {
    class: "is-gone",
    icon: "minus",
    word: "Removed",
};
const CHANGED: Mark = Mark {
    class: "is-changed",
    icon: "pencil",
    word: "Changed",
};
const SAME: Mark = Mark {
    class: "",
    icon: "",
    word: "Unchanged",
};

/// What changes of one kind.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub label: &'static str,
    pub items: Vec<Item>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub mark: Mark,
    /// As it's written in the file.
    pub what: String,
    /// What becomes of it.
    pub how: String,
    /// The jobs it's for, in words.
    pub jobs: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Job {
    pub name: String,
    /// Where it stands in the file.
    pub href: String,
    pub mark: Mark,
    /// How many jobs it becomes, if that's more than one or changes.
    pub count: String,
    /// The diagram in words.
    pub needs: String,
}

/// Nothing if no workflow changes. `repo` is the path of the repository.
pub(super) fn shown(repo: &str, changes: &Changes) -> Option<CiChanges> {
    if changes.workflows.is_empty() {
        return None;
    }
    let at = |commit: &Option<ObjectId>| {
        let commit = commit.as_ref().map(ObjectId::as_str);
        format!("{repo}/blob/{}", commit.unwrap_or_default())
    };
    let (before, after) = (at(&changes.before), at(&changes.after));
    let shown = changes.workflows.iter().take(SHOWN);
    Some(CiChanges {
        workflows: shown.map(|of| workflow(of, &before, &after)).collect(),
        more: changes.workflows.len().saturating_sub(SHOWN),
    })
}

fn mark(change: Change) -> Mark {
    match change {
        Change::New => NEW,
        Change::Gone => GONE,
        Change::Changed => CHANGED,
        Change::Same => SAME,
    }
}

fn workflow(of: &WorkflowDifference, before: &str, after: &str) -> Workflow {
    let path = pct(of.path.as_bytes());
    let (before, after) = (format!("{before}/{path}"), format!("{after}/{path}"));
    let is_gone = of.change == Change::Gone;
    let problems = of.problem.iter().flat_map(|problem| problem.lines());
    Workflow {
        name: of.name.clone().unwrap_or_else(|| of.path.clone()),
        path: of.path.clone(),
        href: if is_gone { &before } else { &after }.clone(),
        mark: mark(of.change),
        problems: problems.map(title_html).collect(),
        // Nothing of it is left to look into.
        rows: if is_gone { Vec::new() } else { rows(of) },
        graph: graph(&of.jobs, &before, &after).filter(|_| !is_gone),
    }
}

/// The jobs of both versions. Without an order there's only a column with
/// those that aren't the same.
fn graph(jobs: &[JobDifference], before: &str, after: &str) -> Option<Drawing<Job>> {
    let side = |job: &JobDifference| job.after.as_ref().or(job.before.as_ref()).cloned();
    let sides = jobs.iter().map(side).collect::<Option<Vec<Side>>>()?;
    let of = |id: &String| jobs.iter().position(|job| job.id == *id);
    let needs = sides
        .iter()
        .map(|side| side.needs.iter().filter_map(of).collect());
    let needs: Vec<Vec<usize>> = needs.collect();
    let show = |at: usize| {
        let (job, side) = (jobs.get(at)?, sides.get(at)?);
        let file = if job.after.is_some() { after } else { before };
        Some(Job {
            name: job.id.clone(),
            href: format!("{file}#L{}", side.line),
            mark: mark(job.change),
            count: count(job),
            needs: match side.needs.is_empty() {
                true => String::new(),
                false => format!("(needs {})", side.needs.join(", ")),
            },
        })
    };
    draw(&needs, show).or_else(|| {
        let changed = (0..jobs.len()).filter(|at| jobs[*at].change != Change::Same);
        let cells: Vec<_> = changed.map(show).collect();
        (!cells.is_empty()).then(|| Drawing {
            rows: cells.len(),
            columns: vec![Drawn {
                lines: String::new(),
                cells,
            }],
        })
    })
}

fn count(job: &JobDifference) -> String {
    // Without names only a run knows how many there are.
    let of = |side: &Option<Side>| side.as_ref().map(|side| side.names.len());
    match (of(&job.before), of(&job.after)) {
        (Some(one), Some(two)) if one != two && one > 0 && two > 0 => {
            format!("{one} \u{2192} {two}")
        }
        (_, Some(count)) | (Some(count), None) if count > 1 => count.to_string(),
        _ => String::new(),
    }
}

/// What changes, with the jobs it's for.
#[derive(Default)]
struct Items(Vec<(Mark, String, String, Vec<String>)>);

impl Items {
    fn add(&mut self, mark: Mark, (what, how): (&str, String), job: &str) {
        let known = self.0.iter_mut();
        let mut same = known.filter(|(m, w, h, _)| (*m, w.as_str(), h) == (mark, what, &how));
        match same.next() {
            Some((.., jobs)) => jobs.push(job.to_owned()),
            None => self
                .0
                .push((mark, what.to_owned(), how, vec![job.to_owned()])),
        }
    }

    /// `all` is how many jobs there are.
    fn row(self, label: &'static str, all: usize) -> Option<Row> {
        let items = self.0.into_iter().map(|(mark, what, how, jobs)| Item {
            mark,
            what,
            how,
            jobs: match jobs.len() {
                count if count == all && count > 1 => "all jobs".to_owned(),
                count if count > NAMED_JOBS => format!("{count} jobs"),
                _ => jobs.join(", "),
            },
        });
        let items: Vec<Item> = items.collect();
        (!items.is_empty()).then_some(Row { label, items })
    }
}

/// First what matters for trust, then what else is different.
fn rows(of: &WorkflowDifference) -> Vec<Row> {
    let [
        mut rights,
        mut secrets,
        mut runners,
        mut conditions,
        mut variables,
        mut others,
    ] = [(); 6].map(|()| Items::default());
    let known_labels = |labels: &Vec<String>| {
        let before = of.jobs.iter().filter_map(|job| job.before.as_ref());
        before.into_iter().any(|side| side.labels == *labels)
    };
    for job in &of.jobs {
        let id = job.id.as_str();
        let (before, Some(after)) = (job.before.as_ref(), &job.after) else {
            continue;
        };
        for (mark, name, how) in permissions(before.map(|side| side.permissions), after.permissions)
        {
            rights.add(mark, (name, how), id);
        }
        let names = |of: fn(&Side) -> &Names| names(before.map(of), of(after));
        for (mark, name) in names(|side| &side.secrets) {
            secrets.add(mark, (&name, String::new()), id);
        }
        for (mark, name) in names(|side| &side.variables) {
            variables.add(mark, (&name, String::new()), id);
        }
        let labels = after.labels.join(", ");
        match before {
            Some(before) if before.labels != after.labels => {
                let how = format!("(was {})", before.labels.join(", "));
                runners.add(CHANGED, (&labels, how), id);
            }
            None if !known_labels(&after.labels) => {
                runners.add(NEW, (&labels, String::new()), id);
            }
            _ => {}
        }
        if let Some(before) = before.filter(|side| side.condition != after.condition) {
            let (mark, what) = match &after.condition {
                Some(condition) if before.condition.is_none() => (NEW, condition),
                Some(condition) => (CHANGED, condition),
                None => (GONE, before.condition.as_ref().unwrap_or(&labels)),
            };
            conditions.add(mark, (what, String::new()), id);
        }
        // The diagram shows what a job needs, and the rows above the rest.
        let told = ["if", "needs", "permissions", "runs-on"];
        for key in job.keys.iter().filter(|key| !told.contains(&key.as_str())) {
            others.add(CHANGED, (key, String::new()), id);
        }
    }
    let mut starts = Items::default();
    for trigger in of.triggers.iter().filter(|t| t.change != Change::Same) {
        let any = |text: &String| match text.as_str() {
            "" => "any".to_owned(),
            text => text.to_owned(),
        };
        let how = match trigger.change {
            Change::Changed => format!("{} \u{2192} {}", any(&trigger.before), any(&trigger.after)),
            _ => trigger.after.clone(),
        };
        starts.add(mark(trigger.change), (&trigger.event, how), "");
    }
    for key in of.settings.iter().filter(|_| of.change == Change::Changed) {
        others.add(CHANGED, (key, String::new()), "the workflow");
    }
    let all = of.jobs.iter().filter(|job| job.after.is_some()).count();
    let rows = [
        rights.row("Permissions", all),
        secrets.row("Secrets", all),
        starts.row("Starts on", usize::MAX),
        runners.row("Runners", all),
        conditions.row("Conditions", all),
        variables.row("Variables", all),
        others.row("Also changed", all),
    ];
    rows.into_iter().flatten().collect()
}

/// What the job's token may do now, and no longer. A new job is compared
/// with what every job may do, unless its workflow says otherwise.
fn permissions(
    before: Option<Permissions>,
    after: Permissions,
) -> Vec<(Mark, &'static str, String)> {
    let word = |access| match access {
        Access::None => "none",
        Access::Read => "read",
        Access::Write => "write",
    };
    let of = |of: Permissions| [of.contents, of.issues, of.merge_requests, of.statuses];
    let names = ["contents", "issues", "merge-requests", "statuses"];
    let old = of(before.unwrap_or_default());
    let changes = names.into_iter().zip(old.into_iter().zip(of(after)));
    let changes = changes.filter(|(_, (old, new))| old != new);
    let changes = changes.map(|(name, (old, new))| match before {
        Some(_) => (
            CHANGED,
            name,
            format!("{} \u{2192} {}", word(old), word(new)),
        ),
        None => (NEW, name, word(new).to_owned()),
    });
    // That a new job may do less than usual is no news.
    let mut changes: Vec<_> = changes
        .filter(|(mark, _, how)| *mark != NEW || how != "none")
        .collect();
    let elsewhere = match (before.is_some_and(|before| before.id_token), after.id_token) {
        (false, true) => Some((NEW, "to sign in to other services")),
        (true, false) => Some((GONE, "to sign in to other services")),
        _ => None,
    };
    changes.extend(elsewhere.map(|(mark, how)| (mark, "id-token", how.to_owned())));
    changes
}

type Names = Option<BTreeSet<String>>;

/// The names that come and go. Without a set of names it can be any.
fn names(before: Option<&Names>, after: &Names) -> Vec<(Mark, String)> {
    let any = || "any (the name is computed)".to_owned();
    let nothing = Some(BTreeSet::new());
    match (before.unwrap_or(&nothing), after) {
        (Some(before), Some(after)) => {
            let new = after.difference(before).map(|name| (NEW, name.clone()));
            let gone = before.difference(after).map(|name| (GONE, name.clone()));
            new.chain(gone).collect()
        }
        (None, None) => Vec::new(),
        (Some(_), None) => vec![(NEW, any())],
        (None, Some(after)) => {
            let only = after.iter().map(|name| (NEW, name.clone()));
            only.chain([(GONE, any())]).collect()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_service::ci_changes::Trigger;

    use super::*;

    fn side(line: usize, needs: &[&str]) -> Side {
        let own = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Side {
            line,
            needs: own(needs),
            condition: None,
            names: own(&["x"]),
            labels: own(&["linux"]),
            permissions: Permissions::default(),
            secrets: Some(BTreeSet::new()),
            variables: Some(BTreeSet::new()),
        }
    }

    fn job(id: &str, change: Change, sides: [Option<Side>; 2], keys: &[&str]) -> JobDifference {
        let [before, after] = sides;
        JobDifference {
            id: id.to_owned(),
            change,
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            before,
            after,
        }
    }

    fn difference(jobs: Vec<JobDifference>) -> WorkflowDifference {
        WorkflowDifference {
            path: ".slath/workflows/a b.yml".to_owned(),
            name: Some("Checks".to_owned()),
            change: Change::Changed,
            problem: None,
            triggers: Vec::new(),
            settings: Vec::new(),
            jobs,
        }
    }

    /// The rows in one line each.
    fn told(of: &WorkflowDifference) -> Vec<String> {
        let item = |item: &Item| {
            let parts = [item.mark.word, &item.what, &item.how, &item.jobs];
            let parts = parts.into_iter().filter(|part| !part.is_empty());
            parts.collect::<Vec<_>>().join(" ")
        };
        let row = |row: Row| {
            let items: Vec<_> = row.items.iter().map(item).collect();
            format!("{}: {}", row.label, items.join("; "))
        };
        rows(of).into_iter().map(row).collect()
    }

    #[test]
    fn conf_ci_20_what_matters_for_trust_comes_first() {
        let names = |names: &[&str]| Some(names.iter().map(|name| (*name).to_owned()).collect());
        let may = |contents, statuses| Permissions {
            contents,
            statuses,
            ..Permissions::default()
        };
        let old = Side {
            secrets: names(&["OLD"]),
            condition: Some("always()".to_owned()),
            ..side(5, &[])
        };
        let new = Side {
            secrets: names(&["KEY"]),
            labels: vec!["linux".to_owned(), "gpu".to_owned()],
            permissions: may(Access::Write, Access::None),
            ..side(9, &[])
        };
        let deploy = Side {
            secrets: None,
            permissions: Permissions {
                id_token: true,
                ..may(Access::Write, Access::None)
            },
            variables: names(&["URL"]),
            ..side(20, &["test"])
        };
        let test = job(
            "test",
            Change::Changed,
            [Some(old), Some(new)],
            &["if", "steps"],
        );
        let mut of = difference(vec![
            test,
            job("deploy", Change::New, [None, Some(deploy)], &[]),
        ]);
        let trigger = |event: &str, change, before: &str, after: &str| Trigger {
            event: event.to_owned(),
            change,
            before: before.to_owned(),
            after: after.to_owned(),
        };
        of.triggers = vec![
            trigger("pull_request", Change::New, "", ""),
            trigger("push", Change::Changed, "", "{branches: main}"),
            trigger("schedule", Change::Same, "", ""),
        ];
        of.settings = vec!["env".to_owned()];
        let expected = [
            "Permissions: Changed contents read \u{2192} write test; \
             Changed statuses write \u{2192} none test; New contents write deploy; \
             New id-token to sign in to other services deploy",
            "Secrets: New KEY test; Removed OLD test; New any (the name is computed) deploy",
            "Starts on: New pull_request; Changed push any \u{2192} {branches: main}",
            "Runners: Changed linux, gpu (was linux) test",
            "Conditions: Removed always() test",
            "Variables: New URL deploy",
            "Also changed: Changed steps test; Changed env the workflow",
        ];
        assert_eq!(told(&of), expected);
    }

    #[test]
    fn many_jobs_are_only_counted() {
        let changed = |id: &str| {
            let sides = [Some(side(1, &[])), Some(side(2, &[]))];
            job(id, Change::Changed, sides, &["steps"])
        };
        let mut jobs: Vec<_> = ["a", "b", "c", "d"].map(changed).into();
        assert_eq!(
            told(&difference(jobs.clone())),
            ["Also changed: Changed steps all jobs"]
        );
        jobs.push(job(
            "e",
            Change::Same,
            [Some(side(1, &[])), Some(side(2, &[]))],
            &[],
        ));
        assert_eq!(
            told(&difference(jobs.clone())),
            ["Also changed: Changed steps 4 jobs"]
        );
        jobs.remove(0);
        assert_eq!(
            told(&difference(jobs)),
            ["Also changed: Changed steps b, c, d"]
        );
    }

    #[test]
    fn conf_ci_20_the_diagram_has_the_jobs_of_both_versions() {
        let more = Side {
            names: vec![String::new(); 3],
            ..side(4, &["build"])
        };
        let jobs = vec![
            job(
                "build",
                Change::Same,
                [Some(side(3, &[])), Some(side(3, &[]))],
                &[],
            ),
            job(
                "test",
                Change::Changed,
                [Some(side(8, &[])), Some(more)],
                &["strategy"],
            ),
            job("docs", Change::Gone, [Some(side(9, &["build"])), None], &[]),
        ];
        let changes = |jobs: Vec<JobDifference>| Changes {
            before: ObjectId::parse("1".repeat(40)).ok(),
            after: ObjectId::parse("2".repeat(40)).ok(),
            workflows: vec![difference(jobs)],
        };
        let graph = |jobs: Vec<JobDifference>| {
            let shown = shown("/a/b", &changes(jobs)).unwrap();
            let graph = shown.workflows.into_iter().next().unwrap().graph.unwrap();
            let cells = graph.columns.into_iter().map(|column| {
                let jobs = column.cells.into_iter().flatten();
                let jobs = jobs.map(|j| [j.mark.word.to_owned(), j.name, j.count, j.needs, j.href]);
                jobs.map(|parts| parts.join("|")).collect::<Vec<_>>()
            });
            cells.collect::<Vec<_>>()
        };
        let file = ".slath/workflows/a%20b.yml#L";
        let [old, new] = ["1", "2"].map(|c| format!("/a/b/blob/{}/{file}", c.repeat(40)));
        let expected = [
            vec![format!("Unchanged|build|||{new}3")],
            vec![
                format!("Changed|test|1 \u{2192} 3|(needs build)|{new}4"),
                format!("Removed|docs||(needs build)|{old}9"),
            ],
        ];
        assert_eq!(graph(jobs), expected);
        // Without an order only what isn't the same.
        let same = job(
            "build",
            Change::Same,
            [Some(side(3, &[])), Some(side(3, &[]))],
            &[],
        );
        let jobs = vec![
            same,
            job("lint", Change::New, [None, Some(side(7, &[]))], &[]),
        ];
        assert_eq!(graph(jobs), [vec![format!("New|lint|||{new}7")]]);
        assert!(shown("/a/b", &Changes::default()).is_none());
    }
}
