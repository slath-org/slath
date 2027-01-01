// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which keys a workflow file may use, and what the others get as an
//! answer. The parser reads only keys listed here, and the documentation's
//! table is made from the same lists.

/// A mapping of the file whose keys are fixed.
#[derive(Debug)]
pub struct Place {
    /// As the documentation writes it, such as `jobs.<job>`.
    pub name: &'static str,
    pub keys: &'static [Key],
}

#[derive(Debug)]
pub struct Key {
    pub name: &'static str,
    pub support: Support,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    /// What it does, for the documentation.
    Yes(&'static str),
    /// Why not, or what to do instead.
    No(&'static str),
}

const fn yes(name: &'static str, does: &'static str) -> Key {
    Key {
        name,
        support: Support::Yes(does),
    }
}

const fn no(name: &'static str, instead: &'static str) -> Key {
    Key {
        name,
        support: Support::No(instead),
    }
}

impl Place {
    pub(crate) fn key(&self, name: &str) -> Option<&Key> {
        self.keys.iter().find(|key| key.name == name)
    }

    pub(crate) fn supported(&self) -> impl Iterator<Item = &'static str> {
        self.keys
            .iter()
            .filter(|key| matches!(key.support, Support::Yes(_)))
            .map(|key| key.name)
    }
}

pub static WORKFLOW: Place = Place {
    name: "workflow",
    keys: &[
        yes(
            "name",
            "The name shown for its runs; the file’s name if missing",
        ),
        yes("run-name", "A name for each run, with expressions"),
        yes("on", "What starts it"),
        yes("env", "Variables for every step of every job"),
        yes("defaults", "Settings for every script"),
        yes("permissions", "What the token of every job may do"),
        yes("concurrency", "Which runs can’t run at the same time"),
        yes("jobs", "The jobs, by ID"),
    ],
};

pub static EVENTS: Place = Place {
    name: "on",
    keys: &[
        yes("push", "A branch or tag was pushed"),
        yes("pull_request", "A merge request was opened or changed"),
        yes("merge_request", "The same as `pull_request`"),
        yes(
            "merge_group",
            "A change in the merge queue is tested, as the commit that lands",
        ),
        yes("workflow_dispatch", "Someone starts it by hand"),
        yes("schedule", "At fixed times"),
        no(
            "pull_request_target",
            "it would run a stranger’s changes with this repository’s secrets; use `pull_request`",
        ),
        no(
            "workflow_run",
            "it would give a stranger’s run a way to this repository’s secrets; \
             put the jobs into one workflow and connect them with `needs`",
        ),
    ],
};

pub static PUSH: Place = Place {
    name: "on.push",
    keys: &[
        yes("branches", "Only these branches"),
        yes("branches-ignore", "All but these branches"),
        yes("tags", "Only these tags"),
        yes("tags-ignore", "All but these tags"),
        yes("paths", "Only if one of these files changed"),
        yes("paths-ignore", "Unless only these files changed"),
    ],
};

pub static MERGE_REQUEST: Place = Place {
    name: "on.pull_request",
    keys: &[
        yes(
            "types",
            "`opened`, `synchronize`, `reopened` (these three if it’s missing), \
             `ready_for_review`, `closed`",
        ),
        yes("branches", "Only into these branches"),
        yes("branches-ignore", "Into all but these branches"),
        yes("paths", "Only if one of these files changed"),
        yes("paths-ignore", "Unless only these files changed"),
    ],
};

pub static MERGE_GROUP: Place = Place {
    name: "on.merge_group",
    keys: &[
        yes(
            "types",
            "Only `checks_requested`, which is also the default",
        ),
        yes("branches", "Only into these branches"),
        yes("branches-ignore", "Into all but these branches"),
    ],
};

pub static DISPATCH: Place = Place {
    name: "on.workflow_dispatch",
    keys: &[yes("inputs", "What the form asks for, by name")],
};

pub static INPUT: Place = Place {
    name: "on.workflow_dispatch.inputs.<name>",
    keys: &[
        yes(
            "type",
            "`string` (the default), `boolean`, `number`, `choice`",
        ),
        yes("description", "The label in the form"),
        yes("required", "Whether it must be filled in"),
        yes("default", "The value if nothing is given"),
        yes("options", "The values of a `choice`"),
        no("deprecationMessage", "it has no meaning for a form"),
    ],
};

pub static SCHEDULE: Place = Place {
    name: "on.schedule[*]",
    keys: &[
        yes(
            "cron",
            "Minute, hour, day, month, weekday; in UTC, at most every 5 minutes",
        ),
        no("timezone", "schedules are in UTC"),
    ],
};

pub static JOB: Place = Place {
    name: "jobs.<job>",
    keys: &[
        yes(
            "name",
            "The name shown for it, up to 200 characters; its ID if missing",
        ),
        yes("runs-on", "The labels a runner must have"),
        yes("needs", "The jobs to wait for"),
        yes("if", "Whether it runs"),
        yes("strategy", "Runs it several times with different values"),
        yes("container", "The image its steps run in"),
        yes("services", "Containers that run beside it, by name"),
        yes("env", "Variables for every step"),
        yes("defaults", "Settings for its scripts"),
        yes("permissions", "What its token may do"),
        yes("concurrency", "Which jobs can’t run at the same time"),
        yes("outputs", "Values for the jobs that need this one"),
        yes("timeout-minutes", "When to stop it"),
        yes(
            "continue-on-error",
            "Whether the run may succeed although this job fails",
        ),
        yes(
            "fails-without-change",
            "Only in Slath: whether it also runs without the change of a merge request, \
             with only its tests, and has to fail there",
        ),
        yes("steps", "What it does, in this order"),
        no(
            "environment",
            "environments and their protection rules come later",
        ),
        no(
            "uses",
            "reusable workflows come later; use a local action (`uses: ./path` in a step)",
        ),
        no("with", "it belongs to reusable workflows, which come later"),
        no(
            "secrets",
            "it belongs to reusable workflows, which come later",
        ),
    ],
};

pub static STRATEGY: Place = Place {
    name: "jobs.<job>.strategy",
    keys: &[
        yes(
            "matrix",
            "Lists of values by name; `include` and `exclude` add and remove combinations",
        ),
        yes(
            "fail-fast",
            "Whether one failure cancels the others; `true` if missing",
        ),
        yes("max-parallel", "How many run at the same time"),
    ],
};

const NO_HOST: &str = "a job can’t reach the machine it runs on";

pub static CONTAINER: Place = Place {
    name: "jobs.<job>.container",
    keys: &[
        yes("image", "The image"),
        yes("env", "Variables inside it"),
        no("credentials", "sign-in to registries comes later"),
        no("ports", NO_HOST),
        no("volumes", NO_HOST),
        no("options", NO_HOST),
    ],
};

pub static SERVICE: Place = Place {
    name: "jobs.<job>.services.<name>",
    keys: &[
        yes("image", "The image"),
        yes("env", "Variables inside it"),
        yes(
            "ports",
            "Ports the job reaches at `localhost`, such as `5432:5432`",
        ),
        yes(
            "options",
            "Only `--health-cmd`, `--health-interval`, `--health-timeout`, \
             `--health-retries`, and `--health-start-period`",
        ),
        no("credentials", "sign-in to registries comes later"),
        no("volumes", NO_HOST),
    ],
};

pub static DEFAULTS: Place = Place {
    name: "defaults",
    keys: &[yes(
        "run",
        "`shell` and `working-directory` of every script",
    )],
};

pub static DEFAULTS_RUN: Place = Place {
    name: "defaults.run",
    keys: &[
        yes("shell", "`bash` or `sh`"),
        yes("working-directory", "Where scripts run"),
    ],
};

pub static CONCURRENCY: Place = Place {
    name: "concurrency",
    keys: &[
        yes(
            "group",
            "Of those with the same name, one runs and one waits; case doesn’t matter",
        ),
        yes(
            "cancel-in-progress",
            "Whether a new one stops the one that runs",
        ),
        no("queue", "one waits; a longer queue comes later"),
    ],
};

pub static PERMISSIONS: Place = Place {
    name: "permissions",
    keys: &[
        yes(
            "contents",
            "Commits, branches, tags, and releases; `read` without `permissions`",
        ),
        yes(
            "statuses",
            "Statuses of commits; `write` without `permissions`",
        ),
        yes("issues", "Issues"),
        yes("pull-requests", "Merge requests"),
        yes("merge-requests", "The same as `pull-requests`"),
        yes(
            "id-token",
            "`write` lets the job sign in to other services; `write-all` doesn’t include it",
        ),
        no("checks", "use `statuses`"),
        no("packages", "Slath has no packages"),
        no("pages", "Slath has no pages"),
        no("deployments", "Slath has no deployments"),
        no("actions", "a job can’t control runs"),
        no("attestations", "attestations come later"),
        no("discussions", "Slath has no discussions"),
        no(
            "security-events",
            "Slath takes no security reports from jobs",
        ),
    ],
};

pub static STEP: Place = Place {
    name: "jobs.<job>.steps[*]",
    keys: &[
        yes("id", "The name other steps use for its outputs"),
        yes("name", "The name shown for it"),
        yes("if", "Whether it runs"),
        yes(
            "run",
            "A script; without expressions, which belong in `env`",
        ),
        yes(
            "shell",
            "`bash` (the default, or `sh` if the image has no Bash) or `sh`",
        ),
        yes("working-directory", "Where the script runs"),
        yes(
            "uses",
            "An action: built in, `./path`, or `owner/repo@commit`",
        ),
        yes("with", "The inputs of the action"),
        yes("env", "Variables for this step"),
        yes(
            "continue-on-error",
            "Whether the job goes on if the step fails",
        ),
        yes("timeout-minutes", "When to stop it"),
    ],
};

pub static ACTION_RUNS: Place = Place {
    name: "runs",
    keys: &[
        yes(
            "using",
            "`composite`, or `node` with a version, such as `node24`",
        ),
        yes("steps", "With `composite`: steps like those of a job"),
        yes("main", "With `node`: the program"),
        yes(
            "post",
            "With `node`: a program after the last step of the job",
        ),
        yes("post-if", "Whether `post` runs"),
        no("pre", "nothing of an action runs before the first step"),
        no("pre-if", "nothing of an action runs before the first step"),
        no("image", "actions that run as an image aren’t supported"),
        no("args", "actions that run as an image aren’t supported"),
        no(
            "entrypoint",
            "actions that run as an image aren’t supported",
        ),
        no("env", "actions that run as an image aren’t supported"),
    ],
};

/// The actions the runner brings along, with the inputs they know.
pub static ACTIONS: [&Place; 6] = [
    &CHECKOUT,
    &CACHE,
    &CACHE_RESTORE,
    &CACHE_SAVE,
    &UPLOAD_ARTIFACT,
    &DOWNLOAD_ARTIFACT,
];

static CHECKOUT: Place = Place {
    name: "actions/checkout",
    keys: &[
        yes("repository", "`namespace/name`; this repository if missing"),
        yes(
            "ref",
            "The branch, tag, or commit; the run’s commit if missing",
        ),
        yes("path", "Where to put it in the workspace"),
        yes(
            "fetch-depth",
            "How many commits of history; 1 if missing, 0 for all",
        ),
        yes("fetch-tags", "Whether to fetch tags"),
        yes(
            "persist-credentials",
            "Whether later steps can push; `false` if missing",
        ),
        no("token", "it always uses the job’s token"),
        no("ssh-key", "it always uses the job’s token"),
        no("submodules", "fetch them in a step of their own"),
        no("lfs", "fetch them in a step of their own"),
    ],
};

const CACHE_PATH: Key = yes("path", "The files and directories, one per line");
const CACHE_KEY: Key = yes("key", "The name of the entry");
const CACHE_FALLBACKS: Key = yes(
    "restore-keys",
    "Beginnings of other names to take instead, one per line",
);
const CACHE_REQUIRED: Key = yes("fail-on-cache-miss", "Whether a missing entry is an error");
const CACHE_LOOKUP: Key = yes("lookup-only", "Only look whether there’s an entry");

static CACHE: Place = Place {
    name: "actions/cache",
    keys: &[
        CACHE_PATH,
        CACHE_KEY,
        CACHE_FALLBACKS,
        CACHE_REQUIRED,
        CACHE_LOOKUP,
    ],
};

static CACHE_RESTORE: Place = Place {
    name: "actions/cache/restore",
    keys: &[
        CACHE_PATH,
        CACHE_KEY,
        CACHE_FALLBACKS,
        CACHE_REQUIRED,
        CACHE_LOOKUP,
    ],
};

static CACHE_SAVE: Place = Place {
    name: "actions/cache/save",
    keys: &[CACHE_PATH, CACHE_KEY],
};

static UPLOAD_ARTIFACT: Place = Place {
    name: "actions/upload-artifact",
    keys: &[
        yes("name", "Its name; `artifact` if missing"),
        yes("path", "The files and directories, one per line"),
        yes(
            "if-no-files-found",
            "`warn` (the default), `error`, or `ignore`",
        ),
        yes("retention-days", "How long to keep it"),
        yes("overwrite", "Whether to replace one of the same name"),
        yes(
            "include-hidden-files",
            "Whether to take files such as `.env`",
        ),
        no("compression-level", "the runner chooses it"),
    ],
};

static DOWNLOAD_ARTIFACT: Place = Place {
    name: "actions/download-artifact",
    keys: &[
        yes("name", "Its name; all of the run if missing"),
        yes("pattern", "Only those with a matching name"),
        yes("path", "Where to put it in the workspace"),
        yes("merge-multiple", "Whether to put all into one directory"),
        no("run-id", "it takes artifacts only from its own run"),
        no("repository", "it takes artifacts only from its own run"),
        no("github-token", "it always uses the job’s token"),
    ],
};
