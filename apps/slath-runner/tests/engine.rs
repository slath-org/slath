// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Jobs in containers of the real engines. `just test-runner` runs these
//! with Podman and Docker, and with a runner that needs no libraries of the
//! image.
#![allow(clippy::unwrap_used)]

#[path = "common/places.rs"]
mod places;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_runner_lib::engine::{self, Engine, Kind, Limits, Until};
use slath_runner_lib::git::Git;
use slath_runner_lib::job::{self, Way};
use slath_runner_lib::log::Log;
use slath_runner_lib::space::Storage;
use slath_runner_lib::steps::{Machine, Stop};
use slath_runner_lib::store::Store;
use slath_runner_lib::wire::{Bytes, Entry, EntryKind, Order, Said, receive, send};
use slath_runner_protocol::report::{End, JobResult};
use slath_runner_protocol::{Container, Health, Service, Task};
use tempfile::TempDir;

use places::places;

const SHELL: &str = "docker.io/library/busybox:1.37\
    @sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028";
const DATABASE: &str = "docker.io/valkey/valkey:9-alpine\
    @sha256:63acba13b60aa26caba528dd1db935fc635607daf043cd49f76162187059784c";

/// A tag that the Buildah project never moves, as the guide advises.
const BUILDER: &str = "quay.io/buildah/stable:v1.46.1-immutable\
    @sha256:12132e724a8a5c7e6970c3fced03f3db6c8077d9afa08803df274df4cf3de846";

const LIMITS: Limits = Limits {
    memory_bytes: 512 << 20,
    cpu_millis: 1000,
    processes: 200,
    disk_bytes: 200 << 20,
    may_change_users: false,
    may_build_images: false,
};

static GOES_ON: AtomicBool = AtomicBool::new(false);
static RUNS: AtomicU32 = AtomicU32::new(0);

fn within(seconds: u64) -> Until<'static> {
    Until {
        deadline: Instant::now() + Duration::from_secs(seconds),
        cancelled: &GOES_ON,
    }
}

/// A runner of its own for each test. What it made is gone at the end.
struct Runner {
    engine: Engine,
    program: &'static str,
    directory: TempDir,
    storage: Storage,
    shares: bool,
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.engine.remove_leftovers().unwrap();
    }
}

struct Job {
    client: Child,
    orders: Option<ChildStdin>,
    answers: BufReader<ChildStdout>,
    /// What its image sets.
    env: Vec<(String, String)>,
}

impl Runner {
    fn new(kind: Kind) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let id = directory.path().file_name().unwrap().to_str().unwrap();
        let id = format!("test-{}", id.trim_start_matches('.'));
        let program = match kind {
            Kind::Podman => "podman",
            Kind::Docker => "docker",
        };
        let engine = Engine::new(kind, PathBuf::from(program), &id).unwrap();
        assert!(!engine.version().unwrap().is_empty());
        let layout = engine.layout().unwrap();
        Self {
            engine,
            program,
            directory,
            storage: Storage::new(layout.root),
            shares: layout.shares_images,
        }
    }

    /// Makes the network and the job's container, and starts it.
    fn start(&self, task: &str) -> Job {
        self.start_with(task, SHELL, &LIMITS)
    }

    fn start_with(&self, task: &str, image: &str, limits: &Limits) -> Job {
        let helper = std::env::var_os("SLATH_RUNNER_BIN").unwrap();
        let helper = PathBuf::from(helper);
        let files = self
            .engine
            .stage(self.directory.path(), &helper, self.shares);
        let files = files.unwrap();
        self.engine.create_network(task).unwrap();
        self.engine.pull(image, within(300)).unwrap();
        let container = Container {
            image: image.to_owned(),
            env: Vec::new(),
        };
        let name = self.engine.create_job(task, &container, limits, &files);
        let mut client = self.engine.start_job(&name.unwrap()).unwrap();
        let mut job = Job {
            orders: client.stdin.take(),
            answers: BufReader::new(client.stdout.take().unwrap()),
            client,
            env: Vec::new(),
        };
        let Said::Ready { env } = job.answer() else {
            panic!("it isn't ready");
        };
        job.env = env;
        let entry = |name: &str| Entry {
            path: Bytes(name.as_bytes().to_vec()),
            kind: EntryKind::Directory,
        };
        job.send(&Order::Unpack {
            directory: "/slath".to_owned(),
            is_new: false,
            entries: ["work", "temp", "home"].map(entry).to_vec(),
            size: 0,
        });
        assert_eq!(job.answer(), Said::Written);
        job
    }

    /// Makes the repository `a/b`; returns what a run for it knows.
    fn code(&self) -> Value {
        let repository = self.directory.path().join("a/b.git");
        let git = |arguments: &[&str]| {
            let mut git = Command::new("git");
            git.args(["-c", "user.name=a", "-c", "user.email=a@example.org"]);
            git.args(["-c", "commit.gpgSign=false", "-c", "core.bare=false"]);
            let output = git.args(arguments).current_dir(&repository).output();
            String::from_utf8(output.unwrap().stdout)
                .unwrap()
                .trim()
                .to_owned()
        };
        if !repository.exists() {
            std::fs::create_dir_all(&repository).unwrap();
            git(&["init", "-qb", "main"]);
            std::fs::write(repository.join("test.sh"), "echo tested\n").unwrap();
            let action = "runs: {using: composite, steps: [{run: sh $GITHUB_ACTION_PATH/test.sh}]}";
            std::fs::write(repository.join("action.yml"), action).unwrap();
            git(&["add", "."]);
            git(&["commit", "-qm", "a"]);
        }
        json!({
            "repository": "a/b", "ref": "refs/heads/main", "sha": git(&["rev-parse", "HEAD"]),
            "server_url": "https://git.example.org",
        })
    }

    /// Runs a whole job; returns its end and its log.
    fn run(&self, job: Value) -> (End, Vec<String>) {
        self.run_with(job, true)
    }

    fn run_with(&self, job: Value, may_change_users: bool) -> (End, Vec<String>) {
        // Tests run side by side.
        let id = RUNS.fetch_add(1, Ordering::Relaxed);
        let task: Task = serde_json::from_value(json!({
            "id": format!("w{}-{id}", std::process::id()), "trust": "external", "token": "x",
            "secrets": {"KEY": "a-long-secret"}, "contexts": {"github": self.code()}, "job": job,
            "limits": {"seconds": 120, "log_bytes": 1_000_000, "output_bytes": 1000,
                "report_bytes": 1_000_000},
            "script_inputs": [],
        }))
        .unwrap();
        let helper = PathBuf::from(std::env::var_os("SLATH_RUNNER_BIN").unwrap());
        let way = Way::Containers {
            engine: self.engine.clone(),
            limits: Limits {
                may_change_users,
                ..LIMITS
            },
            files: self
                .engine
                .stage(self.directory.path(), &helper, self.shares)
                .unwrap(),
            image: SHELL.to_owned(),
            storage: self.storage.clone(),
        };
        let machine = Machine {
            name: "here".to_owned(),
            os: "Linux",
            arch: "X64",
        };
        let log = Arc::new(Mutex::new(Log::new(&task)));
        let git = Git {
            server: format!("file://{}", self.directory.path().display()),
            directory: self.directory.path().join("git"),
            ca_file: None,
            keeps_copies: false,
        };
        let (server, _) = places();
        let store: &dyn Store = &server;
        let around = (&machine, &git, Some(store));
        let end = job::run(&task, &way, around, &log, &Stop::default());
        let rows = log.lock().unwrap().report().rows;
        // Only services may go on until everything is removed.
        let name = format!("slath-{}", task.id);
        let running = ["ps", "--quiet", &format!("--filter=name=^{name}$")];
        // Docker needs a moment to notice.
        eventually("no step runs", || self.says(&running).is_empty());
        way.clear(&task.id);
        assert_eq!(self.left(&format!("slath-{}", task.id)), "");
        (end, rows.into_iter().map(|row| row.text).collect())
    }

    fn says(&self, arguments: &[&str]) -> String {
        let output = Command::new(self.program).args(arguments).output().unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// The containers and networks whose names start with this.
    fn left(&self, name: &str) -> String {
        let name = format!("name=^{name}");
        let format = "{{.Names}}";
        let containers = self.says(&["ps", "--all", "--filter", &name, "--format", format]);
        let networks = self.says(&["network", "ls", "--filter", &name, "--format", "{{.Name}}"]);
        containers + &networks
    }
}

impl Job {
    fn send(&mut self, order: &Order) {
        send(self.orders.as_mut().unwrap(), order).unwrap();
    }

    fn answer(&mut self) -> Said {
        receive(&mut self.answers).unwrap().unwrap()
    }

    fn run(&mut self, script: &str) -> (Vec<String>, Option<i32>) {
        self.send(&Order::Run {
            id: 1,
            program: "/bin/sh".to_owned(),
            arguments: vec!["-c".to_owned(), script.to_owned()],
            env: self.env.clone(),
            directory: "/slath/work".to_owned(),
        });
        let mut lines = Vec::new();
        loop {
            match self.answer() {
                Said::Printed { line, .. } => lines.push(line),
                Said::Ended { code, .. } => return (lines, code),
                other => panic!("{other:?}"),
            }
        }
    }
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A container can use only itself, and the limits hold.
fn is_isolated(kind: Kind) {
    let runner = Runner::new(kind);
    let task = format!("a{}", std::process::id());
    let mut job = runner.start(&task);
    let name = format!("slath-{task}");
    let format = "{{.HostConfig.Privileged}} {{.HostConfig.LogConfig.Type}} \
        {{.HostConfig.Memory}} {{.HostConfig.MemorySwap}} {{.HostConfig.PidsLimit}} \
        {{len .HostConfig.Devices}} {{len .NetworkSettings.Networks}}";
    let settings = runner.says(&["inspect", "--format", format, &name]);
    assert_eq!(settings, "false none 536870912 536870912 200 0 1");
    // Podman puts the helper there as an image, and keeps what the job
    // writes beside it with the container.
    let format = "{{range .Mounts}}{{.Type}} {{.Destination}} {{.Source}}\n{{end}}";
    let mounts = runner.says(&["inspect", "--format", format, &name]);
    let id = runner.says(&["inspect", "--format", "{{.Id}}", &name]);
    for mount in mounts.lines().filter(|line| !line.is_empty()) {
        assert_eq!(kind, Kind::Podman, "{mount}");
        let source = mount.strip_prefix("image /slath localhost/slath-runner:");
        let changes = mount.strip_prefix("bind /slath ");
        let is_own = changes.is_some_and(|path| path.contains(&format!("/{id}/")));
        assert!(source.is_some() || is_own, "{mount}");
    }
    let options = runner.says(&["inspect", "--format", "{{.HostConfig.SecurityOpt}}", &name]);
    assert_eq!(options, "[no-new-privileges]");

    let (lines, _) = job.run("grep -E '^(Cap|NoNewPrivs)' /proc/self/status | cut -f 2 | sort -u");
    assert_eq!(lines, ["0000000000000000", "1"]);
    let (lines, _) = job.run("cat /sys/fs/cgroup/memory.max /sys/fs/cgroup/pids.max; ls /slath");
    assert_eq!(
        lines,
        ["536870912", "200", "home", "slath-runner", "temp", "work"]
    );
    // No socket of an engine and nothing of this machine.
    let home = std::env::var("HOME").unwrap();
    let (_, code) = job.run(&format!(
        "ls {home} /var/run/docker.sock /run/podman 2>/dev/null"
    ));
    assert_ne!(code, Some(0));
    let (lines, _) = job.run("echo x > a && cat a && pwd");
    assert_eq!(lines, ["x", "/slath/work"]);
    // Git works only in directories of its own user.
    let (lines, _) = job.run("test $(stat -c %u .) = $(id -u) && echo mine");
    assert_eq!(lines, ["mine"]);

    runner.engine.remove(&task).unwrap();
    assert_eq!(runner.left(&name), "");
}

/// Services are found by name and at `localhost`, and the job waits until
/// they're ready.
fn has_services(kind: Kind) {
    let runner = Runner::new(kind);
    let task = format!("s{}", std::process::id());
    let mut job = runner.start(&task);
    runner.engine.pull(DATABASE, within(120)).unwrap();
    let mut service = Service {
        name: "cache".to_owned(),
        image: DATABASE.to_owned(),
        env: Vec::new(),
        ports: Vec::new(),
        health: None,
    };
    let env = vec![("SHOWN".to_owned(), "a 'b' $HOME".to_owned())];
    let limits = Limits {
        may_change_users: true,
        ..LIMITS
    };
    let started = runner.engine.start_service(&task, &service, &env, &limits);
    let address = started.unwrap();
    let mut health = Health {
        command: "valkey-cli ping && test \"$SHOWN\" = \"a 'b' \\$HOME\"".to_owned(),
        interval_ms: Some(500),
        timeout_ms: None,
        start_period_ms: None,
        retries: Some(20),
    };
    let wait = |service: &Service, health: &Health| {
        runner.engine.wait_for(&task, service, health, within(30))
    };
    wait(&service, &health).unwrap();
    let ping = |at: &str| format!("printf 'PING\\r\\n' | nc -w 2 {at} 6379 | tr -d '\\r'");
    assert_eq!(job.run(&ping("cache")).0, ["+PONG"]);
    job.send(&Order::Forward {
        port: Some(6379),
        to: format!("{address}:6379").parse().unwrap(),
        is_udp: false,
    });
    assert_eq!(job.answer(), Said::Listening { port: 6379 });
    assert_eq!(job.run(&ping("localhost")).0, ["+PONG"]);
    // The same for a name server, at a port that otherwise only root can
    // use, and over UDP.
    let (lines, _) = job.run(
        "echo 'db.test 10.1.2.3' > names; (dnsd -c names -p 53 > /dev/null 2>&1 &); hostname -i",
    );
    job.send(&Order::Forward {
        port: Some(5353),
        to: format!("{}:53", lines[0].trim()).parse().unwrap(),
        is_udp: true,
    });
    assert_eq!(job.answer(), Said::Listening { port: 5353 });
    let ask = "nslookup -port=5353 -type=a db.test 127.0.0.1 | grep -o 10.1.2.3";
    assert_eq!(job.run(ask).0, ["10.1.2.3"]);
    assert!(
        runner
            .engine
            .log_of(&task, &service)
            .unwrap()
            .contains("Ready")
    );

    // One that never is, and one that has ended.
    health.command = "echo no >&2; false".to_owned();
    health.retries = Some(2);
    let error = wait(&service, &health).unwrap_err().to_string();
    assert!(error.contains("`cache` isn’t ready"), "{error}");
    service.name = "gone".to_owned();
    service.image = SHELL.to_owned();
    let started = runner.engine.start_service(&task, &service, &env, &LIMITS);
    started.unwrap();
    let error = wait(&service, &health).unwrap_err().to_string();
    assert!(error.contains("`gone` has ended"), "{error}");
}

/// Whole jobs, and what they say if one can't start.
fn runs_jobs(kind: Kind) {
    let runner = Runner::new(kind);
    let run = |script: &str| json!({"action": {"run": {"script": script}}});
    let ask = |at: &str| {
        let words = "printf 'AUTH a-long-secret\\r\\nPING\\r\\n'";
        format!("{words} | nc -w 2 {at} 6379 | tr -d '\\r'")
    };
    let options = "--requirepass ${{ secrets.KEY }}";
    let mut shown = run("echo $KEY");
    shown["env"] = json!([{"name": "KEY", "value": "${{ secrets.KEY }}"}]);
    let checkout = json!({"action": {"use": {"action": {"built_in": "actions/checkout"}}}});
    let test = run("sh test.sh && test $(stat -c %u .git) = $(id -u) && echo x >> test.sh");
    // The checkout changes its file, so the action must have its own.
    let commit = runner.code()["sha"].clone();
    let action = json!({"remote": {"repository": "a/b", "path": "", "commit": commit}});
    let action = json!({"action": {"use": {"action": action}}});
    let (end, log) = runner.run(json!({
        "id": "a", "name": "a",
        "steps": [run(&ask("cache")), run(&ask("localhost")), shown, checkout, test, action],
        "services": [{
            "name": "cache", "image": DATABASE, "ports": [{"published": 6379, "inside": 6379}],
            "env": [{"name": "VALKEY_EXTRA_FLAGS", "value": options}],
            "health": {"command": "valkey-cli ping", "interval_ms": 300, "retries": 30},
        }],
    }));
    assert_eq!(end.result, JobResult::Success, "{end:?} {log:?}");
    let count = |line: &str| log.iter().filter(|l| *l == line).count();
    assert_eq!(
        (count("+OK"), count("+PONG"), count("***")),
        (2, 2, 1),
        "{log:?}"
    );

    // By the step, and by the action from its own copy.
    assert_eq!(count("tested"), 2, "{log:?}");

    // It would change to a user of its own.
    let database = json!({"id": "a", "name": "a", "steps": [], "services": [{
        "name": "cache", "image": DATABASE,
        "health": {"command": "valkey-cli ping", "interval_ms": 300, "retries": 30},
    }]});
    let (end, log) = runner.run_with(database, false);
    let message = end.message.unwrap();
    assert!(
        message.contains("`cache` has ended. If its image"),
        "{message} {log:?}"
    );
    // With what it has printed.
    assert!(log.iter().any(|l| l.starts_with("cache: ")), "{log:?}");

    let no_such = json!({"image": "localhost/no/such:1"});
    let (end, _) = runner.run(json!({"id": "a", "name": "a", "steps": [], "container": no_such}));
    let message = end.message.unwrap();
    assert_eq!(end.result, JobResult::Error);
    assert!(
        message.contains("the image `localhost/no/such:1` can’t be fetched: "),
        "{message}"
    );
}

/// A job that takes all it can get harms only itself, and says why.
fn holds_limits(kind: Kind) {
    let runner = Runner::new(kind);
    let run = |script: &str| {
        let action = json!({"run": {"script": script}});
        json!({"action": action, "continue_on_error": "true"})
    };
    let many = "i=0; while [ $i -lt 400 ]; do sleep 60 & i=$((i + 1)); done; echo started all";
    let (end, log) = runner.run(json!({
        "id": "a", "name": "a",
        "steps": [
            run("tail /dev/zero; echo tail $?"),
            run("echo memory is back"),
            run(many),
            run("echo one more"),
        ],
    }));
    let has = |line: &str| log.iter().any(|l| l == line);
    let killed = "##[error]The step ended with exit code 137.";
    assert!(has(killed), "{end:?} {log:?}");
    assert!(has("memory is back"), "{end:?} {log:?}");
    assert!(!has("started all"), "{end:?} {log:?}");
    // What a step leaves in the background goes on until the job ends.
    let full = "too many processes are still running";
    assert!(log.iter().any(|l| l.ends_with(full)), "{end:?} {log:?}");
    assert_eq!(end.result, JobResult::Success, "{log:?}");
    let next = json!({"id": "a", "name": "a", "steps": [run("echo as new")]});
    let (end, log) = runner.run(next);
    assert_eq!(end.result, JobResult::Success, "{end:?}");
    assert!(log.iter().any(|l| l == "as new"), "{log:?}");
}

/// A job can't fill the disk.
fn guards_the_disk(kind: Kind) {
    let mut runner = Runner::new(kind);
    let is_ended = |because: &str, runner: &Runner| {
        let script = "dd if=/dev/zero of=big bs=1M count=250; echo written; sleep 110";
        let step = json!({"action": {"run": {"script": script}}});
        let (end, log) = runner.run(json!({"id": "a", "name": "a", "steps": [step]}));
        let message = end.message.unwrap_or_default();
        assert_eq!(end.result, JobResult::Error, "{message} {log:?}");
        assert!(message.contains(because), "{message} {log:?}");
    };
    is_ended("has written more than 0.2 GiB", &runner);

    // Too little is left for the engine itself.
    runner.storage.reserve_bytes = u64::MAX;
    is_ended("almost no space left", &runner);
}

/// Nothing is left of a runner that was killed, and it removes only its
/// own.
fn leaves_nothing(kind: Kind) {
    let (runner, other) = (Runner::new(kind), Runner::new(kind));
    let [mine, theirs] = ["l", "o"].map(|name| format!("{name}{}", std::process::id()));
    let (mut job, _kept) = (runner.start(&mine), other.start(&theirs));
    job.run("sleep 300 &");
    // As if the runner were gone, with its end of the pipe.
    job.orders = None;
    let name = format!("slath-{mine}");
    let state = || runner.says(&["inspect", "--format", "{{.State.Running}}", &name]);
    eventually("the container ends by itself", || state() == "false");
    let _ = job.client.wait().unwrap();

    // The engine's client can be killed, too.
    let second = format!("m{}", std::process::id());
    let mut job = runner.start(&second);
    engine::kill(&mut job.client).unwrap();
    let mut rest = String::new();
    let _ = job.answers.read_line(&mut rest);

    runner.engine.remove_leftovers().unwrap();
    assert_eq!(runner.left(&name), "");
    assert_eq!(runner.left(&format!("slath-{second}")), "");
    assert_ne!(runner.left(&format!("slath-{theirs}")), "");
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_isolates_jobs() {
    is_isolated(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_04_docker_isolates_jobs() {
    is_isolated(Kind::Docker);
}

/// With seven rights in a container that's as closed as any other.
#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_lets_jobs_build_images() {
    let runner = Runner::new(Kind::Podman);
    let task = format!("b{}", std::process::id());
    let limits = Limits {
        may_change_users: true,
        may_build_images: true,
        ..LIMITS
    };
    let layout = runner.engine.layout().unwrap();
    runner.engine.can_give(&layout, &limits).unwrap();
    let mut job = runner.start_with(&task, BUILDER, &limits);
    let format =
        "{{.HostConfig.Privileged}} {{len .HostConfig.Devices}} {{.HostConfig.SecurityOpt}}";
    let settings = runner.says(&["inspect", "--format", format, &format!("slath-{task}")]);
    assert_eq!(settings, "false 0 [no-new-privileges]");
    // CHOWN, DAC_OVERRIDE, FOWNER, SETGID, SETUID, SYS_CHROOT, SETFCAP.
    let (lines, _) = job.run("grep CapBnd /proc/self/status | cut -f 2");
    assert_eq!(lines, ["00000000800400cb"]);

    // A step of the build is another user than the job, so it can't read
    // what the job has.
    let (lines, code) = job.run(&format!(
        "echo topsecret > /key; (KEY=topsecret sleep 100 > /dev/null 2>&1 &)
        cat > Containerfile <<'END'
FROM {SHELL}
RUN adduser -D app && echo built > /made && chown app /made
RUN ! grep -s topsecret /key /proc/[0-9]*/environ /proc/[0-9]*/root/key
USER app
RUN echo by $(whoami) >> /made
CMD [\"cat\", \"/made\"]
END
        export HOME=/slath/home
        buildah --storage-driver overlay build -t made . > log 2>&1 || {{ tail -n 20 log; exit 1; }}
        buildah --storage-driver overlay push -q made oci-archive:made.tar && test -s made.tar
        at=$(buildah --storage-driver overlay from made)
        buildah --storage-driver overlay run $at cat /made"
    ));
    assert_eq!(
        (lines, code),
        (vec!["built".to_owned(), "by app".to_owned()], Some(0))
    );
    runner.engine.remove(&task).unwrap();
    assert_eq!(runner.left(&format!("slath-{task}")), "");
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_holds_limits() {
    holds_limits(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_04_docker_holds_limits() {
    holds_limits(Kind::Docker);
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_guards_the_disk() {
    guards_the_disk(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_04_docker_guards_the_disk() {
    guards_the_disk(Kind::Docker);
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_10_podman_runs_services() {
    has_services(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_10_docker_runs_services() {
    has_services(Kind::Docker);
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_keeps_nothing_of_a_killed_runner() {
    leaves_nothing(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_04_docker_keeps_nothing_of_a_killed_runner() {
    leaves_nothing(Kind::Docker);
}

/// A job without a container of its own has made files with the engine that
/// don't belong to the runner's user.
fn on_the_machine(engine: &str, arguments: &[&str]) -> (TempDir, Way) {
    let directory = TempDir::new().unwrap();
    std::fs::create_dir_all(directory.path().join("job/work")).unwrap();
    let mut command = Command::new(engine);
    command.args(arguments);
    command.current_dir(directory.path().join("job/work"));
    assert!(command.status().unwrap().success());
    let way = Way::Host {
        directory: directory.path().to_owned(),
        helper: PathBuf::new(),
    };
    (directory, way)
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_files_of_other_ids_are_removed() {
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("kept"), "").unwrap();
    // Podman keeps the mount, as it does with those of killed containers. In
    // a directory that only Podman can change, it stays until the end.
    let script = format!(
        "mkdir -p a/m && touch a/b && mount --bind {} a/m && chmod 700 a && chown 1000:1000 a",
        outside.path().display()
    );
    let (directory, way) = on_the_machine("podman", &["unshare", "sh", "-c", &script]);
    let job = directory.path().join("job");
    assert!(
        std::fs::remove_dir_all(&job).is_err(),
        "it's hard to remove"
    );
    way.clear("job");
    assert!(!job.exists() && outside.path().join("kept").exists());
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_04_docker_files_of_root_dont_stop_the_runner() {
    let docker = |directory: &std::path::Path, script: &str| -> Vec<String> {
        let volume = format!("{}:/job", directory.display());
        let all = ["run", "--rm", "-v", &volume, SHELL, "sh", "-c", script];
        all.map(str::to_owned).to_vec()
    };
    let (directory, way) = on_the_machine("docker", &["version"]);
    let make = docker(
        directory.path(),
        "mkdir /job/job/work/a && touch /job/job/work/a/b",
    );
    assert!(
        Command::new("docker")
            .args(make)
            .status()
            .unwrap()
            .success()
    );
    std::fs::create_dir(directory.path().join("other")).unwrap();
    assert_eq!(way.clean(), Ok(()));
    assert!(!directory.path().join("other").exists());
    // Only root can do that.
    let remove = docker(directory.path(), "rm -rf /job/job");
    assert!(
        Command::new("docker")
            .args(remove)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_jobs_share_only_the_program() {
    let runner = Runner::new(Kind::Podman);
    let [first, second] = ["p", "q"].map(|name| format!("{name}{}", std::process::id()));
    let mut job = runner.start(&first);
    let (_, code) = job.run("cd /slath && rm slath-runner && echo x > slath-runner && echo y > y");
    assert_eq!(code, Some(0));
    let mut job = runner.start(&second);
    let (lines, _) = job.run("ls /slath; test $(wc -c < /slath/slath-runner) -gt 2 && echo whole");
    let expected = ["home", "slath-runner", "temp", "work", "whole"];
    assert_eq!(lines, expected);

    // Somebody cleans up the images while jobs run.
    let id = runner.directory.path().file_name().unwrap();
    let id = id.to_str().unwrap().trim_start_matches('.');
    let image = format!("localhost/slath-runner:test-{id}");
    let images = || runner.says(&["images", "--quiet", &image]);
    assert_ne!(images(), "");
    runner.says(&["image", "rm", &image]);
    assert_eq!(images(), "");
    for task in [&first, &second] {
        runner.engine.remove(task).unwrap();
        assert_eq!(runner.left(&format!("slath-{task}")), "");
    }
    let networks = runner.says(&["network", "ls", "--format", "{{.Name}}"]);
    assert!(!networks.contains(&first), "{networks}");
    let empty = || runner.run(json!({"id": "a", "name": "a", "steps": []}));
    let (end, log) = empty();
    assert_eq!(end.result, JobResult::Success, "{end:?} {log:?}");
    assert_ne!(images(), "");
    // As if Podman had lost what's in it.
    runner.says(&["image", "rm", &image]);
    let nothing = runner.directory.path().join("nothing.tar");
    std::fs::write(&nothing, [0; 1024]).unwrap();
    runner.says(&["import", nothing.to_str().unwrap(), &image]);
    let (end, log) = empty();
    assert_eq!(end.result, JobResult::Success, "{end:?} {log:?}");
    runner.engine.remove_leftovers().unwrap();
    assert_eq!(images(), "");
}

/// A runner that's registered again has another ID, and another image.
#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn podman_keeps_no_image_of_an_earlier_id() {
    let mut runner = Runner::new(Kind::Podman);
    let other = Runner::new(Kind::Podman);
    if !runner.shares {
        return;
    }
    let task = |name: &str| format!("{name}{}", std::process::id());
    let has_image = |of: &Runner, suffix: &str| {
        let id = of.directory.path().file_name().unwrap();
        let id = id.to_str().unwrap().trim_start_matches('.');
        let image = format!("localhost/slath-runner:test-{id}{suffix}");
        !of.says(&["images", "--quiet", &image]).is_empty()
    };
    drop((runner.start(&task("r")), other.start(&task("u"))));
    assert!(has_image(&runner, "") && has_image(&other, ""));
    runner.engine.remove_leftovers().unwrap();
    drop(runner.start(&task("r")));
    runner.engine.remove(&task("r")).unwrap();
    // The same directory, as after `slath-runner register --replace`.
    let id = runner.directory.path().file_name().unwrap();
    let id = id.to_str().unwrap().trim_start_matches('.');
    let program = PathBuf::from(runner.program);
    runner.engine = Engine::new(Kind::Podman, program, &format!("test-{id}-again")).unwrap();
    drop(runner.start(&task("t")));
    assert!(!has_image(&runner, ""));
    assert!(has_image(&runner, "-again") && has_image(&other, ""));
}

/// `slath-runner doctor` starts a container itself.
fn doctor_agrees(kind: Kind) {
    let runner = Runner::new(kind);
    let config = runner.directory.path().join("config.toml");
    let state = runner.directory.path().join("state");
    let text = format!(
        "state_dir = {state:?}\n[container]\nengine = \"{}\"\nmemory_mib = 128\n",
        kind.to_string().to_lowercase()
    );
    std::fs::write(&config, text).unwrap();
    let program = std::env::var_os("SLATH_RUNNER_BIN").unwrap();
    let mut doctor = Command::new(program);
    doctor.arg("--config").arg(config).arg("doctor");
    let output = doctor.output().unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    let is_fine = |code: &str| {
        said.lines()
            .any(|line| line.starts_with(&format!("ok   {code} ")))
    };
    assert!(
        is_fine("engine.works") && is_fine("engine.container"),
        "{said}"
    );
    assert_eq!(runner.left("slath-doctor"), "");
    let images = runner.says(&["images", "--format", "{{.Repository}}:{{.Tag}}"]);
    for left in ["localhost/slath-runner-check", "slath-runner:doctor-"] {
        assert!(!images.contains(left), "{images}");
    }
    // It made no directory for a runner that there isn't.
    assert!(!state.exists());
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn doctor_tries_podman_out() {
    doctor_agrees(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn doctor_tries_docker_out() {
    doctor_agrees(Kind::Docker);
}

#[test]
#[ignore = "needs Podman; run `just test-runner`"]
fn conf_ci_04_podman_runs_jobs() {
    runs_jobs(Kind::Podman);
}

#[test]
#[ignore = "needs Docker; run `just test-runner`"]
fn conf_ci_04_docker_runs_jobs() {
    runs_jobs(Kind::Docker);
}
