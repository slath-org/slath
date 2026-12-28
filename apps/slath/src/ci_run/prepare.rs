// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a local run needs to know before its first job.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use slath_ci::foreseen::{Facts, Proposed, contexts_here};
use slath_ci::github::{Head, Place};
use slath_ci::here::{Run, keep};
use slath_ci::own::Affected;
use slath_ci::preview::{self, Preview};
use slath_ci::start::{Start, starts};
use slath_core::path_classes::{self, PathClasses};
use slath_core::projects::{self, Detected, Projects, Tree};
use slath_git::Runner;
use slath_git::browse::tree_files;
use slath_git::checkout::Checkout;
use slath_runner_lib::env_file;
use slath_runner_protocol::Secret;
use slath_workflow::Options;
use slath_workflow::dispatch::fill_in;
use slath_workflow::expr::Object;
use slath_workflow::step::{Action, Source};
use url::Url;

use super::Asked;
use crate::ci_event::{Kind, Situation, failed, files, look, named};
use crate::ci_pin::git;

pub type Secrets = BTreeMap<String, Secret>;

pub struct Prepared {
    pub situation: Situation,
    pub workflows: Vec<Workflow>,
    pub secrets: Secrets,
    /// What the person should know before the first job.
    pub notes: Vec<String>,
    /// The top directory of the checkout.
    pub root: PathBuf,
    /// Where jobs get the repository from.
    pub server: String,
}

pub struct Workflow {
    pub preview: Preview,
    pub run: Run,
}

/// Decides what runs, and puts a copy of the checkout's files into `space`.
pub async fn prepare(asked: &Asked, space: &Path) -> Result<Prepared, String> {
    let variables = asked.happens.variables()?;
    let inputs = asked.inputs.iter().map(|given| {
        let (name, value) = named("--input", given)?;
        Ok((name, value.to_owned()))
    });
    let inputs: BTreeMap<String, String> = inputs.collect::<Result<_, String>>()?;
    let secrets = match &asked.secrets {
        Some(path) => read_secrets(path).map_err(|e| format!("{}: {e}", path.display()))?,
        None => Secrets::new(),
    };
    let here = std::env::current_dir().map_err(|e| format!("can't read this directory: {e}"))?;
    let git = git()?.ok_or("this needs Git, which isn't installed")?;
    let checkout = Checkout::find(&git, &here).await.map_err(|e| failed(&e))?;
    let checkout = checkout.ok_or("this directory isn't in a Git repository")?;
    let files = files::read(&checkout.root, asked.happens.with_github)?;
    let situation = look(&asked.happens, Some(&checkout)).await?;
    let options = Options::default();
    let started = situation.happens(|event, _| starts(files, &options, event));
    let started = choose(started, asked)?;

    let known = Known::of(&git, &checkout, &situation, space).await?;
    let tests: Vec<&str> = known.changed_tests.iter().map(String::as_str).collect();
    let mut workflows = Vec::new();
    let mut notes = BTreeSet::new();
    for start in started {
        let Ok(workflow) = &start.workflow else {
            continue;
        };
        let declared = workflow.on.dispatch.as_deref().unwrap_or_default();
        let inputs = match situation.kind {
            Kind::Manual => fill_in(declared, &inputs).map_err(|problems| {
                let say = |p: slath_workflow::dispatch::InputProblem| {
                    format!("input `{}` {}", p.name, p.message)
                };
                problems.into_iter().map(say).collect::<Vec<_>>().join("\n")
            })?,
            _ => Object::default(),
        };
        let facts = known.facts((&start.path, &start.name), &tests);
        let values = (variables.clone(), inputs);
        let contexts =
            situation.happens(|event, branch| contexts_here(event, branch, &facts, values));
        let preview = preview::of(&start, &contexts);
        if !preview.is_left_out {
            notes.extend(missing(&preview, &secrets, &variables));
            notes.extend(needs_server(workflow));
        }
        if let Ok(workflow) = start.workflow {
            let run = Run::new(workflow, start.name, contexts);
            workflows.push(Workflow { preview, run });
        }
    }
    Ok(Prepared {
        situation,
        workflows,
        secrets,
        notes: notes.into_iter().collect(),
        server: known.server,
        root: checkout.root.clone(),
    })
}

/// The workflows and jobs that were asked for. An error in any file is one
/// here, too: nobody knows whether it's for this event.
fn choose(started: Vec<Start>, asked: &Asked) -> Result<Vec<Start>, String> {
    let is_wanted = |start: &Start, wanted: &str| {
        let file = Path::new(&start.path);
        let names = [file.file_name(), file.file_stem()];
        let mut names = names.into_iter().flatten().filter_map(|name| name.to_str());
        start.path == wanted.trim_start_matches("./")
            || start.name == wanted
            || names.any(|name| name == wanted)
    };
    let all = &asked.workflows;
    if let Some(none) = all
        .iter()
        .find(|wanted| !started.iter().any(|start| is_wanted(start, wanted)))
    {
        return Err(format!("no workflow `{none}` runs for this event"));
    }
    let mut chosen: Vec<Start> = started
        .into_iter()
        .filter(|start| all.is_empty() || all.iter().any(|wanted| is_wanted(start, wanted)))
        .collect();
    let problems = chosen.iter().filter_map(|start| {
        let problem = start.workflow.as_ref().err()?;
        Some(format!("{}: {problem}", start.path))
    });
    let problems: Vec<String> = problems.collect();
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    if !asked.only.is_empty() {
        let mut found = BTreeSet::new();
        chosen.retain_mut(|start| {
            let Ok(workflow) = &mut start.workflow else {
                return false;
            };
            let missing = keep(workflow, &asked.only);
            let there = asked.only.iter().filter(|id| !missing.contains(id));
            found.extend(there);
            missing.len() < asked.only.len()
        });
        if let Some(none) = asked.only.iter().find(|id| !found.contains(id)) {
            return Err(format!("there's no job `{none}` in what this event runs"));
        }
    }
    match chosen.as_slice() {
        [] => Err("no workflow runs for this event".to_owned()),
        [first, second, ..] if asked.happens.event == Kind::Manual => Err(format!(
            "which workflow do you want to start? There are {} and {}, for example",
            first.path, second.path
        )),
        _ => Ok(chosen),
    }
}

/// The secrets and variables that jobs read but nobody gave.
fn missing(preview: &Preview, secrets: &Secrets, variables: &Object) -> Vec<String> {
    let mut notes = Vec::new();
    for job in preview.result.iter().flatten() {
        let mut say = |names: Vec<&String>, what: &str, option: &str| {
            if !names.is_empty() {
                let names: Vec<&str> = names.into_iter().map(String::as_str).collect();
                let names = names.join(", ");
                notes.push(format!(
                    "`{}` reads {what} without a value here: {names} ({option})",
                    job.id
                ));
            }
        };
        let named = job.secrets.iter().flatten();
        let named = named.filter(|name| *name != "GITHUB_TOKEN" && !secrets.contains_key(*name));
        say(named.collect(), "secrets", "--secrets");
        let named = job.variables.iter().flatten();
        let named = named.filter(|name| variables.get(name).is_none());
        say(named.collect(), "variables", "--var");
    }
    notes
}

/// What can't work without the server.
fn needs_server(workflow: &slath_workflow::Workflow) -> Vec<String> {
    let mut notes = Vec::new();
    for job in &workflow.jobs {
        for step in &job.steps {
            if let Action::Use {
                action: Source::Remote { repository, .. },
                ..
            } = &step.action
            {
                notes.push(format!(
                    "`{}` can't run here, since only the server has the action {repository}",
                    job.id
                ));
            }
        }
    }
    notes
}

/// Reads lines of `NAME=VALUE`. An error never shows what's in the file.
fn read_secrets(path: &Path) -> Result<Secrets, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let about = file.metadata().map_err(|e| e.to_string())?;
    if about.permissions().mode() & 0o077 != 0 {
        return Err("others can read it; `chmod 600` changes that".to_owned());
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| e.to_string())?;
    let values = env_file::values(&text).map_err(|e| {
        let line = e.split(':').next().unwrap_or_default().to_owned();
        format!("{line} isn't NAME=VALUE")
    })?;
    let secret = |(name, value): (String, String)| (name.to_ascii_uppercase(), Secret::new(value));
    Ok(values.into_iter().map(secret).collect())
}

/// As the server does it, but with the checkout's own projects and classes.
/// `files` are the paths of all its files.
fn affected(root: &Path, files: &[Vec<u8>], situation: &Situation) -> Affected {
    let read = |file: &str| std::fs::read_to_string(root.join(file)).ok();
    let workspaces = Detected::ALL.into_iter();
    let workspaces = workspaces.filter_map(|kind| Some((kind, read(kind.workspace_file())?)));
    let workspaces: Vec<(Detected, String)> = workspaces.collect();
    let workspaces = workspaces.iter().map(|(kind, text)| (*kind, text.as_str()));
    let tree = Tree {
        workspaces: workspaces.collect(),
        files,
        cut: false,
    };
    let projects = Projects::build(read(projects::FILE).as_deref(), &tree);
    let classes = PathClasses::parse(read(path_classes::FILE).as_deref());
    Affected::new(&projects, &classes, situation.changed.as_deref())
}

/// The changed files that are there and that the server takes for tests.
fn changed_tests(root: &Path, situation: &Situation) -> Vec<String> {
    let classes = std::fs::read_to_string(root.join(path_classes::FILE)).ok();
    let classes = PathClasses::parse(classes.as_deref());
    let is_test = |path: &&String| {
        classes.is_test(path.as_bytes()) && root.join(path).symlink_metadata().is_ok()
    };
    let changed = situation.changed.iter().flatten();
    changed.filter(is_test).cloned().collect()
}

/// What the checkout says about itself.
struct Known {
    /// Where the snapshot is.
    server: String,
    place: Origin,
    default_branch: String,
    before: String,
    commit: String,
    base: String,
    head: slath_git::browse::HeadCommit,
    changed_tests: Vec<String>,
    affected: Affected,
}

impl Known {
    async fn of(
        git: &Runner,
        checkout: &Checkout<'_>,
        situation: &Situation,
        space: &Path,
    ) -> Result<Self, String> {
        let failed = |e| failed(&e);
        let branch = situation.branch.as_deref().unwrap_or_default();
        let origin = checkout.origin(branch).await.map_err(failed)?;
        let (remote, url) = origin.unzip();
        let place = url.as_deref().and_then(Origin::read);
        let place = place.unwrap_or_else(|| Origin::unknown(&checkout.root));
        let repositories = space.join("repositories");
        let directory = repositories.join(format!("{}/{}.git", place.owner, place.name));
        let full_ref = match &situation.tag {
            Some(tag) => format!("refs/tags/{tag}"),
            None if branch.is_empty() => "refs/heads/main".to_owned(),
            None => format!("refs/heads/{branch}"),
        };
        let snapshot = checkout.snapshot(&directory, &full_ref, remote.as_deref());
        let snapshot = snapshot.await.map_err(failed)?;
        let commit = snapshot.commit.to_string();
        let nothing = "0".repeat(commit.len());
        let on_server = async |name: Option<&str>| match name {
            Some(name) => {
                let known = checkout.on_server(name).await.map_err(failed)?;
                Ok::<_, String>(known.map(|known| known.commit.to_string()))
            }
            None => Ok(None),
        };
        let pushed = on_server(situation.branch.as_deref()).await?;
        let base = on_server(situation.target.as_deref()).await?;
        let default = checkout.default_branch(branch).await.map_err(failed)?;
        let files = tree_files(git, &directory, &snapshot.commit).await;
        let files: Vec<Vec<u8>> = files.map_err(failed)?.into_iter().map(|f| f.path).collect();
        // The one that a push would bring, not the snapshot of the files.
        let head = snapshot.head.unwrap_or(snapshot.commit);
        let head = checkout.about(&head).await.ok().flatten();
        Ok(Self {
            // Git reads `%` in an address as the start of a code.
            server: format!("file://{}", repositories.display()).replace('%', "%25"),
            place,
            default_branch: default.map_or_else(|| "main".to_owned(), |known| known.branch),
            before: pushed.unwrap_or_else(|| nothing.clone()),
            commit,
            base: base.unwrap_or(nothing),
            head: head.unwrap_or_default(),
            changed_tests: changed_tests(&checkout.root, situation),
            affected: affected(&checkout.root, &files, situation),
        })
    }

    fn facts<'a>(
        &'a self,
        workflow: (&'a str, &'a str),
        changed_tests: &'a [&'a str],
    ) -> Facts<'a> {
        let head = &self.head;
        Facts {
            place: Place {
                server: &self.place.server,
                owner: &self.place.owner,
                repository: &self.place.name,
                id: "0",
                default_branch: &self.default_branch,
                actor: "local",
            },
            before: &self.before,
            commit: &self.commit,
            head: Head {
                message: &head.message,
                time: &head.committed_at,
                author_name: &head.author_name,
                author_email: &head.author_email,
            },
            merge_request: Proposed {
                number: 1,
                title: head.message.lines().next().unwrap_or_default(),
                is_draft: false,
                base: &self.base,
                repository: &self.place.full_name,
            },
            changed_tests,
            affected: &self.affected,
            workflow,
            run: ("0", 1),
        }
    }
}

/// Which repository of which server it is, as far as the address says it
/// that the checkout pushes to. Nobody asks that server.
#[derive(Debug, PartialEq, Eq)]
struct Origin {
    server: String,
    owner: String,
    name: String,
    full_name: String,
}

impl Origin {
    fn new(server: String, owner: &str, name: &str) -> Self {
        let clean = |name: &str| {
            let is_fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            let name = name.replace(|c| !is_fine(c), "-");
            let name = name.trim_start_matches(['.', '-']);
            if name.is_empty() { "local" } else { name }.to_owned()
        };
        let (owner, name) = (clean(owner), clean(name));
        Self {
            server,
            full_name: format!("{owner}/{name}"),
            owner,
            name,
        }
    }

    fn unknown(root: &Path) -> Self {
        let name = root.file_name().unwrap_or_default().to_string_lossy();
        Self::new("http://localhost".to_owned(), "local", &name)
    }

    /// Reads an address. A name or password in it is left out.
    fn read(address: &str) -> Option<Self> {
        let (server, path) = if let Ok(url) = Url::parse(address)
            && let Some(host) = url.host_str()
        {
            let web = matches!(url.scheme(), "http" | "https");
            let port = url.port().filter(|_| web);
            let port = port.map(|port| format!(":{port}")).unwrap_or_default();
            let scheme = if web { url.scheme() } else { "https" };
            (format!("{scheme}://{host}{port}"), url.path().to_owned())
        } else {
            // `git@host:owner/name.git`
            let (host, path) = address.split_once(':')?;
            let host = host.rsplit('@').next().filter(|host| !host.contains('/'))?;
            (format!("https://{host}"), path.to_owned())
        };
        let path = path.trim_end_matches('/').trim_end_matches(".git");
        let (before, name) = path.rsplit_once('/')?;
        let owner = before
            .rsplit('/')
            .next()
            .filter(|owner| !owner.is_empty())?;
        Some(Self::new(server, owner, name))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_21_the_repository_is_named_as_on_the_server() {
        let read = |address| {
            let origin = Origin::read(address)?;
            Some(format!("{} {}", origin.server, origin.full_name))
        };
        for (address, expected) in [
            (
                "https://git.example/acme/app.git",
                "https://git.example acme/app",
            ),
            (
                "https://me:secret@git.example/acme/app",
                "https://git.example acme/app",
            ),
            (
                "http://localhost:3000/acme/app/",
                "http://localhost:3000 acme/app",
            ),
            (
                "ssh://git@git.example:2222/acme/app.git",
                "https://git.example acme/app",
            ),
            (
                "git@git.example:acme/app.git",
                "https://git.example acme/app",
            ),
        ] {
            assert_eq!(read(address).as_deref(), Some(expected));
        }
        assert_eq!(read("../app.git"), None);
        let unknown = Origin::unknown(Path::new("/home/me/my app"));
        assert_eq!(unknown.full_name, "local/my-app");
    }

    #[test]
    fn conf_ci_21_the_changed_tests_are_those_that_the_server_finds() {
        let root = tempfile::tempdir().unwrap();
        for directory in ["tests", "checks", ".slath"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        for file in ["tests/a.rs", "checks/b.rs", "main.rs"] {
            std::fs::write(root.path().join(file), "").unwrap();
        }
        let changed = ["main.rs", "tests/a.rs", "tests/gone.rs", "checks/b.rs"];
        let mut situation = Situation::default();
        assert!(changed_tests(root.path(), &situation).is_empty());
        situation.changed = Some(changed.map(str::to_owned).to_vec());
        assert_eq!(changed_tests(root.path(), &situation), ["tests/a.rs"]);
        let own = "[tests]\npaths = [\"checks/**\"]\n";
        std::fs::write(root.path().join(path_classes::FILE), own).unwrap();
        assert_eq!(changed_tests(root.path(), &situation), ["checks/b.rs"]);
    }

    #[test]
    fn conf_ci_15_a_local_run_finds_projects_as_the_server_does() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".slath")).unwrap();
        let write = |file: &str, text: &str| std::fs::write(root.path().join(file), text).unwrap();
        write(
            projects::FILE,
            "[web]\nroot = \"apps/web\"\n[api]\nroot = \"services/api\"\n",
        );
        write(path_classes::FILE, "[manuals]\npaths = [\"docs/**\"]\n");
        let files = ["apps/web/a.ts", "services/api/b.rs", "docs/c.md"];
        let files = files.map(|path| path.as_bytes().to_vec());
        let mut situation = Situation::default();
        let nobody_knows = affected(root.path(), &files, &situation);
        assert_eq!(nobody_knows.projects, ["api", "web"]);
        assert!(nobody_knows.classes.contains(&"manuals".to_owned()));
        assert_eq!(nobody_knows.paths, None);
        situation.changed = Some(vec!["docs/c.md".to_owned(), "apps/web/a.ts".to_owned()]);
        let found = affected(root.path(), &files, &situation);
        assert_eq!(found.projects, ["web"]);
        assert_eq!(found.paths, Some(2));
        assert!(found.classes.contains(&"manuals".to_owned()));
    }

    #[test]
    fn conf_ci_21_secrets_are_only_read_from_a_private_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mode = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(file.path(), mode).unwrap();
        };
        std::fs::write(file.path(), "token=abc=def\nKEY<<END\na\nb\nEND\n").unwrap();
        mode(0o640);
        let why = read_secrets(file.path()).unwrap_err();
        assert!(why.starts_with("others can read it"), "{why}");
        mode(0o600);
        let secrets = read_secrets(file.path()).unwrap();
        assert_eq!(secrets["TOKEN"].expose(), "abc=def");
        assert_eq!(secrets["KEY"].expose(), "a\nb");
        std::fs::write(file.path(), "A=1\nhunter2").unwrap();
        let why = read_secrets(file.path()).unwrap_err();
        assert_eq!(why, "line 2 isn't NAME=VALUE");
    }
}
