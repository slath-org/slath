# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Structure of .github/workflows/release.yml (release qualification):
the artifacts are built once, every qualification job uses them, and
nothing is published unless every required job succeeded."""
import re
import tomllib
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github/workflows/release.yml"
QUALIFY = ["tests", "e2e", "compose", "setup", "runner", "upgrade-matrix"]


def load():
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]


def needs(job):
    n = job.get("needs", [])
    return [n] if isinstance(n, str) else n


def scripts(job):
    return "\n".join(s.get("run", "") for s in job.get("steps", []))


class ReleaseWorkflow(unittest.TestCase):
    def test_conf_ops_09_publish_needs_a_gate_that_fails_on_any_non_success(self):
        jobs = load()
        self.assertEqual(needs(jobs["publish"]), ["gate"])
        gate = jobs["gate"]
        self.assertEqual(gate.get("if"), "always()")
        self.assertEqual(set(needs(gate)), {"preconditions", "build", "runner-macos", "programs", *QUALIFY})
        # Skipped and cancelled count as failures, not only "failure".
        self.assertIn('all(.[]; .result == "success")', scripts(gate))
        # Every job except the final two is required by the gate.
        self.assertEqual(set(jobs) - {"gate", "publish"}, set(needs(gate)))

    def test_conf_ops_09_qualification_runs_on_the_built_artifacts_only(self):
        jobs = load()
        for name in QUALIFY:
            job = jobs[name]
            self.assertEqual(needs(job), ["build"], name)
            uses = [s.get("uses", "") for s in job["steps"]]
            self.assertTrue(any(u.startswith("actions/download-artifact@") for u in uses), name)
            run = scripts(job)
            self.assertNotRegex(run, r"cargo build[^\n]*-p slath(-runner)?(\s|$)", name)
            self.assertNotIn("docker build", run, name)
            self.assertRegex(run, r"SLATH_(BIN|IMAGE|RUNNER_BIN)=", name)

    def test_conf_ops_09_images_are_pushed_by_digest_and_tagged_after_the_gate(self):
        jobs = load()
        build = scripts(jobs["build"])
        self.assertIn("push-by-digest=true", build)
        self.assertNotRegex(build, r"-t \"?\$IMAGE:")
        publish = scripts(jobs["publish"])
        self.assertIn("imagetools create", publish)
        self.assertIn("image-x86_64.digest", publish)
        self.assertIn("image-aarch64.digest", publish)
        # Published files are checked against the build job's hashes.
        self.assertRegex(publish, r"sha256sum -c \.\./artifacts/build-x86_64/slath-x86_64\.sha256")

    def test_conf_ops_09_the_report_has_the_size_of_every_image(self):
        jobs = load()
        self.assertIn("image-$ARCH.size.json", scripts(jobs["build"]))
        gate = scripts(jobs["gate"])
        self.assertIn('--image-size "$a=artifacts/build-$a/image-$a.size.json"', gate)
        for arch in (m["arch"] for m in jobs["build"]["strategy"]["matrix"]["include"]):
            self.assertRegex(gate, rf"for a in [^;]*\b{arch}\b")

    def test_conf_ops_09_a_release_has_the_runner_that_was_tested(self):
        jobs = load()
        self.assertIn("--target runner", scripts(jobs["build"]))
        arches = {m["arch"] for m in jobs["build"]["strategy"]["matrix"]["include"]}
        self.assertEqual(set(jobs["runner"]["strategy"]["matrix"]["arch"]), arches)
        publish = scripts(jobs["publish"])
        for arch in arches:
            self.assertIn(f"../artifacts/runner-{arch}/slath-runner-{arch}.sha256", publish)

    def test_conf_ops_09_the_runner_for_macos_is_tested_as_it_is_published(self):
        jobs = load()
        self.assertEqual(needs(jobs["runner-macos"]), ["preconditions"])
        steps = [s.get("run", "") for s in jobs["runner-macos"]["steps"]]
        [build] = [i for i, run in enumerate(steps) if "cargo build" in run]
        [test] = [i for i, run in enumerate(steps) if "cargo test" in run]
        self.assertLess(build, test)
        self.assertIn("SLATH_RUNNER_BIN=", steps[test])
        # The tests build one, too, but don't touch the one to publish.
        self.assertIn("shasum -a 256 -c slath-runner-macos.sha256", steps[test])
        publish = scripts(jobs["publish"])
        self.assertIn("artifacts/runner-macos/slath-*-macos dist/", publish)
        self.assertIn("../artifacts/runner-macos/slath-runner-macos.sha256", publish)

    def test_every_program_is_checked_for_the_systems_that_the_guides_promise(self):
        programs = load()["programs"]
        self.assertEqual(set(needs(programs)), {"build", "runner-macos"})
        [download] = [s for s in programs["steps"] if "download-artifact@" in s.get("uses", "")]
        [check] = [s for s in programs["steps"] if "eseifert/crossbin@" in s.get("uses", "")]
        self.assertEqual(download["with"]["pattern"], "{build,runner}-*")
        self.assertEqual(check["with"]["path"], download["with"]["path"])
        oldest = tomllib.loads((ROOT / "crossbin.toml").read_text(encoding="utf-8"))
        for guide, promise in [
            ("admin/install.md", f"glibc {oldest['min-glibc']} or newer"),
            ("ci/runner-setup.md", f"macOS {oldest['min-macos'].removesuffix('.0')} or newer"),
        ]:
            text = " ".join((ROOT / "docs" / guide).read_text(encoding="utf-8").split())
            self.assertIn(promise, text, guide)

    def test_a_release_has_the_licenses_of_what_the_binaries_contain(self):
        jobs = load()
        build = scripts(jobs["build"])
        self.assertIn("/usr/share/doc/slath/RUST-CRATES.txt", build)
        self.assertIn("slath-runner-licenses.txt", build)
        steps = [s.get("run", "") for s in jobs["publish"]["steps"]]
        [collect] = [run for run in steps if "sha256sum slath-* > SHA256SUMS" in run]
        copied = collect.index("cp artifacts/{build,runner}-x86_64/slath-*-licenses.txt dist/")
        # Listed and signed like the binaries.
        self.assertLess(copied, collect.index("SHA256SUMS"))
        dockerfile = (WORKFLOW.parent.parent.parent / "Dockerfile").read_text(encoding="utf-8")
        for program in ("slath", "slath-runner"):
            self.assertIn(f"rust_notices.py {program} --out", dockerfile)
        self.assertIn("COPY --from=build /out/RUST-CRATES.txt /usr/share/doc/slath/", dockerfile)

    def test_conf_supply_03_signing_is_verified_before_anything_is_published(self):
        publish = load()["publish"]
        self.assertEqual(publish["permissions"].get("id-token"), "write")
        self.assertEqual(publish["permissions"].get("attestations"), "write")
        steps = publish["steps"]
        names = [st.get("name", st.get("uses", "")) for st in steps]
        def index(pred):
            return next(i for i, st in enumerate(steps) if pred(st))
        attest = [i for i, st in enumerate(steps) if st.get("uses", "").startswith("actions/attest-build-provenance@")]
        self.assertEqual(len(attest), 2, names)
        files = steps[attest[0]]["with"]["subject-path"]
        self.assertIn("dist/slath-*", files)
        self.assertIn("dist/SHA256SUMS", files)
        self.assertEqual(steps[attest[1]]["with"]["push-to-registry"], True)
        verify = index(lambda st: "gh attestation verify" in st.get("run", ""))
        tags = index(lambda st: "-t \"$IMAGE:$v\"" in st.get("run", ""))
        release = index(lambda st: "gh release create" in st.get("run", ""))
        self.assertLess(max(attest), verify)
        self.assertLess(verify, tags)
        self.assertLess(verify, release)
        run = steps[verify]["run"]
        self.assertIn("--signer-workflow", run)
        self.assertIn("--source-ref", run)
        self.assertIn("--custom-trusted-root", run)
        self.assertIn("tampered", run)

    def test_jobs_that_pull_the_built_image_sign_in_to_read_it(self):
        # The image is pushed by digest before anything is published, and
        # the package may be private: pulling it needs the job's token.
        for name, job in load().items():
            run = scripts(job)
            if "docker pull" not in run or name == "build":
                continue
            self.assertEqual(job.get("permissions", {}).get("packages"), "read", name)
            self.assertLess(run.index("docker login ghcr.io"), run.index("docker pull"), name)

    def test_the_test_suite_has_the_pinned_jj_versions(self):
        self.assertIn("just tools", scripts(load()["tests"]))

    def test_browser_tests_run_in_shards_that_each_report(self):
        jobs = load()
        e2e = jobs["e2e"]
        shards = e2e["strategy"]["matrix"]["shard"]
        self.assertIn('--shard="$SHARD/', scripts(e2e))
        for n in shards:
            self.assertIn(f"e2e-{n}", scripts(jobs["gate"]))

    def test_the_scripts_tests_report_for_the_conformance_gate(self):
        # This file's conf_ops_09/conf_supply_03 tests count only as JUnit.
        jobs = load()
        self.assertIn("scripts/unittest_junit.py target/scripts/junit.xml", scripts(jobs["tests"]))
        uploads = [s["with"] for s in jobs["tests"]["steps"] if "upload-artifact" in s.get("uses", "")]
        self.assertIn({"name": "junit-scripts", "path": "target/scripts/junit.xml"}, uploads)
        self.assertRegex(scripts(jobs["gate"]), r"for j in [^;]*\bscripts\b")

    def test_red_nightlies_block_the_release(self):
        pre = scripts(load()["preconditions"])
        for wf in ["upgrade-matrix.yml", "oidc-providers.yml", "compat-matrix.yml", "runner-matrix.yml"]:
            self.assertIn(wf, pre)
        self.assertIn("--branch main", pre)
        self.assertIn('"schedule"', pre)
        self.assertIn('"workflow_dispatch"', pre)

    def test_actions_are_pinned_to_commits(self):
        for name, job in load().items():
            for s in job.get("steps", []):
                if "uses" in s:
                    self.assertRegex(s["uses"], r"@[0-9a-f]{40}$", f"{name}: {s['uses']}")


if __name__ == "__main__":
    unittest.main()


class Documentation(unittest.TestCase):
    def test_the_documentation_is_a_signed_release_file_and_no_key_is_needed(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        publish = load()["publish"]
        run = scripts(publish)
        # Built by the built image, packed with the files that get signed.
        self.assertIn("docs build --published", run)
        self.assertIn('dist/slath-docs-$v.tar.gz', run)
        names = [s.get("name", "") for s in publish["steps"]]
        self.assertLess(names.index("Collect the files to publish"), names.index("Sign the files (Sigstore, build provenance)"))
        # The website fetches it; this repository holds no key to it.
        self.assertNotIn("SLATH_ORG_DEPLOY_KEY", text)
        self.assertNotIn("slath-org/slath.org", text)


class ImageTags(unittest.TestCase):
    def test_pre_releases_get_only_their_own_tag(self):
        run = scripts(load()["publish"])
        self.assertIn('tags=(-t "$IMAGE:$v")', run)
        self.assertIn('[[ "$v" == *-* ]] || tags+=(-t "$IMAGE:${v%.*}" -t "$IMAGE:latest")', run)

