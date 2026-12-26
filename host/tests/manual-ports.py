#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The port tables of the Linux setup manual, made from the installer's port table (Tap #96).

Function: the manual's ports were typed by hand and missed the MOS (Media Object Server) ports. This writes them from
linux/tap-ports.tsv, between the markers `<!-- ports:NAME -->` and `<!-- /ports:NAME -->` of docs/manual/linux.html:
`table` (the rows of the Ports table) and `listen`, `full`, `lab` (the "Firewall, in" cells of the profile table); and
`mos` (the MOS port range) in docs/manual/first-mos.html.

Reads:  linux/tap-ports.tsv (or --ports), docs/manual/linux.html and first-mos.html (in --manual, a folder).
Writes: with --write, those two pages; else nothing.
Status: used by CI (.github/workflows/ci.yml, "Manual port tables").
Rerun:  safe; the same input gives the same file.
Usage:  python3 -I host/tests/manual-ports.py [--write] [--ports FILE] [--manual FOLDER]
        exit 1 when a page differs from the table (and --write is not given).
"""
import argparse
import difflib
import html
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# services that do not listen at all in a profile that does not open them; the others listen on 127.0.0.1 only
CLOSED_WHEN_NOT_OPEN = {'rtsp-aes67', 'rtsp-discovery', 'nmos-node', 'nmos-is07', 'nmos-is12'}


def read_table(path):
    rows = []
    with open(path, encoding='utf-8') as file:
        for line in file:
            if line.strip() and not line.startswith('#'):
                tier, protocol, port, owner, service, text = line.split(None, 5)
                rows.append(dict(tier=tier, protocol=protocol, port=port, owner=owner, service=service, text=text.strip()))
    return rows


def port_cells(rows):
    """The rows of the Ports table: the Tap's own sockets. Two protocols of one service and port share a row."""
    merged = []
    for row in rows:
        if row['owner'] != 'tap':
            continue
        protocol = 'UDP' if row['protocol'] in ('udp', 'rtp') else 'TCP'
        previous = merged[-1] if merged else None
        if previous and (previous['service'], previous['port']) == (row['service'], row['port']):
            previous['protocol'] += ' and ' + protocol
            previous['text'] = row['text']
            continue
        merged.append(dict(row, protocol=protocol))
    out = []
    for row in merged:
        if row['tier'] == 'listen':
            listen = full = 'every interface'
        else:
            listen = 'closed' if row['service'] in CLOSED_WHEN_NOT_OPEN else 'this computer'
            full = 'every interface'
        opens = 'yes, with SNMP' if row['tier'] == 'snmp' else 'yes'
        cells = [f"{row['protocol']} {row['port']}", html.escape(row['text']), listen, full, opens]
        out.append('    <tr>' + ''.join(f'<td>{cell}</td>' for cell in cells) + '</tr>')
    return '\n' + '\n'.join(out) + '\n    '


def ports_of(rows, tier, protocol):
    ports = [row['port'] for row in rows if row['tier'] == tier and row['protocol'] == protocol]
    return ', '.join(sorted(ports, key=lambda port: int(port.split('-')[0])))


def profile_cells(rows):
    """The "Firewall, in" cell of each profile: what it opens beyond the profile before it."""
    listen = f"UDP {ports_of(rows, 'listen', 'udp')} and RTP multicast {ports_of(rows, 'listen', 'rtp')}"
    full = f"Listen + TCP {ports_of(rows, 'full', 'tcp')}; UDP {ports_of(rows, 'full', 'udp')}; UDP {ports_of(rows, 'snmp', 'udp')} with SNMP"
    lab = f"Full + TCP {ports_of(rows, 'lab', 'tcp')}"
    return {'listen': listen, 'full': full, 'lab': lab}


def page_contents(rows):
    """What each page holds between its markers."""
    mos = ', '.join(row['port'] for row in rows if row['service'] == 'mos')
    return {'linux.html': dict(profile_cells(rows), table=port_cells(rows)), 'first-mos.html': {'mos': mos}}


def render(page, text, contents):
    for name, content in contents.items():
        pattern = re.compile(f'(<!-- ports:{name} -->).*?(<!-- /ports:{name} -->)', re.S)
        text, count = pattern.subn(lambda match: match.group(1) + content + match.group(2), text)
        if count != 1:
            sys.exit(f'✘ {page} needs the markers ports:{name} one time (found {count})')
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--write', action='store_true', help='write the pages')
    parser.add_argument('--ports', default=os.path.join(ROOT, 'core/linux/tap-ports.tsv'))
    parser.add_argument('--manual', default=os.path.join(ROOT, 'docs/manual'))
    arguments = parser.parse_args()
    differing = []
    for page, contents in page_contents(read_table(arguments.ports)).items():
        path = os.path.join(arguments.manual, page)
        with open(path, encoding='utf-8') as file:
            before = file.read()
        after = render(page, before, contents)
        if before == after:
            continue
        if arguments.write:
            with open(path, 'w', encoding='utf-8') as file:
                file.write(after)
            print(f'written: {path}')
        else:
            differing.append(page)
            sys.stdout.writelines(difflib.unified_diff(before.splitlines(True), after.splitlines(True), page, 'linux/tap-ports.tsv'))
    if differing:
        sys.exit(f"✘ {', '.join(differing)} differ from linux/tap-ports.tsv: python3 -I host/tests/manual-ports.py --write")
    print('✔ the port tables of the manual match the port table')


if __name__ == '__main__':
    main()
