#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Fails on a new or grown complex function (XTM (Ward-Beck XTM console) issue 300).

Why: hundreds of functions were over the usual limits, and nothing stopped more. The ones that are there stay; the gate
holds the line.

Rule: three measures, each with the default limit of its tool:
- clippy::cognitive_complexity (Rust, limit 25);
- clippy::too_many_arguments (Rust, limit 7; .cargo/config.toml allows it for the plain clippy step);
- ruff C901 (Python, McCabe complexity, limit 10).
A function that is over a limit and is not in the baseline fails, and so does one whose score rose above the baseline.
An `#[allow(...)]` or `# noqa: C901` on a function (a lookup table) takes it out of the gate. The same words for a
whole file or crate (`# ruff: noqa: C901`, `#![allow(...)]`) take all of it out, with no message.

Only the files that this repository tracks are judged: a submodule (core, the modules) is judged in its own repository.
Clippy runs over the workspace of the Tap, then over each tracked crate that has a workspace of its own
(utils/gpu, utils/telephone, the spectrolith worker), with all their features. The list is read from the tracked
Cargo.toml files. Rust that Linux does not compile (a condition for Windows or macOS) is not measured.

A function is known by its file and its name, so a moved or renamed one counts as new. Two limits of this: functions
of one name in one file share an entry, and the baseline keeps a score until it is written again, so a function that
got simpler may grow back to it.

Reads: host/tests/complexity-baseline.json; the output of `cargo clippy` and of `ruff check`.
Writes: nothing; with --write-baseline, host/tests/complexity-baseline.json.
Needs: the Rust toolchain with clippy (the pinned one of ci.yml: another one may score differently) and ruff
(the environment variable RUFF names the command, for example "pipx run ruff==0.15.11"). utils/gpu needs
Ward-Beck-Plugin-Core in the folder beside this repository, at PLUGIN_CORE_REVISION of ci.yml.
Usage: python3 -I host/tests/complexity-gate.py [--write-baseline]
Exit: 0 nothing new or grown, 1 something is, 2 a tool did not run or could not read a file.
Status: used by CI (.github/workflows/ci.yml).
"""
import argparse
import json
import os
import pathlib
import re
import shlex
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
BASELINE = ROOT / "host/tests/complexity-baseline.json"
RUST_LINTS = ("clippy::cognitive_complexity", "clippy::too_many_arguments")


def run(command):
    """Runs a tool in the repository and gives what it wrote. Why: a tool that fails must not read as a pass."""
    try:
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    except OSError as error:
        tool_failure(command[0], str(error))
    return result.returncode, result.stdout, result.stderr


def tracked_files():
    """Gives the files that this repository tracks (a submodule shows as one folder, not as its files)."""
    code, output, errors = run(["git", "ls-files", "-z"])
    if code:
        tool_failure("git ls-files", errors)
    return set(output.split("\0"))


def tool_failure(tool, errors):
    """Says which tool did not run, and ends with exit 2."""
    print(f"complexity gate: {tool} did not run\n{errors[-4000:]}")
    raise SystemExit(2)


def function_name(file_lines, line_number):
    """Gives the name of the function at or above `line_number` (1 is the first line)."""
    for line in reversed(file_lines[:line_number]):
        found = re.search(r"\bfn\s+(\w+)|\bdef\s+(\w+)", line)
        if found:
            return found.group(1) or found.group(2)
    return "?"


def rust_workspaces(files):
    """Gives the root folder of each Cargo workspace of this repository, the Tap's own first.

    Why: `cargo clippy --workspace` does not reach a crate that has a workspace of its own."""
    folders = {ROOT}
    for name in sorted(files):
        if pathlib.PurePosixPath(name).name != "Cargo.toml":
            continue
        code, output, errors = run(["cargo", "locate-project", "--workspace", "--message-format", "plain", "--manifest-path", name])
        if code:
            tool_failure(f"cargo locate-project of {name}", errors)
        folders.add(pathlib.Path(output.strip()).parent)
    return sorted(folders, key=lambda folder: (folder != ROOT, folder))


def clippy_findings(folder, output, files):
    """Gives (lint, file, line, score) from the messages of the Clippy run over the workspace in `folder`."""
    found = set()
    for text in output.splitlines():
        message = json.loads(text).get("message") if text.startswith("{") else None
        lint = ((message or {}).get("code") or {}).get("code")
        if lint not in RUST_LINTS:
            continue
        span = next(span for span in message["spans"] if span["is_primary"])
        score = int(re.search(r"\((\d+)/\d+\)", message["message"]).group(1))
        # Clippy names a file from its workspace's folder, or with the whole path when it is outside it
        path = (folder / span["file_name"]).resolve()
        name = path.relative_to(ROOT).as_posix() if path.is_relative_to(ROOT) else None
        if name in files:
            found.add((lint, name, span["line_start"], score))
    return found


def compiler_errors(output):
    """Gives the compile errors in Clippy's messages (they are on its output, not in its error text)."""
    errors = []
    for text in output.splitlines():
        message = json.loads(text).get("message") if text.startswith("{") else None
        if message and message.get("level") == "error":
            errors.append(message.get("rendered") or message["message"])
    return "".join(errors)


def rust_findings(files):
    """Gives (lint, file, line, score) for each Rust function over a limit."""
    found = set()
    for folder in rust_workspaces(files):
        command = ["cargo", "clippy", "--workspace", "--all-targets", "--message-format=json"]
        if folder != ROOT:
            # one build folder for the crates outside the Tap's workspace, so that a dependency is checked once
            command += ["--all-features", "--manifest-path", str(folder / "Cargo.toml"),
                        "--target-dir", str(ROOT / "target/complexity-outside")]
        command.append("--")
        for lint in RUST_LINTS:
            command += ["-W", lint]
        code, output, errors = run(command)
        if code:
            tool_failure(f"cargo clippy in {folder}", errors + compiler_errors(output))
        # a set: the library and its test build, or two workspaces, can report one place
        found |= clippy_findings(folder, output, files)
    return found


def python_findings(files):
    """Gives (lint, file, line, score) for each Python function over the limit."""
    python_files = sorted(name for name in files if name.endswith(".py"))
    command = shlex.split(os.environ.get("RUFF", "ruff")) + ["check", "--isolated", "--no-cache", "--select", "C901", "--output-format", "json"]
    code, output, errors = run(command + python_files)
    # ruff: 0 nothing found, 1 something found; with no list on its output it did not run
    if code not in (0, 1) or not output.startswith("["):
        tool_failure("ruff", errors)
    found = set()
    for item in json.loads(output):
        name = pathlib.Path(item["filename"]).resolve().relative_to(ROOT).as_posix()
        score = re.search(r"\((\d+) > \d+\)", item["message"])
        if not score:
            # a syntax error: ruff reports it whatever is selected, and cannot measure that file
            tool_failure("ruff", f"{name}:{item['location']['row']}: {item['message']}")
        found.add(("ruff C901", name, item["location"]["row"], int(score.group(1))))
    return found


def by_function(findings):
    """Gives {"lint | file | function": the scores, highest first}. Why: line numbers move with each change."""
    lines_of = {}
    table = {}
    for lint, name, line_number, score in findings:
        if name not in lines_of:
            lines_of[name] = (ROOT / name).read_text(encoding="utf-8").splitlines()
        table.setdefault(f"{lint} | {name} | {function_name(lines_of[name], line_number)}", []).append(score)
    return {key: sorted(scores, reverse=True) for key, scores in sorted(table.items())}


def worse(now, baseline):
    """Gives one line for each function that is new or grown against the baseline."""
    problems = []
    for key, scores in now.items():
        before = baseline.get(key, [])
        if len(scores) > len(before) or any(score > old for score, old in zip(scores, before)):
            problems.append(f"{key}: now {scores}, baseline {before or 'none'}")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--write-baseline", action="store_true", help="record the functions that are over a limit now")
    options = parser.parse_args()
    files = tracked_files()
    now = by_function(rust_findings(files) | python_findings(files))
    if options.write_baseline:
        BASELINE.write_text(json.dumps(now, indent=1) + "\n", encoding="utf-8")
        print(f"complexity gate: {len(now)} functions written to {BASELINE.relative_to(ROOT)}")
        return 0
    baseline = json.loads(BASELINE.read_text(encoding="utf-8"))
    problems = worse(now, baseline)
    for problem in problems:
        print(f"FAIL {problem}")
    gone = sum(1 for key in baseline if key not in now)
    print(f"complexity gate: {len(now)} functions over a limit, {len(problems)} new or grown, {gone} of the baseline no longer over")
    if problems:
        print("Make the function smaller. Only with a reason: python3 -I host/tests/complexity-gate.py --write-baseline")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
