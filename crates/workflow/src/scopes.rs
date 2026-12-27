// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which contexts and functions an expression may use in which place.
//! `slath` holds the same as `github`, and a little more.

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
pub const JOB_ENV: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "vars", "needs", "strategy", "matrix", "secrets",
    ],
    functions: &[],
};

/// Whatever is computed on the runner.
pub const STEP: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "vars", "needs", "strategy", "matrix", "secrets", "env",
        "job", "runner", "steps",
    ],
    functions: &[Function::HashFiles],
};

/// The `if` of a step. It can't see secrets, since what a condition asks
/// for would show in the log.
pub const STEP_IF: Scope<'static> = Scope {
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

/// Where a step of a job or of an action uses expressions.
#[derive(Debug, Clone, Copy)]
pub struct Steps {
    pub setting: Scope<'static>,
    pub condition: Scope<'static>,
}

pub const JOB_STEPS: Steps = Steps {
    setting: STEP,
    condition: STEP_IF,
};

/// An action gets secrets and variables only through its inputs, so that a
/// workflow shows what it hands on.
pub const ACTION_STEPS: Steps = Steps {
    setting: ACTION_STEP,
    condition: ACTION_STEP_IF,
};

pub const ACTION_STEP: Scope<'static> = Scope {
    contexts: &[
        "github", "slath", "inputs", "strategy", "matrix", "env", "job", "runner", "steps",
    ],
    functions: &[Function::HashFiles],
};

pub const ACTION_STEP_IF: Scope<'static> = Scope {
    contexts: ACTION_STEP.contexts,
    functions: STEP_IF.functions,
};

/// What an input is if a step doesn't set it.
pub const ACTION_INPUT: Scope<'static> = Scope {
    contexts: &["github", "slath", "strategy", "matrix", "job", "runner"],
    functions: &[Function::HashFiles],
};

const STATUS: [Function; 4] = [
    Function::Success,
    Function::Failure,
    Function::Always,
    Function::Cancelled,
];
