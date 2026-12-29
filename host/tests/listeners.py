#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""A socket that the code opens and the port table does not know fails the build (Tap #115).

Function: finds each place in the sources that opens a socket, and holds it to host/tests/listeners.tsv: the file, the
number of places in it, and the rows of SUB MODULE - core/linux/tap-ports.tsv that they are (or why they need no row). It also checks
that each row of the Tap has a place, that the containers publish only ports that have a row, and that each row that
takes writes (callers `control`) names a test of a refused write.

Why: a module could open a port that the firewall rules, the port list and the manual did not know about.

Reads:  SUB MODULE - core/linux/tap-ports.tsv, host/tests/listeners.tsv, the sources of host/, apps/, modules/, utils/ and PTP/ (tests
        left out) and the docker-compose*.yml files at the top.
Writes: nothing.
Status: used by CI (.github/workflows/ci.yml, "Every socket the code opens has a row").
Rerun:  safe.
Needs:  the submodules.
Usage:  python3 -I host/tests/listeners.py [--root FOLDER] [--found]
        --found lists each place found; exit 1 when the code and the declarations differ.
Tutorial: add a socket, run this, and add (or count up) the line of its file in listeners.tsv; a socket that receives
        needs a row in SUB MODULE - core/linux/tap-ports.tsv.
Related: host/tests/port-defaults.py (the default numbers), host/tests/manual-ports.py (the manual).
"""
import argparse
import glob
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FOLDERS = ('host', 'apps', 'modules', 'utils', 'SUB MODULE - core/utils', 'SUB MODULE - core/plugin', 'SUB MODULE - PTP')
SKIPPED_FOLDERS = {'target', 'tests', 'test', 'examples', 'node_modules', 'web'}
# what opens a socket, or a port of a container
OPENS = re.compile('|'.join((
    r'\b(?:TcpListener|UdpSocket|UnixListener|UnixDatagram)::bind\(',
    r'\bsocket\w*\.bind\(\s*&',
    r'\.bind\(\s*&\s*(?:SockAddr|(?:std::net::)?SocketAddr)',
    r'\bTcpSocket::new',
    r'\bUdpConnection::create_connection\(',
    r'\bServer::https?\(',
    r'\bjoin_multicast_v[46]\w*\(',
    r'\bServiceDaemon::new\(',
    r'"udpsrc"|\btcpserversrc\b|\bsrtsrc\b',
    r'"--network",\s*"host"|"-p",\s*&',
    r'\bdgram\.createSocket\(|\bcreateServer\(',
)))
TEST_MODULE = re.compile(r'^([ \t]*)#\[cfg\(test\)\]\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s+\w+\s*\{.*?^\1\}', re.S | re.M)
COMMENT_LINE = re.compile(r'^\s*//.*$', re.M)
# a line of listeners.tsv that needs no row: it only sends, only looks an address up, or is not in the Tap
NO_ROW = {'send', 'probe', 'outside'}
# each service of the Tap that takes writes, and the test that shows that a caller off the list cannot write
WRITE_REFUSAL = {
    'ember': ('modules/SUB MODULE - Ember-Plus.WBSps.ca/rust/src/wire_tests.rs', 'set_control_peers'),
    'nmos-node': ('apps/discovery/src/nmos.rs', 'an_unlisted_address_does_not_write'),
    'nmos-is07': ('modules/SUB MODULE - NMOS-IS-07.WBSps.ca/rust/src/http.rs', 'set_control_peers'),
    'nmos-is12': ('modules/SUB MODULE - NMOS-IS-12.WBSps.ca/rust/src/session.rs', 'an_unlisted_address_reads_and_does_not_write'),
    'st2138': ('modules/SUB MODULE - SMPTE-ST2138.WBSps.ca/rust/src/tests.rs', 'set_control_peers'),
    'rpc': ('modules/SUB MODULE - RPC.WBSps.ca/rust/src/tests.rs', 'set_control_peers'),
    'osc': ('modules/SUB MODULE - OSC.WBSps.ca/rust/src/tests.rs', 'set_control_peers'),
    'aes70': ('modules/SUB MODULE - AES70.WBSps.ca/rust/src/server.rs', 'set_control_peers'),
    'mos': ('modules/SUB MODULE - MOS.WBSps.ca/rust/src/link.rs', 'set_control_peers'),
}


def read(path):
    with open(path, encoding='utf-8', errors='replace') as file:
        return file.read()


def table_lines(path, columns):
    """Gives the fields of each line that is not blank or a comment; the last field takes the rest of the line."""
    # two or more blanks separate the fields: a submodule folder name holds single blanks
    split = (lambda line: re.split(r'\s{2,}|\t', line.strip(), maxsplit=columns - 1)) if path.endswith('listeners.tsv') else (lambda line: line.split(None, columns - 1))
    return [split(line) for line in read(path).splitlines() if line.strip() and not line.startswith('#')]


def places(root):
    """Gives {file: [line of each place that opens a socket]}, tests and comment lines left out."""
    found = {}
    for folder in FOLDERS:
        for base, folders, files in os.walk(os.path.join(root, folder)):
            folders[:] = [name for name in folders if name not in SKIPPED_FOLDERS]
            for name in files:
                if not name.endswith(('.rs', '.mjs', '.js')) or name in ('tests.rs', 'build.rs') or name.endswith(('_tests.rs', '.test.mjs')):
                    continue
                path = os.path.join(base, name)
                text = TEST_MODULE.sub(lambda match: '\n' * match.group(0).count('\n'), read(path))
                text = COMMENT_LINE.sub('', text)
                numbers = [text.count('\n', 0, match.start()) + 1 for match in OPENS.finditer(text)]
                if numbers:
                    found[os.path.relpath(path, root).replace(os.sep, '/')] = numbers
    return found


def published(root):
    """Gives (file, address, port, protocol) of each port that a compose file publishes, and each host network."""
    for path in sorted(glob.glob(os.path.join(root, 'docker-compose*.yml'))):
        text = read(path)
        name = os.path.basename(path)
        if re.search(r'^\s*network_mode:\s*["\']?host', text, re.M):
            yield name, '', 'the host network', ''
        for block in re.findall(r'^\s*ports:\s*\n((?:\s*(?:-|#).*\n)+)', text, re.M):
            for entry in re.findall(r'^\s*-\s*["\']?([\d.:a-z/-]+)', block, re.M):
                mapping, _, protocol = entry.partition('/')
                parts = mapping.split(':')
                yield name, parts[0] if len(parts) == 3 else '', parts[-2] if len(parts) > 1 else parts[0], protocol or 'tcp'


def holds(port_cell, port):
    first, _, last = port_cell.partition('-')
    return first.isdigit() and port.isdigit() and int(first) <= int(port) <= int(last or first)


def check(root):
    """Gives (the problems, how many places were compared). Why: main prints them."""
    rows = [dict(zip(('tier', 'protocol', 'port', 'owner', 'service', 'bind', 'callers', 'what'), fields))
            for fields in table_lines(os.path.join(root, 'SUB MODULE - core/linux/tap-ports.tsv'), 8)]
    services = {row['service'] for row in rows}
    problems = []
    declared = {}
    named = set()
    for fields in table_lines(os.path.join(root, 'host/tests/listeners.tsv'), 4):
        if len(fields) != 4:
            problems.append(f'listeners.tsv: {fields[0]}: a line is file, number, rows and why')
            continue
        path, count, names, _ = fields
        declared[path] = int(count)
        for name in names.split(','):
            if name in services:
                named.add(name)
            elif name not in NO_ROW:
                problems.append(f'listeners.tsv: {path}: {name} is no row of SUB MODULE - core/linux/tap-ports.tsv')
    found = places(root)
    for path, numbers in sorted(found.items()):
        if declared.get(path) != len(numbers):
            problems.append(f'{path}: opens a socket in {len(numbers)} places (lines {", ".join(map(str, numbers))}), '
                            f'listeners.tsv declares {declared.get(path, 0)}: add the row to SUB MODULE - core/linux/tap-ports.tsv and the line to listeners.tsv')
    for path in sorted(set(declared) - set(found)):
        problems.append(f'listeners.tsv: {path} opens no socket now: take its line out')
    # a container that nothing but its compose file opens is held by the compose check below
    for row in rows:
        if row['owner'] == 'tap' and row['service'] not in named:
            problems.append(f'SUB MODULE - core/linux/tap-ports.tsv: {row["service"]} has no place in listeners.tsv that opens it')
    for name, address, port, protocol in published(root):
        matching = [row for row in rows if row['owner'] == 'docker' and row['protocol'] == protocol and holds(row['port'], port)]
        if not matching:
            problems.append(f'{name}: publishes {protocol or "on"} {port}, and SUB MODULE - core/linux/tap-ports.tsv has no docker row for it')
        elif address.startswith('127.') != (matching[0]['bind'] == 'loopback'):
            problems.append(f'{name}: {protocol} {port} is published on {address or "every address"}, its row says bind {matching[0]["bind"]}')
    for service in sorted({row['service'] for row in rows if row['owner'] == 'tap' and row['callers'] == 'control'}):
        if service not in WRITE_REFUSAL:
            problems.append(f'{service}: a `control` row needs its write-refusal test in WRITE_REFUSAL')
            continue
        path, name = WRITE_REFUSAL[service]
        if not os.path.exists(os.path.join(root, path)) or name not in read(os.path.join(root, path)):
            problems.append(f'{service}: the write-refusal test {name} is not in {path}')
    return problems, sum(map(len, found.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--root', default=ROOT, help='the folder of the repository')
    parser.add_argument('--found', action='store_true', help='list each place found')
    arguments = parser.parse_args()
    if arguments.found:
        for path, numbers in sorted(places(arguments.root).items()):
            print(path, len(numbers), numbers)
    problems, compared = check(arguments.root)
    if problems:
        sys.exit('\n'.join(f'✘ {problem}' for problem in problems))
    print(f'✔ {compared} places that open a socket are declared, and each row of the Tap has one')


if __name__ == '__main__':
    main()
