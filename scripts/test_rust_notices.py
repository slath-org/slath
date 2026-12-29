# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""The licenses that come with the binaries (rust_notices.py)."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import rust_notices  # noqa: E402


class Notices(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def crate(self, name, license_id="MIT", files=None, authors=()):
        folder = self.root / name
        folder.mkdir()
        for path, text in (files or {}).items():
            path = folder / path
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        return {"name": name, "version": "1.0.0", "license": license_id,
                "authors": list(authors), "manifest_path": str(folder / "Cargo.toml")}

    def test_every_text_is_there_once_with_the_crates_it_belongs_to(self):
        crates = [
            self.crate("one", files={"LICENSE-MIT": "MIT, by A\n", "src/lib.rs": "code"}),
            self.crate("two", files={"LICENSE": "MIT, by A", "NOTICE": "Thanks to B"}),
        ]
        text, missing = rust_notices.notices("slath", crates)
        self.assertEqual(missing, [])
        self.assertEqual(text.count("MIT, by A"), 1)
        self.assertIn("one 1.0.0\ntwo 1.0.0\n", text)
        self.assertIn("Thanks to B", text)
        self.assertNotIn("code", text.splitlines())
        self.assertIn("Rust standard library", text)

    def test_libraries_in_other_languages_inside_a_crate_count(self):
        crate = self.crate("sys", files={
            "LICENSE": "MIT, by A", "lib/zstd/COPYING": "BSD, by C", "lib/license.c": "int x;"})
        text, _ = rust_notices.notices("slath", [crate])
        self.assertIn("BSD, by C", text)
        self.assertNotIn("int x;", text)

    def test_a_crate_without_a_text_gets_that_of_its_license(self):
        crate = self.crate("bare", "Zlib OR MIT", authors=["D"])
        text, missing = rust_notices.notices("slath", [crate])
        self.assertEqual(missing, [])
        self.assertIn("bare 1.0.0, by D\n", text)

    def test_a_license_without_a_text_is_an_error(self):
        for license_id in ["Zlib", "MIT AND Zlib", None]:
            crate = self.crate(f"bare-{license_id}".replace(" ", "-"), license_id)
            _, missing = rust_notices.notices("slath", [crate])
            self.assertEqual(len(missing), 1, license_id)

    def test_only_the_runner_contains_musl(self):
        self.assertNotIn("musl libc", rust_notices.notices("slath", [])[0])
        self.assertIn("musl libc", rust_notices.notices("slath-runner", [])[0])


if __name__ == "__main__":
    unittest.main()
