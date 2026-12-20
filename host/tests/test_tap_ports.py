# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""A free port for every control port of a test Tap (test-tap-ports.txt), so that it never takes the live Tap's (Tap #69).

Usage
    sys.path.insert(0, "<Ward-Beck-Audio-Tap>/host/tests"); from test_tap_ports import tap_port_env
    environment = dict(os.environ, **tap_port_env(), WBS_PORT=..., ...)
    tap_port_env({"WBS_RPC_PORT": 12345}) keeps the ports given and fills in the rest.
"""

import socket
from pathlib import Path

LIST = Path(__file__).with_name("test-tap-ports.txt")


def tap_port_variables(path: Path = LIST) -> list:
    """The variable names of test-tap-ports.txt."""
    return [line.strip() for line in path.read_text().splitlines() if line.strip() and not line.strip().startswith("#")]


def free_port(udp: bool = False) -> int:
    """A port free on TCP (Transmission Control Protocol), and on UDP (User Datagram Protocol) too when udp, for SNMP
    (Simple Network Management Protocol) and OSC (Open Sound Control); never 8467."""
    while True:
        with socket.socket() as tcp_socket:
            tcp_socket.bind(("0.0.0.0", 0))
            port = tcp_socket.getsockname()[1]
        if port == 8467:
            continue
        if not udp:
            return port
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp_socket:
                udp_socket.bind(("0.0.0.0", port))
            return port
        except OSError:
            continue


def tap_port_env(given: dict = None, path: Path = LIST) -> dict:
    """{"WBS_EMBER_PORT": "…", …}: every variable of test-tap-ports.txt on a free port (those in given kept)."""
    given = given or {}
    return {
        variable_name: str(given.get(variable_name) or free_port(variable_name in ("WBS_SNMP_PORT", "WBS_OSC_PORT")))
        for variable_name in tap_port_variables(path)
    }
