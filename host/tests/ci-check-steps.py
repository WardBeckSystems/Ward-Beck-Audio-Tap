#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Checks that no check step of ci.yml can hide another (Ward-Beck-Audio-Tap#125).

Why: one failing documentation check skipped the tests, Clippy and the plugin-alone builds.

Rule: in a job with more than one check step, every check step carries `if: ${{ !cancelled() }}`. A check step is a step
with `run:` that is not named in SETUP_STEPS. The job still fails when any step fails, so release.yml publishes nothing.

Reads: .github/workflows/ci.yml.
Writes: nothing.
Usage: python3 -I host/tests/ci-check-steps.py
Exit: 0 when every check step runs after a failure, 1 otherwise.
Status: used by CI (.github/workflows/ci.yml).
"""
import pathlib
import re
import sys

CONDITION = "if: ${{ !cancelled() }}"
# Steps that only prepare the runner. A new one goes here too.
SETUP_STEPS = {
    "Submodules",
    "Plugin-Core beside the Tap (utils/gpu takes it by path)",
    "ALSA headers (LOGIC's MIDI) + libudev (the Stream Deck driver)",
}


def check_steps(text):
    """Gives each job with its check steps. Why: read as text, so that the runner needs no YAML (YAML Ain't Markup Language) library."""
    jobs = {}
    for job in re.split(r"^  (?=[\w-]+:$)", text.split("\njobs:\n", 1)[1], flags=re.MULTILINE):
        steps = []
        for step in re.split(r"^      - ", job, flags=re.MULTILINE)[1:]:
            lines = [line.strip() for line in step.splitlines()]
            name = next((line.removeprefix("name: ") for line in lines if line.startswith("name: ")), lines[0])
            if any(line.startswith("run:") for line in lines) and name not in SETUP_STEPS:
                steps.append((name, CONDITION in lines))
        if steps:
            jobs[job.split(":", 1)[0]] = steps
    return jobs


def main():
    workflow = pathlib.Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"
    jobs = check_steps(workflow.read_text(encoding="utf-8"))
    if not jobs:
        print("ci check steps: none found, the check reads nothing")
        return 1
    failures = 0
    for job, steps in jobs.items():
        for name, runs_after_failure in steps:
            if len(steps) > 1 and not runs_after_failure:
                failures += 1
                print(f"FAIL job {job}, step {name!r}: needs `{CONDITION}`")
    print(f"ci check steps: {sum(map(len, jobs.values()))} in {len(jobs)} jobs, {failures} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
