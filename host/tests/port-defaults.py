#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The default port numbers in the code, held to the port table SUB MODULE - core/linux/tap-ports.tsv (Tap #114).

Function: finds the default of each port in the Rust sources (the environment variable with its number, and the few
ports written as constants) and fails when one differs from its row, when a port variable names no row, or when a row
that had a default in the code has none left.

Why: a changed default built cleanly and left the firewall rules and the manual wrong. The ports of the standards
(PTP (Precision Time Protocol) 319 and 320, mDNS (multicast Domain Name System) 5353, SAP (Session Announcement
Protocol) 9875, the RTP (Real-time Transport Protocol) range) are not compared. A socket with no row at all is the
work of host/tests/listeners.py (Tap #115).

Reads:  SUB MODULE - core/linux/tap-ports.tsv, the *.rs files of host/, apps/, modules/, utils/ and SUB MODULE - core/ (test files left out).
Writes: nothing.
Status: used by CI (.github/workflows/ci.yml, "Default ports").
Rerun:  safe.
Needs:  the submodules.
Usage:  python3 -I host/tests/port-defaults.py [--root FOLDER]
        exit 1 when the code and the table differ.
"""
import argparse
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FOLDERS = ('host', 'apps', 'modules', 'utils', 'SUB MODULE - core/utils', 'SUB MODULE - core/plugin')
# a variable name and its number, side by side, or read from the environment with the number after unwrap_or
VARIABLE = re.compile(r'"(WBS_[A-Z0-9_]+)"(?:\s*,\s*|[^\n;]*?unwrap_or\()(\d+)\b')
# the environment variable of each default, and the service of its row
SERVICES = {
    'WBS_PORT': 'tap-http',
    'WBS_AES67_RTSP_PORT': 'rtsp-aes67',
    'WBS_DISCOVERY_RTSP_PORT': 'rtsp-discovery',
    'WBS_EMBER_PORT': 'ember',
    'WBS_NMOS_PORT': 'nmos-node',
    'WBS_IS07_PORT': 'nmos-is07',
    'WBS_IS12_PORT': 'nmos-is12',
    'WBS_ST2138_PORT': 'st2138',
    'WBS_RPC_PORT': 'rpc',
    'WBS_OSC_PORT': 'osc',
    'WBS_AES70_PORT': 'aes70',
    'WBS_SNMP_PORT': 'snmp',
    'WBS_MOS_LOWER': 'mos',
    'WBS_MOS_UPPER': 'mos',
    'WBS_MOS_QUERY': 'mos',
    'WBS_MOS_WEBSOCKET': 'mos',
}
# port variables with a default that need no row of the Tap, each with why
NOT_ROWS = {
    'WBS_AES67_PORT': 'the port that the transmitters send to, inside the RTP range',
    'WBS_NV_CONTROLLER_PORT': 'a container of the lab: a docker row, not a socket of the Tap',
}
# ports written as constants: (service, file, pattern, the port or ports that the match means)
CONSTANTS = (
    ('sip', 'apps/aoip/src/lib.rs', r'SIP_GROUP: \(&str, u16\) = \("[\d.]+", (\d+)\)', lambda match: [match[1]]),
    ('snmp', 'modules/SUB MODULE - SNMP.WBSps.ca/rust/src/lib.rs', r'UdpSocket::bind\(\(ip, (\d+)\)\)', lambda match: [match[1]]),
    ('codec-rtp', 'modules/SUB MODULE - Codec-Link.WBSps.ca/rust/src/link.rs', r'let port = (\d+) \+ (\d+) \* \(link_number',
     lambda match: [match[1]]),
    ('panel-line', 'host/src/panels.rs', r'\("M7880", (\d+)\)', lambda match: [match[1] + 1]),
    ('panel-turret', 'host/src/panels.rs', r'\("M7886", (\d+)\)', lambda match: [match[1] + 1]),
)


def ranges(path):
    """Gives {service: [(first, last), …]} of the Tap's rows with a number. Why: a service may have several rows."""
    found = {}
    with open(path, encoding='utf-8') as file:
        for line in file:
            if not line.strip() or line.startswith('#'):
                continue
            _, _, port, owner, service = line.split()[:5]
            if owner == 'tap' and port not in ('any', 'ephemeral'):
                first, _, last = port.partition('-')
                found.setdefault(service, []).append((int(first), int(last or first)))
    return found


def sources(root):
    for folder in FOLDERS:
        for base, folders, files in os.walk(os.path.join(root, folder)):
            folders[:] = [name for name in folders if name not in ('target', 'tests', 'node_modules')]
            for name in files:
                if name.endswith('.rs') and name != 'tests.rs' and not name.endswith('_tests.rs'):
                    path = os.path.join(base, name)
                    with open(path, encoding='utf-8') as file:
                        yield os.path.relpath(path, root), file.read()


def check(root):
    """Gives (the problems, how many defaults were compared). Why: main prints them."""
    table = ranges(os.path.join(root, 'SUB MODULE - core/linux/tap-ports.tsv'))
    problems = []
    seen = set()
    compared = 0

    def compare(service, port, where):
        nonlocal compared
        compared += 1
        seen.add(service)
        if not any(first <= port <= last for first, last in table.get(service, [])):
            problems.append(f'{where}: the default of {service} is {port}, and SUB MODULE - core/linux/tap-ports.tsv has no row for that')

    texts = dict(sources(root))
    for path, text in sorted(texts.items()):
        for variable, number in VARIABLE.findall(text):
            if variable in SERVICES:
                compare(SERVICES[variable], int(number), f'{path} ({variable})')
            elif variable.endswith('_PORT') and variable not in NOT_ROWS:
                problems.append(f'{path}: {variable} has a default port and no service: add it to SUB MODULE - core/linux/tap-ports.tsv and SERVICES')
    for service, path, pattern, ports in CONSTANTS:
        match = re.search(pattern, texts.get(path, ''))
        if not match:
            problems.append(f'{path}: the port of {service} is not where this check looks for it')
            continue
        groups = {index: int(value) for index, value in enumerate(match.groups(), 1)}
        for port in ports(groups):
            compare(service, port, path)
    for service in sorted(set(SERVICES.values()) - seen):
        problems.append(f'no default of {service} found in the code (variable renamed, or written another way)')
    return problems, compared


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--root', default=ROOT, help='the folder of the repository')
    problems, compared = check(parser.parse_args().root)
    if problems:
        sys.exit('\n'.join(f'✘ {problem}' for problem in problems))
    print(f'✔ {compared} default ports in the code match SUB MODULE - core/linux/tap-ports.tsv')


if __name__ == '__main__':
    main()
