#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The footer groups of the XTM (Ward-Beck XTM console), held to the buckets of core/linux/tap-modules.tsv (Tap #114).

Function: reads the footer's groups and their views from the XTM at the commit XTM_REF pins, and compares each view's
group with the buckets that core/linux/tap-modules.tsv gives it. The differences known today are in
host/tests/footer-buckets-baseline.json; the check fails on a difference that is not there, and on a line there that is
no longer a difference. So a view moved in the XTM fails the build at the next XTM_REF move.

Why: a module choice by bucket (install.sh --modules) hides views; a view in another footer group than its bucket does
not follow the choice, and a view with no row is never hidden.

Reads:  <xtm>/src/app/lower-unit-switcher.ts and video-buckets.ts, core/linux/tap-modules.tsv, the baseline.
Writes: with --write, the baseline; else nothing.
Status: used by CI (.github/workflows/ci.yml, "Footer groups").
Rerun:  safe.
Needs:  a checkout of the XTM at XTM_REF (read only).
Usage:  python3 -I host/tests/footer-buckets.py --xtm FOLDER [--write] [--root FOLDER]
        exit 1 when the differences are not those of the baseline, or the footer cannot be read.

The footer is TypeScript, read as text: quoted views, and the lists this file knows by name (VENUES, SPORT_VIEWS,
VIDEO_BUCKETS). A new list stops the check with its name: teach `footer_groups` to read it. The tabs of the DISCOVERY
bay ("tab:NAME" in the table) are not compared.
"""
import argparse
import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASELINE = 'host/tests/footer-buckets-baseline.json'
NO_ROW = 'no row'
NO_GROUP = 'no footer group'


def uncommented(text):
    """Gives TypeScript without its comments. Why: comments quote view names and brackets."""
    return re.sub(r'/\*.*?\*/|(?<![:\'"\\])//[^\n]*', '', text, flags=re.S)


def literal(text, name):
    """Gives the text of the array that `const name` is set to, without the outer brackets."""
    match = re.search(rf'\bconst {name}\b[^=]*=\s*\[', text)
    if not match:
        sys.exit(f'✘ the XTM has no list {name}: host/tests/footer-buckets.py must learn where it went')
    depth = 1
    for index in range(match.end(), len(text)):
        depth += {'[': 1, ']': -1}.get(text[index], 0)
        if depth == 0:
            return text[match.end():index]
    sys.exit(f'✘ the list {name} of the XTM does not end')


def quoted(text):
    return re.findall(r"'([^']*)'", text)


def footer_groups(switcher, video):
    """Gives {view: group} of the footer. Why: the comparison is view by view."""
    name = 'GROUP_LIST' if re.search(r'\bconst GROUP_LIST\b', switcher) else 'GROUPS'
    body = literal(switcher, name)
    lists = {
        'VENUES': lambda: quoted(literal(switcher, 'VENUES')),
        'SPORT_VIEWS': lambda: re.findall(r"\[\s*'([^']+)'\s*,", literal(switcher, 'SPORT_COLS')),
        'VIDEO_BUCKETS.map((bucket) => videoMode(bucket.id))':
            lambda: ['vb' + identity for identity in re.findall(r"\bid:\s*'([^']+)'", literal(video, 'VIDEO_BUCKETS'))],
    }
    groups = {}
    for match in re.finditer(r"\[\s*'([A-Z ]+)'\s*,\s*", body):
        rest = body[match.end():]
        depth, end = 0, None
        for index, character in enumerate(rest):
            depth += {'[': 1, '(': 1, ']': -1, ')': -1}.get(character, 0)
            if depth < 0:
                end = index
                break
        views = rest[:end].strip()
        if views.startswith('[') and views.endswith(']'):
            views = views[1:-1]
        for spread in re.findall(r'\.\.\.([\w.]+(?:\(\((?:\w+)\) => \w+\([\w.]+\)\))?)', views):
            if spread not in lists:
                sys.exit(f'✘ the footer group {match[1]} takes {spread}: host/tests/footer-buckets.py does not read it')
        found = quoted(views)
        for key, read in lists.items():
            if key in views:
                items = read()
                if not items:
                    sys.exit(f'✘ {key} of the XTM read as empty')
                found += items
        if not found and views.strip():
            sys.exit(f'✘ the footer group {match[1]}: its views ({views.strip()}) cannot be read')
        for view in found:
            groups[view] = match[1]
    if len(groups) < 50:
        sys.exit(f'✘ only {len(groups)} views read from the footer: host/tests/footer-buckets.py no longer reads it')
    return groups


def table_buckets(text):
    """Gives {view: the buckets of its rows}, the DISCOVERY tabs left out."""
    buckets = {}
    for line in text.splitlines():
        if line.startswith('#') or not line.strip():
            continue
        _, bucket, views = line.split('\t')[:3]
        for view in views.split(','):
            if view != '-' and not view.startswith('tab:'):
                buckets.setdefault(view, set()).add(bucket)
    return buckets


def differences(groups, buckets):
    """Gives {view: "footer GROUP, table BUCKET"} of each view that the two do not place alike."""
    found = {}
    for view in sorted(set(groups) | set(buckets)):
        group = groups.get(view, NO_GROUP)
        rows = buckets.get(view, set())
        if rows != {group}:
            found[view] = f"footer {group}, table {'+'.join(sorted(rows)) or NO_ROW}"
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--xtm', required=True, help='a checkout of the XTM at XTM_REF')
    parser.add_argument('--write', action='store_true', help='write the baseline')
    parser.add_argument('--root', default=ROOT, help='the folder of the repository')
    arguments = parser.parse_args()

    def read(folder, path):
        with open(os.path.join(folder, path), encoding='utf-8') as file:
            return file.read()

    switcher = uncommented(read(arguments.xtm, 'src/app/lower-unit-switcher.ts'))
    video = uncommented(read(arguments.xtm, 'src/app/video-buckets.ts'))
    now = differences(footer_groups(switcher, video), table_buckets(read(arguments.root, 'core/linux/tap-modules.tsv')))
    path = os.path.join(arguments.root, BASELINE)
    if arguments.write:
        with open(path, 'w', encoding='utf-8') as file:
            json.dump(now, file, indent=2)
            file.write('\n')
        print(f'written: {BASELINE} ({len(now)} differences)')
        return
    known = json.loads(read(arguments.root, BASELINE))
    problems = [f'{view}: {text}' for view, text in now.items() if known.get(view) != text]
    problems += [f'{view}: the baseline has "{text}", which is no longer so' for view, text in known.items() if view not in now]
    if problems:
        sys.exit('\n'.join(f'✘ {problem}' for problem in problems) +
                 '\nMove the rows of core/linux/tap-modules.tsv to the footer (keep an old bucket name accepted), then run\n'
                 'python3 -I host/tests/footer-buckets.py --xtm FOLDER --write')
    print(f'✔ the footer and core/linux/tap-modules.tsv differ only as the baseline says ({len(now)} views)')


if __name__ == '__main__':
    main()
