"""Exercise failure paths of the behavior gate without a network or native build."""
from __future__ import annotations

import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import baseline


class GateTests(unittest.TestCase):
    def test_missing_duplicate_or_empty_group_stops_the_run(self):
        text = baseline.MANIFEST.read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as name, patch.object(baseline, "MANIFEST", Path(name) / "suite"):
            for damaged in (text.replace("[replay]", ""), text + "\n" + next(l for l in text.splitlines() if l.startswith("* ")),
                            text.replace("[stream]", "[unreviewed]")):
                baseline.MANIFEST.write_text(damaged, encoding="utf-8")
                with self.assertRaises(ValueError):
                    baseline.cases(False)

    def test_a_missing_or_ignored_case_is_not_a_pass(self):
        with patch.object(baseline.subprocess, "check_output", return_value=b"other: test\n"):
            with self.assertRaisesRegex(ValueError, "missing tests"):
                baseline.exercise(Path.cwd(), Path("fixture.exe"), {"tracking": ["track::e"]})
        with patch.object(baseline.subprocess, "check_output", return_value=b"track::e: test\n"):
            ignored = subprocess.CompletedProcess([], 0, b"test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured;")
            with patch.object(baseline.subprocess, "run", return_value=ignored), self.assertRaisesRegex(ValueError, "incomplete"):
                baseline.exercise(Path.cwd(), Path("fixture.exe"), {"tracking": ["track::e"]})

    def test_a_different_revision_policy_or_variant_cannot_ship(self):
        with tempfile.TemporaryDirectory() as name, patch.object(baseline, "revision", return_value="abc"):
            root = Path(name)
            with patch.object(baseline, "compile_tests", side_effect=[baseline.MANIFEST, Path(baseline.__file__)]), \
                    patch.object(baseline, "exercise"), patch.object(baseline.subprocess, "run"):
                baseline.run_all(root, False)
            baseline.verify_release(root, "abc")
            f = root / "target/baseline/abc.json"
            evidence = json.loads(f.read_text())
            for change in [{"revision":"xyz"}, {"variants":{"A":"0"*64}}, {"runner":"old"},
                           {"manifest":"old"}, {"tests":{}}, {"variants":{"A":"0"*64, "B":"0"*64}}]:
                f.write_text(json.dumps({**evidence, **change}))
                with self.assertRaises(ValueError):
                    baseline.verify_release(root, "abc")
            f.write_text(json.dumps(evidence))
            with patch.object(baseline, "compile_tests", side_effect=ValueError("build failed")):
                with self.assertRaises(ValueError):
                    baseline.run_all(root, False)
            with self.assertRaises(ValueError):
                baseline.verify_release(root, "abc")
