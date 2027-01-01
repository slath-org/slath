// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `actions/checkout`, which is part of the runner.
//!
//! Git runs on this machine and not in the job's container, since few images
//! have it. The files then go through the helper, which writes them as the
//! user who runs the steps. Nothing from a repository is run here: there are
//! no hooks, no filters, and no submodules.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use slath_runner_protocol::{Secret, Trust};
use slath_workflow::expr::Object;

use crate::engine::Until;
use crate::files::Files;
use crate::git::{Error, Git, Run, header, is_commit, is_name};
use crate::place::Place;
use crate::state::Pairs;

/// What a step asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `namespace/name`.
    repository: String,
    /// Whether that's the repository of the run.
    pub(crate) is_own: bool,
    what: What,
    /// In the workspace; empty for the workspace itself.
    path: String,
    /// Everything if it's missing.
    pub(crate) depth: Option<u32>,
    pub(crate) has_tags: bool,
    keeps_token: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum What {
    /// A commit, and the ref it stands for if that's known.
    Commit(String, Option<String>),
    /// A branch, a tag, or a full ref.
    Name(String),
    DefaultBranch,
}

/// Of which job a checkout is.
#[derive(Debug, Clone, Copy)]
pub struct Of<'a> {
    pub trust: Trust,
    pub token: &'a Secret,
    /// The context of that name.
    pub github: &'a Object,
}

impl Request {
    /// Reads the inputs of the step. An error says which is wrong.
    pub fn new(with: &Pairs, github: &Object) -> Result<Self, String> {
        let input = |name: &str| {
            let found = with.iter().find(|(known, _)| known == name);
            found
                .map(|(_, value)| value.trim())
                .filter(|v| !v.is_empty())
        };
        let is_on = |name| match input(name).map(str::to_ascii_lowercase).as_deref() {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(_) => Err(format!("`{name}` must be `true` or `false`.")),
        };
        let own = text(github, "repository");
        let repository = input("repository").unwrap_or(&own);
        let is_own = repository.eq_ignore_ascii_case(&own);
        if !is_repository(repository) {
            return Err(format!(
                "`repository` must be `namespace/name`, not `{repository}`."
            ));
        }
        let what = match input("ref") {
            Some(name) if is_commit(name) => What::Commit(name.to_ascii_lowercase(), None),
            Some(name) if is_name(name) => What::Name(name.to_owned()),
            Some(name) => return Err(format!("`ref` can’t be `{name}`.")),
            None if is_own => {
                let (commit, full_ref) = (text(github, "sha"), text(github, "ref"));
                if !is_commit(&commit) || !is_name(&full_ref) {
                    return Err("The server hasn’t said which commit this run is for.".to_owned());
                }
                What::Commit(commit, Some(full_ref))
            }
            None => What::DefaultBranch,
        };
        let path = input("path").unwrap_or_default().trim_end_matches('/');
        let mut parts = path.split('/');
        if path.starts_with('/') || parts.any(|part| part == "..") {
            return Err("`path` must be in the workspace.".to_owned());
        }
        let depth = match input("fetch-depth").map(str::parse) {
            None => Some(1),
            Some(Ok(0)) => None,
            Some(Ok(depth)) => Some(depth),
            Some(Err(_)) => return Err("`fetch-depth` must be a number.".to_owned()),
        };
        Ok(Self {
            repository: repository.to_owned(),
            is_own,
            what,
            path: path.trim_start_matches("./").to_owned(),
            depth,
            has_tags: is_on("fetch-tags")?,
            keeps_token: is_on("persist-credentials")?,
        })
    }
}

impl Git {
    /// Puts a repository into the workspace. Returns the outputs of the
    /// step and a line for the log.
    pub fn checkout(
        &self,
        request: &Request,
        of: Of<'_>,
        (place, workspace): (&Place, &str),
        until: Until<'_>,
    ) -> Result<(Pairs, String), Error> {
        let start = Instant::now();
        if self.is_without(&request.repository) {
            let why = "A local run doesn’t contact the server that has other repositories.";
            return Err(Error::Said(why.to_owned()));
        }
        // Gone with it, also after an error.
        let tree = self.on_its_way()?;
        let tree = tree.path();
        let run = Run {
            git: self,
            token: of.token,
            until,
        };
        let url = format!("{}/{}.git", self.server, request.repository);
        let (commit, full_ref) = match &request.what {
            What::Commit(commit, full_ref) => (commit.clone(), full_ref.clone()),
            What::Name(name) => {
                let (commit, full_ref) = run.find(&url, name)?;
                (commit, Some(full_ref))
            }
            What::DefaultBranch => {
                let (commit, full_ref) = run.head(&url)?;
                (commit, Some(full_ref))
            }
        };
        run.start(tree, &commit)?;
        let name = full_ref.as_deref();

        let wanted = (request, commit.as_str(), name);
        if !self.fetch_through_copy(&run, of, wanted, &url, tree)? {
            let refs = request.refs(&commit, name, "refs/remotes/origin");
            run.fetch(tree, &url, request.depth, &refs)?;
        }
        set_head(&run, tree, &commit, name)?;
        run.git(tree, &["read-tree", &commit])?;
        let files = Files::of(&run, tree)?;
        let needs_git = files.are_changed(&run, tree)?;
        if needs_git {
            run.git(tree, &["reset", "--quiet", "--hard"])?;
        }
        configure(tree, request, of)?;
        let to = match request.path.as_str() {
            "" => workspace.to_owned(),
            path => format!("{workspace}/{path}"),
        };
        place.unpack(tree, &to, until)?;
        if !needs_git {
            files.write(&run, tree, place, &to)?;
        }

        let short = commit.get(..12).unwrap_or(&commit);
        let name = name.map(short_name);
        let mut line = format!("{} is at {short}", request.repository);
        if let Some(name) = name {
            let _ = write!(line, " ({name})");
        }
        let _ = write!(line, ", in {:.1} s", start.elapsed().as_secs_f64());
        let outputs = vec![
            ("ref".to_owned(), full_ref.unwrap_or_else(|| commit.clone())),
            ("commit".to_owned(), commit),
        ];
        Ok((outputs, line))
    }

    /// The files of a repository at a commit, without its history. They are
    /// there as long as what's returned.
    pub(crate) fn files(
        &self,
        repository: &str,
        commit: &str,
        token: &Secret,
        until: Until<'_>,
    ) -> Result<tempfile::TempDir, Error> {
        if !is_repository(repository) || !is_commit(commit) {
            let why = "An action needs `namespace/name@` and a commit.";
            return Err(Error::Said(why.to_owned()));
        }
        let files = self.on_its_way()?;
        let tree = files.path();
        let run = Run {
            git: self,
            token,
            until,
        };
        run.start(tree, commit)?;
        let url = format!("{}/{repository}.git", self.server);
        run.fetch(tree, &url, Some(1), &[commit.to_owned()])?;
        run.git(tree, &["checkout", "--quiet", "--detach", commit])?;
        std::fs::remove_dir_all(tree.join(".git"))?;
        Ok(files)
    }
}

impl Request {
    /// What to fetch: first the commit, then the refs that go with it.
    pub(crate) fn refs(&self, commit: &str, name: Option<&str>, branches: &str) -> Vec<String> {
        let mut refs = vec![commit.to_owned()];
        if self.depth.is_none() {
            refs.push(format!("+refs/heads/*:{branches}/*"));
        }
        if self.depth.is_none() || self.has_tags {
            refs.push("+refs/tags/*:refs/tags/*".to_owned());
        } else if let Some(tag) = name.filter(|name| name.starts_with("refs/tags/")) {
            // With its message, which `git describe` needs.
            refs.push(format!("+{tag}:{tag}"));
        }
        refs
    }
}

/// Lets the repository be at the commit, on a branch of the same name if
/// it's one.
fn set_head(run: &Run<'_>, tree: &Path, commit: &str, full_ref: Option<&str>) -> Result<(), Error> {
    let branch = full_ref.and_then(|name| name.strip_prefix("refs/heads/"));
    if let Some(branch) = branch {
        let remote = format!("refs/remotes/origin/{branch}");
        run.git(tree, &["update-ref", &remote, commit])?;
        // Named in full, so that no branch can be taken for an option.
        run.git(
            tree,
            &["update-ref", &format!("refs/heads/{branch}"), commit],
        )?;
        run.git(
            tree,
            &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
        )?;
    } else {
        let known = full_ref.and_then(|name| name.strip_prefix("refs/merge-requests/"));
        if let Some(name) = known {
            let remote = format!("refs/remotes/merge-requests/{name}");
            run.git(tree, &["update-ref", &remote, commit])?;
        }
        // `git status` tells from the message where it is.
        let why = format!("checkout: moving from main to {commit}");
        run.git(
            tree,
            &["update-ref", "--no-deref", "-m", &why, "HEAD", commit],
        )?;
    }
    Ok(())
}

/// Lets Git in the job know where the repository is.
fn configure(tree: &Path, request: &Request, of: Of<'_>) -> Result<(), Error> {
    // As others see it, not as this machine reaches it.
    let server = text(of.github, "server_url");
    let url = format!("{server}/{}.git", request.repository);
    let fetch = "+refs/heads/*:refs/remotes/origin/*";
    let mut settings = vec![
        ("remote.origin.url", url),
        ("remote.origin.fetch", fetch.to_owned()),
    ];
    let key = format!("http.{server}/.extraheader");
    if request.keeps_token {
        settings.push((&key, header(of.token)));
    }
    let mut lines = String::new();
    for (key, value) in settings {
        let _ = writeln!(lines, "{}", section(key, &value));
    }
    let path = tree.join(".git/config");
    let mut config = std::fs::read_to_string(&path)?;
    config.push_str(&lines);
    std::fs::write(path, config)?;
    Ok(())
}

/// A setting as it's in a file. The token must not be in a command line.
fn section(key: &str, value: &str) -> String {
    let (section, name) = key.rsplit_once('.').unwrap_or((key, ""));
    let (section, sub) = section.split_once('.').unwrap_or((section, ""));
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "[{section} \"{}\"]\n\t{name} = \"{}\"",
        quoted(sub),
        quoted(value)
    )
}

pub(crate) fn text(context: &Object, name: &str) -> String {
    let value = context.get(name);
    value
        .map(|value| value.to_text().to_string())
        .unwrap_or_default()
}

fn short_name(full_ref: &str) -> &str {
    let names = ["refs/heads/", "refs/tags/", "refs/"];
    let known = names.iter().find_map(|start| full_ref.strip_prefix(start));
    known.unwrap_or(full_ref)
}

fn is_repository(name: &str) -> bool {
    let is_part = |part: &str| {
        let is_known = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
        !part.is_empty() && !part.starts_with(['.', '-']) && part.bytes().all(is_known)
    };
    name.split_once('/')
        .is_some_and(|(a, b)| is_part(a) && is_part(b))
}
