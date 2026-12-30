"""Run the eight SayHand behavior checks. Local fixtures only, no application launch."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
MANIFEST = HERE / "baseline.txt"
GROUPS = ("stream", "screen", "pointer", "early", "routing", "replay", "tracking", "precision")


def cases(placement_only: bool) -> dict[str, list[str]]:
    """Select checked-in names, never a prefix search that silently finds zero tests."""
    selected: dict[str, list[str]] = {}
    seen = set()
    for raw in MANIFEST.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
            if section not in GROUPS or section in selected:
                raise ValueError(f"bad group: {line}")
            rows = selected[section] = []
            continue
        if not selected or not re.fullmatch(r"[*PF] [a-zA-Z0-9_]+(?:::[a-zA-Z0-9_]+)+", line):
            raise ValueError(f"bad test entry: {line}")
        scope, name = line.split()
        if name in seen:
            raise ValueError(f"duplicate test: {name}")
        seen.add(name)
        if scope == "*" or scope == ("P" if placement_only else "F"):
            rows.append(name)
    if tuple(selected) != GROUPS or not all(selected.values()):
        raise ValueError("all eight behavior groups are required")
    return selected


def exercise(repo: Path, exe: Path, groups: dict[str, list[str]]) -> None:
    listing = subprocess.check_output([exe, "--list", "--format", "terse"], cwd=repo, timeout=60)
    available = {l.removesuffix(": test") for l in listing.decode().splitlines() if l.endswith(": test")}
    missing = set(sum(groups.values(), [])) - available
    if missing:
        raise ValueError("missing tests: " + ", ".join(sorted(missing)))
    for group, names in groups.items():
        print(f"{group}: {len(names)} tests", flush=True)
        # The keypad scenarios measure wall time and count requests received
        # before a deadline. Give each a fresh process, never a retry or skip.
        timed = [n for n in names if n.startswith("agent::tests::six_numbers_and_a_field_")]
        for batch in [[n] for n in timed] + [[n for n in names if n not in timed]]:
            if not batch:
                continue
            run = subprocess.run(
                [exe, "--test-threads", "1", "--exact", *batch], cwd=repo, timeout=900,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            )
            output = run.stdout.decode("utf-8", "replace")
            summary = f"test result: ok. {len(batch)} passed; 0 failed; 0 ignored; 0 measured;"
            if run.returncode or summary not in output:
                print(output, file=sys.stderr)
                raise ValueError(f"{group}: incomplete or failed")
        print(f"{group}: passed", flush=True)


def git(repo: Path, *args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=repo, text=True, encoding="utf-8").strip()


def revision(repo: Path) -> str:
    if git(repo, "status", "--porcelain", "--untracked-files=normal"):
        raise ValueError("commit the code under test first; the worktree must be clean")
    return git(repo, "rev-parse", "HEAD")


def compile_tests(repo: Path, variant: str) -> Path:
    cmd = ["cargo", "test", "--locked", "--offline", "--release", "--no-run", "--bin", "sayhand", "--message-format=json-render-diagnostics"]
    if variant == "B":
        cmd.extend(["--features", "smart-interruptions"])
    # Keep build caches local to a checkout by default. Explicitly sharing
    # CARGO_TARGET_DIR across worktrees can make Cargo reuse a sibling binary.
    env = os.environ.copy()
    env.setdefault("CARGO_TARGET_DIR", str(repo / "target"))
    build = subprocess.run(cmd, cwd=repo, env=env, stdout=subprocess.PIPE, check=True)
    for line in build.stdout.splitlines():
        event = json.loads(line)
        if event["reason"] != "compiler-artifact" or not event.get("executable"):
            continue
        if event["target"]["name"] != "sayhand" or not event["profile"]["test"]:
            continue
        if Path(event["target"]["src_path"]).resolve() != repo / "src" / "main.rs":
            raise ValueError("test target belongs to another checkout")
        if ("smart-interruptions" in event["features"]) != (variant == "B"):
            raise ValueError("unexpected interruption policy")
        return Path(event["executable"])
    raise ValueError("Cargo returned no test executable")


def run_all(repo: Path, placement: bool) -> None:
    rev = revision(repo)
    groups = cases(placement)
    path = repo / "target" / "baseline" / f"{rev}.json"
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text("{}\n", encoding="utf-8")  # A failed recheck must invalidate any old pass.
    variants = ["PR"] if placement else ["A", "B"]
    evidence = {}
    for variant in variants:
        print(f"SayHand {rev[:12]} / {variant}", flush=True)
        exe = compile_tests(repo, variant)
        exercise(repo, exe, groups)
        evidence[variant] = hashlib.sha256(exe.read_bytes()).hexdigest()
    if not placement:
        if evidence["A"] == evidence["B"]:
            raise ValueError("A and B must be distinct builds")
        subprocess.run(["node", "--test", "tools/ui/settings.test.cjs"], cwd=repo, check=True, timeout=120)
    if rev != revision(repo):
        raise ValueError("the tested revision changed during the run")
    report = {
        "revision": rev, "tests": {k: len(v) for k, v in groups.items()}, "variants": evidence,
        "manifest": hashlib.sha256(MANIFEST.read_bytes()).hexdigest(),
        "runner": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
    }
    path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"All eight groups passed: {path}")


def verify_release(repo: Path, commit: str) -> None:
    if revision(repo) != commit:
        raise ValueError("the requested commit must be checked out and clean")
    path = repo / "target" / "baseline" / f"{commit}.json"
    if not path.is_file():
        raise ValueError("run python tools/baseline.py before packaging")
    report = json.loads(path.read_text(encoding="utf-8"))
    expected = {k: len(v) for k, v in cases(False).items()}
    if (not isinstance(report, dict) or report.get("revision") != commit
            or report.get("tests") != expected
            or report.get("manifest") != hashlib.sha256(MANIFEST.read_bytes()).hexdigest()
            or report.get("runner") != hashlib.sha256(Path(__file__).read_bytes()).hexdigest()):
        raise ValueError("missing or stale baseline; run python tools/baseline.py")
    binaries = report.get("variants")
    if (not isinstance(binaries, dict) or set(binaries) != {"A", "B"}
            or any(not isinstance(v, str) or not re.fullmatch("[0-9a-f]{64}", v) for v in binaries.values())
            or binaries["A"] == binaries["B"]):
        raise ValueError("the baseline did not verify both A and B")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--placement-pr", type=Path, help="check the upstream-only PR checkout instead of personal A/B")
    args = parser.parse_args()
    try:
        run_all((args.placement_pr or HERE.parent).resolve(), args.placement_pr is not None)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"Behavior baseline failed: {error}")
