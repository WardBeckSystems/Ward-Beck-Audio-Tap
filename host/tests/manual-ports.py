#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The port tables of the Linux setup manual and the read-mes, made from the installer's port table (Tap #96, #114).

Function: the manual's ports were typed by hand and missed the MOS (Media Object Server) ports. This writes them from
core/linux/tap-ports.tsv, between the markers `<!-- ports:NAME -->` and `<!-- /ports:NAME -->` of docs/manual/linux.html:
`table` (the rows of the Ports table) and `listen`, `full`, `lab` (the "Firewall, in" cells of the profile table, also
in linux/README.md and docs/DEPLOYMENT.md); and `mos` (the MOS port range) in docs/manual/first-mos.html.

Reads:  SUB MODULE - core/linux/tap-ports.tsv (or --ports), and the four pages under the repository (or --root).
Writes: with --write, those pages; else nothing.
Status: used by CI (.github/workflows/ci.yml, "Manual port tables").
Rerun:  safe; the same input gives the same file.
Usage:  python3 -I host/tests/manual-ports.py [--write] [--ports FILE] [--root FOLDER]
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
# The columns of the table; the last takes the rest of the line.
COLUMNS = ('tier', 'protocol', 'port', 'owner', 'service', 'bind', 'callers', 'text')
# the "Who may call" cell of each value of the callers column
CALLER_CELLS = {
    'any': 'anyone: receive or read only',
    'control': 'anyone reads; who may write is set by WBS_CONTROL_PEERS',
    'token': 'this computer, else a token',
    'secret': 'the Tap’s own processes',
    'community': 'who knows the community string (read only)',
    'session': 'the browser of the session',
    'unfiltered': 'any sender (not checked)',
}
PORT_CELLS = {'any': 'port of your choice', 'ephemeral': 'any free port'}
# Where a row of the tier `never` listens, as (Listen only, Full node): no profile opens it, so the tier does not say.
AS_GIVEN = 'the address you give'
NEVER_CELLS = {
    'tap-http': ('this computer', 'this computer'),
    'panel-line': ('this computer', 'this computer'),
    'panel-turret': ('this computer', 'this computer'),
    'rack': ('this computer', 'this computer'),
    'webrtc': ('this computer’s network address', 'this computer’s network address'),
    'ptz-freed': (AS_GIVEN, AS_GIVEN),
    'ptz-tsl': (AS_GIVEN, AS_GIVEN),
    'tally-tsl-in': (AS_GIVEN, AS_GIVEN),
    'transport-in': (AS_GIVEN, AS_GIVEN),
    'scte-104': (AS_GIVEN, AS_GIVEN),
    'telephone': ('this computer’s network address', 'this computer’s network address'),
    'sip': ('every interface', 'every interface'),
    'codec-rtp': ('every interface', 'every interface'),
    'snmp': ('this computer', 'every interface'),
}


def read_table(path):
    rows = []
    with open(path, encoding='utf-8') as file:
        for line in file:
            if line.strip() and not line.startswith('#'):
                row = dict(zip(COLUMNS, line.split(None, len(COLUMNS) - 1), strict=True))
                rows.append(dict(row, text=row['text'].strip()))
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
        if row['tier'] == 'never':
            if row['service'] not in NEVER_CELLS:
                sys.exit(f"✘ {row['service']}: a `never` row needs its cells in NEVER_CELLS")
            listen, full = NEVER_CELLS[row['service']]
        elif row['tier'] == 'listen':
            listen = full = 'every interface'
        else:
            listen = 'closed' if row['service'] in CLOSED_WHEN_NOT_OPEN else 'this computer'
            full = 'every interface'
        opens = {'snmp': 'yes, with SNMP', 'never': 'no'}.get(row['tier'], 'yes')
        port = PORT_CELLS.get(row['port'], row['port'])
        if row['callers'] not in CALLER_CELLS:
            sys.exit(f"✘ {row['service']}: callers {row['callers']} needs its cell in CALLER_CELLS")
        cells = [f"{row['protocol']} {port}", html.escape(row['text']), listen, full, CALLER_CELLS[row['callers']], opens]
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
    cells = profile_cells(rows)
    return {
        'docs/manual/linux.html': dict(cells, table=port_cells(rows)),
        'docs/manual/first-mos.html': {'mos': mos},
        'linux/README.md': cells,
        'docs/DEPLOYMENT.md': cells,
    }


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
    parser.add_argument('--ports', default=os.path.join(ROOT, 'SUB MODULE - core/linux/tap-ports.tsv'))
    parser.add_argument('--root', default=ROOT, help='the folder of the repository that holds the pages')
    arguments = parser.parse_args()
    differing = []
    for page, contents in page_contents(read_table(arguments.ports)).items():
        path = os.path.join(arguments.root, page)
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
            sys.stdout.writelines(difflib.unified_diff(before.splitlines(True), after.splitlines(True), page, 'SUB MODULE - core/linux/tap-ports.tsv'))
    if differing:
        sys.exit(f"✘ {', '.join(differing)} differ from SUB MODULE - core/linux/tap-ports.tsv: python3 -I host/tests/manual-ports.py --write")
    print('✔ the port tables of the manual and the read-mes match the port table')


if __name__ == '__main__':
    main()
