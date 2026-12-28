#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Cuts the power of a virtual machine that runs Slath, again and again, while
clients push and merge. Whatever the server has confirmed must be there after
the next start, and `git fsck` must find every repository whole.

The machine (scripts/power-cut/) runs in a container, so the computer needs
only Docker or Podman; with /dev/kvm it's faster. PostgreSQL runs in a
container of its own and keeps its data, which is the hardest case: the
database knows of every push that the machine might have lost.

A cut loses what was only in the machine's memory. What it has sent to its
disk stays, so this doesn't show a disk that loses its own cache.

With --no-sync, the calls that write data to the disk do nothing. That
shows whether the test would find a loss at all.

Usage: power_cut.py [--cuts 20] [--image slath:test] [--no-sync]
                    [--file-system ext4|xfs|btrfs] [--clients 4]
Exit status 1 if something was lost, unless --no-sync is given.
"""
import argparse
import base64
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

FILES = Path(__file__).resolve().parent / "power-cut"
POSTGRES = "docker.io/library/postgres:18"
REPO = "ada/power"
# How long the kernel may take without /dev/kvm, and Slath after it.
BOOT, START = 60, 240


def engine() -> str:
    names = [os.environ.get("SLATH_CONTAINER_ENGINE"), "docker", "podman"]
    found = next((n for n in names if n and shutil.which(n)), None)
    return found or sys.exit("This needs Docker or Podman.")


ENGINE = engine()


def run(*command: str, **more) -> str:
    done = subprocess.run(command, capture_output=True, text=True, **more)
    if done.returncode:
        raise RuntimeError(f"{' '.join(command[:4])} failed: {done.stderr.strip()[-2000:]}")
    return done.stdout.strip()


class Machine:
    """The virtual machine and its database, with fresh disks."""

    def __init__(self, image: str, fs: str, sync: bool):
        self.name = f"slath-power-{os.getpid()}-{random.randrange(10**6)}"
        self.vm, self.db = f"{self.name}-vm", f"{self.name}-db"
        run(ENGINE, "network", "create", self.name)
        run(ENGINE, "run", "-d", "--name", self.db, "--network", self.name, "-e", "POSTGRES_USER=slath",
            "-e", "POSTGRES_PASSWORD=slath", "-e", "POSTGRES_DB=slath", POSTGRES)
        address = run(ENGINE, "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", self.db)
        deadline = time.monotonic() + 60
        while subprocess.run([ENGINE, "exec", self.db, "pg_isready", "-q", "-h", "127.0.0.1", "-U", "slath"]).returncode:
            if time.monotonic() > deadline:
                raise RuntimeError("PostgreSQL doesn't start")
            time.sleep(1)
        self.port = random.randrange(20000, 30000)
        self.url = f"http://127.0.0.1:{self.port}"
        kvm = ["--device", "/dev/kvm"] if os.path.exists("/dev/kvm") else []
        run(ENGINE, "create", "--name", self.vm, "--network", self.name, "-v", f"{self.name}:/machine", *kvm,
            "-p", f"127.0.0.1:{self.port}:3000", image, fs, f"power-cut.db={address}", f"power-cut.url={self.url}",
            f"power-cut.sync={'yes' if sync else 'no'}")
        self.token = ""

    def boot(self) -> int:
        """Starts it, and returns where in the console this start begins.
        An emulated processor sometimes hangs in the kernel's first seconds:
        then it's switched off and on again."""
        for _ in range(5):
            seen = len(self.console())
            run(ENGINE, "start", self.vm)
            deadline = time.monotonic() + BOOT
            while time.monotonic() < deadline:
                if self.console()[seen:]:
                    return seen
                time.sleep(0.5)
            self.cut()
        raise RuntimeError(f"the machine doesn't boot\n{self.end_of_console()}")

    def start(self) -> list[str]:
        """Starts it, and returns what it said about its repositories."""
        seen = self.boot()
        deadline = time.monotonic() + START
        while time.monotonic() < deadline:
            said = self.console()[seen:]
            if failed := [s for s in said if s.startswith("failed")]:
                raise RuntimeError(f"the machine {failed[0]}\n{self.end_of_console()}")
            if "checked" in said and self.answers():
                self.token = next(s.split()[1] for s in said if s.startswith("token "))
                return said
            time.sleep(0.5)
        raise RuntimeError(f"the machine doesn't start\n{self.end_of_console()}")

    def logs(self) -> str:
        done = subprocess.run([ENGINE, "logs", self.vm], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return done.stdout.decode(errors="replace")

    def console(self) -> list[str]:
        return [m.strip() for m in re.findall(r"power-cut: ([^\r\n]*)", self.logs())]

    def end_of_console(self) -> str:
        return "\n".join(self.logs().splitlines()[-15:])

    def answers(self) -> bool:
        try:
            with urllib.request.urlopen(f"{self.url}/-/readyz", timeout=5) as r:
                return r.status == 200
        except OSError:
            return False

    def cut(self) -> None:
        run(ENGINE, "kill", "--signal", "KILL", self.vm)

    def remove(self) -> None:
        for what in (("rm", "-f", self.vm, self.db), ("volume", "rm", "-f", self.name), ("network", "rm", self.name)):
            subprocess.run([ENGINE, *what], capture_output=True)


class Client:
    """Pushes one branch again and again, and merges into main in between.
    Remembers what the server has confirmed, and what it was asked for since."""

    def __init__(self, machine: Machine, number: int, folder: Path):
        self.machine, self.name, self.folder = machine, f"client-{number}", folder / f"client-{number}"
        self.confirmed: dict[str, str] = {}
        self.asked: dict[str, set[str]] = {}
        # A file of each merge.
        self.merged: list[str] = []
        self.pushes = self.count = 0

    def git(self, *args: str) -> str:
        login = base64.b64encode(f"ada:{self.machine.token}".encode()).decode()
        env = {"PATH": os.environ["PATH"], "HOME": str(self.folder.parent), "GIT_CONFIG_GLOBAL": os.devnull,
               "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0", "GIT_CONFIG_COUNT": "3",
               "GIT_CONFIG_KEY_0": "user.name", "GIT_CONFIG_VALUE_0": "Ada",
               "GIT_CONFIG_KEY_1": "user.email", "GIT_CONFIG_VALUE_1": "ada@example.org",
               "GIT_CONFIG_KEY_2": "http.extraHeader", "GIT_CONFIG_VALUE_2": f"Authorization: Basic {login}"}
        return run("git", "-C", str(self.folder), *args, env=env, timeout=60)

    def api(self, method: str, path: str, body: dict) -> dict:
        req = urllib.request.Request(
            f"{self.machine.url}/api/v1/repos/{REPO}{path}", json.dumps(body).encode(), method=method,
            headers={"Authorization": f"Bearer {self.machine.token}", "Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.load(r)

    def push(self, branch: str) -> str:
        self.count += 1
        folder = self.folder / self.name / str(self.count % 7)
        folder.mkdir(parents=True, exist_ok=True)
        for n in range(3):
            (folder / f"{self.count}-{n}").write_text(f"{random.random()}\n" * random.randrange(1, 200))
        self.git("add", "-A")
        self.git("commit", "-q", "-m", f"Change {self.count} of {self.name}")
        oid, ref = self.git("rev-parse", "HEAD"), f"refs/heads/{branch}"
        self.asked.setdefault(ref, set()).add(oid)
        self.git("push", "-q", "--force", f"{self.machine.url}/{REPO}.git", f"HEAD:{ref}")
        self.confirmed[ref], self.asked[ref] = oid, set()
        self.pushes += 1
        return oid

    def merge(self) -> None:
        branch = f"{self.name}-{self.count}"
        head = self.push(branch)
        new = {"title": branch, "source_branch": branch, "target_branch": "main"}
        number = self.api("POST", "/merge-requests", new)["number"]
        strategy = random.choice(["merge-commit", "squash", "rebase"])
        self.api("POST", f"/merge-requests/{number}/merge", {
            "strategy": strategy, "expected_head_oid": head, "delete_source": False})
        self.merged.append(f"{self.name}/{self.count % 7}/{self.count}-0")
        self.take_main()

    def take_main(self) -> None:
        self.git("fetch", "-q", f"{self.machine.url}/{REPO}.git", "main")
        self.git("reset", "-q", "--hard", "FETCH_HEAD")

    def work(self, ends: threading.Event) -> None:
        while not ends.is_set():
            try:
                self.merge() if self.count % 3 == 2 else self.push(self.name)
            except urllib.error.HTTPError as e:
                # Such as somebody else's merge at the same moment.
                if e.code != 409:
                    print(f"  {self.name}: {e.code} {e.read()[:300]!r}")
            except (RuntimeError, OSError, subprocess.TimeoutExpired):
                time.sleep(0.2)


def lost(client: Client, refs: dict[str, str]) -> list[str]:
    """The branches that aren't where the server said they are."""
    return [f"{ref} is {refs.get(ref, 'gone')} instead of {oid}" for ref, oid in client.confirmed.items()
            if refs.get(ref) not in {oid} | client.asked[ref]]


class Trial:
    def __init__(self, args: argparse.Namespace, image: str):
        self.args, self.image = args, image
        self.clients: list[Client] = []
        self.folder = Path(tempfile.mkdtemp(prefix="slath-power-"))
        self.machine = Machine(image, args.file_system, not args.no_sync)
        try:
            self.machine.start()
            self.make_clients()
        except BaseException:
            self.remove()
            raise

    def make_clients(self) -> None:
        for n in range(self.args.clients):
            c = Client(self.machine, n, self.folder)
            c.folder.mkdir()
            c.git("init", "-q", "-b", "main")
            if n == 0:
                c.push("main")
                # From now on, main moves by merges.
                c.confirmed.pop("refs/heads/main")
            else:
                c.take_main()
            self.clients.append(c)

    def round(self) -> tuple[int, int, list[str]]:
        """Works, cuts the power, starts again, and says what was lost."""
        before = self.confirmed()
        ends = threading.Event()
        workers = [threading.Thread(target=c.work, args=(ends,), daemon=True) for c in self.clients]
        for w in workers:
            w.start()
        time.sleep(random.uniform(*self.args.seconds))
        ends.set()
        self.machine.cut()
        for w in workers:
            w.join()
        after = self.confirmed()
        said = self.machine.start()
        problems = [s for s in said if s.startswith("broken")]
        refs = {ref: oid for oid, ref in (s.split()[1:3] for s in said if s.startswith("ref "))}
        for c in self.clients:
            problems += lost(c, refs)
        problems += self.lost_merges(refs.get("refs/heads/main"))
        return after[0] - before[0], after[1] - before[1], problems

    def confirmed(self) -> tuple[int, int]:
        """How many pushes and merges the server has confirmed so far."""
        return sum(c.pushes for c in self.clients), sum(len(c.merged) for c in self.clients)

    def lost_merges(self, main: str | None) -> list[str]:
        c = self.clients[0]
        if main is None:
            return ["main is gone"]
        try:
            c.git("fetch", "-q", f"{self.machine.url}/{REPO}.git", "main")
            landed = set(c.git("ls-tree", "-r", "--name-only", "FETCH_HEAD").splitlines())
        except RuntimeError as e:
            return [f"main can't be fetched: {e}"]
        return [f"the merge of {f} isn't in main" for c in self.clients for f in c.merged if f not in landed]

    def remove(self) -> None:
        self.machine.remove()
        shutil.rmtree(self.folder, ignore_errors=True)


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--cuts", type=int, default=20)
    p.add_argument("--image", default="slath:test")
    p.add_argument("--no-sync", action="store_true")
    p.add_argument("--file-system", choices=["ext4", "xfs", "btrfs"], default="ext4")
    p.add_argument("--clients", type=int, default=4)
    p.add_argument("--seconds", type=float, nargs=2, default=(8, 20), metavar=("MIN", "MAX"),
                   help="how long clients work before a cut")
    args = p.parse_args()
    image = "localhost/slath-power-cut"
    run(ENGINE, "build", "-q", "--build-arg", f"SLATH={args.image}", "-t", image, str(FILES))
    print(f"{args.cuts} cuts, {args.file_system}, {'without' if args.no_sync else 'with'} syncing", flush=True)
    pushes = merges = bad = 0
    trial = None
    try:
        for n in range(1, args.cuts + 1):
            trial = trial or Trial(args, image)
            p_now, m_now, problems = trial.round()
            pushes, merges = pushes + p_now, merges + m_now
            print(f"cut {n}: {p_now} pushes and {m_now} merges confirmed, {len(problems) or 'no'} problems", flush=True)
            for problem in problems[:5]:
                print(f"  {problem}", flush=True)
            if problems:
                # What comes next would only find the same again.
                bad += 1
                trial.remove()
                trial = None
    finally:
        if trial:
            trial.remove()
    print(f"{pushes} pushes and {merges} merges confirmed; something was lost in {bad} of {args.cuts} cuts")
    return 1 if bad and not args.no_sync else 0


if __name__ == "__main__":
    sys.exit(main())
