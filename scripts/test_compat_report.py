# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""The nightly Git/jj matrix report and the shape of its workflow."""
import argparse
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compat_report  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github/workflows/compat-matrix.yml"

JUNIT = """<?xml version="1.0"?>
<testsuites><testsuite name="compat">
<testcase name="jj_prediction::conf_jj_09_predicted_ids_match_every_jj_release"/>
<testcase name="flow_parity::conf_jj_11_every_flow"><failure message="differ"/></testcase>
<testcase name="skipped"><skipped/></testcase>
</testsuite></testsuites>
"""

VERSIONS = """
[[git]]
version = "2.56.0"
sha256 = "x"
[[jj]]
version = "0.46.0"
sha256.x86_64 = "x"
"""


class Report(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        (self.dir / "versions.toml").write_text(VERSIONS)
        (self.dir / "junit.xml").write_text(JUNIT)

    def args(self, junit="junit.xml"):
        return argparse.Namespace(
            junit=str(self.dir / junit),
            git="/bin/git",
            jj=["/jj-0.46.0/bin/jj", "/jj-0.47.1/bin/jj"],
            versions=str(self.dir / "versions.toml"),
            preview=False,
        )

    def build(self, args):
        return compat_report.build(args, self.version_of, lambda git: ["sha1", "files"])

    def version_of(self, binary):
        return {"/bin/git": "2.56.0"}.get(binary) or binary.split("jj-")[1].split("/")[0]

    def test_names_clients_and_the_unpinned_latest_release(self):
        report, _ = self.build(self.args())
        self.assertEqual(
            report["clients"],
            [
                {"tool": "git", "version": "2.56.0", "pinned": True},
                {"tool": "jj", "version": "0.46.0", "pinned": True},
                {"tool": "jj", "version": "0.47.1", "pinned": False},
            ],
        )
        self.assertEqual(report["unpinned"], ["jj 0.47.1"])
        text = compat_report.markdown(report, [])
        self.assertIn("| jj | 0.47.1 | latest release, not pinned yet |", text)

    def test_says_which_formats_a_new_repository_gets(self):
        args = self.args()
        report, _ = self.build(args)
        self.assertIn("New repositories of this Git: sha1, files.", compat_report.markdown(report, []))
        args.preview = True
        report, _ = self.build(args)
        text = compat_report.markdown(report, [])
        self.assertIn("# Git 3.0 preview", text)
        self.assertIn("| git | 2.56.0 | pinned, built with the breaking changes of Git 3.0 |", text)

    def test_asks_git_itself_for_the_formats(self):
        git = shutil.which("git")
        if git is None:
            self.skipTest("no git")
        formats = compat_report.default_formats(git)
        self.assertIn(formats[0], ("sha1", "sha256"))
        self.assertIn(formats[1], ("files", "reftable"))

    def test_failures_and_a_missing_junit_file_are_not_green(self):
        report, problems = self.build(self.args())
        self.assertEqual(problems, ["1 tests failed"])
        self.assertEqual(report["tests"]["failures"], ["flow_parity::conf_jj_11_every_flow"])
        self.assertIn("`flow_parity::conf_jj_11_every_flow`", compat_report.markdown(report, problems))
        _, problems = self.build(self.args("missing.xml"))
        self.assertTrue(problems[0].startswith("no JUnit file"))


class Workflow(unittest.TestCase):
    def setUp(self):
        self.wf = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
        self.job = self.wf["jobs"]["compat-matrix"]
        self.run = "\n".join(s.get("run", "") for s in self.job["steps"])

    def test_runs_nightly(self):
        on = self.wf[True] if True in self.wf else self.wf["on"]
        self.assertIn("schedule", on)
        self.assertIn("workflow_dispatch", on)

    def test_pinned_clients_and_the_latest_jj_release(self):
        self.assertIn("scripts/install-git.sh", self.run)
        self.assertIn("just tools", self.run)
        self.assertIn("scripts/install-jj-latest.sh", self.run)
        self.assertIn("SLATH_TEST_JJ", self.run)
        self.assertIn("--test compat", self.run)
        self.assertIn("scripts/compat_report.py", self.run)

    def test_publishes_the_report_and_tracks_failures_in_an_issue(self):
        steps = self.job["steps"]
        upload = [s for s in steps if s.get("uses", "").startswith("actions/upload-artifact@")]
        self.assertEqual(len(upload), 1)
        self.assertEqual(upload[0].get("if"), "always()")
        issue = [s for s in steps if "gh issue" in s.get("run", "")]
        self.assertTrue(issue, "no step opens or annotates the tracking issue")
        self.assertIn("failure()", issue[0].get("if", ""))
        self.assertEqual(self.job["permissions"].get("issues"), "write")

    def test_the_preview_reports_failures_but_blocks_nothing(self):
        cells = {c["label"]: c for c in self.job["strategy"]["matrix"]["include"]}
        self.assertEqual(set(cells), {"compat-matrix", "git-3-preview"})
        self.assertFalse(cells["compat-matrix"]["preview"])
        self.assertTrue(cells["git-3-preview"]["preview"])
        self.assertEqual(self.job["continue-on-error"], "${{ matrix.preview }}")
        self.assertIs(self.job["strategy"]["fail-fast"], False)
        self.assertIn("scripts/install-git.sh --breaking-changes", self.run)
        # Each has an issue of its own, so neither closes the other's.
        for step in self.job["steps"]:
            if "gh issue" in step.get("run", ""):
                self.assertEqual(step["env"]["LABEL"], "${{ matrix.label }}")
                self.assertIn('--label "$LABEL"', step["run"])

    def test_actions_are_pinned_to_commits(self):
        for s in self.job["steps"]:
            if "uses" in s:
                self.assertRegex(s["uses"], r"@[0-9a-f]{40}\b", s["uses"])


class ReleaseNeedsTheMatrix(unittest.TestCase):
    def test_a_red_matrix_blocks_the_release(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn("compat-matrix.yml", release)


if __name__ == "__main__":
    unittest.main()
