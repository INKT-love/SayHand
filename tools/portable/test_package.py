"""Offline synthetic tests: no real binaries, Git writes, or installed data."""

from __future__ import annotations

import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch
import zipfile


SPEC = importlib.util.spec_from_file_location("portable_package", Path(__file__).with_name("package.py"))
assert SPEC and SPEC.loader
pack = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pack)

COMMIT = "0123456789abcdef0123456789abcdef01234567"
STAMP = 1798546956


class FakeGit:
    """Only supports the read-only Git calls made by the real packager."""

    def __init__(self):
        self.calls = []
        self.files = {name: f"committed resource: {name}\n".encode() for name in pack.SOURCE_FILES}
        self.files["Cargo.toml"] = b'[package]\nname = "sayhand"\nversion = "0.3.0"\n'
        self.files[".env.example"] = b"# Names only, no credential values\nOPENAI_API_KEY=\nDEEPSEEK_API_KEY=\n"
        self.files["defaults/settings.toml"] = b'[model]\nprovider = "openai"\n'
        self.modes = {}

    def __call__(self, repo, *args):
        self.calls.append(args)
        if args == ("rev-parse", "--verify", f"{COMMIT}^{{commit}}"):
            return f"{COMMIT}\n".encode()
        if args == ("show", "-s", "--format=%ct", COMMIT):
            return f"{STAMP}\n".encode()
        if args[:4] == ("ls-tree", "-z", COMMIT, "--") and len(args) == 5:
            name = args[4]
            if name not in self.files:
                return b""
            mode = self.modes.get(name, "100644")
            return f"{mode} blob {'a' * 40}\t{name}\0".encode()
        if args[0] == "show" and len(args) == 2 and args[1].startswith(COMMIT + ":"):
            return self.files[args[1].split(":", 1)[1]]
        raise AssertionError(f"Unexpected Git call: {args}")


class PackagingTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="sayhand-package-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bins = self.root / "synthetic-build"
        self.bins.mkdir()
        (self.bins / "sayhand.exe").write_bytes(b"SYNTHETIC GUI BINARY\0")
        (self.bins / "terminal.exe").write_bytes(b"SYNTHETIC CLI BINARY\0")
        self.licenses = self.root / "synthetic-licenses.txt"
        self.licenses.write_text("Synthetic dependency\nPermission for test fixtures only.\n", encoding="utf-8")
        self.fake = FakeGit()
        self.patcher = patch.object(pack, "git", self.fake)
        self.patcher.start()
        self.addCleanup(self.patcher.stop)

    def make(self, output="out", variant="A", commit=COMMIT):
        return pack.package(
            repo=self.root,
            bin_dir=self.bins,
            licenses=self.licenses,
            output_dir=self.root / output,
            variant=variant,
            commit=commit,
        )

    def test_exact_whitelist_ignores_working_tree_and_runtime_data(self):
        # Poisoned nearby files must not be traversed or included. These are
        # inert synthetic markers, not actual credentials or installed data.
        for name in ("settings.toml", ".env", "logs/run.txt", "speech/config.json", "private/token.txt", "assets/extra.txt"):
            path = self.bins / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"UNTRACKED SYNTHETIC MARKER")
        (self.root / "defaults").mkdir()
        (self.root / "defaults/settings.toml").write_bytes(b"UNCOMMITTED SETTINGS MARKER")
        folder, archive = self.make()
        expected = set(pack.SOURCE_FILES) | set(pack.RUNTIME_COPIES) | {
            "sayhand.exe", "sayhand.com", "THIRD-PARTY-LICENSES.txt", "build-info.json", "SHA256SUMS"
        }
        actual = {path.relative_to(folder).as_posix() for path in folder.rglob("*") if path.is_file()}
        self.assertEqual(expected, actual)
        self.assertEqual((folder / "settings.toml").read_bytes(), self.fake.files["defaults/settings.toml"])
        self.assertEqual((folder / "sayhand.com").read_bytes(), (self.bins / "terminal.exe").read_bytes())
        for target, source in pack.RUNTIME_COPIES.items():
            self.assertEqual((folder / target).read_bytes(), self.fake.files[source])
        with zipfile.ZipFile(archive) as zipped:
            self.assertEqual(set(zipped.namelist()), {f"{folder.name}/{name}" for name in expected})
            for name in zipped.namelist():
                self.assertNotIn(b"SYNTHETIC MARKER", zipped.read(name))

    def test_manifest_covers_all_payload_and_contains_no_input_paths(self):
        folder, _ = self.make()
        info_bytes = (folder / "build-info.json").read_bytes()
        info = json.loads(info_bytes)
        self.assertEqual(info["source_commit"], COMMIT)
        self.assertEqual(info["variant"], "A")
        self.assertEqual(info["cargo_features"], [])
        self.assertFalse(info["binaries_executed"])
        self.assertFalse(info["services_contacted"])
        self.assertNotIn(self.root.name, info_bytes.decode())
        for path, digest in info["input_file_sha256"].items():
            self.assertEqual(hashlib.sha256((folder / path).read_bytes()).hexdigest(), digest)
        lines = (folder / "SHA256SUMS").read_text(encoding="utf-8").splitlines()
        checks = dict((path, digest) for digest, path in (line.split("  ", 1) for line in lines))
        self.assertIn("build-info.json", checks)
        self.assertNotIn("SHA256SUMS", checks)
        self.assertEqual(len(checks), len(info["input_file_sha256"]) + 1)
        for path, digest in checks.items():
            self.assertEqual(hashlib.sha256((folder / path).read_bytes()).hexdigest(), digest)

    def test_identical_inputs_produce_byte_identical_zip_in_other_directory(self):
        folder1, zip1 = self.make("first")
        folder2, zip2 = self.make("second")
        self.assertEqual(zip1.read_bytes(), zip2.read_bytes())
        self.assertEqual(folder1.name, folder2.name)
        with zipfile.ZipFile(zip1) as zipped:
            self.assertEqual(zipped.namelist(), sorted(zipped.namelist()))
            for entry in zipped.infolist():
                self.assertEqual(entry.compress_type, zipfile.ZIP_STORED)
                self.assertEqual(entry.date_time, pack.zip_time(STAMP))
                self.assertEqual(entry.external_attr >> 16, 0o100644)

    def test_b_variant_has_distinct_name_and_explicit_feature_metadata(self):
        folder, _ = self.make(variant="B")
        self.assertIn("-B-Smart-", folder.name)
        info = json.loads((folder / "build-info.json").read_bytes())
        self.assertEqual(info["cargo_features"], ["smart-interruptions"])
        self.assertEqual(info["variant_name"], "Smart")

    def test_existing_folder_and_zip_are_never_overwritten(self):
        folder, archive = self.make()
        before = archive.read_bytes()
        sentinel = folder / "keep.txt"
        sentinel.write_text("keep", encoding="utf-8")
        with self.assertRaises(pack.PackageError):
            self.make()
        self.assertEqual(archive.read_bytes(), before)
        self.assertEqual(sentinel.read_text(encoding="utf-8"), "keep")
        separate = self.root / "archive-only"
        separate.mkdir()
        (separate / archive.name).write_bytes(b"existing archive")
        with self.assertRaises(pack.PackageError):
            self.make("archive-only")
        self.assertFalse((separate / folder.name).exists())

    def test_invalid_commit_or_variant_rejected_before_output(self):
        for commit in ("HEAD", "abc", "f" * 39, "g" * 40, COMMIT + ":README.md"):
            with self.subTest(commit=commit), self.assertRaises(pack.PackageError):
                self.make(commit=commit)
        with self.assertRaises(pack.PackageError):
            self.make(variant="C")
        self.assertFalse((self.root / "out").exists())

    def test_missing_or_non_regular_tracked_resource_rejected(self):
        del self.fake.files["defaults/prompts/live/watch.md"]
        with self.assertRaisesRegex(pack.PackageError, "Missing tracked resource"):
            self.make()
        self.assertFalse((self.root / "out").exists())
        self.fake.files["defaults/prompts/live/watch.md"] = b"safe"
        self.fake.modes["LICENSE"] = "120000"
        with self.assertRaisesRegex(pack.PackageError, "regular tracked file"):
            self.make()

    def test_wrong_project_version_rejected(self):
        self.fake.files["Cargo.toml"] = b'[package]\nname="sayhand"\nversion="0.2.0"\n'
        with self.assertRaisesRegex(pack.PackageError, "version 0.3.0"):
            self.make()
        self.assertFalse((self.root / "out").exists())

    def test_nonempty_env_example_assignment_rejected(self):
        self.fake.files[".env.example"] = b"OPENAI_API_KEY=synthetic-value-must-not-ship\n"
        with self.assertRaisesRegex(pack.PackageError, "empty credential assignments"):
            self.make()
        self.assertFalse((self.root / "out").exists())

    def test_missing_or_empty_binary_and_invalid_license_rejected(self):
        terminal = self.bins / "terminal.exe"
        terminal.unlink()
        with self.assertRaisesRegex(pack.PackageError, "terminal.exe"):
            self.make()
        terminal.write_bytes(b"")
        with self.assertRaisesRegex(pack.PackageError, "must not be empty"):
            self.make()
        terminal.write_bytes(b"SYNTHETIC CLI")
        self.licenses.write_bytes(b"invalid UTF-8: \xff")
        with self.assertRaisesRegex(pack.PackageError, "UTF-8"):
            self.make()
        self.assertFalse((self.root / "out").exists())

    def test_symlink_binary_is_rejected_without_following(self):
        binary = self.bins / "sayhand.exe"
        binary.unlink()
        target = self.root / "synthetic-target.bin"
        target.write_bytes(b"not to follow")
        try:
            binary.symlink_to(target)
        except OSError:
            self.skipTest("Creating a file symlink is not enabled on this machine.")
        with self.assertRaisesRegex(pack.PackageError, "non-symlink"):
            self.make()

    def test_zip_time_has_explicit_dos_bounds(self):
        self.assertEqual(pack.zip_time(0), (1980, 1, 1, 0, 0, 0))
        self.assertEqual(pack.zip_time(4_500_000_000), (2107, 12, 31, 23, 59, 58))
        self.assertEqual(pack.zip_time(STAMP + 1)[-1] % 2, 0)


class GitExecutionTests(unittest.TestCase):
    def test_git_disables_lazy_fetch_and_does_not_echo_stderr(self):
        result = SimpleNamespace(returncode=1, stdout=b"", stderr=b"synthetic private path should not be echoed")
        with patch.object(pack.subprocess, "run", return_value=result) as run:
            with self.assertRaises(pack.PackageError) as raised:
                pack.git(Path("synthetic-repo"), "show", COMMIT)
        self.assertNotIn("private path", str(raised.exception))
        options = run.call_args.kwargs
        self.assertEqual(options["env"]["GIT_NO_LAZY_FETCH"], "1")
        self.assertEqual(options["env"]["GIT_TERMINAL_PROMPT"], "0")
        self.assertNotIn("shell", options)


if __name__ == "__main__":
    unittest.main()
