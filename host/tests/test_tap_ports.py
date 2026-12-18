# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""A free port for every control port of a test Tap (test-tap-ports.txt), so that it never takes the live Tap's (Tap #69).

Usage
    sys.path.insert(0, "<Ward-Beck-Audio-Tap>/host/tests"); from test_tap_ports import tap_port_env
    env = dict(os.environ, **tap_port_env(), WBS_PORT=..., ...)
    tap_port_env({"WBS_RPC_PORT": 12345}) keeps the ports given and fills in the rest.
"""

import socket
from pathlib import Path

LIST = Path(__file__).with_name("test-tap-ports.txt")


def tap_port_vars(path: Path = LIST) -> list:
    """The variable names of test-tap-ports.txt."""
    return [l.strip() for l in path.read_text().splitlines() if l.strip() and not l.strip().startswith("#")]


def free_port(udp: bool = False) -> int:
    """A port free on TCP (and on UDP too when udp, for SNMP and OSC), never 8467."""
    while True:
        with socket.socket() as s:
            s.bind(("0.0.0.0", 0))
            port = s.getsockname()[1]
        if port == 8467:
            continue
        if not udp:
            return port
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as u:
                u.bind(("0.0.0.0", port))
            return port
        except OSError:
            continue


def tap_port_env(given: dict = None, path: Path = LIST) -> dict:
    """{"WBS_EMBER_PORT": "…", …}: every variable of test-tap-ports.txt on a free port (those in given kept)."""
    given = given or {}
    return {v: str(given.get(v) or free_port(v in ("WBS_SNMP_PORT", "WBS_OSC_PORT"))) for v in tap_port_vars(path)}
