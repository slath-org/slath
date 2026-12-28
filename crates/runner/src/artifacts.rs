// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `actions/upload-artifact` and `actions/download-artifact`, which are
//! parts of the runner. The files never touch this machine's disk: they go
//! through it between the server and the place where the steps run.

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use slath_runner_protocol::{Artifact, Upload, problem_with_name};

use crate::client;
use crate::engine::Until;
use crate::hash::matches_name;
use crate::pack::{Order, Packed, answer};
use crate::place::{self, Ended, Place, Program, Reading};
use crate::state::Pairs;
use crate::steps::Stopped;
use crate::store::Store;

/// The longest pause after the server couldn't be reached.
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

/// The most that the program says about what it has packed.
const MOST_SAID: u64 = 1024 * 1024;

/// What a step needs to move files.
pub(crate) struct Mover<'a> {
    pub store: &'a dyn Store,
    pub task: &'a str,
    pub place: &'a Place,
    /// This program where the steps run.
    pub helper: &'a str,
    /// The directories of the job: `work`, `temp`, and `home` are in it.
    pub root: &'a str,
    pub until: Until<'a>,
    /// How long to wait for a server that's away.
    pub patience: Duration,
}

pub(crate) fn input<'a>(with: &'a Pairs, name: &str) -> Option<&'a str> {
    let found = with.iter().find(|(known, _)| known == name);
    let value = found.map(|(_, value)| value.trim());
    value.filter(|value| !value.is_empty())
}

pub(crate) fn is_on(with: &Pairs, name: &str) -> Result<bool, Stopped> {
    match input(with, name).map(str::to_ascii_lowercase).as_deref() {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(Stopped::why(format!("`{name}` must be `true` or `false`."))),
    }
}

/// So many bytes, for people.
pub(crate) fn size(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mib = bytes as f64 / (1024.0 * 1024.0);
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else if mib < 1.0 {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{mib:.1} MiB")
    }
}

pub(crate) fn files(count: usize) -> String {
    match count {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    }
}

impl Mover<'_> {
    /// Uploads what a step asks for. Returns its outputs without the
    /// address, and a line for the log.
    pub fn upload(&self, with: &Pairs) -> Result<(Pairs, String), Stopped> {
        let name = input(with, "name").unwrap_or("artifact");
        if let Some(why) = problem_with_name(name) {
            return Err(Stopped::why(why));
        }
        let patterns = input(with, "path");
        let patterns = patterns.ok_or_else(|| Stopped::why("It needs a `path`."))?;
        let days = match input(with, "retention-days").map(str::parse) {
            // On GitHub, this is what the repository says.
            None | Some(Ok(0)) => None,
            Some(Ok(days)) => Some(days),
            Some(Err(_)) => return Err(Stopped::why("`retention-days` must be a number.")),
        };
        let if_none = input(with, "if-no-files-found").unwrap_or("warn");
        if !["warn", "error", "ignore"].contains(&if_none) {
            let why = "`if-no-files-found` must be `warn`, `error`, or `ignore`.";
            return Err(Stopped::why(why));
        }
        let overwrite = is_on(with, "overwrite")?;
        let with_hidden = is_on(with, "include-hidden-files")?;

        let start = Instant::now();
        let archive = format!("{}/temp/artifact.zip", self.root);
        let packed = self.order(&Order::Pack {
            directory: format!("{}/work", self.root),
            patterns: self.without_home(patterns),
            with_hidden,
            archive: archive.clone(),
        })?;
        if packed.count == 0 {
            let mut why = "There are no files to upload.".to_owned();
            if !with_hidden {
                why += " Those whose name starts with a dot need `include-hidden-files: true`.";
            }
            return match if_none {
                "error" => Err(Stopped::why(why)),
                "ignore" => Ok((Pairs::new(), why)),
                _ => Ok((Pairs::new(), format!("##[warning]{why}"))),
            };
        }
        let upload = Upload {
            name: name.to_owned(),
            file: packed.file.clone(),
            sha256: packed.sha256.clone(),
            days,
            overwrite,
        };
        let kept = self.send(&packed, |content| {
            self.store.upload(self.task, &upload, packed.size, content)
        });
        if packed.file.is_none() {
            // The next one needs the room.
            self.place.write(&archive, b"")?;
        }
        let kept = kept?;
        let line = format!(
            "Uploaded `{name}`: {}, {}, in {:.1} s",
            files(packed.count),
            size(packed.size),
            start.elapsed().as_secs_f64()
        );
        let outputs = [("artifact-id", kept.id), ("artifact-digest", kept.sha256)];
        let outputs = outputs.map(|(name, value)| (name.to_owned(), value));
        Ok((outputs.into(), line))
    }

    /// Downloads what a step asks for, from its own run. Returns its
    /// outputs, and lines for the log.
    pub fn download(&self, with: &Pairs) -> Result<(Pairs, Vec<String>), Stopped> {
        let is_merged = is_on(with, "merge-multiple")?;
        let (name, pattern) = (input(with, "name"), input(with, "pattern"));
        if pattern.is_some_and(|text| text.contains(['[', '{', '(']) || text.starts_with('!')) {
            let why = "In `pattern`, only `*` and `?` stand for something else.";
            return Err(Stopped::why(why));
        }
        let to = match self.without_home(input(with, "path").unwrap_or_default()) {
            path if path.starts_with('/') => path,
            path => format!("{}/work/{path}", self.root),
        };
        let to = to.trim_end_matches('/').to_owned();
        let all = self.retry(|| Ok(self.store.artifacts(self.task)?))?;
        let is_asked = |artifact: &Artifact| match (name, pattern) {
            (Some(name), _) => artifact.name == name,
            (None, Some(pattern)) => matches_name(pattern, &artifact.name),
            (None, None) => true,
        };
        let known: Vec<String> = all.iter().map(|a| format!("`{}`", a.name)).collect();
        let asked: Vec<Artifact> = all.into_iter().filter(is_asked).collect();
        if let (Some(name), true) = (name, asked.is_empty()) {
            let known = match known.is_empty() {
                true => "It has none so far. The job may need `needs`.".to_owned(),
                false => format!("It has {}.", known.join(", ")),
            };
            let why = format!("This run has no artifact `{name}`. {known}");
            return Err(Stopped::why(why));
        }
        let mut lines = Vec::new();
        for artifact in &asked {
            let start = Instant::now();
            // The server checks names, too. This one becomes a directory.
            if let Some(why) = problem_with_name(&artifact.name) {
                return Err(Stopped::why(why));
            }
            let to = match name.is_some() || is_merged {
                true => to.clone(),
                false => format!("{to}/{}", artifact.name),
            };
            let count = self.fetch(artifact, &to)?;
            lines.push(format!(
                "Downloaded `{}`: {}, {}, in {:.1} s",
                artifact.name,
                files(count),
                size(artifact.size),
                start.elapsed().as_secs_f64()
            ));
        }
        if asked.is_empty() {
            lines.push("This run has no such artifacts.".to_owned());
        }
        Ok((vec![("download-path".to_owned(), to)], lines))
    }

    /// Puts one artifact into a directory. Returns how many files it has.
    fn fetch(&self, artifact: &Artifact, to: &str) -> Result<usize, Stopped> {
        let archive = format!("{}/temp/artifact.zip", self.root);
        let path = match &artifact.file {
            Some(file) => match problem_with_name(file) {
                Some(why) => return Err(Stopped::why(why)),
                None => format!("{to}/{file}"),
            },
            None => archive.clone(),
        };
        self.receive(&path, &artifact.sha256, || {
            self.store.download(self.task, &artifact.id)
        })?;
        if artifact.file.is_some() {
            return Ok(1);
        }
        let unpacked = self.order(&Order::Unpack {
            archive: archive.clone(),
            directory: to.to_owned(),
        })?;
        self.place.write(&archive, b"")?;
        Ok(unpacked.count)
    }

    /// Sends the file that was packed.
    pub fn send<T>(
        &self,
        packed: &Packed,
        send: impl Fn(&mut dyn Read) -> Result<T, client::Error>,
    ) -> Result<T, Stopped> {
        self.retry(|| {
            let mut content = Content {
                mover: self,
                from: self.place.open(&packed.path),
            };
            Ok(send(&mut content)?)
        })
    }

    /// Writes what the server sends to a file, and checks its hash.
    pub fn receive<R: Read>(
        &self,
        path: &str,
        sha256: &str,
        fetch: impl Fn() -> Result<R, client::Error>,
    ) -> Result<(), Stopped> {
        self.retry(|| {
            let mut arriving = Arriving {
                mover: self,
                from: fetch()?,
                hash: Sha256::new(),
                trouble: None,
            };
            self.place.write(path, b"")?;
            // The path is a full one.
            let written = self.place.fill("/", false, |batch| {
                batch.append(Path::new(path), &mut arriving)
            });
            if let Some(trouble) = arriving.trouble {
                return Err(trouble);
            }
            written?;
            let hash = arriving.hash.finalize();
            let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
            if hash == sha256 {
                Ok(())
            } else {
                Err(client::Error::Unreachable("the file is incomplete".to_owned()).into())
            }
        })
    }

    /// `~` is the home directory of the job.
    pub fn without_home(&self, paths: &str) -> String {
        let lines = paths.lines().map(|line| {
            let line = line.trim();
            let (not, path) = match line.strip_prefix('!') {
                Some(path) => ("!", path.trim_start()),
                None => ("", line),
            };
            match path.strip_prefix('~') {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                    format!("{not}{}/home{rest}", self.root)
                }
                _ => line.to_owned(),
            }
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Has this program do something as the user who runs the steps.
    pub fn order(&self, order: &Order) -> Result<Packed, Stopped> {
        let path = format!("{}/temp/files.json", self.root);
        let text = serde_json::to_vec(order).map_err(|e| Stopped::why(e.to_string()))?;
        self.place.write(&path, &text)?;
        let program = Program {
            name: self.helper.to_owned(),
            arguments: vec!["files".to_owned(), path.clone()],
            env: Pairs::new(),
            directory: format!("{}/work", self.root),
        };
        match self.place.run(program, self.until)? {
            Ended::Code(0) => {}
            Ended::Code(_) => return Err(Stopped::why("The files can't be read or written.")),
            other => return Err(Stopped::Step(other)),
        }
        let (said, _) = self.place.read(&answer(&path), MOST_SAID)?;
        let done: Result<Packed, String> =
            serde_json::from_slice(&said).map_err(|e| Stopped::why(e.to_string()))?;
        done.map_err(Stopped::why)
    }

    fn check(&self) -> Result<(), Stopped> {
        if self.until.cancelled.load(Ordering::Relaxed) {
            Err(Stopped::Step(Ended::Cancelled))
        } else if Instant::now() >= self.until.deadline {
            Err(Stopped::Step(Ended::TookTooLong))
        } else {
            Ok(())
        }
    }

    /// Tries it again as long as the server is away, until the step has to
    /// stop.
    pub fn retry<T>(&self, what: impl Fn() -> Result<T, Trouble>) -> Result<T, Stopped> {
        let start = Instant::now();
        let mut pause = Duration::from_secs(1);
        loop {
            // A transfer that was interrupted since the step has to stop
            // looks as if the server were away.
            let tried = what();
            let e = match tried {
                Ok(done) => return Ok(done),
                Err(Trouble::Stopped(why)) => return Err(why),
                Err(Trouble::Server(e)) => e,
            };
            self.check()?;
            if !e.may_pass() || start.elapsed() >= self.patience {
                return Err(Stopped::why(e.to_string()));
            }
            tracing::warn!(task = self.task, "a file has to wait: {e}");
            let next = Instant::now() + pause;
            while Instant::now() < next {
                self.check()?;
                thread::sleep(Duration::from_millis(100));
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }
}

pub(crate) enum Trouble {
    Server(client::Error),
    Stopped(Stopped),
}

impl From<client::Error> for Trouble {
    fn from(e: client::Error) -> Self {
        Self::Server(e)
    }
}

impl From<Stopped> for Trouble {
    fn from(why: Stopped) -> Self {
        Self::Stopped(why)
    }
}

impl From<place::Error> for Trouble {
    fn from(e: place::Error) -> Self {
        Self::Stopped(e.into())
    }
}

/// What the server sends, with the hash of what has come.
struct Arriving<'a, R> {
    mover: &'a Mover<'a>,
    from: R,
    hash: Sha256,
    /// Why there's no more.
    trouble: Option<Trouble>,
}

impl<R: Read> Read for Arriving<'_, R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let trouble = match self.mover.check() {
            Err(why) => why.into(),
            Ok(()) => match self.from.read(to) {
                Ok(count) => {
                    self.hash.update(&to[..count]);
                    return Ok(count);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                Err(e) => client::Error::Unreachable(e.to_string()).into(),
            },
        };
        self.trouble = Some(trouble);
        Err(io::Error::other("there's no more"))
    }
}

/// A file where the steps run, as long as the step may go on.
struct Content<'a> {
    mover: &'a Mover<'a>,
    from: Reading<'a>,
}

impl Read for Content<'_> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.mover.check().is_err() {
            return Err(io::Error::other("the step was stopped"));
        }
        self.from.read(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_for_people() {
        for (bytes, expected) in [
            (0, "0 bytes"),
            (1023, "1023 bytes"),
            (1024, "1 KiB"),
            (3 * 1024 * 1024 / 2, "1.5 MiB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }
}
