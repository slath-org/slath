// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which contexts and functions an expression may use in which place.
//! `slath` holds the same as `github`.

use crate::expr::{Function, Scope};

/// Known when a run starts.
pub(crate) const RUN: Scope<'static> = Scope {
    contexts: &["github", "slath", "inputs", "vars"],
    functions: &[],
};

/// `env` of the whole workflow.
pub(crate) const RUN_ENV: Scope<'static> = Scope {
    contexts: &["github", "slath", "inputs", "vars", "secrets"],
    functions: &[],
};

/// The `if` of a job.
pub(crate) const JOB_IF: Scope<'static> = Scope {
    contexts: &["github", "slath", "inputs", "vars", "needs"],
    functions: &STATUS,
};

/// `strategy`, which `matrix` comes from.
pub(crate) const JOB_START: Scope<'static> = Scope {
    contexts: &["github", "slath", "inputs", "vars", "needs"],
    functions: &[],
};

/// The settings of a job.
pub(crate) const JOB: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "vars", "needs", "strategy", "matrix",
    ],
    functions: &[],
};

/// `env` of a job.
pub(crate) const JOB_ENV: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "vars", "needs", "strategy", "matrix", "secrets",
    ],
    functions: &[],
};

/// Whatever is computed on the runner.
pub(crate) const STEP: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "vars", "needs", "strategy", "matrix", "secrets", "env",
        "job", "runner", "steps",
    ],
    functions: &[Function::HashFiles],
};

/// The `if` of a step. It can't see secrets, since what a condition asks
/// for would show in the log.
pub(crate) const STEP_IF: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "vars", "needs", "strategy", "matrix", "env", "job", "runner",
        "steps",
    ],
    functions: &[
        Function::HashFiles,
        Function::Success,
        Function::Failure,
        Function::Always,
        Function::Cancelled,
    ],
};

const STATUS: [Function; 4] = [
    Function::Success,
    Function::Failure,
    Function::Always,
    Function::Cancelled,
];
