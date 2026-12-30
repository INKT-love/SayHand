"""Build a clean SayHand 0.3 portable directory and deterministic ZIP.

Python 3.11+, standard library only. Resources come from exact Git blobs;
the only external inputs are the two named binaries and the licence text.
This module never executes the binaries or reads an installed configuration.
"""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[2]
VERSION = "0.3.0"
VARIANTS = {
    "A": ("Continuous", []),
    "B": ("Smart", ["smart-interruptions"]),
}

# Deliberately explicit. Do not replace this with rglob(), copytree(), an entire
# Git tree, or an installed program's defaults/prompts directories.
PROMPTS = (
    "deepseek/notes.toml",
    "deepseek/quick.md",
    "deepseek/system.md",
    "deepseek/tools.toml",
    "live/listen.md",
    "live/questions.toml",
    "live/watch.md",
    "openai/notes.toml",
    "openai/quick.md",
    "openai/system.md",
    "openai/tools.toml",
)
SOURCE_FILES = (
    ".env.example",
    "LICENSE",
    "README.md",
    "README.en.md",
    "AB-TESTING.md",
    "docs/images/ball-placement.png",
    *(f"docs/images/ball-{state}.png" for state in ("confirm", "idle", "listening", "working")),
    *(f"docs/images/{page}-{language}.png" for language in ("zh", "en") for page in ("account", "own", "services", "settings")),
    "defaults/SETTINGS.md",
    "defaults/设置说明.md",
    "defaults/settings.toml",
    "defaults/one-by-one.toml",
    *(f"defaults/prompts/{name}" for name in PROMPTS),
)
RUNTIME_COPIES = {
    "settings.toml": "defaults/settings.toml",
    "SETTINGS.md": "defaults/SETTINGS.md",
    "设置说明.md": "defaults/设置说明.md",
    **{f"prompts/{name}": f"defaults/prompts/{name}" for name in PROMPTS},
}


class PackageError(Exception):
    """A validation or output error, without shell output or private paths."""


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def git(repo: Path, *args: str) -> bytes:
    try:
        result = subprocess.run(
            ["git", "--no-optional-locks", "-C", str(repo), *args],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
            # A partial clone must fail on a missing local object rather than
            # contact its promisor remote during packaging.
            env={**os.environ, "GIT_NO_LAZY_FETCH": "1", "GIT_TERMINAL_PROMPT": "0"},
        )
    except OSError as error:
        raise PackageError("Git is required to read the specified source commit.") from error
    if result.returncode:
        # Do not echo Git stderr: it may include a private repository path.
        raise PackageError("Git could not read the specified commit or a required resource.")
    return result.stdout


def committed_file(repo: Path, commit: str, name: str) -> bytes:
    # A symlink's contents are never followed, but reject it as a resource too.
    record = git(repo, "ls-tree", "-z", commit, "--", name)
    try:
        metadata, recorded_name = record.rstrip(b"\0").split(b"\t", 1)
        mode, kind, _ = metadata.split(b" ")
    except ValueError as error:
        raise PackageError(f"Missing tracked resource: {name}") from error
    if (
        not record.endswith(b"\0")
        or record.count(b"\0") != 1
        or recorded_name != name.encode("utf-8")
        or mode not in (b"100644", b"100755")
        or kind != b"blob"
    ):
        raise PackageError(f"Resource must be a regular tracked file: {name}")
    return git(repo, "show", f"{commit}:{name}")


def read_input(path: Path, label: str) -> bytes:
    # A named file only; never traverse a binary directory or follow a symlink.
    if path.is_symlink() or not path.is_file():
        raise PackageError(f"{label} must be a regular, non-symlink file.")
    try:
        data = path.read_bytes()
    except OSError as error:
        raise PackageError(f"Cannot read {label}.") from error
    if not data:
        raise PackageError(f"{label} must not be empty.")
    return data


def json_bytes(value: object) -> bytes:
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode("utf-8")


def clean_example(data: bytes) -> None:
    """The shipped example may name credentials, but cannot contain values."""
    try:
        lines = data.decode("utf-8-sig").splitlines()
    except UnicodeError as error:
        raise PackageError("The tracked .env.example must be UTF-8 text.") from error
    for line in lines:
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, equals, value = line.partition("=")
        if not equals or not re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", key.strip()) or value.strip():
            raise PackageError("The tracked .env.example must contain only empty credential assignments.")


def collect(
    *, repo: Path, bin_dir: Path, licenses: Path, variant: str, commit: str
) -> tuple[str, int, dict[str, bytes]]:
    if not re.fullmatch(r"[0-9a-fA-F]{40}", commit):
        raise PackageError("--commit must be the full 40-character Git commit SHA.")
    commit = commit.lower()
    if variant not in VARIANTS:
        raise PackageError("--variant must be A or B.")
    resolved = git(repo, "rev-parse", "--verify", f"{commit}^{{commit}}").decode("ascii").strip()
    if resolved != commit:
        raise PackageError("--commit must identify the commit itself, not a tag object.")
    try:
        timestamp = int(git(repo, "show", "-s", "--format=%ct", commit).strip())
        committed_at = datetime.fromtimestamp(timestamp, timezone.utc)
        cargo = tomllib.loads(committed_file(repo, commit, "Cargo.toml").decode("utf-8"))
    except (ValueError, UnicodeError, OverflowError, OSError) as error:
        raise PackageError("Invalid committed Cargo.toml or commit timestamp.") from error
    if cargo.get("package", {}).get("name") != "sayhand" or cargo["package"].get("version") != VERSION:
        raise PackageError(f"The specified commit must contain SayHand version {VERSION}.")

    files = {name: committed_file(repo, commit, name) for name in SOURCE_FILES}
    # Source links stay useful in the binary archive without bundling Rust
    # sources. Point only at fixed paths under the exact personal-fork commit.
    for readme in ("README.md", "README.en.md"):
        files[readme] = re.sub(
            rb"\]\((src/[a-z_]+\.rs)\)",
            lambda m: b"](https://github.com/INKT-love/SayHand/blob/" + commit.encode("ascii") + b"/" + m.group(1) + b")",
            files[readme],
        )
    clean_example(files[".env.example"])
    for target, source in RUNTIME_COPIES.items():
        files[target] = files[source]
    files["sayhand.exe"] = read_input(bin_dir / "sayhand.exe", "sayhand.exe")
    files["sayhand.com"] = read_input(bin_dir / "terminal.exe", "terminal.exe")
    license_text = read_input(licenses, "third-party licence text")
    try:
        if not license_text.decode("utf-8-sig").strip() or b"\0" in license_text:
            raise UnicodeError
    except UnicodeError as error:
        raise PackageError("Third-party licences must be nonempty UTF-8 text without NUL bytes.") from error
    files["THIRD-PARTY-LICENSES.txt"] = license_text

    label, features = VARIANTS[variant]
    name = f"SayHand-v{VERSION}-{variant}-{label}-{commit[:12]}"
    files["build-info.json"] = json_bytes(
        {
            "schema_version": 1,
            "project": "SayHand",
            "version": VERSION,
            "package_name": name,
            "variant": variant,
            "variant_name": label,
            "cargo_features": features,
            "source_commit": commit,
            "source_commit_time_utc": committed_at.strftime("%Y-%m-%dT%H:%M:%SZ"),
            "resource_source": "regular tracked Git blobs at source_commit; working tree ignored",
            "binary_provenance": "caller-supplied; compiler, source commit and feature flags not verified by this packager",
            "archive_format": "ZIP_STORED; sorted members; commit timestamp; fixed permissions",
            "binaries_executed": False,
            "services_contacted": False,
            "input_file_sha256": {key: sha256(value) for key, value in sorted(files.items())},
        }
    )
    # The checksum file covers every payload file, including build-info, except
    # itself. The ZIP's own hash is printed after successful writing.
    files["SHA256SUMS"] = "".join(
        f"{sha256(data)}  {path}\n" for path, data in sorted(files.items())
    ).encode("utf-8")
    return name, timestamp, files


def zip_time(timestamp: int) -> tuple[int, int, int, int, int, int]:
    # DOS ZIP times cannot represent dates outside 1980..2107 or odd seconds.
    date = datetime.fromtimestamp(timestamp, timezone.utc)
    if date.year < 1980:
        return (1980, 1, 1, 0, 0, 0)
    if date.year > 2107:
        return (2107, 12, 31, 23, 59, 58)
    return (date.year, date.month, date.day, date.hour, date.minute, date.second // 2 * 2)


def write_package(name: str, timestamp: int, files: dict[str, bytes], output_dir: Path) -> tuple[Path, Path]:
    # Resolve the parent before joining the fixed generated basename. Input
    # directories are never recursively copied or deleted.
    output_dir = output_dir.resolve()
    folder, archive = output_dir / name, output_dir / f"{name}.zip"
    if folder.exists() or folder.is_symlink() or archive.exists() or archive.is_symlink():
        raise PackageError("The package folder or ZIP already exists; choose a fresh output directory.")
    for path in files:
        relative = PurePosixPath(path)
        if relative.is_absolute() or ".." in relative.parts or "\\" in path or ":" in path:
            raise PackageError("Unsafe generated package member.")

    try:
        output_dir.mkdir(parents=True, exist_ok=True)
        folder.mkdir()  # Never merge with or overwrite an existing package.
        # Exclusive creation also protects an archive created since the check.
        with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_STORED) as zipped:
            for path, data in sorted(files.items()):
                destination = folder.joinpath(*PurePosixPath(path).parts)
                destination.parent.mkdir(parents=True, exist_ok=True)
                with destination.open("xb") as stream:
                    stream.write(data)
                os.utime(destination, (timestamp, timestamp))
                entry = zipfile.ZipInfo(f"{name}/{path}", zip_time(timestamp))
                entry.create_system = 3
                entry.external_attr = 0o100644 << 16
                entry.compress_type = zipfile.ZIP_STORED
                zipped.writestr(entry, data)
    except OSError as error:
        # Leave partial output visible for inspection; never recursively delete
        # a caller's directory, and a later invocation will refuse to reuse it.
        raise PackageError("Cannot write package; any partial output is retained. Choose a fresh output directory after resolving the error.") from error
    return folder, archive


def package(
    *, repo: Path, bin_dir: Path, licenses: Path, output_dir: Path, variant: str, commit: str
) -> tuple[Path, Path]:
    name, timestamp, files = collect(repo=repo, bin_dir=bin_dir, licenses=licenses, variant=variant, commit=commit)
    return write_package(name, timestamp, files, output_dir)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, required=True, help="directory containing sayhand.exe and terminal.exe")
    parser.add_argument("--licenses", type=Path, required=True, help="UTF-8 third-party licence text produced for these binaries")
    parser.add_argument("--output-dir", type=Path, required=True, help="parent directory; generated folder/ZIP must not exist")
    parser.add_argument("--variant", choices=tuple(VARIANTS), required=True)
    parser.add_argument("--commit", required=True, help="full 40-character commit SHA matching the build")
    args = parser.parse_args(argv)
    try:
        # Release entry point only. The assembly helpers are also used by
        # offline tests with synthetic Git objects and synthetic binaries.
        sys.path.insert(0, str(ROOT / "tools"))
        from baseline import verify_release
        verify_release(ROOT, args.commit)
        folder, archive = package(repo=ROOT, **vars(args))
        digest = sha256(archive.read_bytes())
    except (PackageError, OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Packaging failed: {error}", file=sys.stderr)
        return 1
    print(f"Directory: {folder}")
    print(f"ZIP: {archive}")
    print(f"ZIP SHA256: {digest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
