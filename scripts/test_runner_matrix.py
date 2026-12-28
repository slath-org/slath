# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""The shape of the nightly matrix of the CI runner, and its report."""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github/workflows/runner-matrix.yml"


class Workflow(unittest.TestCase):
    def setUp(self):
        self.wf = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
        self.steps = {job: self.wf["jobs"][job]["steps"] for job in ("runner", "report")}

    def step(self, job: str, words: str) -> dict:
        found = [s for s in self.steps[job] if words in s.get("run", "")]
        self.assertEqual(len(found), 1, words)
        return found[0]

    def test_runs_nightly_on_both_architectures_and_in_each_mode(self):
        on = self.wf[True] if True in self.wf else self.wf["on"]
        self.assertIn("schedule", on)
        self.assertIn("workflow_dispatch", on)
        strategy = self.wf["jobs"]["runner"]["strategy"]
        self.assertIs(strategy["fail-fast"], False)
        cells = strategy["matrix"]
        self.assertEqual(cells, {"arch": ["x86_64", "aarch64"], "mode": ["podman", "docker", "host"]})
        self.assertEqual(self.step("runner", "cargo nextest")["if"], "matrix.mode == 'host'")
        for words in ("test-runner.sh", "SLATH_RUNNER_BIN="):
            self.assertEqual(self.step("runner", words)["if"], "matrix.mode != 'host'")

    def test_failures_go_to_an_issue_but_not_those_of_a_merge_request(self):
        report = self.wf["jobs"]["report"]
        self.assertEqual((report["needs"], report["if"]), ("runner", "always()"))
        self.assertEqual(report["permissions"], {"contents": "read", "issues": "write"})
        self.assertIn("github.event_name != 'pull_request'", self.step("report", "gh issue")["if"])

    @unittest.skipUnless(shutil.which("jq"), "needs jq")
    def test_the_report_names_every_cell(self):
        script = self.step("report", "jq -s")["run"]
        cells = [
            {"arch": "x86_64", "mode": "podman", "version": "5.4.2", "result": "success"},
            {"arch": "aarch64", "mode": "host", "version": "", "result": "failure"},
        ]
        with tempfile.TemporaryDirectory() as at:
            for n, cell in enumerate(cells):
                cell_at = Path(at, "cells", str(n), "cell.json")
                cell_at.parent.mkdir(parents=True)
                cell_at.write_text(json.dumps(cell, indent=2) + "\n")
            env = os.environ | {"GITHUB_STEP_SUMMARY": f"{at}/summary"}
            subprocess.run(["bash", "-eo", "pipefail", "-c", script], cwd=at, env=env, check=True)
            made = json.loads(Path(at, "report/compatibility.json").read_text())
            self.assertEqual(made, {"runner": cells[::-1]})
            text = Path(at, "summary").read_text()
        self.assertIn("| podman | 5.4.2 | x86_64 | success |", text)
        self.assertIn("| host |  | aarch64 | failure |", text)

    def test_actions_are_pinned_to_commits(self):
        for step in self.steps["runner"] + self.steps["report"]:
            if "uses" in step:
                self.assertRegex(step["uses"], r"@[0-9a-f]{40}$", step["uses"])


if __name__ == "__main__":
    unittest.main()
