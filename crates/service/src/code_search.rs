// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finding lines in the files of a commit.
//!
//! A question can hold a secret that somebody looks for, so neither
//! questions nor what they find are logged or kept.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use slath_core::authz::{Action, Subject};
use slath_core::ids::UserId;
use slath_git::args::RepoPath;
use slath_git::code_search::{Found, Keep, Limits, Question, Scope, search};
use slath_git::object::ObjectId;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use crate::error::{FieldError, Result, ServiceError};
use crate::repos::RepoAccess;
use crate::{Services, audit};

/// The longest question, in characters.
pub const QUESTION_CHARS: usize = 1000;
/// Most lines before and after a match.
pub const CONTEXT_LINES: usize = 5;
/// Lines with a match that are shown of one file.
const LINES_PER_FILE: usize = 50;
const PATIENCE: Duration = Duration::from_secs(2);

/// What to look for, and where.
#[derive(Debug, Clone)]
pub struct CodeSearch {
    pub question: Question,
    /// This file, or what's below this directory.
    pub below: RepoPath,
    /// Only the files of this project.
    pub project: Option<String>,
    /// Lines to add before and after each match.
    pub context: usize,
    /// Most lines to find, if that's fewer than the server allows.
    pub lines: usize,
}

/// Who may search now.
pub struct Turns {
    all: Arc<Semaphore>,
    /// Otherwise somebody with many addresses could take every turn.
    visitors: Arc<Semaphore>,
    asking: Mutex<HashSet<Who>>,
    done: Notify,
    /// How long a search waits for its turn.
    patience: Duration,
}

/// Each of them has one search at a time.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Who {
    User(UserId),
    Job(uuid::Uuid),
    Visitor(String),
}

impl Who {
    fn new(subject: &Subject, address: Option<&str>) -> Self {
        match subject {
            Subject::User { id, .. } => Self::User(*id),
            Subject::Job { id, .. } => Self::Job(*id),
            Subject::Anonymous | Subject::System | Subject::DeployKey { .. } => {
                Self::Visitor(address.map(network).unwrap_or_default())
            }
        }
    }
}

/// An IPv6 network, since a visitor usually has a whole one, or the IPv4
/// address.
fn network(address: &str) -> String {
    match address.parse() {
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}")
        }
        _ => address.to_owned(),
    }
}

/// The right to search, until it's dropped.
struct Turn {
    _asking: Asking,
    _visitor: Option<OwnedSemaphorePermit>,
    _one: OwnedSemaphorePermit,
}

struct Asking {
    turns: Arc<Turns>,
    who: Who,
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.turns.asking().remove(&self.who);
        self.turns.done.notify_waiters();
    }
}

impl Turns {
    #[must_use]
    pub fn new(at_once: usize) -> Self {
        Self {
            all: Arc::new(Semaphore::new(at_once.max(1))),
            visitors: Arc::new(Semaphore::new((at_once / 2).max(1))),
            asking: Mutex::default(),
            done: Notify::new(),
            patience: PATIENCE,
        }
    }

    fn asking(&self) -> std::sync::MutexGuard<'_, HashSet<Who>> {
        self.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a turn, but not for long.
    async fn take(self: &Arc<Self>, who: Who) -> Result<Turn> {
        let is_visitor = matches!(who, Who::Visitor(_));
        let turn = async {
            let asking = self.ask(who).await;
            let visitor = if is_visitor {
                Arc::clone(&self.visitors).acquire_owned().await.ok()
            } else {
                None
            };
            let one = Arc::clone(&self.all).acquire_owned().await;
            Ok(Turn {
                _asking: asking,
                _visitor: visitor,
                _one: one.map_err(ServiceError::internal)?,
            })
        };
        let refusal = ServiceError::RateLimited {
            retry_after: PATIENCE.as_secs(),
        };
        timeout(self.patience, turn).await.unwrap_or(Err(refusal))
    }

    /// Waits until `who` has no other search.
    async fn ask(self: &Arc<Self>, who: Who) -> Asking {
        loop {
            let mut done = std::pin::pin!(self.done.notified());
            // Before looking, so that none that ends meanwhile is missed.
            done.as_mut().enable();
            if self.asking().insert(who.clone()) {
                let turns = Arc::clone(self);
                return Asking { turns, who };
            }
            done.await;
        }
    }
}

impl Services {
    /// Finds lines in the files of `commit`, which the subject has resolved
    /// from a name in the repository.
    pub async fn search_code(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        commit: &ObjectId,
        wanted: &CodeSearch,
    ) -> Result<Found> {
        self.authorize(subject, a, Action::RepoRead)?;
        let is_hidden = self.content_trust_hides_commit(subject, a.repo.id, commit);
        if is_hidden.await? {
            return Err(ServiceError::NotFound);
        }
        let pattern = pattern(&wanted.question)?;
        let scope = Scope {
            commit: commit.clone(),
            below: wanted.below.clone(),
            keep: self.files_of_project(a, wanted.project.as_deref()).await?,
        };
        let limits = &self.config.limits;
        let limits = Limits {
            time: limits.code_search_time.0,
            bytes: limits.code_search_bytes.0,
            file_bytes: limits.code_search_file_bytes.0,
            lines: wanted.lines.min(limits.code_search_lines),
            lines_per_file: LINES_PER_FILE,
            context: wanted.context.min(CONTEXT_LINES),
        };
        let address = audit::CLIENT_IP.try_with(Clone::clone).ok().flatten();
        let turn = self
            .code_searches
            .take(Who::new(subject, address.as_deref()));
        let turn = turn.await?;
        let git_dir = self.repo_path(a.repo.id);
        // The search keeps the turn until its last thread is done.
        let found = search(&self.runner, &git_dir, &scope, &pattern, &limits, turn)
            .await
            .map_err(ServiceError::internal)?;
        if found.all == Some(0) && !wanted.below.is_root() {
            // Nothing to search, or no such place?
            let mut reader = self.object_reader(a.repo.id).await?;
            slath_git::browse::lookup_path(&mut reader, commit, &wanted.below)
                .await
                .map_err(ServiceError::internal)?
                .ok_or(ServiceError::NotFound)?;
        }
        Ok(found)
    }

    /// The files of a project, or all without one.
    async fn files_of_project(&self, a: &RepoAccess, name: Option<&str>) -> Result<Keep> {
        let Some(name) = name else {
            return Ok(Arc::new(|_: &[u8]| true));
        };
        let loaded = self.projects_of(&a.repo).await?;
        let project = loaded.projects.get(name).cloned();
        let project = project.ok_or_else(|| {
            let message = "The default branch has no project with this name.";
            invalid("project", "not_found", message)
        })?;
        Ok(Arc::new(move |path: &[u8]| project.contains(path)))
    }
}

fn invalid(field: &str, code: &str, message: &str) -> ServiceError {
    ServiceError::Invalid(vec![FieldError::new(field, code, message)])
}

fn pattern(question: &Question) -> Result<slath_git::code_search::Pattern> {
    let text = &question.text;
    if text.is_empty() {
        return Err(invalid("q", "required", "Say what to look for."));
    }
    if text.chars().count() > QUESTION_CHARS {
        let message = format!("Search for at most {QUESTION_CHARS} characters.");
        return Err(invalid("q", "too_long", &message));
    }
    if text.contains(['\n', '\r', '\0']) {
        return Err(invalid("q", "invalid", "Search for text within one line."));
    }
    question.compile().map_err(|why| {
        // The engine explains itself in several lines with a drawing.
        let why = why.lines().last().unwrap_or_default();
        let why = why
            .trim()
            .trim_start_matches("error: ")
            .trim_end_matches('.');
        let message = format!("This expression can’t be used: {why}.");
        invalid("q", "invalid", &message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visitor(address: &str) -> Who {
        Who::new(&Subject::Anonymous, Some(address))
    }

    /// Four at once, for tests that don't wait long.
    fn turns() -> Arc<Turns> {
        Arc::new(Turns {
            patience: Duration::from_millis(200),
            ..Turns::new(4)
        })
    }

    fn is_refused(turn: &Result<Turn>) -> bool {
        matches!(turn, Err(ServiceError::RateLimited { retry_after: 2 }))
    }

    #[tokio::test]
    async fn conf_git_14_everybody_has_one_search_at_a_time() {
        let turns = turns();
        let user = Who::User(UserId::new());
        let first = turns.take(user.clone()).await.unwrap();
        assert!(is_refused(&turns.take(user.clone()).await));
        let other = turns.take(Who::User(UserId::new())).await;
        assert!(other.is_ok());
        // It gets its turn when the first is done in time.
        let (second, ()) = tokio::join!(turns.take(user.clone()), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            drop(first);
        });
        drop(second.unwrap());
        assert!(turns.take(user).await.is_ok());
    }

    #[tokio::test]
    async fn conf_git_14_visitors_leave_turns_for_the_others() {
        let turns = turns();
        // The same network counts as one.
        let one = turns.take(visitor("2001:db8:1:2::1")).await.unwrap();
        assert!(is_refused(&turns.take(visitor("2001:db8:1:2::9")).await));
        let two = turns.take(visitor("203.0.113.7")).await.unwrap();
        assert!(is_refused(&turns.take(visitor("203.0.113.8")).await));
        let users: Vec<_> = [(); 2].map(|()| Who::User(UserId::new())).into();
        let mut held = Vec::new();
        for user in users {
            held.push(turns.take(user).await.unwrap());
        }
        assert!(is_refused(&turns.take(Who::User(UserId::new())).await));
        drop((one, two));
        assert!(turns.take(visitor("203.0.113.8")).await.is_ok());
    }

    #[test]
    fn conf_git_14_a_question_that_cannot_be_asked_says_why() {
        let why = |text: &str, is_regex| {
            let question = Question {
                text: text.to_owned(),
                is_regex,
                ..Question::default()
            };
            match pattern(&question) {
                Err(ServiceError::Invalid(fields)) => fields[0].message.clone(),
                _ => String::new(),
            }
        };
        assert_eq!(why("", false), "Say what to look for.");
        assert_eq!(why("a(b", false), "");
        assert_eq!(
            why("a(b", true),
            "This expression can’t be used: unclosed group."
        );
        assert_eq!(why("a\nb", false), "Search for text within one line.");
        let long = "ä".repeat(QUESTION_CHARS + 1);
        assert_eq!(why(&long, false), "Search for at most 1000 characters.");
        assert_eq!(why(&long[2..], false), "");
    }
}
