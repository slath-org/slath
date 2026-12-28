// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What the runner and its helper inside a job say to each other, as lines
//! of JSON.
//!
//! The helper is this same program, started where the steps are to run: as
//! the first process of the job's container, or on the machine itself. So
//! both modes work alike, a container needs no directory of the host, and
//! secrets appear in no command line and in nothing that the engine keeps.
//!
//! The steps run beside the helper and could change what it says. The
//! runner therefore believes it no more than it believes them.

use std::io::{self, BufRead, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The longest line of either side. A file has to fit in, too.
pub const MAX_LINE: usize = 32 * 1024 * 1024;

/// From the runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// Starts a program. It gets these variables and no others.
    Run {
        id: u32,
        program: String,
        arguments: Vec<String>,
        env: Vec<(String, String)>,
        directory: String,
    },
    /// Ends the program and what it has started: first it's asked to stop,
    /// then it's killed.
    Stop { id: u32, grace_ms: u64 },
    Write {
        path: String,
        content: Bytes,
        is_executable: bool,
    },
    /// Writes what `entries` describe into a directory, in this order. So
    /// many bytes come after the message: the contents of all its files,
    /// one after the other, since as text they'd take much longer.
    Unpack {
        directory: String,
        /// Removes what's in the directory first.
        is_new: bool,
        entries: Vec<Entry>,
        size: usize,
    },
    /// Asks for a file, or a part of it.
    Read { path: String, from: u64, most: u64 },
    /// Makes a port of a service available at `localhost`; any free one if
    /// it doesn't say which.
    Forward {
        port: Option<u16>,
        to: std::net::SocketAddr,
        is_udp: bool,
    },
    /// Asks for one hash of all files that patterns name.
    Hash {
        directory: String,
        patterns: Vec<String>,
    },
    /// Ends everything that runs, and the helper.
    End,
}

/// From the helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Said {
    /// It can work now. Then come its variables.
    Ready { env: Vec<(String, String)> },
    /// A line that a program has printed.
    Printed { id: u32, line: String },
    /// A program has ended: with a code, or by a signal.
    Ended {
        id: u32,
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// A program couldn't be started.
    NotStarted { id: u32, why: String },
    /// The answer to a `Write` or an `Unpack`.
    Written,
    /// The answer to a `Read`. So many bytes come after the message, and
    /// it says whether those are the last ones.
    File { size: usize, is_whole: bool },
    /// The answer to a `Read` if there's no such file.
    Missing,
    /// The answer to a `Forward`: where the service is now.
    Listening { port: u16 },
    /// The answer to a `Hash`; empty if there's no such file.
    Hash { hash: String },
    /// An order other than `Run` or `Stop` that didn't work.
    Failed { why: String },
}

/// Something in a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its path there. Git takes names that aren't UTF-8.
    pub path: Bytes,
    pub kind: EntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Directory,
    File {
        size: usize,
        is_executable: bool,
    },
    /// More of the file that came last.
    More {
        size: usize,
    },
    Link {
        to: Bytes,
    },
}

/// Any bytes, as Base64.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let bytes = STANDARD.decode(text).map_err(serde::de::Error::custom)?;
        Ok(Self(bytes))
    }
}

/// Writes one message.
pub fn send(to: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)?;
    to.flush()
}

/// The next message, or nothing at the end.
pub fn receive<T: DeserializeOwned>(from: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    let limit = MAX_LINE as u64 + 1;
    io::Read::take(&mut *from, limit).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        let why = "a message is too long or was cut off";
        return Err(io::Error::new(io::ErrorKind::InvalidData, why));
    }
    Ok(Some(serde_json::from_slice(&line)?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn messages_come_one_after_the_other() {
        let mut sent = Vec::new();
        let first = Order::Stop { id: 1, grace_ms: 2 };
        let content = Bytes(vec![0, 255, b'\n']);
        let second = Order::Write {
            path: "a\nb".to_owned(),
            content,
            is_executable: false,
        };
        send(&mut sent, &first).unwrap();
        send(&mut sent, &second).unwrap();
        let mut from = sent.as_slice();
        assert_eq!(receive(&mut from).unwrap(), Some(first));
        assert_eq!(receive(&mut from).unwrap(), Some(second));
        assert_eq!(receive::<Order>(&mut from).unwrap(), None);
    }

    #[test]
    fn a_message_that_is_cut_off_or_too_long_is_an_error() {
        assert!(receive::<Order>(&mut &b"\"end\""[..]).is_err());
        assert!(receive::<Order>(&mut &b"\"other\"\n"[..]).is_err());
        let long = io::Read::take(io::repeat(b' '), MAX_LINE as u64 * 2);
        assert!(receive::<Order>(&mut io::BufReader::new(long)).is_err());
    }
}
