"""Prepare an optional user-owned offline recognizer, without loading it.

The clean release never includes a Python environment, speech server or model.
Use only with a local server that implements the expected module-level hook.
"""
from __future__ import annotations

import argparse
import ast
from pathlib import Path
import re
import unicodedata


def normalize(text: str) -> str:
    """Remove recognizer markup, preserving words, names, case and negations."""
    return unicodedata.normalize("NFC", re.sub(r"<\|[^|<>\r\n]{1,64}\|>", "", text)).strip()


def render_server(source: str) -> str:
    """Replace the legacy hook by structure; never execute the input module."""
    tree = ast.parse(source)
    hooks = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "normalize"]
    module_imports = {alias.name for n in tree.body if isinstance(n, ast.Import)
                      for alias in n.names if alias.asname is None}
    if len(hooks) != 1 or not {"re", "unicodedata"}.issubset(module_imports):
        raise ValueError("incompatible offline speech server")
    hook, = hooks
    if (hook.decorator_list or hook.args.posonlyargs or hook.args.kwonlyargs or hook.args.vararg
            or hook.args.kwarg or hook.args.defaults or [arg.arg for arg in hook.args.args] != ["text"]):
        raise ValueError("unexpected normalization signature")
    implementation = Path(__file__).read_text(encoding="utf-8")
    ours = next(n for n in ast.parse(implementation).body
                if isinstance(n, ast.FunctionDef) and n.name == "normalize")
    replacement = ast.get_source_segment(implementation, ours)
    lines = source.splitlines(keepends=True)
    result = "".join(lines[:hook.lineno - 1]) + replacement + "\n" + "".join(lines[hook.end_lineno:])
    ast.parse(result)
    return result


def prepare(source: Path, destination: Path) -> None:
    rendered = render_server(source.read_text(encoding="utf-8-sig"))
    with destination.open("x", encoding="utf-8", newline="\n") as out:
        out.write(rendered)


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("source", type=Path)
    args.add_argument("destination", type=Path)
    options = args.parse_args()
    try:
        prepare(options.source, options.destination)
    except (ValueError, OSError, SyntaxError, UnicodeError):
        args.exit(2, "Cannot prepare the offline recognizer. Check its format and use a fresh output path.\n")
