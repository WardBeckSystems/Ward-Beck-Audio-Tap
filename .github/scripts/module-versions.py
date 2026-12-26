#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Gives each module crate the version of the Tap.

Purpose:  a release moves one version. Module crates that take Ward-Beck-Module-Core write their version out, so that a
          clone of their own repository builds (Tap #101); this script keeps them at [workspace.package] version.
Function: rewrites the `version = "…"` line of each such module crate.
Reads:    Cargo.toml, modules/*/**/Cargo.toml.
Writes:   the same module manifests, only with --write.
Usage:    python3 -I .github/scripts/module-versions.py [--write]     (exit 1: a version differs and --write is absent)
Related:  host/tests/module_versions.rs. Each changed module repository then needs its commit and its pointer here.
"""
import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VERSION = re.compile(r'^version = "([^"]*)"', re.MULTILINE)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--write', action='store_true', help='set the versions')
    arguments = parser.parse_args()
    wanted = VERSION.search((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))[1]
    differing = []
    for manifest in sorted(ROOT.glob('modules/*/**/Cargo.toml')):
        text = manifest.read_text(encoding='utf-8')
        if 'Ward-Beck-Module-Core' not in text:
            continue
        found = VERSION.search(text)
        if found and found[1] != wanted:
            differing.append(f'{manifest.relative_to(ROOT)}: {found[1]} -> {wanted}')
            if arguments.write:
                manifest.write_text(VERSION.sub(f'version = "{wanted}"', text, count=1), encoding='utf-8')
    print('\n'.join(differing) or f'every module crate is at {wanted}')
    return 1 if differing and not arguments.write else 0


if __name__ == '__main__':
    sys.exit(main())
