// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The helper that runs where a job's steps run. [`crate::wire`] says what
//! it's told and what it answers.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal};

use crate::datagrams;
use crate::hash::hash_files;
use crate::wire::{Entry, EntryKind, MAX_LINE, Order, Said, receive, send};

/// A longer line is cut in pieces.
const MAX_PRINTED: usize = 1024 * 1024;

/// How long the output of a program that has ended may still take. What it
/// has left running can hold its output open for good.
const LATE_OUTPUT: Duration = Duration::from_millis(300);

/// How often it looks whether something has ended.
const LOOK: Duration = Duration::from_millis(20);

type Shared<T> = Arc<Mutex<T>>;

/// Works on the orders until the last one, or until they stop coming since
/// the runner is gone. Then it ends everything that it has started.
pub fn work(orders: impl Read, answers: impl Write + Send + 'static) -> io::Result<()> {
    // What a program leaves running becomes a child of this process, not of
    // the machine's first one, so that it can be found. In a container this
    // is the first one.
    #[cfg(target_os = "linux")]
    let _ = rustix::process::set_child_subreaper(Some(rustix::process::getpid()));
    let answers: Shared<_> = Arc::new(Mutex::new(answers));
    let running: Shared<HashMap<u32, Pid>> = Shared::default();
    say(
        &answers,
        &Said::Ready {
            env: std::env::vars_os().filter_map(text).collect(),
        },
    )?;
    let mut orders = BufReader::new(orders);
    let result = loop {
        let order = match receive::<Order>(&mut orders) {
            Ok(Some(order)) => order,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        };
        let answer = match order {
            Order::Run {
                id,
                program,
                arguments,
                env,
                directory,
            } => {
                let mut command = Command::new(program);
                command.args(arguments).env_clear().envs(env);
                command.current_dir(directory);
                reap(&running);
                match start(id, command, &answers, &running) {
                    Ok(()) => continue,
                    Err(e) => Said::NotStarted {
                        id,
                        why: match e.kind() {
                            // There's a limit for each job.
                            io::ErrorKind::WouldBlock => {
                                "too many processes are still running".to_owned()
                            }
                            _ => e.to_string(),
                        },
                    },
                }
            }
            Order::Stop { id, grace_ms } => {
                let group = lock(&running).get(&id).copied();
                if let Some(group) = group {
                    let running = running.clone();
                    let grace = Duration::from_millis(grace_ms);
                    if spawn(move || stop(id, group, grace, &running)).is_err() {
                        let _ = rustix::process::kill_process_group(group, Signal::KILL);
                    }
                }
                continue;
            }
            Order::Unpack {
                directory,
                is_new,
                entries,
                size,
            } => {
                if size > MAX_LINE {
                    break Err(io::Error::other("a message is too long"));
                }
                let mut contents = vec![0; size];
                if let Err(e) = orders.read_exact(&mut contents) {
                    break Err(e);
                }
                match unpack(Path::new(&directory), is_new, &entries, &contents) {
                    Ok(()) => Said::Written,
                    Err(why) => Said::Failed { why },
                }
            }
            Order::Write {
                path,
                content,
                is_executable,
            } => match write(Path::new(&path), &content.0, is_executable) {
                Ok(()) => Said::Written,
                Err(e) => failed(&path, &e),
            },
            Order::Read { path, from, most } => match read(Path::new(&path), from, most) {
                Ok((content, is_whole)) => {
                    let size = content.len();
                    let mut answers = lock(&answers);
                    let sent = send(&mut *answers, &Said::File { size, is_whole });
                    let sent = sent.and_then(|()| answers.write_all(&content));
                    match sent.and_then(|()| answers.flush()) {
                        Ok(()) => continue,
                        Err(e) => break Err(e),
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => Said::Missing,
                Err(e) => failed(&path, &e),
            },
            Order::Forward { port, to, is_udp } => match forward(port.unwrap_or(0), to, is_udp) {
                Ok(port) => Said::Listening { port },
                Err(e) => failed(&format!("port {}", port.unwrap_or(0)), &e),
            },
            Order::Hash {
                directory,
                patterns,
            } => match hash_files(Path::new(&directory), &patterns) {
                Ok(hash) => Said::Hash { hash },
                Err(e) => failed(&directory, &e),
            },
            Order::End => break Ok(()),
        };
        if let Err(e) = say(&answers, &answer) {
            break Err(e);
        }
    };
    end_all();
    result
}

fn text((name, value): (std::ffi::OsString, std::ffi::OsString)) -> Option<(String, String)> {
    Some((name.into_string().ok()?, value.into_string().ok()?))
}

fn lock<T>(shared: &Shared<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a thread. It counts as a process, so a job that has as many as it
/// may have prevents it. This one has to go on then: without it, the job's
/// container ends.
fn spawn(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().spawn(work).map(drop)
}

fn say<W: Write>(answers: &Shared<W>, said: &Said) -> io::Result<()> {
    send(&mut *lock(answers), said)
}

fn failed(path: &str, e: &io::Error) -> Said {
    Said::Failed {
        why: format!("{path}: {e}"),
    }
}

/// Writes files and directories. An error names the path.
fn unpack(
    directory: &Path,
    is_new: bool,
    entries: &[Entry],
    mut contents: &[u8],
) -> Result<(), String> {
    let at = |path: &Path, e: &io::Error| format!("{}: {e}", path.display());
    if is_new {
        empty(directory).map_err(|e| at(directory, &e))?;
    }
    std::fs::create_dir_all(directory).map_err(|e| at(directory, &e))?;
    let mut next = |size| {
        let (content, rest) = contents.split_at_checked(size).unwrap_or_default();
        contents = rest;
        content
    };
    for entry in entries {
        let path = directory.join(OsStr::from_bytes(&entry.path.0));
        let done = match &entry.kind {
            EntryKind::Directory => std::fs::create_dir(&path),
            EntryKind::File {
                size,
                is_executable,
            } => {
                let mode = if *is_executable { 0o777 } else { 0o666 };
                let mut options = OpenOptions::new();
                let file = options.write(true).create_new(true).mode(mode).open(&path);
                file.and_then(|mut file| file.write_all(next(*size)))
            }
            EntryKind::More { size } => {
                let file = open(&path, OFlags::WRONLY | OFlags::APPEND);
                file.and_then(|mut file| file.write_all(next(*size)))
            }
            EntryKind::Link { to } => std::os::unix::fs::symlink(OsStr::from_bytes(&to.0), &path),
        };
        done.map_err(|e| at(&path, &e))?;
    }
    Ok(())
}

/// Removes everything in a directory, but not the directory: that may be
/// where a program is.
fn empty(directory: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn write(path: &Path, content: &[u8], is_executable: bool) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let mut file = open(path, OFlags::WRONLY | OFlags::CREATE)?;
    file.set_len(0)?;
    file.write_all(content)?;
    if is_executable {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Opens a file, and nothing else. A step could put a pipe in its place, and
/// opening or reading that would take until somebody writes to it.
fn open(path: &Path, how: OFlags) -> io::Result<File> {
    let how = how | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(rustix::fs::open(path, how, Mode::from_raw_mode(0o666))?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("this isn't a file"));
    }
    Ok(file)
}

/// So many bytes of a file, and whether those are the last ones.
fn read(path: &Path, from: u64, most: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut file = open(path, OFlags::RDONLY)?;
    file.seek(SeekFrom::Start(from))?;
    let mut content = Vec::new();
    file.take(most.saturating_add(1))
        .read_to_end(&mut content)?;
    let is_whole = content.len() as u64 <= most;
    content.truncate(usize::try_from(most).unwrap_or(usize::MAX));
    Ok((content, is_whole))
}

/// Passes what comes to a port of this machine or container on to a
/// service, and returns the port.
fn forward(port: u16, to: SocketAddr, is_udp: bool) -> io::Result<u16> {
    if is_udp {
        return datagrams::forward(port, to);
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let port = listener.local_addr()?.port();
    // Some programs try only this address for `localhost`. Not every
    // container has it.
    let other = TcpListener::bind((Ipv6Addr::LOCALHOST, port)).ok();
    for listener in [Some(listener), other].into_iter().flatten() {
        spawn(move || {
            for connection in listener.incoming() {
                let passed_on = connection.and_then(|from| spawn(move || connect(&from, to)));
                // Too many files are open, for example.
                if passed_on.is_err() {
                    thread::sleep(LOOK);
                }
            }
        })?;
    }
    Ok(port)
}

/// Copies both ways until both sides are done.
fn connect(from: &TcpStream, to: SocketAddr) {
    let Ok(service) = TcpStream::connect_timeout(&to, Duration::from_secs(10)) else {
        return;
    };
    let _ = (from.set_nodelay(true), service.set_nodelay(true));
    let copy = |mut from: &TcpStream, mut to: &TcpStream| {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    };
    thread::scope(|scope| {
        let there = thread::Builder::new().spawn_scoped(scope, || copy(from, &service));
        if there.is_ok() {
            copy(&service, from);
        }
    });
}

/// Starts a program in a process group of its own. Its output and its end
/// are told as they come.
fn start<W: Write + Send + 'static>(
    id: u32,
    mut command: Command,
    answers: &Shared<W>,
    running: &Shared<HashMap<u32, Pid>>,
) -> io::Result<()> {
    // Errors go where the rest goes, so that the order stays.
    let (output, input) = io::pipe()?;
    command.stdin(Stdio::null()).process_group(0);
    command.stdout(input.try_clone()?).stderr(input);
    // It waits for the runner to keep up, instead of filling the memory.
    let (lines, printed) = sync_channel(1000);
    spawn(move || {
        let mut output = BufReader::new(output);
        while let Ok(Some(line)) = line(&mut output) {
            if lines.send(line).is_err() {
                break;
            }
        }
    })?;
    // Both threads are there before the program is, so that none runs that
    // nobody watches. They end if it can't be started.
    let (started, child) = sync_channel(1);
    let (answers, now_running) = (answers.clone(), running.clone());
    spawn(move || {
        let Ok(child) = child.recv() else { return };
        let said = tell(id, child, &printed, &answers);
        lock(&now_running).remove(&id);
        // If nobody listens anymore, the runner is gone.
        let _ = say(&answers, &said);
        // What still runs in the background can go on printing.
        for line in printed {
            if say(&answers, &Said::Printed { id, line }).is_err() {
                break;
            }
        }
    })?;
    let child = command.spawn()?;
    if let Some(group) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        lock(running).insert(id, group);
    }
    let _ = started.send(child);
    Ok(())
}

/// Passes on what a program prints until it has ended.
fn tell<W: Write>(
    id: u32,
    mut child: Child,
    printed: &Receiver<String>,
    answers: &Shared<W>,
) -> Said {
    let mut ended: Option<(std::process::ExitStatus, Instant)> = None;
    loop {
        match printed.recv_timeout(LOOK) {
            Ok(line) => {
                let _ = say(answers, &Said::Printed { id, line });
            }
            // Everything has been read.
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        match ended {
            Some((_, at)) if at.elapsed() > LATE_OUTPUT => break,
            Some(_) => {}
            None => {
                let status = child.try_wait().ok().flatten();
                ended = status.map(|status| (status, Instant::now()));
            }
        }
    }
    let status = ended.map(|(status, _)| status);
    let status = status.or_else(|| child.wait().ok());
    Said::Ended {
        id,
        code: status.and_then(|status| status.code()),
        signal: status.and_then(|status| status.signal()),
    }
}

/// The next line without its end. Bytes that aren't text are replaced.
fn line(from: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = Vec::new();
    let count = from.take(MAX_PRINTED as u64).read_until(b'\n', &mut line)?;
    if count == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    Ok(Some(String::from_utf8_lossy(&line).into_owned()))
}

/// Asks a program and everything in its group to stop, and kills what
/// doesn't.
fn stop(id: u32, group: Pid, grace: Duration, running: &Shared<HashMap<u32, Pid>>) {
    let _ = rustix::process::kill_process_group(group, Signal::TERM);
    let end = Instant::now() + grace;
    while Instant::now() < end && lock(running).get(&id) == Some(&group) {
        thread::sleep(LOOK);
    }
    let _ = rustix::process::kill_process_group(group, Signal::KILL);
}

/// Kills everything that this process has started, directly or not. Since a
/// process can start others meanwhile, it goes on until there are none.
fn end_all() {
    for _ in 0..500 {
        let all = descendants();
        if all.is_empty() {
            return;
        }
        for process in all {
            let _ = rustix::process::kill_process(process, Signal::KILL);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Lets go of what programs have left running and that has ended since.
/// Until then it counts as a process, and there's a limit for those.
fn reap(running: &Shared<HashMap<u32, Pid>>) {
    let me = rustix::process::getpid().as_raw_nonzero().get();
    let mine: Vec<i32> = lock(running)
        .values()
        .map(|p| p.as_raw_nonzero().get())
        .collect();
    for process in processes().iter().filter(|p| p.parent == me && p.has_ended) {
        if !mine.contains(&process.id)
            && let Some(id) = Pid::from_raw(process.id)
        {
            let _ = rustix::process::waitpid(Some(id), rustix::process::WaitOptions::NOHANG);
        }
    }
}

struct Process {
    id: i32,
    parent: i32,
    has_ended: bool,
}

#[cfg(target_os = "linux")]
fn processes() -> Vec<Process> {
    let mut found = Vec::new();
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    for process in all {
        let Ok(id) = process.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(process.path().join("stat")) else {
            continue;
        };
        // The name before it can contain anything, also parentheses.
        let Some((_, after_name)) = stat.rsplit_once(") ") else {
            continue;
        };
        let mut fields = after_name.split(' ');
        let state = fields.next();
        let parent = fields.next().and_then(|parent| parent.parse().ok());
        if let (Some(state), Some(parent)) = (state, parent) {
            let has_ended = matches!(state, "Z" | "X");
            found.push(Process {
                id,
                parent,
                has_ended,
            });
        }
    }
    found
}

/// Every process below this one that hasn't ended.
fn descendants() -> Vec<Pid> {
    let all = processes();
    let mut found = Vec::new();
    let mut next = vec![rustix::process::getpid().as_raw_nonzero().get()];
    while let Some(parent) = next.pop() {
        for process in all.iter().filter(|process| process.parent == parent) {
            next.push(process.id);
            if !process.has_ended {
                found.extend(Pid::from_raw(process.id));
            }
        }
    }
    found
}
