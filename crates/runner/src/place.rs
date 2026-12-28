// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Where the steps of a job run: the runner's side of the helper, in a
//! container or on this machine.

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Write};
use std::net::SocketAddr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use slath_runner_protocol::Port;

use crate::engine::Until;
use crate::state::{Files, Pairs};
use crate::wire::{Bytes, Entry, EntryKind, MAX_LINE, Order, Said, receive, send};

/// How long a program has to stop by itself.
const GRACE: Duration = Duration::from_secs(10);

/// How long the helper has for anything but running a program.
const SOON: Duration = Duration::from_secs(120);

const LOOK: Duration = Duration::from_millis(50);

/// How many bytes of a file come from the helper at once.
const PART: u64 = 4 * 1024 * 1024;

/// How many bytes of files go to the helper at once.
const BATCH: usize = 1024 * 1024;
const MOST_ENTRIES: usize = 4096;

pub struct Place {
    talk: Mutex<Talk>,
    /// The variables that the image or the machine sets.
    pub env: Pairs,
}

struct Talk {
    orders: Box<dyn Write + Send>,
    /// With the content if it's a file.
    said: Receiver<(Said, Vec<u8>)>,
    /// The number of the next program.
    next: u32,
}

/// A program and what it runs with.
#[derive(Debug, Clone, Default)]
pub struct Program {
    pub name: String,
    pub arguments: Vec<String>,
    pub env: Pairs,
    pub directory: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Code(i32),
    Signal(i32),
    NotStarted(String),
    TookTooLong,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The container has ended, for example.
    #[error("the place where the steps run is gone")]
    Gone,
    #[error("{0}")]
    Said(String),
}

impl Place {
    /// Takes over the two ends of a helper that is starting. `print` gets
    /// each line that a program prints, in order.
    pub fn new(
        orders: impl Write + Send + 'static,
        answers: impl Read + Send + 'static,
        mut print: impl FnMut(&str) + Send + 'static,
    ) -> Result<Self, Error> {
        let (sender, said) = sync_channel(16);
        thread::spawn(move || {
            let mut answers = BufReader::new(answers);
            while let Ok(Some(message)) = receive(&mut answers) {
                let size = match message {
                    Said::Printed { line, .. } => {
                        print(&line);
                        continue;
                    }
                    Said::File { size, .. } => size,
                    _ => 0,
                };
                let mut content = vec![0; size.min(MAX_LINE)];
                let is_there = size <= MAX_LINE && answers.read_exact(&mut content).is_ok();
                if !is_there || sender.send((message, content)).is_err() {
                    break;
                }
            }
        });
        let Ok((Said::Ready { env }, _)) = said.recv_timeout(SOON) else {
            return Err(Error::Gone);
        };
        let talk = Talk {
            orders: Box::new(orders),
            said,
            next: 0,
        };
        Ok(Self {
            talk: Mutex::new(talk),
            env,
        })
    }

    /// Runs a program to its end, or until it has to stop.
    pub fn run(&self, program: Program, until: Until<'_>) -> Result<Ended, Error> {
        let mut talk = self.talk();
        let id = talk.next;
        talk.next += 1;
        talk.order(&Order::Run {
            id,
            program: program.name,
            arguments: program.arguments,
            env: program.env,
            directory: program.directory,
        })?;
        // Why it was stopped, and when it's enough.
        let mut stopped: Option<(Ended, Instant)> = None;
        loop {
            match talk.said.recv_timeout(LOOK).map(|(said, _)| said) {
                Ok(Said::Ended {
                    id: of,
                    code,
                    signal,
                }) if of == id => {
                    let own = match (code, signal) {
                        (Some(code), _) => Ended::Code(code),
                        (None, signal) => Ended::Signal(signal.unwrap_or(0)),
                    };
                    return Ok(stopped.map_or(own, |(why, _)| why));
                }
                Ok(Said::NotStarted { id: of, why }) if of == id => {
                    return Ok(Ended::NotStarted(why));
                }
                // Nothing else has been asked for.
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Gone),
            }
            if let Some((_, end)) = &stopped {
                if Instant::now() > *end {
                    return Err(Error::Gone);
                }
                continue;
            }
            let why = if until.cancelled.load(Ordering::Relaxed) {
                Ended::Cancelled
            } else if Instant::now() >= until.deadline {
                Ended::TookTooLong
            } else {
                continue;
            };
            let grace_ms = u64::try_from(GRACE.as_millis()).unwrap_or(u64::MAX);
            talk.order(&Order::Stop { id, grace_ms })?;
            stopped = Some((why, Instant::now() + GRACE + SOON));
        }
    }

    pub fn write(&self, path: &str, content: &[u8]) -> Result<(), Error> {
        let order = Order::Write {
            path: path.to_owned(),
            content: Bytes(content.to_vec()),
            is_executable: false,
        };
        match self.ask(&order)? {
            Said::Written => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// Makes the directories that a job works in, as the user who runs its
    /// steps.
    pub fn make_directories(&self, root: &str) -> Result<(), Error> {
        let entry = |name: &str| Entry {
            path: Bytes(name.as_bytes().to_vec()),
            kind: EntryKind::Directory,
        };
        let order = Order::Unpack {
            directory: root.to_owned(),
            is_new: false,
            entries: ["work", "temp", "home"].map(entry).to_vec(),
            size: 0,
        };
        match self.ask(&order)? {
            Said::Written => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// Copies a directory of this machine there, in place of what's there.
    pub fn unpack(&self, from: &Path, to: &str, until: Until<'_>) -> Result<(), Error> {
        self.fill(to, true, |batch| {
            let said = |e: std::io::Error| Error::Said(e.to_string());
            let mut directories = vec![PathBuf::new()];
            while let Some(directory) = directories.pop() {
                for entry in std::fs::read_dir(from.join(&directory)).map_err(said)? {
                    if until.cancelled.load(Ordering::Relaxed) || Instant::now() >= until.deadline {
                        return Err(Error::Said("it was stopped".to_owned()));
                    }
                    let entry = entry.map_err(said)?;
                    let path = directory.join(entry.file_name());
                    // Of the entry itself: a link could lead anywhere.
                    let kind = entry.file_type().map_err(said)?;
                    if kind.is_dir() {
                        batch.add(&path, EntryKind::Directory)?;
                        directories.push(path);
                    } else if kind.is_symlink() {
                        let to = std::fs::read_link(entry.path()).map_err(said)?;
                        batch.link(&path, to.into_os_string().into_vec())?;
                    } else if kind.is_file() {
                        let mut file = File::open(entry.path()).map_err(said)?;
                        let known = file.metadata().map_err(said)?;
                        let is_executable = known.permissions().mode() & 0o100 != 0;
                        batch.file(&path, is_executable, &mut file)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Writes what `with` adds to a directory there, in place of what's
    /// there if it's a new one.
    pub(crate) fn fill<E: From<Error>>(
        &self,
        to: &str,
        is_new: bool,
        with: impl FnOnce(&mut Batch<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut talk = self.talk();
        let mut batch = Batch {
            talk: &mut talk,
            to,
            is_new,
            entries: Vec::new(),
            contents: Vec::new(),
            under_way: 0,
        };
        let done = with(&mut batch).and_then(|()| {
            batch.send()?;
            Ok(batch.wait(0)?)
        });
        if done.is_err() {
            // The answers that are still to come are none for what's asked
            // next.
            while batch.under_way > 0 && batch.wait(0).is_err() {}
        }
        done
    }

    /// The first part of a file, and whether that's all of it. One that's
    /// missing is empty.
    pub fn read(&self, path: &str, most: u64) -> Result<(Vec<u8>, bool), Error> {
        let read = self.read_if_there(path, most)?;
        Ok(read.unwrap_or_else(|| (Vec::new(), true)))
    }

    /// The same, but nothing if it's missing.
    pub fn read_if_there(&self, path: &str, most: u64) -> Result<Option<(Vec<u8>, bool)>, Error> {
        let (path, from) = (path.to_owned(), 0);
        let mut talk = self.talk();
        talk.order(&Order::Read { path, from, most })?;
        match talk.hear()? {
            (Said::File { is_whole, .. }, content) => Ok(Some((content, is_whole))),
            (Said::Missing, _) => Ok(None),
            (other, _) => Err(unexpected(other)),
        }
    }

    /// A file there, to be read from its start to its end. Nothing else can
    /// be done with the place meanwhile.
    pub(crate) fn open<'a>(&'a self, path: &'a str) -> Reading<'a> {
        Reading {
            talk: self.talk(),
            path,
            asked: 0,
            under_way: 0,
            is_whole: false,
            part: Cursor::default(),
        }
    }

    /// Makes a service available at `localhost`, and returns the port.
    pub fn forward(&self, port: Port, to: SocketAddr) -> Result<u16, Error> {
        let (port, is_udp) = (port.published, port.udp);
        match self.ask(&Order::Forward { port, to, is_udp })? {
            Said::Listening { port } => Ok(port),
            other => Err(unexpected(other)),
        }
    }

    fn talk(&self) -> MutexGuard<'_, Talk> {
        self.talk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, order: &Order) -> Result<Said, Error> {
        let mut talk = self.talk();
        talk.order(order)?;
        Ok(talk.hear()?.0)
    }
}

/// A file where the steps run.
pub(crate) struct Reading<'a> {
    talk: MutexGuard<'a, Talk>,
    path: &'a str,
    /// Up to where it has been asked for.
    asked: u64,
    /// How many parts are still to come.
    under_way: usize,
    /// Whether the last part has come.
    is_whole: bool,
    part: Cursor<Vec<u8>>,
}

impl Reading<'_> {
    fn next(&mut self) -> Result<Vec<u8>, Error> {
        // One is read there while another is on its way.
        while self.under_way < 2 {
            let (path, from) = (self.path.to_owned(), self.asked);
            self.talk.order(&Order::Read {
                path,
                from,
                most: PART,
            })?;
            self.asked += PART;
            self.under_way += 1;
        }
        let (said, content) = self.talk.hear()?;
        self.under_way -= 1;
        match said {
            Said::File { is_whole, .. } => {
                self.is_whole = is_whole;
                Ok(content)
            }
            Said::Missing => Err(Error::Said("the file is gone".to_owned())),
            other => Err(unexpected(other)),
        }
    }
}

impl Read for Reading<'_> {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        let is_read = self.part.position() >= self.part.get_ref().len() as u64;
        if is_read && !self.is_whole {
            let part = self.next();
            self.part = Cursor::new(part.map_err(|e| std::io::Error::other(e.to_string()))?);
        }
        self.part.read(to)
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        // The next order needs its own answer.
        while self.under_way > 0 && self.talk.hear().is_ok() {
            self.under_way -= 1;
        }
    }
}

/// What goes to the helper in one message.
pub(crate) struct Batch<'a> {
    talk: &'a mut Talk,
    to: &'a str,
    /// Whether nothing has been sent.
    is_new: bool,
    entries: Vec<Entry>,
    contents: Vec<u8>,
    /// How many messages have no answer yet.
    under_way: usize,
}

impl Batch<'_> {
    pub fn add(&mut self, path: &Path, kind: EntryKind) -> Result<(), Error> {
        let path = Bytes(path.as_os_str().as_bytes().to_vec());
        self.entries.push(Entry { path, kind });
        if self.contents.len() >= BATCH || self.entries.len() >= MOST_ENTRIES {
            self.send()?;
        }
        Ok(())
    }

    pub fn link(&mut self, path: &Path, to: Vec<u8>) -> Result<(), Error> {
        self.add(path, EntryKind::Link { to: Bytes(to) })
    }

    /// A file with all that `from` has.
    pub fn file(
        &mut self,
        path: &Path,
        is_executable: bool,
        from: &mut dyn Read,
    ) -> Result<(), Error> {
        let kind = |size| EntryKind::File {
            size,
            is_executable,
        };
        if self.part(path, kind, from)? {
            return Ok(());
        }
        self.append(path, from)
    }

    /// Adds all that `from` has to a file that's there.
    pub fn append(&mut self, path: &Path, from: &mut dyn Read) -> Result<(), Error> {
        while !self.part(path, |size| EntryKind::More { size }, from)? {}
        Ok(())
    }

    /// Returns whether it was the last part.
    fn part(
        &mut self,
        path: &Path,
        kind: impl FnOnce(usize) -> EntryKind,
        from: &mut dyn Read,
    ) -> Result<bool, Error> {
        let size = from.take(BATCH as u64).read_to_end(&mut self.contents);
        let size = size.map_err(|e| Error::Said(e.to_string()))?;
        self.add(path, kind(size))?;
        Ok(size < BATCH)
    }

    fn send(&mut self) -> Result<(), Error> {
        // The helper writes one while the next is read. Its answers must
        // not pile up, or both sides would wait for each other.
        self.wait(3)?;
        self.talk.order(&Order::Unpack {
            directory: self.to.to_owned(),
            is_new: std::mem::take(&mut self.is_new),
            entries: std::mem::take(&mut self.entries),
            size: self.contents.len(),
        })?;
        let sent = self.talk.orders.write_all(&self.contents);
        let sent = sent.and_then(|()| self.talk.orders.flush());
        sent.map_err(|_| Error::Gone)?;
        self.contents.clear();
        self.under_way += 1;
        Ok(())
    }

    /// Waits until at most so many messages have no answer.
    fn wait(&mut self, most: usize) -> Result<(), Error> {
        while self.under_way > most {
            let Ok((said, _)) = self.talk.hear() else {
                self.under_way = 0;
                return Err(Error::Gone);
            };
            self.under_way -= 1;
            if said != Said::Written {
                return Err(unexpected(said));
            }
        }
        Ok(())
    }
}

impl Drop for Batch<'_> {
    /// After an error, answers may still come. Whoever talks to the helper
    /// next must not take them for its own.
    fn drop(&mut self) {
        while self.under_way > 0 {
            let _ = self.wait(self.under_way - 1);
        }
    }
}

impl Talk {
    fn order(&mut self, order: &Order) -> Result<(), Error> {
        send(&mut self.orders, order).map_err(|_| Error::Gone)
    }

    /// The next answer, with the content if it's a file.
    fn hear(&self) -> Result<(Said, Vec<u8>), Error> {
        self.said.recv_timeout(SOON).map_err(|_| Error::Gone)
    }
}

fn unexpected(said: Said) -> Error {
    match said {
        Said::Failed { why } => Error::Said(why),
        // A step has taken over the helper; nothing it says counts.
        _ => Error::Gone,
    }
}

/// `hashFiles` of a job's workspace.
#[derive(Clone)]
pub struct Workspace<'a> {
    pub place: &'a Place,
    pub path: String,
}

impl Files for Workspace<'_> {
    fn hash(&self, patterns: &[String]) -> Result<String, String> {
        let order = Order::Hash {
            directory: self.path.clone(),
            patterns: patterns.to_vec(),
        };
        match self.place.ask(&order) {
            Ok(Said::Hash { hash }) => Ok(hash),
            Ok(other) => Err(unexpected(other).to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
}
