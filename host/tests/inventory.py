#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The process list of the documentation, held to host/racks.toml (Tap #114).

Function: every process of host/racks.toml is in the table of docs/PROCESSES.md and the table names no other; the
process counts between `<!-- processes:count -->` and `<!-- /processes:count -->` come from racks.toml.

Why: the table missed 25 processes and said 108 when the plan had 131.

Reads:  host/racks.toml, docs/PROCESSES.md, docs/manual/linux.html (under the repository, or --root).
Writes: with --write, the counts in the two pages (the table is written by hand); else nothing.
Status: used by CI (.github/workflows/ci.yml, "Process list").
Rerun:  safe; the same input gives the same file.
Usage:  python3 -I host/tests/inventory.py [--write] [--root FOLDER]
        exit 1 when the table or a count differs.
"""
import argparse
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# in the table and not in racks.toml: the process that reads racks.toml
NOT_PLANNED = {'supervisor'}
PAGES = ('docs/PROCESSES.md', 'docs/manual/linux.html')


def read_plan(text):
    """Gives ({line name: how many processes}, the lazy line names). Why: a worker line makes `count` processes."""
    plan = {}
    lazy = []
    for line in text.splitlines():
        match = re.match(r'([\w-]+)\s*=\s*(.+)', line)
        if not match:
            continue
        name, value = match.groups()
        if name == 'lazy':
            lazy = re.findall(r'"([^"]+)"', value)
        elif name in ('master', 'tally', 'stop_first'):
            continue
        else:
            count = re.search(r'\bcount\s*=\s*(\d+)', value)
            plan[name] = int(count.group(1)) if count else 1
    return plan, lazy


def table_names(text):
    """Gives the process names of the table under the header `| Process (`. Why: `turret-1 … turret-8` is one line."""
    lines = text.split('| Process (', 1)[1].split('\n')[2:]
    names = set()
    for line in lines:
        if not line.startswith('|'):
            break
        cell = re.sub(r'\([^)]*\)', '', line.split('|')[1])
        for part in cell.split(','):
            word = part.split('…')[0].strip()
            if word:
                names.add(re.sub(r'-1$', '', word) if '…' in part else word)
    return names


def count_text(plan, lazy):
    total = sum(plan.values())
    waiting = sum(plan[name] for name in lazy)
    return f'{total} processes, {waiting} of them only while something is routed to them'


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--write', action='store_true', help='write the counts')
    parser.add_argument('--root', default=ROOT, help='the folder of the repository')
    arguments = parser.parse_args()

    def read(path):
        with open(os.path.join(arguments.root, path), encoding='utf-8') as file:
            return file.read()

    plan, lazy = read_plan(read('host/racks.toml'))
    problems = []
    listed = table_names(read('docs/PROCESSES.md')) - NOT_PLANNED
    for name in sorted(set(plan) - listed):
        problems.append(f'docs/PROCESSES.md: the table has no line for the process {name}')
    for name in sorted(listed - set(plan)):
        problems.append(f'docs/PROCESSES.md: the table names {name}, which host/racks.toml does not have')
    for page in PAGES:
        before = read(page)
        after, found = re.subn(r'(<!-- processes:count -->).*?(<!-- /processes:count -->)',
                               lambda match: match.group(1) + count_text(plan, lazy) + match.group(2), before)
        if found != 1:
            problems.append(f'{page}: needs the markers processes:count one time (found {found})')
        elif before != after and arguments.write:
            with open(os.path.join(arguments.root, page), 'w', encoding='utf-8') as file:
                file.write(after)
            print(f'written: {page}')
        elif before != after:
            problems.append(f'{page}: the process count differs: python3 -I host/tests/inventory.py --write')
    if problems:
        sys.exit('\n'.join(f'✘ {problem}' for problem in problems))
    print(f'✔ the process list matches host/racks.toml: {count_text(plan, lazy)}')


if __name__ == '__main__':
    main()
