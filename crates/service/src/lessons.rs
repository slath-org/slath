// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review lessons become instructions: from a review thread, a person
//! proposes an edit of an agent instruction file. Slath writes the edit
//! as one commit on the target branch's head, on a new branch, and opens
//! an ordinary merge request from it, so push protection, the facts, and
//! the sensitive-path requirement apply as to any other. Only which thread
//! it came from is remembered, for the thread and the file's history.
//!
//! People only: a bot can't start it, since what agents are told is for
//! people to decide.

use std::collections::HashMap;

use slath_core::authz::{Action, Subject, UserKind};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::merge;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::merge_requests::NewMr;
use crate::repos::RepoAccess;
use crate::update_branch::SourceWrite;

/// At most this much of the thread's first comment is quoted on the form.
const QUOTE_MAX_CHARS: usize = 2000;

fn internal(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::internal(e.to_string())
}

/// An instruction file as the form edits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LessonFile {
    pub path: String,
    /// Its blob on the target branch's head; `None` for a new file.
    pub blob: Option<String>,
    pub text: String,
}

/// What the form shows.
#[derive(Debug, Clone)]
pub struct LessonForm {
    pub number: i32,
    pub thread: uuid::Uuid,
    /// The thread's first comment (Markdown), cut after
    /// `QUOTE_MAX_CHARS`.
    pub quote: String,
    pub target_branch: String,
    /// The instruction files on the target branch's head, closest to the
    /// thread's file first.
    pub files: Vec<String>,
    /// The file being edited; `None` while one is to be chosen.
    pub file: Option<LessonFile>,
    pub title: String,
}

/// A proposed instruction change, as submitted.
#[derive(Debug, Clone, Default)]
pub struct NewLesson {
    pub path: String,
    pub text: String,
    pub title: String,
    /// The blob the form showed; `None` (or empty) for a new file.
    pub base_blob: Option<String>,
}

/// Where a thread came from, for a commit of a review lesson.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LessonLink {
    /// The merge request the thread is on.
    pub number: i32,
    pub thread: uuid::Uuid,
}

/// The default title of a lesson from merge request `n`.
fn default_title(n: i32) -> String {
    format!("Review lesson from !{n}")
}

/// How many leading directories `a` and `b` share.
fn shared_dirs(a: &str, b: &str) -> usize {
    let dirs = |p: &str| -> Vec<String> {
        let mut parts: Vec<String> = p.split('/').map(str::to_owned).collect();
        parts.pop();
        parts
    };
    dirs(a)
        .iter()
        .zip(dirs(b).iter())
        .take_while(|(x, y)| x == y)
        .count()
}

/// `text` with CRLF and lone CR line ends as LF (what a textarea sends).
fn lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

impl Services {
    /// The repository and merge request of a lesson, the thread's first
    /// comment, and the file it's on (empty for the whole merge request),
    /// for a person who may push to the repository and can read the thread.
    async fn lesson_access(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        thread: uuid::Uuid,
    ) -> Result<(RepoAccess, MergeRequest, String, String)> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let threads = slath_db::mr_threads::threads(&self.pool, m.id).await?;
        let t = threads
            .into_iter()
            .find(|t| t.id == thread && t.finding.is_none())
            .ok_or(ServiceError::NotFound)?;
        let first = slath_db::mr_threads::comments(&self.pool, m.id)
            .await?
            .into_iter()
            .find(|c| c.thread_id == t.id && !c.pending && c.deleted_at.is_none())
            .ok_or(ServiceError::NotFound)?;
        if !self.may_propose_lessons(subject, &a) {
            return Err(ServiceError::Forbidden);
        }
        Ok((a, m, first.body, t.anchor.path.unwrap_or_default()))
    }

    /// Whether the subject may propose instruction changes from the
    /// threads of `a` (the thread shows the link): a person who may push
    /// and open merge requests (never in an archived repository).
    #[must_use]
    pub fn may_propose_lessons(&self, subject: &Subject, a: &RepoAccess) -> bool {
        matches!(
            subject,
            Subject::User {
                kind: UserKind::Human,
                ..
            }
        ) && a.can(subject, Action::RepoPush)
            && a.can(subject, Action::MrCreate)
    }

    /// The form for proposing an instruction change from a thread. `path`
    /// chooses the file; without it, the only one is chosen, or
    /// `AGENTS.md` when there's none. `choose`: none is chosen yet.
    pub async fn lesson_form(
        &self,
        subject: &Subject,
        mr: (&str, &str, i32),
        thread: uuid::Uuid,
        path: Option<&str>,
        choose: bool,
    ) -> Result<LessonForm> {
        let (a, m, body, near) = self.lesson_access(subject, mr, thread).await?;
        let found = self.instructions_on(&a, &m.target_branch, None).await?;
        let mut files: Vec<String> = found.files.iter().map(|f| f.path.clone()).collect();
        files.sort_by(|x, y| {
            shared_dirs(y, &near)
                .cmp(&shared_dirs(x, &near))
                .then_with(|| x.cmp(y))
        });
        let chosen = match (path.map(str::trim).filter(|p| !p.is_empty()), files.len()) {
            _ if choose => None,
            (Some(p), _) => Some(p.to_owned()),
            (None, 0) => Some("AGENTS.md".to_owned()),
            (None, 1) => files.first().cloned(),
            (None, _) => None,
        };
        let file = match chosen {
            Some(p) => Some(self.lesson_file(&a, &m, &p).await?),
            None => None,
        };
        let mut quote: String = body.chars().take(QUOTE_MAX_CHARS).collect();
        if quote.len() < body.len() {
            quote.push('…');
        }
        Ok(LessonForm {
            number: m.number,
            thread,
            quote,
            target_branch: m.target_branch.clone(),
            files,
            file,
            title: default_title(m.number),
        })
    }

    /// `path` on the target branch's head, checked to be an instruction
    /// file that the form can edit.
    async fn lesson_file(
        &self,
        a: &RepoAccess,
        m: &MergeRequest,
        path: &str,
    ) -> Result<LessonFile> {
        let classes = self.path_classes(a.repo.id, &a.repo.default_branch).await;
        if !classes
            .get("instructions")
            .is_some_and(|c| c.matches(path.as_bytes()))
        {
            return Err(ServiceError::invalid(
                "path",
                "not_instructions",
                "Choose an agent instruction file (such as AGENTS.md or CLAUDE.md).",
            ));
        }
        let target = RefName::branch(m.target_branch.as_bytes()).map_err(internal)?;
        let head = self.branch_head(a.repo.id, &target).await?;
        let blob = match &head {
            Some(head) => self.blob_id_at(a, head, path).await?,
            None => None,
        };
        let text = match head.filter(|_| blob.is_some()) {
            None => String::new(),
            Some(head) => {
                let max = usize::try_from(self.config.limits.instructions_max_bytes.get())
                    .unwrap_or(usize::MAX);
                match self.blob_at(a.repo.id, &head, path).await {
                    Some(b) if b.len() <= max => String::from_utf8(b).map_err(|_| {
                        ServiceError::invalid("path", "not_text", "This file isn't text.")
                    })?,
                    _ => {
                        return Err(ServiceError::invalid(
                            "path",
                            "too_large",
                            "This file is too large to edit here.",
                        ));
                    }
                }
            }
        };
        Ok(LessonFile {
            path: path.to_owned(),
            blob,
            text,
        })
    }

    /// The ID of the file at `path` in a commit, if there is one.
    async fn blob_id_at(
        &self,
        a: &RepoAccess,
        commit: &ObjectId,
        path: &str,
    ) -> Result<Option<String>> {
        let out = self
            .runner
            .repo(&self.repo_path(a.repo.id))
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{commit}:{path}"))
            .output()
            .await
            .map_err(internal)?;
        let oid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        Ok((out.status.success() && oid.len() == 40).then_some(oid))
    }

    /// Proposes an instruction change from a thread: one commit on the
    /// target branch's head, on a new branch, and a merge request from it.
    pub async fn propose_instruction_change(
        &self,
        subject: &Subject,
        mr: (&str, &str, i32),
        thread: uuid::Uuid,
        l: &NewLesson,
    ) -> Result<MergeRequest> {
        let (ns, repo, _) = mr;
        let (a, m, ..) = self.lesson_access(subject, mr, thread).await?;
        let Subject::User { id: user, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let path = l.path.trim();
        let file = self.lesson_file(&a, &m, path).await?;
        let text = lf(&l.text);
        if text.trim().is_empty() {
            return Err(ServiceError::invalid(
                "text",
                "required",
                "Enter the file's text.",
            ));
        }
        self.check_body("text", &text)?;
        let base = l.base_blob.as_deref().filter(|b| !b.is_empty());
        if file.blob.as_deref() != base {
            return Err(ServiceError::conflict(format!(
                "{path} changed on {} since the form was opened; open it again to see the new text.",
                m.target_branch
            )));
        }
        if text == file.text {
            return Err(ServiceError::invalid(
                "text",
                "unchanged",
                format!("The text is the same as on {}.", m.target_branch),
            ));
        }
        // Push protection looks at the lines the edit adds.
        let old: std::collections::HashSet<&str> = file.text.lines().collect();
        let added: String = text
            .lines()
            .filter(|l| !old.contains(l))
            .flat_map(|l| [l, "\n"])
            .collect();
        let blocking: Vec<String> = self
            .blocking_in(&a.repo, &[(Some(path), added.as_bytes())])
            .await?
            .into_iter()
            .map(|f| f.description)
            .collect();
        if !blocking.is_empty() {
            return Err(ServiceError::invalid(
                "text",
                "secret",
                format!(
                    "The text contains what looks like a secret ({}); remove it to continue.",
                    blocking.join(", ")
                ),
            ));
        }

        let target = RefName::parse(format!("refs/heads/{}", m.target_branch).into_bytes())
            .map_err(internal)?;
        let head = self
            .branch_head(a.repo.id, &target)
            .await?
            .ok_or_else(|| ServiceError::conflict("The target branch is gone.".into()))?;
        let dir = self.repo_path(a.repo.id);
        let tree = merge::set_file(
            &self.runner,
            &dir,
            &head,
            path.as_bytes(),
            text.into_bytes(),
        )
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ServiceError::invalid(
                "path",
                "invalid",
                "Something other than a file is at this path.",
            )
        })?;
        let me = self.identity_of(*user).await?;
        let title = l.title.trim();
        let message = if title.is_empty() {
            default_title(m.number)
        } else {
            title.to_owned()
        };
        let commit =
            merge::new_commit(&tree, std::slice::from_ref(&head), &me, &me, None, &message);
        let new = merge::write_commit(&self.runner, &dir, &commit)
            .await
            .map_err(internal)?;
        let branch = self.lesson_branch(subject, &a, &m, thread, &new).await?;

        let opened = self
            .create_mr(
                subject,
                ns,
                repo,
                &NewMr {
                    source_branch: branch.clone(),
                    target_branch: m.target_branch.clone(),
                    title: message.clone(),
                    description: format!(
                        "Proposed from [a review thread](/{ns}/{repo}/merge-requests/{n}#thread-{thread}) on !{n}.",
                        n = m.number
                    ),
                    ..NewMr::default()
                },
            )
            .await;
        let opened = match opened {
            Ok(o) => o,
            Err(e) => {
                // Nothing points at the branch yet: take it away again.
                if let Ok(name) = RefName::branch(branch.as_bytes()) {
                    let _ =
                        slath_git::refs::update_cas(&self.runner, &dir, &name, None, Some(&new))
                            .await;
                }
                return Err(e);
            }
        };
        slath_db::instruction_lessons::insert(
            &self.pool,
            a.repo.id,
            opened.id,
            thread,
            path,
            new.as_str(),
            *user,
        )
        .await?;
        self.audit(
            subject,
            "mr.propose_instruction_change",
            crate::audit::Target::new("merge_request", Some(*opened.id.as_uuid()))
                .in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({
                "number": opened.number,
                "from": m.number,
                "thread": thread,
                "path": path,
                "oid": new.as_str(),
            }),
        )
        .await;
        Ok(opened)
    }

    /// Creates the lesson's branch at `new`: `lesson/<n>-<thread>`, or
    /// with `-2` … `-9` when that's taken, if its protection lets the
    /// proposer push there.
    async fn lesson_branch(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: &MergeRequest,
        thread: uuid::Uuid,
        new: &ObjectId,
    ) -> Result<String> {
        let dir = self.repo_path(a.repo.id);
        let stem = format!("lesson/{}-{}", m.number, &thread.simple().to_string()[..8]);
        for k in 1..=9 {
            let branch = if k == 1 {
                stem.clone()
            } else {
                format!("{stem}-{k}")
            };
            let name = RefName::branch(branch.as_bytes()).map_err(internal)?;
            let w = SourceWrite {
                src: a.repo.id,
                role: a.ctx.role,
                maintainer_edit: false,
                source: name.clone(),
                head: new.clone(),
            };
            if let Some(why) = self.source_protection_refusal(subject, &w, false).await? {
                return Err(ServiceError::conflict(format!(
                    "The branch {branch} can't be created: {why}."
                )));
            }
            match slath_git::refs::update_cas(&self.runner, &dir, &name, Some(new), None).await {
                Ok(()) => {}
                Err(slath_git::refs::RefUpdateError::Conflict { .. }) => continue,
                Err(e) => return Err(internal(e)),
            }
            let user = match subject {
                Subject::User { id, .. } => Some(*id),
                _ => None,
            };
            self.record_push(
                a.repo.id,
                user,
                slath_db::refs::Cause::Vouched,
                &[slath_git::ipc::RefUpdate {
                    name: name.as_bytes().to_vec(),
                    old: "0".repeat(40),
                    new: new.as_str().to_owned(),
                }],
            )
            .await?;
            return Ok(branch);
        }
        Err(ServiceError::conflict(format!(
            "Branches {stem} to {stem}-9 exist already; delete some of them first."
        )))
    }

    /// For each thread of `m`, the open merge request made from it, if any.
    pub async fn open_lessons(&self, m: &MergeRequest) -> Result<HashMap<uuid::Uuid, i32>> {
        Ok(
            slath_db::instruction_lessons::from_threads_of(&self.pool, m.id)
                .await?
                .into_iter()
                .filter(|l| l.state == "open")
                .map(|l| (l.thread, l.number))
                .collect(),
        )
    }

    /// For the commits `oids` of a repository the viewer reads, the threads
    /// their review lessons came from, if the viewer can read those threads'
    /// merge requests.
    pub async fn lesson_links(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        (ns, repo): (&str, &str),
        oids: &[String],
    ) -> Result<HashMap<String, LessonLink>> {
        if oids.is_empty() {
            return Ok(HashMap::new());
        }
        let found = slath_db::instruction_lessons::commits(&self.pool, a.repo.id, oids).await?;
        let mut out = HashMap::new();
        let mut readable: HashMap<i32, bool> = HashMap::new();
        for c in found {
            let ok = match readable.get(&c.thread_mr) {
                Some(ok) => *ok,
                None => {
                    let ok = self.mr(subject, ns, repo, c.thread_mr).await.is_ok();
                    readable.insert(c.thread_mr, ok);
                    ok
                }
            };
            if ok {
                out.entry(c.oid).or_insert(LessonLink {
                    number: c.thread_mr,
                    thread: c.thread,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_dirs_counts_leading_directories() {
        assert_eq!(shared_dirs("AGENTS.md", "src/a.rs"), 0);
        assert_eq!(shared_dirs("src/AGENTS.md", "src/a.rs"), 1);
        assert_eq!(shared_dirs("src/web/AGENTS.md", "src/web/x/a.rs"), 2);
        assert_eq!(shared_dirs("src/web/AGENTS.md", "src/api/a.rs"), 1);
        assert_eq!(shared_dirs("AGENTS.md", ""), 0);
    }

    #[test]
    fn line_ends_become_lf() {
        assert_eq!(lf("a\r\nb\rc\n"), "a\nb\nc\n");
    }
}
