// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finds lines in the files of one commit, with ripgrep's engine.
//!
//! One `git ls-tree` lists the files, and a few workers search parts of the
//! list at the same time, each with one `git cat-file` that sends the
//! contents, since unpacking them takes most of the time. A search that
//! reaches one of its limits returns what it has found so far.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use grep_matcher::{LineMatchKind, LineTerminator, Match, Matcher, NoCaptures};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{
    BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkContextKind, SinkMatch,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};

use crate::args::RepoPath;
use crate::error::GitError;
use crate::object::ObjectId;
use crate::runner::{GitChild, Runner};

/// Git takes a file with a zero byte in the first so many bytes for a binary
/// one.
const LOOK: usize = 8000;
/// At most so many workers, and no more than half of the processor's cores.
const WORKERS: usize = 4;
/// What a worker gets at once.
const BATCH_BYTES: u64 = 2 * 1024 * 1024;
const BATCH_FILES: usize = 256;
/// The batches that are on their way.
const WINDOW: usize = 3 * WORKERS;
/// The bytes of a line that are kept, and those before its first match.
const WIDTH: usize = 400;
const LEAD: usize = 100;
/// The matches that are marked in one line.
const MARKS: usize = 50;
/// How large an expression may get, and the tables made from it.
const COMPILED: usize = 512 * 1024;
const TABLES: usize = 16 * 1024 * 1024;
/// A thread looks after so many bytes whether the search is over. The worst
/// expressions need more than a second for them, since they grow too many
/// tables.
const STEP: usize = 16 * 1024;
/// Expressions aren't tried on longer lines, which nothing could interrupt.
pub const LONG_LINE: usize = STEP;
/// How long to count the other files once the search has stopped.
const COUNTING: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Case {
    /// Case matters if the question has an upper-case letter.
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

/// What to look for in each line.
#[derive(Debug, Clone, Default)]
pub struct Question {
    pub text: String,
    /// `text` is a regular expression, and not the words themselves.
    pub is_regex: bool,
    pub case: Case,
    pub whole_words: bool,
}

/// A question that can be searched for.
#[derive(Debug, Clone)]
pub struct Pattern {
    matcher: RegexMatcher,
    is_regex: bool,
}

impl Question {
    /// Fails with what's wrong with the expression, in words.
    pub fn compile(&self) -> Result<Pattern, String> {
        let mut builder = RegexMatcherBuilder::new();
        builder
            .fixed_strings(!self.is_regex)
            .word(self.whole_words)
            .case_smart(self.case == Case::Smart)
            .case_insensitive(self.case == Case::Insensitive)
            .multi_line(true)
            .line_terminator(Some(b'\n'))
            .size_limit(COMPILED)
            .dfa_size_limit(TABLES);
        let matcher = builder.build(&self.text).map_err(|e| e.to_string())?;
        Ok(Pattern {
            matcher,
            is_regex: self.is_regex,
        })
    }
}

/// Whether a path is searched.
pub type Keep = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// Which files are searched.
#[derive(Clone)]
pub struct Scope {
    pub commit: ObjectId,
    /// Only this file, or those below this directory.
    pub below: RepoPath,
    /// And only the paths for which this holds.
    pub keep: Keep,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub time: Duration,
    /// Of all files that are read.
    pub bytes: u64,
    /// Larger files are left out.
    pub file_bytes: u64,
    /// Lines with a match, in all and in one file.
    pub lines: usize,
    pub lines_per_file: usize,
    /// Lines to add before and after each.
    pub context: usize,
}

/// Why a search has stopped before its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Time,
    Bytes,
    Lines,
}

/// A part of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub is_match: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// From 1.
    pub number: u64,
    /// The line, or if it's long, the part around its first match.
    pub pieces: Vec<Piece>,
    /// Something is missing at the start, or at the end.
    pub is_cut: (bool, bool),
    /// The character of the whole line at which its first match starts, from
    /// 1. `None` if the line is only near one that matches.
    pub column: Option<usize>,
}

impl Line {
    #[must_use]
    pub const fn is_match(&self) -> bool {
        self.column.is_some()
    }
}

/// The lines found in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFile {
    pub path: Vec<u8>,
    pub lines: Vec<Line>,
    /// How many more lines of it match.
    pub more: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    /// By path.
    pub files: Vec<InFile>,
    /// The lines with a match in `files`.
    pub lines: usize,
    /// The files that were searched, and their size.
    pub searched: u64,
    pub searched_bytes: u64,
    /// Those that would have been searched, unless there are too many to
    /// count.
    pub all: Option<u64>,
    /// Left out since they aren't text, or too large.
    pub binary: u64,
    pub too_large: u64,
    /// The lines above [`LONG_LINE`] in the searched files, which an
    /// expression wasn't tried on.
    pub long_lines: u64,
    pub stopped: Option<Stop>,
}

/// A file to search.
struct Wanted {
    path: Vec<u8>,
    oid: String,
    size: u64,
}

/// Files that a worker searches at once, and which part of the list they
/// are.
#[derive(Default)]
struct Batch {
    index: usize,
    files: Vec<Wanted>,
    bytes: u64,
}

/// What the list came to.
#[derive(Default)]
struct Listed {
    files: u64,
    too_large: u64,
    /// The rest would have been more than `Limits::bytes`.
    is_over: bool,
}

/// Tells the threads that nobody waits for them anymore, also when the search
/// itself is dropped.
#[derive(Default)]
struct End(Arc<AtomicBool>);

impl Drop for End {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Searches the files of a commit. Once this ends or is dropped, so do its
/// processes, and its threads soon after. They keep `turn` until then.
pub async fn search<T: Send + Sync + 'static>(
    runner: &Runner,
    git_dir: &Path,
    scope: &Scope,
    pattern: &Pattern,
    limits: &Limits,
    turn: T,
) -> Result<Found, GitError> {
    let turn = Arc::new(turn);
    let deadline = Instant::now() + limits.time;
    let mut list = runner.repo(git_dir).args([
        "ls-tree",
        "-r",
        "-l",
        "-z",
        "--full-tree",
        "--end-of-options",
        scope.commit.as_str(),
    ]);
    if !scope.below.is_root() {
        // Without `--`, which would be a path itself here.
        list = list.arg_bytes(&scope.below.pathspec());
    }
    let list = list.spawn().await?;

    let (send, batches) = mpsc::channel(1);
    let (answer, mut answers) = mpsc::channel(1);
    let window = Arc::new(Semaphore::new(WINDOW));
    let feed = Feed {
        keep: Arc::clone(&scope.keep),
        limits: *limits,
        window: Arc::clone(&window),
        batches: send,
    };
    // Dropping them ends the tasks with their processes.
    let (mut listing, mut workers) = (JoinSet::new(), JoinSet::new());
    listing.spawn(feed.run(list));
    let batches = Arc::new(Mutex::new(batches));
    let end = End::default();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    for _ in 0..WORKERS.min(cores.div_ceil(2)) {
        let worker = Worker {
            runner: runner.clone(),
            git_dir: git_dir.to_owned(),
            pattern: pattern.clone(),
            limits: *limits,
            is_over: Arc::clone(&end.0),
            turn: Arc::clone(&turn),
        };
        workers.spawn(worker.run(Arc::clone(&batches), answer.clone()));
    }
    drop(answer);

    let mut found = Found::default();
    let (mut next, mut early) = (0, BTreeMap::new());
    while found.stopped.is_none() {
        let Ok(answer) = timeout_at(deadline, answers.recv()).await else {
            found.stopped = Some(Stop::Time);
            break;
        };
        let Some((index, chunk)) = answer else {
            break;
        };
        early.insert(index, chunk?);
        while let Some(chunk) = early.remove(&next) {
            next += 1;
            window.add_permits(1);
            found.add(chunk, limits.lines);
        }
    }
    drop(end);
    window.close();
    drop(workers);
    for chunk in early.into_values() {
        found.add(chunk, limits.lines);
    }
    // With what's left of the list, one can say how much is missing.
    if let Ok(Some(listed)) = timeout(COUNTING, listing.join_next()).await {
        let listed = listed.map_err(|_| GitError::Protocol("the list of a search"))??;
        found.all = Some(listed.files);
        found.too_large = listed.too_large;
        if listed.is_over && found.stopped.is_none() {
            found.stopped = Some(Stop::Bytes);
        }
    }
    Ok(found)
}

/// Hands out the listed files.
struct Feed {
    keep: Keep,
    limits: Limits,
    /// How many more batches may be on their way. Otherwise the results of
    /// many would wait for those of a slow one.
    window: Arc<Semaphore>,
    batches: mpsc::Sender<Batch>,
}

impl Feed {
    /// Goes on counting when nobody wants the files anymore.
    async fn run(self, mut list: GitChild) -> Result<Listed, GitError> {
        let (_, files, stderr) = list.take_stdio()?;
        tokio::spawn(crate::runner::read_stderr(stderr));
        let mut files = BufReader::with_capacity(64 * 1024, files);
        let (mut listed, mut batch) = (Listed::default(), Batch::default());
        let (mut record, mut bytes, mut is_wanted) = (Vec::new(), 0, true);
        loop {
            record.clear();
            if files.read_until(0, &mut record).await? == 0 {
                break;
            }
            let Some(file) = wanted(record.strip_suffix(b"\0").unwrap_or(&record))? else {
                continue;
            };
            if !(self.keep)(&file.path) {
                continue;
            }
            if file.size > self.limits.file_bytes {
                listed.too_large += 1;
                continue;
            }
            listed.files += 1;
            bytes += file.size;
            listed.is_over |= bytes > self.limits.bytes;
            if listed.is_over || !is_wanted {
                continue;
            }
            batch.bytes += file.size;
            batch.files.push(file);
            if batch.bytes >= BATCH_BYTES || batch.files.len() >= BATCH_FILES {
                is_wanted = self.hand_out(&mut batch).await;
            }
        }
        if is_wanted && !batch.files.is_empty() {
            self.hand_out(&mut batch).await;
        }
        let status = list.wait().await?;
        if status.success() {
            return Ok(listed);
        }
        let stderr = Vec::new();
        Err(GitError::Failed { status, stderr })
    }

    /// Whether there's somebody who takes it.
    async fn hand_out(&self, batch: &mut Batch) -> bool {
        let Ok(permit) = self.window.acquire().await else {
            return false;
        };
        // Whoever puts the results in order gives it back.
        permit.forget();
        let index = batch.index + 1;
        let next = Batch {
            index,
            ..Batch::default()
        };
        let batch = std::mem::replace(batch, next);
        self.batches.send(batch).await.is_ok()
    }
}

/// A line of the list; `None` for links, submodules, and the like.
fn wanted(record: &[u8]) -> Result<Option<Wanted>, GitError> {
    const BAD: GitError = GitError::Protocol("ls-tree output");
    let tab = record.iter().position(|&b| b == b'\t').ok_or(BAD)?;
    let about = std::str::from_utf8(&record[..tab]).map_err(|_| BAD)?;
    let mut parts = about.split(' ').filter(|part| !part.is_empty());
    let (mode, kind) = (parts.next().ok_or(BAD)?, parts.next().ok_or(BAD)?);
    if kind != "blob" || !mode.starts_with("100") {
        return Ok(None);
    }
    let oid = parts.next().ok_or(BAD)?.to_owned();
    let size = parts.next().and_then(|size| size.parse().ok());
    Ok(Some(Wanted {
        path: record[tab + 1..].to_vec(),
        oid,
        size: size.ok_or(BAD)?,
    }))
}

/// A process that sends the contents of files.
struct Blobs {
    _child: GitChild,
    ask: ChildStdin,
    answers: BufReader<ChildStdout>,
}

impl Blobs {
    async fn open(runner: &Runner, git_dir: &Path) -> Result<Self, GitError> {
        let command = runner.repo(git_dir);
        let command = command.args(["cat-file", "--batch-command", "--buffer"]);
        // The list has a permit already. Waiting for another one while
        // holding it could go on forever.
        let mut child = command.uncounted().spawn().await?;
        let (ask, answers, stderr) = child.take_stdio()?;
        tokio::spawn(crate::runner::read_stderr(stderr));
        Ok(Self {
            _child: child,
            ask,
            answers: BufReader::with_capacity(64 * 1024, answers),
        })
    }

    /// The paths and contents of the files, without the binary ones, and
    /// how many of those there are.
    async fn read(&mut self, files: Vec<Wanted>) -> Result<(Vec<Text>, u64), GitError> {
        let Self { ask, answers, .. } = self;
        let mut asked = String::new();
        for file in &files {
            asked.push_str("contents ");
            asked.push_str(&file.oid);
            asked.push('\n');
        }
        asked.push_str("flush\n");
        let ask = async {
            ask.write_all(asked.as_bytes())
                .await
                .map_err(GitError::from)
        };
        let answers = async {
            let (mut texts, mut binary) = (Vec::with_capacity(files.len()), 0);
            for Wanted { path, size, .. } in files {
                let data = contents(answers, size).await?;
                if data[..data.len().min(LOOK)].contains(&0) {
                    binary += 1;
                } else {
                    texts.push((path, data));
                }
            }
            Ok((texts, binary))
        };
        // At the same time, since Git stops reading when nobody takes what
        // it sends.
        let ((), texts) = tokio::try_join!(ask, answers)?;
        Ok(texts)
    }
}

/// The contents of the next file, which is so large.
async fn contents(answers: &mut BufReader<ChildStdout>, size: u64) -> Result<Vec<u8>, GitError> {
    const BAD: GitError = GitError::Protocol("cat-file output");
    let mut header = Vec::new();
    let mut start = (&mut *answers).take(256);
    start.read_until(b'\n', &mut header).await?;
    let header = std::str::from_utf8(&header).map_err(|_| BAD)?;
    let told = header.trim_end().rsplit(' ').next();
    if told.and_then(|told| told.parse().ok()) != Some(size) {
        return Err(BAD);
    }
    let len = usize::try_from(size).map_err(|_| BAD)?;
    let mut data = vec![0; len + 1];
    answers.read_exact(&mut data).await?;
    if data.pop() == Some(b'\n') {
        Ok(data)
    } else {
        Err(BAD)
    }
}

/// The path and contents of a file.
type Text = (Vec<u8>, Vec<u8>);

struct Worker<T> {
    runner: Runner,
    git_dir: PathBuf,
    pattern: Pattern,
    limits: Limits,
    is_over: Arc<AtomicBool>,
    turn: Arc<T>,
}

/// The number of a batch, and what's in it.
type Answer = (usize, Result<Chunk, GitError>);

impl<T: Send + Sync + 'static> Worker<T> {
    async fn run(self, batches: Arc<Mutex<mpsc::Receiver<Batch>>>, answers: mpsc::Sender<Answer>) {
        // Most searches below a directory need only one.
        let mut blobs = None;
        loop {
            let batch = batches.lock().await.recv().await;
            let Some(batch) = batch else {
                return;
            };
            let chunk = self.search(&mut blobs, batch.files).await;
            if answers.send((batch.index, chunk)).await.is_err() {
                return;
            }
        }
    }

    async fn search(
        &self,
        blobs: &mut Option<Blobs>,
        files: Vec<Wanted>,
    ) -> Result<Chunk, GitError> {
        let blobs = match blobs {
            Some(blobs) => blobs,
            None => blobs.insert(Blobs::open(&self.runner, &self.git_dir).await?),
        };
        let (texts, binary) = blobs.read(files).await?;
        let (pattern, limits) = (self.pattern.clone(), self.limits);
        let (is_over, turn) = (Arc::clone(&self.is_over), Arc::clone(&self.turn));
        let search = move || {
            let _turn = turn;
            search_chunk(&pattern, &limits, texts, &is_over)
        };
        let chunk = tokio::task::spawn_blocking(search).await;
        let chunk = chunk.map_err(|_| GitError::Protocol("a thread of a search failed"))??;
        Ok(Chunk { binary, ..chunk })
    }
}

/// What's in a batch of files.
#[derive(Default)]
struct Chunk {
    files: Vec<InFile>,
    searched: u64,
    bytes: u64,
    binary: u64,
    long_lines: u64,
}

impl Found {
    /// Adds the lines of the next files, `most` in all.
    fn add(&mut self, chunk: Chunk, most: usize) {
        self.searched += chunk.searched;
        self.searched_bytes += chunk.bytes;
        self.binary += chunk.binary;
        self.long_lines += chunk.long_lines;
        for mut file in chunk.files {
            let room = most - self.lines;
            let matches = file.keep_first(room);
            self.lines += matches.min(room);
            if room > 0 {
                self.files.push(file);
            }
            if matches > room {
                self.stopped = Some(Stop::Lines);
                break;
            }
        }
    }
}

impl InFile {
    /// Keeps at most so many lines with a match, and returns how many there
    /// were.
    fn keep_first(&mut self, most: usize) -> usize {
        let is_match = |line: &&Line| line.is_match();
        let matches = self.lines.iter().filter(is_match).count();
        let mut seen = 0;
        let end = self.lines.iter().position(|line| {
            seen += usize::from(line.is_match());
            seen > most
        });
        if let Some(end) = end {
            self.lines.truncate(end);
            self.more += matches - most;
        }
        matches
    }
}

fn search_chunk(
    pattern: &Pattern,
    limits: &Limits,
    files: Vec<Text>,
    is_over: &AtomicBool,
) -> io::Result<Chunk> {
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .before_context(limits.context)
        .after_context(limits.context)
        .binary_detection(BinaryDetection::none())
        .bom_sniffing(false)
        .build();
    let matcher = &Stoppable {
        pattern,
        is_over,
        long_lines: Cell::new(0),
    };
    let mut chunk = Chunk::default();
    for (path, data) in files {
        if is_over.load(Ordering::Relaxed) {
            break;
        }
        let mut sink = Lines {
            matcher,
            most: limits.lines_per_file,
            matches: 0,
            lines: Vec::new(),
        };
        searcher.search_slice(matcher, &data, &mut sink)?;
        chunk.searched += 1;
        chunk.bytes += data.len() as u64;
        if sink.matches > 0 {
            chunk.files.push(InFile {
                path,
                more: sink.matches.saturating_sub(sink.most),
                lines: sink.lines,
            });
        }
    }
    chunk.long_lines = matcher.long_lines.get();
    Ok(chunk)
}

/// Looks at a file in steps, so that a slow expression ends soon after its
/// search.
struct Stoppable<'a> {
    pattern: &'a Pattern,
    is_over: &'a AtomicBool,
    /// The lines left out.
    long_lines: Cell<u64>,
}

impl Stoppable<'_> {
    fn go_on(&self) -> io::Result<()> {
        if self.is_over.load(Ordering::Relaxed) {
            return Err(io::Error::other("the search is over"));
        }
        Ok(())
    }

    /// Whether a line is left out, which is counted.
    fn is_too_long(&self, line: &[u8]) -> bool {
        let is_too_long = self.pattern.is_regex && line.len() > LONG_LINE;
        self.long_lines
            .update(|lines| lines + u64::from(is_too_long));
        is_too_long
    }
}

impl Matcher for Stoppable<'_> {
    type Captures = NoCaptures;
    type Error = io::Error;

    /// In one line.
    fn find_at(&self, line: &[u8], at: usize) -> io::Result<Option<Match>> {
        self.go_on()?;
        Ok(self.pattern.matcher.find_at(line, at)?)
    }

    fn new_captures(&self) -> io::Result<NoCaptures> {
        Ok(NoCaptures::new())
    }

    /// In one line.
    fn shortest_match_at(&self, line: &[u8], at: usize) -> io::Result<Option<usize>> {
        self.go_on()?;
        if self.is_too_long(line) {
            return Ok(None);
        }
        Ok(self.pattern.matcher.shortest_match_at(line, at)?)
    }

    /// `None` for an expression with `\A` or `\z`: the engine then goes
    /// through the lines one by one, and they mean the ends of the line.
    fn line_terminator(&self) -> Option<LineTerminator> {
        self.pattern.matcher.line_terminator()
    }

    /// In the rest of a file.
    fn find_candidate_line(&self, text: &[u8]) -> io::Result<Option<LineMatchKind>> {
        let mut start = 0;
        while start < text.len() {
            self.go_on()?;
            let end = step(text, start);
            // Without the end of the last line: after it, `^$` would find a
            // line that isn't part of the step.
            let lines = &text[start..end];
            let lines = lines.strip_suffix(b"\n").unwrap_or(lines);
            if !self.is_too_long(lines) {
                match self.pattern.matcher.find_candidate_line(lines)? {
                    Some(LineMatchKind::Confirmed(at)) => {
                        return Ok(Some(LineMatchKind::Confirmed(start + at)));
                    }
                    Some(LineMatchKind::Candidate(at)) => {
                        return Ok(Some(LineMatchKind::Candidate(start + at)));
                    }
                    None => {}
                }
            }
            start = end;
        }
        Ok(None)
    }
}

/// Where the last line ends that's within [`STEP`] bytes of `start`, or the
/// first one if it's longer.
fn step(text: &[u8], start: usize) -> usize {
    let near = (start + STEP).min(text.len());
    let is_end = |b: &u8| *b == b'\n';
    if let Some(at) = text[start..near].iter().rposition(is_end) {
        return start + at + 1;
    }
    let rest = text[near..].iter().position(is_end);
    rest.map_or(text.len(), |at| near + at + 1)
}

/// Collects the lines of one file.
struct Lines<'a> {
    matcher: &'a Stoppable<'a>,
    most: usize,
    matches: usize,
    lines: Vec<Line>,
}

impl Lines<'_> {
    fn add(&mut self, number: Option<u64>, text: &[u8], is_match: bool) -> io::Result<()> {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let mut marks = Vec::new();
        if is_match {
            let mark = |m: grep_matcher::Match| {
                if !m.is_empty() {
                    marks.push((m.start(), m.end()));
                }
                marks.len() < MARKS
            };
            self.matcher.find_iter(text, mark)?;
        }
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        let column = is_match.then(|| {
            // An expression can match nothing, such as `x*`.
            let start = marks.first().map_or(0, |mark| mark.0.min(text.len()));
            String::from_utf8_lossy(&text[..start]).chars().count() + 1
        });
        let (pieces, is_cut) = pieces(text, &marks);
        self.lines.push(Line {
            number: number.unwrap_or_default(),
            pieces,
            is_cut,
            column,
        });
        Ok(())
    }
}

impl Sink for Lines<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, hit: &SinkMatch<'_>) -> io::Result<bool> {
        self.matches += 1;
        if self.matches <= self.most {
            self.add(hit.line_number(), hit.bytes(), true)?;
        }
        Ok(true)
    }

    fn context(&mut self, _: &Searcher, near: &SinkContext<'_>) -> io::Result<bool> {
        // Those before a match that isn't kept aren't needed.
        let is_needed = match near.kind() {
            SinkContextKind::Before => self.matches < self.most,
            SinkContextKind::After | SinkContextKind::Other => self.matches <= self.most,
        };
        if is_needed {
            self.add(near.line_number(), near.bytes(), false)?;
        }
        Ok(true)
    }
}

/// The start of the character that the byte at `at` is part of.
fn char_start(text: &[u8], at: usize) -> usize {
    let is_inside = |i: usize| text.get(i).is_some_and(|b| b & 0xC0 == 0x80);
    (at.saturating_sub(3)..=at)
        .rev()
        .find(|&i| !is_inside(i))
        .unwrap_or(at)
}

/// A line in pieces, cut around its first match if it's long, and whether
/// something is missing at its start and end.
fn pieces(text: &[u8], marks: &[(usize, usize)]) -> (Vec<Piece>, (bool, bool)) {
    let (mut from, mut to) = (0, text.len());
    if to > WIDTH {
        let first = marks.first().map_or(0, |mark| mark.0);
        from = char_start(text, first.saturating_sub(LEAD).min(to - WIDTH));
        to = char_start(text, (from + WIDTH).min(to));
    }
    let mut pieces = Vec::new();
    let mut add = |from: usize, to: usize, is_match| {
        if from < to {
            let text = String::from_utf8_lossy(&text[from..to]).into_owned();
            pieces.push(Piece { text, is_match });
        }
    };
    let mut at = from;
    for &(start, end) in marks {
        let (start, end) = (start.clamp(at, to), end.clamp(at, to));
        add(at, start, false);
        add(start, end, true);
        at = end;
    }
    add(at, to, false);
    (pieces, (from > 0, to < text.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        time: Duration::from_secs(5),
        bytes: u64::MAX,
        file_bytes: u64::MAX,
        lines: 100,
        lines_per_file: 3,
        context: 0,
    };

    fn question(text: &str, is_regex: bool) -> Question {
        Question {
            text: text.to_owned(),
            is_regex,
            ..Question::default()
        }
    }

    /// The numbers and marked texts of the lines that match in `text`, and
    /// how many more there are.
    fn found(question: &Question, text: &str, limits: &Limits) -> (Vec<(u64, String)>, usize) {
        let files = vec![(b"a".to_vec(), text.as_bytes().to_vec())];
        let pattern = question.compile().unwrap();
        let chunk = search_chunk(&pattern, limits, files, &AtomicBool::new(false)).unwrap();
        let Some(file) = chunk.files.into_iter().next() else {
            return (Vec::new(), 0);
        };
        let lines = file.lines.into_iter().map(|line| {
            let is_match = line.is_match();
            let marked = |p: Piece| match (p.is_match, is_match) {
                (true, _) => format!("[{}]", p.text),
                (false, true) => p.text,
                (false, false) => format!("({})", p.text),
            };
            (line.number, line.pieces.into_iter().map(marked).collect())
        });
        (lines.collect(), file.more)
    }

    fn lines(question: &Question, text: &str) -> Vec<(u64, String)> {
        found(question, text, &LIMITS).0
    }

    fn line(number: u64, text: &str) -> (u64, String) {
        (number, text.to_owned())
    }

    #[test]
    fn conf_git_14_words_are_words_and_expressions_are_expressions() {
        let text = "a.b(c)\naxb\nA.B(C)\r\n";
        let words = question("a.b(", false);
        assert_eq!(
            lines(&words, text),
            [line(1, "[a.b(]c)"), line(3, "[A.B(]C)")]
        );
        let expression = question("^a.b", true);
        assert_eq!(lines(&expression, text)[1], line(2, "[axb]"));
        // An upper-case letter makes case matter.
        assert_eq!(lines(&question("A.B(", false), text), [line(3, "[A.B(]C)")]);
        let case = |case| Question {
            case,
            ..words.clone()
        };
        assert_eq!(lines(&case(Case::Sensitive), text).len(), 1);
        let upper = Question {
            case: Case::Insensitive,
            ..question("A.B(", false)
        };
        assert_eq!(lines(&upper, text).len(), 2);
        let whole = Question {
            whole_words: true,
            ..question("foo", false)
        };
        assert_eq!(
            lines(&whole, "foobar\na foo, foo\n"),
            [line(2, "a [foo], [foo]")]
        );
    }

    #[test]
    fn conf_git_14_a_wrong_or_huge_expression_says_so() {
        let why = question("a(b", true).compile().unwrap_err();
        assert!(why.contains("unclosed group"), "{why}");
        let why = question(r"\w{1000}{1000}", true).compile().unwrap_err();
        assert!(why.contains("size limit"), "{why}");
        assert!(question("a(b", false).compile().is_ok());
        assert!(question("a\nb", false).compile().is_err());
    }

    /// The numbers of the lines that match, by the engine alone and in steps.
    fn both_ways(expression: &str, text: &[u8]) -> (Vec<u64>, Vec<u64>) {
        let pattern = question(expression, true).compile().unwrap();
        let matcher = &pattern.matcher;
        let mut searcher = SearcherBuilder::new().line_number(true).build();
        let (mut whole, mut steps) = (Vec::new(), Vec::new());
        let sink = grep_searcher::sinks::Bytes(|number, _| {
            whole.push(number);
            Ok(true)
        });
        searcher.search_slice(matcher, text, sink).unwrap();
        let in_steps = Stoppable {
            pattern: &pattern,
            is_over: &AtomicBool::new(false),
            long_lines: Cell::new(0),
        };
        let sink = grep_searcher::sinks::Bytes(|number, _| {
            steps.push(number);
            Ok(true)
        });
        searcher.search_slice(&in_steps, text, sink).unwrap();
        (whole, steps)
    }

    #[test]
    fn conf_git_14_steps_find_the_same_lines() {
        // Lines of all lengths, so that steps end near empty ones, too.
        let mut text = Vec::new();
        for i in 0..20_000_usize {
            text.extend(b"ab c".iter().cycle().take(i * 7 % 23));
            text.push(b'\n');
        }
        text.extend([b'x'; STEP]);
        text.extend(b"\n\nend");
        for expression in [
            "^$",
            "c$",
            r"^\w+$",
            r"\bab\b c",
            "x*",
            "^x+$",
            r"end\z",
            "q",
        ] {
            let (whole, steps) = both_ways(expression, &text);
            assert_eq!(whole, steps, "{expression}");
            assert_eq!(whole.is_empty(), expression == "q", "{expression}");
        }
    }

    #[test]
    fn conf_git_14_expressions_leave_out_very_long_lines() {
        let text = format!("one\n{}one\none", "x".repeat(LONG_LINE));
        let files = || vec![(b"a".to_vec(), text.clone().into_bytes())];
        for (words, is_regex, matches, left_out) in [
            ("one", false, vec![1, 2, 3], 0),
            ("one", true, vec![1, 3], 1),
            (r"\Aone\z", true, vec![1, 3], 1),
        ] {
            let pattern = question(words, is_regex).compile().unwrap();
            let is_over = AtomicBool::new(false);
            let mut chunk = search_chunk(&pattern, &LIMITS, files(), &is_over).unwrap();
            let lines = chunk.files.remove(0).lines;
            let lines: Vec<_> = lines.iter().map(|line| line.number).collect();
            assert_eq!((lines, chunk.long_lines), (matches, left_out), "{words}");
            // Nothing begins once the search is over.
            is_over.store(true, Ordering::Relaxed);
            let matcher = Stoppable {
                pattern: &pattern,
                is_over: &is_over,
                long_lines: Cell::new(0),
            };
            assert!(matcher.find_candidate_line(b"one").is_err());
            assert!(matcher.is_match(b"one").is_err());
        }
    }

    #[test]
    fn conf_git_14_lines_near_a_match_and_the_count_of_the_others() {
        let text = "1\n2\nx\n4\n5\nx\n7\nx\nx\nx\n";
        let near = Limits {
            context: 1,
            ..LIMITS
        };
        let (some, more) = found(&question("x", false), text, &near);
        let expected = [
            line(2, "(2)"),
            line(3, "[x]"),
            line(4, "(4)"),
            line(5, "(5)"),
            line(6, "[x]"),
            line(7, "(7)"),
            line(8, "[x]"),
        ];
        assert_eq!((some.as_slice(), more), (expected.as_slice(), 2));
    }

    #[test]
    fn conf_git_14_a_long_line_is_cut_around_its_match() {
        let long = format!("{}needle{}", "ä".repeat(500), "ö".repeat(500));
        let at = long.find("needle").unwrap();
        let (cut, missing) = pieces(long.as_bytes(), &[(at, at + 6)]);
        assert_eq!(missing, (true, true));
        assert_eq!((cut[1].text.as_str(), cut[1].is_match), ("needle", true));
        assert_eq!(cut[0].text, "ä".repeat(LEAD / 2));
        assert!(cut[2].text.chars().all(|c| c == 'ö'));
        let (whole, missing) = pieces(b"ab", &[]);
        assert_eq!((whole.len(), missing), (1, (false, false)));
        assert_eq!(pieces(b"", &[]), (Vec::new(), (false, false)));
    }

    #[test]
    fn conf_git_14_the_column_counts_characters_of_the_whole_line() {
        let column = |question: &Question, text: &str| {
            let files = vec![(b"a".to_vec(), text.as_bytes().to_vec())];
            let pattern = question.compile().unwrap();
            let chunk = search_chunk(&pattern, &LIMITS, files, &AtomicBool::new(false)).unwrap();
            chunk.files[0].lines[0].column
        };
        assert_eq!(column(&question("x", false), "x"), Some(1));
        assert_eq!(column(&question("x", false), "\u{e4}\u{f6} x x"), Some(4));
        let long = format!("{}x", "\u{e4}".repeat(5000));
        assert_eq!(column(&question("x", false), &long), Some(5001));
        assert_eq!(column(&question("y*", true), "abc"), Some(1));
    }

    #[test]
    fn conf_git_14_only_files_are_searched() {
        let a = "a".repeat(40);
        let of = |record: String| wanted(record.as_bytes()).unwrap().map(|f| f.size);
        assert_eq!(of(format!("100644 blob {a} 12\tb c")), Some(12));
        assert_eq!(of(format!("100755 blob {a}      7\tb")), Some(7));
        assert_eq!(of(format!("120000 blob {a} 12\tlink")), None);
        assert_eq!(of(format!("160000 commit {a} -\tmodule")), None);
        assert!(wanted(b"nonsense").is_err());
    }
}
