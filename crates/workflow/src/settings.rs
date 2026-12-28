// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Settings that a workflow gives all its jobs and a job can change.

use crate::expr::Scope;
use crate::reader::{Fields, Reader};
use crate::schema::{CONCURRENCY, DEFAULTS, DEFAULTS_RUN, PERMISSIONS};
use crate::step::Shell;
use crate::yaml::Content;
use crate::{Setting, Template};

/// What scripts use if their step doesn't say.
#[derive(Debug, Clone, Default)]
pub struct Defaults {
    pub shell: Option<Shell>,
    pub working_directory: Option<Template>,
}

impl Defaults {
    pub(crate) fn read(fields: Fields, scope: Scope<'_>, reader: &mut Reader) -> Self {
        let Some(node) = fields.get("defaults") else {
            return Self::default();
        };
        let Some(run) = reader.fields(node, &DEFAULTS).get("run") else {
            return Self::default();
        };
        let run = reader.fields(run, &DEFAULTS_RUN);
        Self {
            shell: run.get("shell").and_then(|n| Shell::read(n, reader)),
            working_directory: run
                .get("working-directory")
                .and_then(|n| reader.template(n, "`working-directory`", scope)),
        }
    }
}

/// Of the runs or jobs with the same group, one runs at a time.
#[derive(Debug, Clone)]
pub struct Concurrency {
    pub group: Template,
    pub cancel_in_progress: Setting<bool>,
}

impl Concurrency {
    pub(crate) fn read(fields: Fields, scope: Scope<'_>, reader: &mut Reader) -> Option<Self> {
        let node = fields.get("concurrency")?;
        let mut cancel_in_progress = Setting::Fixed(false);
        let group = if node.scalar().is_some() {
            node
        } else {
            let fields = reader.fields(node, &CONCURRENCY);
            if let Some(node) = fields.get("cancel-in-progress") {
                cancel_in_progress = reader.boolean_setting(node, "`cancel-in-progress`", scope)?;
            }
            let Some(group) = fields.get("group") else {
                reader.error(node.at, "`concurrency` needs `group`");
                return None;
            };
            group
        };
        Some(Self {
            group: reader.template(group, "`group`", scope)?,
            cancel_in_progress,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    None,
    Read,
    Write,
}

/// What the token of a job may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub contents: Access,
    pub statuses: Access,
    pub issues: Access,
    pub merge_requests: Access,
    /// Whether the job can prove to other services what it is. It's never
    /// included in others.
    pub id_token: bool,
}

/// Without `permissions` in the workflow.
impl Default for Permissions {
    fn default() -> Self {
        Self {
            contents: Access::Read,
            statuses: Access::Write,
            ..Self::all(Access::None)
        }
    }
}

impl Permissions {
    fn all(access: Access) -> Self {
        Self {
            contents: access,
            statuses: access,
            issues: access,
            merge_requests: access,
            id_token: false,
        }
    }

    /// Once a workflow names one permission, those it doesn't name are
    /// gone.
    pub(crate) fn read(fields: Fields, reader: &mut Reader) -> Option<Self> {
        let node = fields.get("permissions")?;
        if !matches!(node.content, Content::Map(_)) {
            match reader.text(node, "`permissions`")? {
                "read-all" => return Some(Self::all(Access::Read)),
                "write-all" => return Some(Self::all(Access::Write)),
                _ => {
                    let message = "`permissions` must be `read-all`, `write-all`, or a mapping";
                    reader.error(node.at, message);
                    return None;
                }
            }
        }
        let fields = reader.fields(node, &PERMISSIONS);
        if let (Some(_), Some(node)) = (fields.get("pull-requests"), fields.get("merge-requests")) {
            let message = "`pull-requests` and `merge-requests` are the same; keep one";
            reader.error(node.at, message);
        }
        let id_token = fields.get("id-token").is_some_and(|node| {
            let text = node.scalar().map(|s| s.text.as_str());
            if !matches!(text, Some("write" | "none")) {
                reader.error(node.at, "`id-token` must be `write` or `none`");
            }
            text == Some("write")
        });
        let mut access = |name| {
            let Some(node) = fields.get(name) else {
                return Access::None;
            };
            match node.scalar().map(|s| s.text.as_str()) {
                Some("write") => return Access::Write,
                Some("read") => return Access::Read,
                Some("none") => {}
                _ => {
                    let message = format!("`{name}` must be `read`, `write`, or `none`");
                    reader.error(node.at, message);
                }
            }
            Access::None
        };
        Some(Self {
            contents: access("contents"),
            statuses: access("statuses"),
            issues: access("issues"),
            merge_requests: access("pull-requests").max(access("merge-requests")),
            id_token,
        })
    }
}
