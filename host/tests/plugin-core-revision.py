#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Checks that the Tap names one fixed Plugin-Core commit everywhere (Ward-Beck-Audio-Tap#127).

Why: the workflow cloned the head of Plugin-Core, so the result of a Tap commit could change with no Tap change.

Rule: PLUGIN_CORE_REVISION of ci.yml is a full commit hash; Cargo.toml takes every Plugin-Core crate with that `rev`;
Cargo.lock and utils/gpu/Cargo.lock record that commit for every crate they take from Plugin-Core. A lock file that
lost these records (written where a local patch replaced Plugin-Core) fails too, because CI would then take the head.

To move to another Plugin-Core commit, in a clone of the Tap alone (not inside the WBSps.ca checkout): write it in
.github/workflows/ci.yml and in Cargo.toml, then
    cargo update -p wbs-inserts -p wbs-filter-design --precise <commit>
    cargo update --manifest-path utils/gpu/Cargo.toml -p wbs-filter-design --precise <commit>
and run this.

Reads: .github/workflows/ci.yml, Cargo.toml, Cargo.lock, utils/gpu/Cargo.lock.
Writes: nothing.
Usage: python3 -I host/tests/plugin-core-revision.py
Exit: 0 when all name the same commit, 1 otherwise.
Status: used by CI (.github/workflows/ci.yml).
"""
import pathlib
import re
import sys

REPOSITORY = "https://github.com/WardBeckSystems/Ward-Beck-Plugin-Core"
LOCK_FILES = ("Cargo.lock", "utils/gpu/Cargo.lock")


def main():
    root = pathlib.Path(__file__).resolve().parents[2]

    def read(path):
        return (root / path).read_text(encoding="utf-8")

    found = re.search(r"^  PLUGIN_CORE_REVISION: ([0-9a-f]{40})$", read(".github/workflows/ci.yml"), re.MULTILINE)
    if not found:
        print("FAIL .github/workflows/ci.yml: PLUGIN_CORE_REVISION is not a full commit hash")
        return 1
    revision = found.group(1)
    failures = []

    declarations = [line for line in read("Cargo.toml").splitlines() if REPOSITORY in line and not line.startswith("#")]
    if not declarations:
        failures.append("Cargo.toml: no dependency on Plugin-Core found, the check reads nothing")
    failures += [f'Cargo.toml: needs rev = "{revision}": {line}' for line in declarations if f'rev = "{revision}"' not in line]

    for path in LOCK_FILES:
        sources = re.findall(rf'^source = "git\+{re.escape(REPOSITORY)}(?:\.git)?(?:\?[^#"]*)?#([0-9a-f]+)"$', read(path), re.MULTILINE)
        if not sources:
            failures.append(f"{path}: records no commit of Plugin-Core")
        failures += [f"{path}: records Plugin-Core commit {commit}, not {revision}" for commit in sources if commit != revision]

    for failure in failures:
        print(f"FAIL {failure}")
    print(f"plugin-core revision {revision}: {len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
