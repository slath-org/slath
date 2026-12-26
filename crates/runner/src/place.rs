// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Where the steps of a job run: the runner's side of the helper, in a
//! container or on this machine.

use std::io::{BufReader, Read, Write};
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::engine::Until;
use crate::state::{Files, Pairs};
use crate::wire::{Bytes, Order, Said, receive, send};

/// How long a program has to stop by itself.
const GRACE: Duration = Duration::from_secs(10);

/// How long the helper has for anything but running a program.
const SOON: Duration = Duration::from_secs(120);

const LOOK: Duration = Duration::from_millis(50);

pub struct Place {
    talk: Mutex<Talk>,
    /// The variables that the image or the machine sets.
    pub env: Pairs,
}

struct Talk {
    orders: Box<dyn Write + Send>,
    said: Receiver<Said>,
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
                match message {
                    Said::Printed { line, .. } => print(&line),
                    other => {
                        if sender.send(other).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let Ok(Said::Ready { env }) = said.recv_timeout(SOON) else {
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
            match talk.said.recv_timeout(LOOK) {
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

    /// The first part of a file, and whether that's all of it.
    pub fn read(&self, path: &str, most: u64) -> Result<(Vec<u8>, bool), Error> {
        let path = path.to_owned();
        match self.ask(&Order::Read { path, most })? {
            Said::File { content, is_whole } => Ok((content.0, is_whole)),
            other => Err(unexpected(other)),
        }
    }

    /// Makes a service available at `localhost`, and returns the port.
    pub fn forward(&self, port: Option<u16>, to: SocketAddr) -> Result<u16, Error> {
        match self.ask(&Order::Forward { port, to })? {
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
        talk.said.recv_timeout(SOON).map_err(|_| Error::Gone)
    }
}

impl Talk {
    fn order(&mut self, order: &Order) -> Result<(), Error> {
        send(&mut self.orders, order).map_err(|_| Error::Gone)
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
