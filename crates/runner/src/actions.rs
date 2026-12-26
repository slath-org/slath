// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Actions of repositories: what their `action.yml` says is run like the
//! steps of the job.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::time::Instant;

use slath_runner_protocol::report::JobResult;
use slath_runner_protocol::{
    Action, FindActions, FoundAction, MAX_ACTIONS, Source, Step, Variable, WantedAction,
};
use slath_workflow::action::{self, FILES, Runs, within};
use slath_workflow::{Options, Problem};

use crate::cache::Wish;
use crate::place::{Ended, Program};
use crate::state::{Left, Pairs};
use crate::steps::{Around, Done, Running, State, Stopped, This, lock, set, set_about};

/// How deep actions may use each other, as on GitHub.
const MOST_LEVELS: usize = 10;

/// The largest `action.yml`.
const MOST_BYTES: u64 = 512 * 1024;

/// An action that's there to be run.
pub(crate) struct Found {
    /// Where the files of its repository are.
    top: String,
    /// Its directory in there.
    path: String,
    /// What `github` says about it to its steps.
    about: Pairs,
    action: action::Action,
}

/// What's left for the time after the last step.
pub(crate) enum Post {
    Program(Box<PostProgram>),
    /// Something to save if the job went well.
    Cache(Wish),
}

/// A program that an action runs after the job.
pub(crate) struct PostProgram {
    /// The action.
    name: String,
    condition: Option<String>,
    inputs: Pairs,
    about: Pairs,
    /// The variables that only the step of the action sees.
    own: Pairs,
    saved: Pairs,
    program: String,
    version: u32,
}

impl Found {
    fn directory(&self) -> String {
        match self.path.as_str() {
            "" => self.top.clone(),
            path => format!("{}/{path}", self.top),
        }
    }

    /// Where a program is that the action names.
    fn program(&self, name: &str) -> Result<String, Stopped> {
        let path = within(&self.path, name);
        let path =
            path.ok_or_else(|| Stopped::why(format!("`{name}` isn't in its repository.")))?;
        Ok(format!("{}/{path}", self.top))
    }
}

impl Running<'_> {
    /// Fetches the actions of other repositories that the job names, and
    /// those that they name. So the job doesn't start if one is missing.
    pub(crate) fn fetch_actions(&mut self, steps: &[Step]) -> Result<(), Stopped> {
        let remote = |step: &Step| match &step.action {
            Action::Use { action, .. } if matches!(action, Source::Remote { .. }) => {
                Some(action.clone())
            }
            _ => None,
        };
        let mut wanted: Vec<Source> = steps.iter().filter_map(remote).collect();
        let mut seen = HashSet::new();
        // One round for each level, so that the server is asked only once
        // for all actions that are known by then.
        while !wanted.is_empty() {
            wanted.retain(|source| seen.insert(source.clone()));
            self.locate(&wanted)?;
            for source in std::mem::take(&mut wanted) {
                let found = self.find(&source).map_err(|e| e.of(&source))?;
                if let Runs::Steps(steps) = &found.action.runs {
                    let steps = steps.iter().map(Step::from);
                    wanted.extend(steps.filter_map(|step| remote(&step)));
                }
            }
        }
        Ok(())
    }

    /// Asks the server where the repositories of actions are.
    fn locate(&mut self, sources: &[Source]) -> Result<(), Stopped> {
        let mut actions: Vec<WantedAction> = Vec::new();
        for source in sources {
            if let Source::Remote {
                repository, commit, ..
            } = source
            {
                let wanted = WantedAction {
                    repository: repository.clone(),
                    commit: commit.clone(),
                };
                if !self.places.contains_key(&wanted) && !actions.contains(&wanted) {
                    actions.push(wanted);
                }
            }
        }
        while !actions.is_empty() {
            let rest = actions.split_off(actions.len().min(MAX_ACTIONS));
            let find = FindActions { actions };
            let mover = self.mover(None)?;
            let found = mover.retry(|| Ok(mover.server.find_actions(mover.task, &find)?))?;
            if found.len() != find.actions.len() {
                return Err(Stopped::why("The server's answer isn't complete."));
            }
            self.places.extend(find.actions.into_iter().zip(found));
            actions = rest;
        }
        Ok(())
    }

    /// Reads what an action does, and fetches it if it isn't there.
    fn find(&mut self, source: &Source) -> Result<Found, Stopped> {
        let (top, path, of) = match source {
            Source::BuiltIn(_) => return Err(Stopped::why("It isn't in a repository.")),
            Source::Local(path) => (self.directory("work"), path, None),
            Source::Remote {
                repository,
                path,
                commit,
            } => {
                let top = self.fetch(source, (repository, commit))?;
                (top, path, Some((repository, commit)))
            }
        };
        let mut found = Found {
            top,
            path: path.clone(),
            about: Vec::new(),
            action: action::Action {
                name: None,
                inputs: Vec::new(),
                outputs: Vec::new(),
                runs: Runs::Steps(Vec::new()),
            },
        };
        let mut about = vec![("action_path", found.directory())];
        if let Some((repository, commit)) = of {
            about.push(("action_repository", repository.clone()));
            about.push(("action_ref", commit.clone()));
        }
        let about = about
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value));
        found.about = about.collect();
        found.action = self.read(&found.directory(), of.is_none())?;
        Ok(found)
    }

    /// Where the files of an action's repository are, at a commit.
    fn fetch(&mut self, of: &Source, (name, commit): (&str, &str)) -> Result<String, Stopped> {
        let wanted = WantedAction {
            repository: name.to_owned(),
            commit: commit.to_owned(),
        };
        if !self.places.contains_key(&wanted) {
            self.locate(std::slice::from_ref(of))?;
        }
        let repository = match self.places.get(&wanted) {
            Some(FoundAction::Repository(repository)) => repository.clone(),
            Some(FoundAction::Problem(why)) => return Err(Stopped::why(why.clone())),
            None => return Err(Stopped::why("The server doesn't know where it is.")),
        };
        let key = (repository.clone(), commit.to_owned());
        if let Some(there) = self.fetched.get(&key) {
            return Ok(there.clone());
        }
        let start = Instant::now();
        let until = self.until(None);
        let token = &self.work.task.token;
        let files = self.work.git.files(&repository, commit, token, until)?;
        // Not in the workspace, where a checkout would remove them.
        let to = self.directory(&format!("actions/{}", self.fetched.len()));
        self.work.place.unpack(files.path(), &to, until)?;
        let took = start.elapsed().as_secs_f64();
        let short = commit.get(..12).unwrap_or(commit);
        let from = if repository == name {
            String::new()
        } else {
            format!(" from {repository}")
        };
        let line = format!("Fetched the action {name}{from} at {short} in {took:.1} s");
        lock(self.work.log).say(&line);
        self.fetched.insert(key, to.clone());
        Ok(to)
    }

    /// Reads an `action.yml` as the job sees it: on this machine, a link in
    /// a repository could lead to any file.
    fn read(&self, directory: &str, is_local: bool) -> Result<action::Action, Stopped> {
        for name in FILES {
            let path = format!("{directory}/{name}");
            let Some(content) = self.work.place.read_if_there(&path, MOST_BYTES)? else {
                continue;
            };
            let (content, is_whole) = content;
            if !is_whole {
                let why = format!("Its `{name}` has more than {MOST_BYTES} bytes.");
                return Err(Stopped::why(why));
            }
            let text = String::from_utf8(content);
            let text = text.map_err(|_| Stopped::why(format!("Its `{name}` isn't UTF-8.")))?;
            let options = Options {
                script_inputs: self.work.task.script_inputs.clone(),
            };
            return action::parse(&text, &options)
                .map_err(|problems| Stopped::why(listed(name, &problems)));
        }
        let hint = if is_local {
            " The job needs `actions/checkout` before it."
        } else {
            ""
        };
        Err(Stopped::why(format!("It has no `action.yml`.{hint}")))
    }

    /// Runs an action of a repository.
    pub(crate) fn action(
        &mut self,
        source: &Source,
        this: &This<'_>,
        state: &State<'_>,
    ) -> Result<Done, Stopped> {
        self.start_group(state, this);
        let found = self.find(source)?;
        let (inputs, unknown) = state
            .inputs(&found.action, &this.prepared.with)
            .map_err(Stopped::why)?;
        for name in unknown {
            let line = format!("##[warning]The action has no input `{name}`.");
            lock(self.work.log).say(&line);
        }
        match &found.action.runs {
            Runs::Steps(steps) => {
                let steps: Vec<_> = steps.iter().map(Step::from).collect();
                self.steps_of_action(&found, &steps, &inputs, this, state)
            }
            Runs::Node {
                version,
                main,
                post,
            } => {
                let program = found.program(main)?;
                let mut env = self.env_of(this, state);
                set_about(&mut env, &found.about);
                if let Some(post) = post {
                    // It also runs if the step fails: something may be left.
                    let post = PostProgram {
                        name: source.to_string(),
                        condition: post.condition.as_ref().map(|c| c.source.clone()),
                        inputs: inputs.clone(),
                        about: found.about.clone(),
                        own: this.prepared.own.clone(),
                        saved: Vec::new(),
                        program: found.program(&post.program)?,
                        version: *version,
                    };
                    self.posts.push(Post::Program(Box::new(post)));
                }
                let (ended, left) = self.node((&program, *version), env, &inputs, this.limit)?;
                let kept = self.posts.last_mut();
                if let (Some(_), Some(Post::Program(kept)), Ok(left)) = (post, kept, &left) {
                    kept.saved.clone_from(&left.saved);
                }
                Ok((Some(ended), left))
            }
        }
    }

    fn steps_of_action(
        &mut self,
        found: &Found,
        steps: &[Step],
        inputs: &Pairs,
        this: &This<'_>,
        state: &State<'_>,
    ) -> Result<Done, Stopped> {
        if this.level >= MOST_LEVELS {
            let why = format!("Actions use each other more than {MOST_LEVELS} levels deep.");
            return Err(Stopped::why(why));
        }
        let mut inner = state.of_action(inputs, found.about.clone(), &this.prepared);
        let around = Around {
            limit: this.limit,
            level: this.level + 1,
        };
        let mut left = self.steps(steps, &mut inner, Some(around))?;
        let outputs = found.action.outputs.iter().map(|(name, value)| Variable {
            name: name.clone(),
            value: value.source().to_owned(),
        });
        let outputs = inner.outputs(&outputs.collect::<Vec<_>>());
        let is_late = this.limit.is_some_and(|limit| Instant::now() >= limit);
        let ended = match inner.result() {
            JobResult::Cancelled => Some(Ended::Cancelled),
            _ if is_late => Some(Ended::TookTooLong),
            JobResult::Success => Some(Ended::Code(0)),
            // The step that failed has said why.
            JobResult::Failure | JobResult::Error => None,
        };
        let left = outputs.map(|outputs| {
            left.outputs = outputs;
            left
        });
        Ok((ended, left))
    }

    /// Runs a program of an action with the job's Node.js.
    fn node(
        &mut self,
        (program, version): (&str, u32),
        mut env: Pairs,
        inputs: &Pairs,
        limit: Option<Instant>,
    ) -> Result<(Ended, Result<Left, String>), Stopped> {
        for (name, value) in inputs {
            let name = name.replace(' ', "_").to_uppercase();
            set(&mut env, &format!("INPUT_{name}"), value);
        }
        let files = self.files(&mut env)?;
        let mut node = Program {
            name: "node".to_owned(),
            arguments: vec![program.to_owned()],
            env,
            directory: self.directory("work"),
        };
        let mut ended = self.run(node.clone(), limit)?;
        match &mut ended {
            Ended::NotStarted(why) => {
                *why = format!(
                    "The action needs Node.js, and the job has no `node`: {why}. \
                     Use an image that has it, or install it in a step before."
                );
            }
            Ended::Code(code) if *code != 0 => {
                // An old Node.js is a common reason, and hard to see.
                let check = format!(
                    "if (parseInt(process.versions.node) < {version}) console.log('The action \
                     is written for Node.js {version}, and the job has ' + process.version + '.')"
                );
                node.arguments = vec!["-e".to_owned(), check];
                self.run(node, limit)?;
            }
            _ => {}
        }
        Ok((ended, self.left(files)?))
    }

    fn save_after_the_job(&self, wish: &Wish) -> Result<(), Stopped> {
        for line in ["##[group]After the job: actions/cache", "##[endgroup]"] {
            lock(self.work.log).say(line);
        }
        let line = match self.cache_mover(None)?.save(wish) {
            Ok(line) => line,
            Err(Stopped::Gone) => return Err(Stopped::Gone),
            // The job itself is done.
            Err(Stopped::Step(_)) => "##[warning]There was no time to save the cache.".to_owned(),
        };
        lock(self.work.log).say(&line);
        Ok(())
    }

    /// Runs what actions have left for the time after the last step, the
    /// latest first.
    pub(crate) fn after_the_job(&mut self, state: &mut State<'_>) -> Result<(), Stopped> {
        while let Some(post) = self.posts.pop() {
            if self.is_stopped() {
                state.cancel();
            }
            if self.work.stop.is_given_up() {
                break;
            }
            let post = match post {
                Post::Program(post) => *post,
                Post::Cache(wish) => {
                    // What a job leaves that failed may be incomplete.
                    if state.result() == JobResult::Success {
                        self.save_after_the_job(&wish)?;
                    }
                    continue;
                }
            };
            let ended =
                match state.after_the_job(post.condition.as_deref(), &post.inputs, &post.own) {
                    Ok(None) => continue,
                    Err(why) => Ended::NotStarted(why),
                    Ok(Some(prepared)) => {
                        {
                            let mut log = lock(self.work.log);
                            log.say(&format!("##[group]After the job: {}", post.name));
                            log.say("##[endgroup]");
                        }
                        let mut env = self.env_with(&prepared, state);
                        set_about(&mut env, &post.about);
                        for (name, value) in &post.saved {
                            set(&mut env, &format!("STATE_{name}"), value);
                        }
                        let program = (post.program.as_str(), post.version);
                        self.node(program, env, &post.inputs, None)?.0
                    }
                };
            let started = Instant::now();
            let why = self.why(&ended, started, None);
            if ended == Ended::Cancelled {
                state.cancel();
            } else if ended != Ended::Code(0) {
                state.fail();
                self.failed_after.get_or_insert(post.name);
            }
            if let Some(why) = why {
                lock(self.work.log).error(&why);
            }
        }
        Ok(())
    }
}

/// The problems of a file, as many as somebody reads.
fn listed(name: &str, problems: &[Problem]) -> String {
    let mut text = format!("Its `{name}` can't be used:");
    for problem in problems.iter().take(10) {
        let _ = write!(text, "\n{name}:{}: {}", problem.at.line, problem.message);
    }
    text
}
