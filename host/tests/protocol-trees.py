#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Compares the tree of each control protocol of a running Tap with the Tap's parameter registry, name for name,
for some modules of different kinds (XTM (Ward-Beck XTM console) issue 260: the protocols map one to one, tree for tree).

    protocol-trees.py [--tap http://127.0.0.1:8090] [--module faders --module racks ...]

The registry (GET /api/params) is what the Tap offers. For each module, its parameters there must be the ones that:

- RPC (Remote Procedure Call) lists, asked over its own wire (JSON-RPC (JavaScript Object Notation RPC) over HTTP
  (HyperText Transfer Protocol), `GetObjectList`);
- OSC (Open Sound Control) lists, asked over its own wire (UDP (User Datagram Protocol), `/wbs/list <pattern>`);
- SMPTE (Society of Motion Picture and Television Engineers) ST 2138 holds in the module's device, asked over its own
  wire (the REST (Representational State Transfer) API (Application Programming Interface)): the names there are the
  labels, so the labels are compared;
- AES70 holds (the module's own list, GET /api/aes70/objects: at most 300 names an answer, so a module is asked part
  by part);
- NMOS (Networked Media Open Specifications) IS-07 holds as tallies (GET /api/is07, in pages): every parameter but
  the actions, which have no state;
- NMOS IS-12 counts in the module's device (GET /api/is12: a count, no names);
- MIDI (Musical Instrument Digital Interface) 2.0 counts in the module's device (GET /api/midi2), when its port runs.

Ember+ and SNMP (Simple Network Management Protocol) have no list over HTTP: they are not compared here, and the
script says so. Exit 0 when every comparison that was made agreed, 1 when one did not, 2 when the Tap is not there.
"""
import argparse
import json
import socket
import struct
import sys
import urllib.parse
import urllib.request

WAIT = 60
MODULES = ["timer", "faders", "racks", "inputs"]


def read_json(url, body=None):
    request = urllib.request.Request(url, data=None if body is None else json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=WAIT) as reply:
        return json.load(reply)


def read_registry(tap):
    """Every parameter of the Tap, read in pages."""
    parameters, start = [], 0
    while start is not None:
        page = read_json(f"{tap}/api/params?limit=500&from={start}")
        parameters += page["params"]
        start = page.get("more")
    return parameters


def padded(text):
    data = text.encode()
    return data + b"\0" * (4 - len(data) % 4)


def messages_of(packet):
    """The (address, arguments) of each OSC message in a packet; of the arguments, only the texts and whole numbers."""
    if packet.startswith(b"#bundle\0"):
        found, place = [], 16
        while place + 4 <= len(packet):
            size = struct.unpack(">i", packet[place:place + 4])[0]
            found += messages_of(packet[place + 4:place + 4 + size])
            place += 4 + size
        return found

    def text_at(place):
        end = packet.index(b"\0", place)
        return packet[place:end].decode(), (end + 4) & ~3

    address, place = text_at(0)
    tags, place = text_at(place)
    arguments = []
    for tag in tags[1:]:
        if tag == "s":
            argument, place = text_at(place)
            arguments.append(argument)
        elif tag == "i":
            arguments.append(struct.unpack(">i", packet[place:place + 4])[0])
            place += 4
        else:
            break
    return [(address, arguments)]


def osc_list(port, pattern):
    """The addresses that OSC lists for a pattern, and the count that it says at the end."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
        client.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)
        client.settimeout(WAIT)
        client.sendto(padded("/wbs/list") + padded(",s") + padded(pattern), ("127.0.0.1", port))
        addresses = []
        while True:
            for address, arguments in messages_of(client.recv(65536)):
                if address == "/wbs/list":
                    addresses += arguments
                elif address == "/wbs/list/end":
                    return addresses, arguments[0]
                elif address == "/wbs/error":
                    raise RuntimeError(f"OSC: {arguments}")


def aes70_names(tap, part, expected, out):
    """Adds to `out` the names that AES70 holds with `part` in them. A part with more than 300 names is asked in
    smaller parts, made from the expected names. Gives the total that AES70 counted for the part."""
    answer = read_json(f"{tap}/api/aes70/objects?filter={urllib.parse.quote(part, safe='')}")
    listed = [entry["path"] for entry in answer["objects"]]
    out.update(listed)
    if answer["total"] > len(listed):
        # the next level: a branch (asked with its "/"), or a name that ends here (asked whole)
        rests = [name[len(part):] for name in expected if name.startswith(part) and name not in out]
        deeper = sorted({part + rest.split("/")[0] + ("/" if "/" in rest else "") for rest in rests})
        for smaller in deeper:
            aes70_names(tap, smaller, expected, out)
    return answer["total"]


def is07_paths(tap):
    """The path of every IS-07 tally, read in pages."""
    paths, since = set(), 0
    while True:
        page = read_json(f"{tap}/api/is07?since={since}&limit=500")
        paths.update(tally["path"] for tally in page["tallies"])
        if not page.get("more") or page["rev"] == since:
            return paths
        since = page["rev"]


def names_of(entries):
    return [entry.get("name", {}).get("display_strings", {}).get("en", "") for entry in entries.values()]


class Report:
    def __init__(self):
        self.failed = 0

    def same(self, what, expected, found):
        expected, found = sorted(expected), sorted(found)
        if expected == found:
            print(f"  PASS  {what}: {len(found)} names, the same")
            return
        self.failed += 1
        missing, extra = sorted(set(expected) - set(found)), sorted(set(found) - set(expected))
        print(f"  FAIL  {what}: {len(expected)} in the registry, {len(found)} here; missing {missing[:5]} ({len(missing)}), not in the registry {extra[:5]} ({len(extra)})")

    def count(self, what, expected, found):
        if expected == found:
            print(f"  PASS  {what}: {found}, the same count")
        else:
            self.failed += 1
            print(f"  FAIL  {what}: {expected} in the registry, {found} here")

    def skipped(self, what, why):
        print(f"  ----  {what}: not compared ({why})")


def compare(tap, module, registry, served, statuses, tallies, report):
    own = [entry for entry in registry if entry["module"] == module]
    paths = [entry["path"] for entry in own]
    print(f"{module}: {len(paths)} parameters in the registry")
    if not paths:
        report.failed += 1
        print("  FAIL  the registry has no parameter of this module")
        return
    # RPC, over its wire
    answer = read_json(f"http://127.0.0.1:{statuses['rpc']['port']}/", {"jsonrpc": "2.0", "id": 1, "method": "GetObjectList", "params": ["trees", module]})
    report.same("RPC GetObjectList", paths, answer["result"]["Objects"])
    # OSC, over its wire: the parts of the tree that hold this module's parameters
    parts = sorted({"/".join(path.split("/")[:2 if path.startswith("inputs/") else 1]) for path in paths})
    under = [path for path in served if any(path.startswith(part + "/") for part in parts)]
    listed, said = [], 0
    for part in parts:
        addresses, count = osc_list(statuses["osc"]["port"], f"/{part}//*")
        listed += addresses
        said += count
    report.same(f"OSC /wbs/list ({', '.join('/' + part for part in parts)})", ["/" + path for path in under], listed)
    report.count("OSC /wbs/list/end", len(under), said)
    # AES70, from its own list
    found = set()
    for part in parts:
        aes70_names(tap, part + "/", [path for path in served if (part + "/") in path], found)
    report.same("AES70 objects", [path for path in served if any((part + "/") in path for part in parts)], found)
    # ST 2138, over its wire: the labels
    slot = next((device["slot"] for device in statuses["st2138"]["transmit"]["devices"] if device["module"] == module), None)
    if slot is None:
        report.failed += 1
        print("  FAIL  ST 2138 has no device of this module")
    else:
        model = read_json(f"http://127.0.0.1:{statuses['st2138']['transmit']['port']}{statuses['st2138']['transmit']['base']}/{slot}")
        own_endpoint = lambda name: name.startswith(("GET /", "POST /")) or name == "Product"
        held = [name for name in names_of(model.get("params", {})) + names_of(model.get("commands", {})) if not own_endpoint(name)]
        report.same("ST 2138 device (labels)", [entry["label"] for entry in own], held)
    # IS-07: every parameter but the actions
    states = [entry["path"] for entry in own if entry["kind"] != "action"]
    own_paths = set(paths)
    report.same("IS-07 tallies (no actions)", states, [path for path in tallies if path in own_paths])
    # IS-12 and MIDI 2.0: counts
    device = next((device for device in statuses["is12"]["transmit"]["devices"] if device["module"] == module), None)
    report.count("IS-12 device", len(paths), device["params"] if device else 0)
    if statuses["midi2"].get("running"):
        device = next((device for device in statuses["midi2"]["own"] if device["module"] == module), None)
        report.count("MIDI 2.0 device", len(paths), device["parameters"] if device else 0)
    else:
        report.skipped("MIDI 2.0 device", "its port does not run on this Tap")
    report.skipped("Ember+ and SNMP", "no list over HTTP; they are built from the same registry, module for module")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--tap", default="http://127.0.0.1:8090", help="the running Tap")
    parser.add_argument("--module", action="append", help=f"a module to compare (default: {', '.join(MODULES)})")
    arguments = parser.parse_args()
    try:
        registry = read_registry(arguments.tap)
        statuses = {name: read_json(f"{arguments.tap}/api/{name}") for name in ("rpc", "osc", "aes70", "st2138", "is12", "midi2")}
    except OSError as error:
        print(f"no Tap at {arguments.tap}: {error}")
        return 2
    report = Report()
    # what the protocols serve: the modules' parameters, never a control protocol's own
    everything = read_json(f"http://127.0.0.1:{statuses['rpc']['port']}/", {"jsonrpc": "2.0", "id": 1, "method": "GetObjectList", "params": ["trees", ""]})
    served = everything["result"]["Objects"]
    served_paths = set(served)
    left_out = sorted({entry["module"] for entry in registry} - {entry["module"] for entry in registry if entry["path"] in served_paths})
    print(f"the registry: {len(registry)} parameters; served by the protocols: {len(served)}; modules that no protocol serves (the protocols' own): {', '.join(left_out) or 'none'}")
    report.count("OSC addresses (GET /api/osc)", len(served), statuses["osc"]["addresses"])
    report.count("RPC parameters (GET /api/rpc)", len(served), statuses["rpc"]["parameters"])
    report.count("AES70 objects (GET /api/aes70)", len(served), statuses["aes70"]["objects"])
    tallies = is07_paths(arguments.tap)
    # IS-07 is also the Tap's tally bus: a module gives it tallies of its own (a tally lamp, a transmitter on air)
    others = tallies - {entry["path"] for entry in registry}
    print(f"  ----  IS-07 has {len(others)} tallies beside the registry's, given to it by modules as tallies (under: {', '.join(sorted({path.split('/')[0] for path in others}))})")
    report.same("IS-07 tallies of the registry, all (no actions)", [entry["path"] for entry in registry if entry["path"] in served_paths and entry["kind"] != "action"], tallies - others)
    for module in arguments.module or MODULES:
        compare(arguments.tap, module, registry, served, statuses, tallies, report)
    print("every comparison agreed" if not report.failed else f"{report.failed} comparison(s) did not agree")
    return 1 if report.failed else 0


if __name__ == "__main__":
    sys.exit(main())
