// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Where the artifacts and caches of jobs are: on the server, or in
//! directories of this machine for jobs that run without one.

use std::cmp::Reverse;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use slath_runner_protocol::{
    Artifact, Cache, Find, FindActions, FoundAction, Save, Upload, problem_with_name,
};

use crate::client::{Error, Server};
use crate::steps::lock;

/// What a job needs beside its own steps. `task` is the ID of the job.
pub trait Store: Sync {
    /// Keeps a file, or several in an archive, for the run of a task.
    fn upload(
        &self,
        task: &str,
        upload: &Upload,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<Artifact, Error>;

    /// What the jobs of a task's run have kept so far.
    fn artifacts(&self, task: &str) -> Result<Vec<Artifact>, Error>;

    fn download(&self, task: &str, artifact: &str) -> Result<Box<dyn Read>, Error>;

    /// Where the actions are that a task names, in the same order.
    fn find_actions(&self, task: &str, find: &FindActions) -> Result<Vec<FoundAction>, Error>;

    /// The best entry of the caches that a task can read.
    fn find_cache(&self, task: &str, find: &Find) -> Result<Option<Cache>, Error>;

    /// Keeps an entry for later runs. Returns whether it's a new one.
    fn save_cache(
        &self,
        task: &str,
        save: &Save,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<bool, Error>;

    fn cache(&self, task: &str, cache: &str) -> Result<Box<dyn Read>, Error>;
}

impl Store for Server {
    fn upload(
        &self,
        task: &str,
        upload: &Upload,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<Artifact, Error> {
        self.upload(task, upload, size, content)
    }

    fn artifacts(&self, task: &str) -> Result<Vec<Artifact>, Error> {
        self.artifacts(task)
    }

    fn download(&self, task: &str, artifact: &str) -> Result<Box<dyn Read>, Error> {
        Ok(Box::new(self.download(task, artifact)?))
    }

    fn find_actions(&self, task: &str, find: &FindActions) -> Result<Vec<FoundAction>, Error> {
        self.find_actions(task, find)
    }

    fn find_cache(&self, task: &str, find: &Find) -> Result<Option<Cache>, Error> {
        self.find_cache(task, find)
    }

    fn save_cache(
        &self,
        task: &str,
        save: &Save,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<bool, Error> {
        self.save_cache(task, save, size, content)
    }

    fn cache(&self, task: &str, cache: &str) -> Result<Box<dyn Read>, Error> {
        Ok(Box::new(self.cache(task, cache)?))
    }
}

/// The most that all caches of a directory take. Those that weren't used
/// for the longest time make room.
const MOST_CACHED: u64 = 10 * 1024 * 1024 * 1024;

/// The most that the description of an entry can take: its key is short.
const LONGEST_ENTRY: u64 = 16 * 1024;

/// The files of one run on this machine.
#[derive(Debug)]
pub struct Local {
    /// Each artifact in a directory of its name. Nothing that was there
    /// before is changed.
    artifacts: PathBuf,
    /// For later runs, too: a file for each entry, in a directory for each
    /// version.
    caches: PathBuf,
    kept: Mutex<Vec<Artifact>>,
}

/// An entry of the cache. It's the first line of its file, before the
/// content, so that both are there or neither.
#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    key: String,
    sha256: String,
    size: u64,
    /// The file's own time is that of its last use.
    made_ms: u64,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Refused(format!("a file on this machine: {e}"))
    }
}

impl Local {
    pub fn new(artifacts: PathBuf, caches: PathBuf) -> Self {
        let kept = Mutex::default();
        Self {
            artifacts,
            caches,
            kept,
        }
    }

    fn path_of(&self, artifact: &Artifact) -> PathBuf {
        let file = artifact.file.clone();
        let file = file.unwrap_or_else(|| format!("{}.zip", artifact.name));
        self.artifacts.join(&artifact.name).join(file)
    }

    /// Removes what wasn't used for the longest time until there's room.
    fn make_room(&self, size: u64) -> io::Result<()> {
        let mut all = Vec::new();
        for version in files(&self.caches)? {
            for path in files(&version)? {
                let about = fs::metadata(&path)?;
                all.push((about.modified()?, about.len(), path));
            }
        }
        all.sort_unstable();
        let mut taken = all.iter().map(|(_, size, _)| size).sum::<u64>() + size;
        for (_, size, path) in all {
            if taken <= MOST_CACHED {
                break;
            }
            fs::remove_file(path)?;
            taken -= size;
        }
        Ok(())
    }
}

/// Reads the description of an entry. What's left is its content.
fn open(path: &Path) -> io::Result<(Entry, BufReader<File>)> {
    let mut file = BufReader::new(File::open(path)?);
    let mut line = Vec::new();
    file.by_ref()
        .take(LONGEST_ENTRY)
        .read_until(b'\n', &mut line)?;
    Ok((serde_json::from_slice(&line)?, file))
}

/// What's in a directory; nothing if there's none.
fn files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(directory) {
        Ok(entries) => entries.map(|entry| Ok(entry?.path())).collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn hash(text: &str) -> String {
    let hash = Sha256::digest(text);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes a file whole or not at all.
fn write(to: &Path, content: &mut dyn Read) -> io::Result<()> {
    let directory = to.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    io::copy(content, &mut file)?;
    file.flush()?;
    file.persist(to).map_err(|e| e.error)?;
    Ok(())
}

impl Store for Local {
    fn upload(
        &self,
        _task: &str,
        upload: &Upload,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<Artifact, Error> {
        let names = [Some(&upload.name), upload.file.as_ref()];
        if let Some(why) = names
            .into_iter()
            .flatten()
            .find_map(|n| problem_with_name(n))
        {
            return Err(Error::Refused(why.to_owned()));
        }
        let artifact = Artifact {
            id: upload.name.clone(),
            name: upload.name.clone(),
            file: upload.file.clone(),
            size,
            sha256: upload.sha256.clone(),
        };
        let taken = |kept: &[Artifact]| kept.iter().any(|known| known.name == artifact.name);
        if !upload.overwrite && taken(&lock(&self.kept)) {
            let why = "The run has an artifact with this name already. \
                       `overwrite: true` replaces it.";
            return Err(Error::Refused(why.to_owned()));
        }
        let directory = self.artifacts.join(&artifact.name);
        if taken(&lock(&self.kept)) {
            fs::remove_dir_all(&directory)?;
        } else if directory.exists() {
            // It may be the person's own.
            let why = format!("{} exists already.", directory.display());
            return Err(Error::Refused(why));
        }
        write(&self.path_of(&artifact), content)?;
        let mut kept = lock(&self.kept);
        kept.retain(|known| known.name != artifact.name);
        kept.push(artifact.clone());
        Ok(artifact)
    }

    fn artifacts(&self, _task: &str) -> Result<Vec<Artifact>, Error> {
        Ok(lock(&self.kept).clone())
    }

    fn download(&self, _task: &str, artifact: &str) -> Result<Box<dyn Read>, Error> {
        let kept = lock(&self.kept);
        let artifact = kept.iter().find(|known| known.id == artifact);
        let artifact = artifact.ok_or_else(|| Error::Refused("It isn't there.".to_owned()))?;
        Ok(Box::new(File::open(self.path_of(artifact))?))
    }

    fn find_actions(&self, _task: &str, find: &FindActions) -> Result<Vec<FoundAction>, Error> {
        let why = "A local run doesn't contact the server that has it.";
        let found = |_| FoundAction::Problem(why.to_owned());
        Ok(find.actions.iter().map(found).collect())
    }

    /// By the rules of the server: the one with exactly this key, or else
    /// the newest that begins with it or with one of the others, the first
    /// of them first.
    fn find_cache(&self, _task: &str, find: &Find) -> Result<Option<Cache>, Error> {
        let names: Vec<&String> = [&find.key].into_iter().chain(&find.restore_keys).collect();
        let found = files(&self.caches.join(&find.version))?;
        let found = found.into_iter().filter_map(|path| {
            // Another run may just have removed it.
            let (entry, _) = open(&path).ok()?;
            let place = names.iter().position(|name| entry.key.starts_with(*name))?;
            let rank = (entry.key != find.key, place, Reverse(entry.made_ms));
            Some((rank, entry, path))
        });
        let best = found.min_by_key(|(rank, ..)| *rank);
        Ok(best.map(|(_, entry, path)| Cache {
            id: path.to_string_lossy().into_owned(),
            key: entry.key,
            size: entry.size,
            sha256: entry.sha256,
        }))
    }

    fn save_cache(
        &self,
        _task: &str,
        save: &Save,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<bool, Error> {
        let path = self.caches.join(&save.version).join(hash(&save.key));
        if path.is_file() {
            return Ok(false);
        }
        self.make_room(size)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default().as_millis();
        let entry = Entry {
            key: save.key.clone(),
            sha256: save.sha256.clone(),
            size,
            made_ms: u64::try_from(now).unwrap_or(u64::MAX),
        };
        let mut entry = serde_json::to_vec(&entry).map_err(io::Error::from)?;
        entry.push(b'\n');
        write(&path, &mut entry.chain(content))?;
        Ok(true)
    }

    fn cache(&self, _task: &str, cache: &str) -> Result<Box<dyn Read>, Error> {
        let (_, file) = open(Path::new(cache))?;
        // It's the last to make room.
        file.get_ref().set_modified(SystemTime::now())?;
        Ok(Box::new(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(directory: &Path) -> Local {
        Local::new(directory.join("artifacts"), directory.join("caches"))
    }

    fn read(from: Result<Box<dyn Read>, Error>) -> String {
        let mut text = String::new();
        from.unwrap().read_to_string(&mut text).unwrap();
        text
    }

    fn upload(name: &str, overwrite: bool) -> Upload {
        Upload {
            name: name.to_owned(),
            file: Some("a.txt".to_owned()),
            sha256: String::new(),
            days: None,
            overwrite,
        }
    }

    #[test]
    fn conf_ci_21_artifacts_are_kept_in_a_directory() {
        let directory = tempfile::tempdir().unwrap();
        let store = local(directory.path());
        let keep = |upload: &Upload, text: &str| {
            let kept = store.upload("1", upload, text.len() as u64, &mut text.as_bytes());
            kept.map(|artifact| artifact.id).map_err(|e| e.to_string())
        };
        assert_eq!(keep(&upload("one", false), "1"), Ok("one".to_owned()));
        let taken = keep(&upload("one", false), "2").unwrap_err();
        assert!(taken.contains("`overwrite: true` replaces it"), "{taken}");
        assert_eq!(read(store.download("2", "one")), "1");
        keep(&upload("one", true), "3").unwrap();
        assert_eq!(read(store.download("2", "one")), "3");
        assert_eq!(store.artifacts("2").unwrap().len(), 1);
        let file = directory.path().join("artifacts/one/a.txt");
        assert_eq!(fs::read_to_string(file).unwrap(), "3");

        // Several files are an archive, and names can't lead elsewhere.
        let several = Upload {
            file: None,
            ..upload("two", false)
        };
        keep(&several, "zip").unwrap();
        assert!(directory.path().join("artifacts/two/two.zip").is_file());
        assert!(keep(&upload("../up", false), "x").is_err());

        // What was there before the run stays.
        let own = directory.path().join("artifacts/own");
        fs::create_dir(&own).unwrap();
        for overwrite in [false, true] {
            let exists = keep(&upload("own", overwrite), "x").unwrap_err();
            assert!(exists.ends_with("own exists already."), "{exists}");
        }
        assert!(own.is_dir());
    }

    #[test]
    fn conf_ci_21_caches_are_found_as_on_the_server() {
        let directory = tempfile::tempdir().unwrap();
        let store = local(directory.path());
        let save = |key: &str, version: &str| {
            let save = Save {
                key: key.to_owned(),
                version: version.to_owned(),
                sha256: hash(key),
            };
            // Two in the same millisecond are equally new.
            std::thread::sleep(std::time::Duration::from_millis(2));
            let content = format!("{key}\n{version}");
            let size = content.len() as u64;
            let saved = store.save_cache("1", &save, size, &mut content.as_bytes());
            saved.unwrap()
        };
        for key in ["deps-1", "deps-2", "other-1", "deps"] {
            assert!(save(key, "v1"), "{key}");
        }
        assert!(save("deps-3", "v2"));
        assert!(!save("deps-1", "v1"), "there's one already");

        for (key, others, expected) in [
            ("deps-1", &["other"][..], Some("deps-1")),
            // The newest that begins like the key goes before the others.
            ("deps-", &["other"], Some("deps-2")),
            ("deps-9", &["other", "deps-"], Some("other-1")),
            ("deps-9", &["none", "deps-"], Some("deps-2")),
            ("deps-3", &[], None),
        ] {
            let find = Find {
                key: key.to_owned(),
                restore_keys: others.iter().map(|&name| name.to_owned()).collect(),
                version: "v1".to_owned(),
            };
            // Of another run.
            let found = local(directory.path()).find_cache("2", &find).unwrap();
            let name = found.as_ref().map(|cache| cache.key.as_str());
            assert_eq!(name, expected, "{key} {others:?}");
            if let Some(cache) = found {
                let content = read(store.cache("2", &cache.id));
                assert_eq!(content, format!("{}\nv1", cache.key));
                assert_eq!(cache.size, content.len() as u64);
                assert_eq!(cache.sha256, hash(&cache.key));
            }
        }
        // Half of a file, as another program may leave it.
        fs::write(directory.path().join("caches/v1/broken"), "{\"key\"").unwrap();
        let find = Find {
            key: "deps-1".to_owned(),
            restore_keys: Vec::new(),
            version: "v1".to_owned(),
        };
        assert!(store.find_cache("2", &find).unwrap().is_some());
    }
}
