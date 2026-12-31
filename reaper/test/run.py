#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Tests the spotting scripts without REAPER and without a Tap (WBSps.ca-Site-building-tools#156).

Purpose:  makes small Broadcast WAVE files in a temporary folder, serves them as the Tap does on a free loopback port,
          and runs test_spotting.lua, which has a stand-in for the `reaper` table.
Usage:    python3 reaper/test/run.py        (exit 0: every check passed)
Needs:    curl, and Lua 5.4: the program `lua5.4` or `lua`, or else only its library (liblua5.4), which this loads.
"""
import ctypes
import ctypes.util
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import urllib.parse
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

TEST_FOLDER = Path(__file__).resolve().parent
SAMPLE_RATE = 48000
LIVE_TAP_PORT = 8467


def chunk(name, content):
    """Gives a chunk of a WAVE file, with the padding byte of an odd length."""
    return name + struct.pack('<I', len(content)) + content + b'\0' * (len(content) % 2)


def write_wave(path, identifier, samples_of_day, level, finished=True):
    """Writes half a second of audio, with the places and names that SPROCKETS uses for its identity."""
    audio = struct.pack('<h', level) * (SAMPLE_RATE // 2)
    checksum = hashlib.sha256(audio).hexdigest() if finished else ' ' * 64
    broadcast = bytearray(602)
    broadcast[338:346] = struct.pack('<Q', samples_of_day)
    description = (f'<BWFXML><FILE_UID>{identifier}</FILE_UID><WARD_BECK><AUDIO_SHA256>{checksum}</AUDIO_SHA256>'
                   '</WARD_BECK></BWFXML>').encode()
    content = (b'WAVE' + chunk(b'bext', bytes(broadcast))
               + chunk(b'fmt ', struct.pack('<HHIIHH', 1, 1, SAMPLE_RATE, SAMPLE_RATE * 2, 2, 16))
               + chunk(b'iXML', description) + chunk(b'data', audio))
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b'RIFF' + struct.pack('<I', len(content)) + content)


def files_with(identifier, folder):
    """Gives the rows of the asset route: each file under `folder` that has this UUID (Universally Unique Identifier) in its header."""
    rows = []
    for path in sorted(folder.rglob('*.wav')):
        content = path.read_bytes()
        named = re.search(rb'<FILE_UID>(.*?)</FILE_UID>', content)
        checksum = re.search(rb'<AUDIO_SHA256>([0-9a-f]{64})</AUDIO_SHA256>', content)
        if named and named[1].decode() == identifier:
            rows.append({'path': str(path), 'audio_sha256': checksum and checksum[1].decode(), 'read_only': True,
                         'derived_from': None})
    return rows


class StandInTap(BaseHTTPRequestHandler):
    """Answers as identity.rs and http.rs do: 500 and no body for an identifier that is not one."""
    folder = None
    newest = None
    requests = []

    def do_GET(self):
        self.requests.append(self.requestline)
        address = urllib.parse.urlsplit(self.path)
        if address.path == '/api/sprockets':
            rows = [{'path': 'open.wav', 'uuid': str(uuid.uuid4()), 'audio_sha256': None, 'open': True},
                    {'path': 'newest.wav', 'uuid': self.newest, 'audio_sha256': 'a' * 64, 'open': False}]
            return self.answer(200, {'files': rows})
        if address.path != '/api/sprockets/asset':
            return self.answer(404, None)
        try:
            identifier = str(uuid.UUID(urllib.parse.parse_qs(address.query)['uuid'][0]))
        except (KeyError, ValueError):
            return self.answer(500, None)
        return self.answer(200, {'uuid': identifier, 'files': files_with(identifier, self.folder),
                                 'searched': [str(self.folder)]})

    def answer(self, status, value):
        body = b'' if value is None else json.dumps(value).encode()
        self.send_response(status)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def run_with_library(script):
    """Runs a Lua file with the library of Lua, in this process. Gives the exit status."""
    library = ctypes.CDLL(ctypes.util.find_library('lua5.4') or 'liblua5.4.so.0')
    library.luaL_newstate.restype = ctypes.c_void_p
    library.luaL_openlibs.argtypes = [ctypes.c_void_p]
    library.luaL_loadfilex.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p]
    library.lua_pcallk.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ssize_t, ctypes.c_void_p]
    library.lua_tolstring.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p]
    library.lua_tolstring.restype = ctypes.c_char_p
    state = library.luaL_newstate()
    library.luaL_openlibs(state)
    failed = library.luaL_loadfilex(state, os.fsencode(script), None) or library.lua_pcallk(state, 0, 0, 0, 0, None)
    if failed:
        print((library.lua_tolstring(state, -1, None) or b'an error with no text').decode(), file=sys.stderr)
    return 1 if failed else 0


def run_script(script, environment):
    """Runs a Lua file in a process of its own, with the program or with the library."""
    program = shutil.which('lua5.4') or shutil.which('lua')
    command = [program, str(script)] if program else [sys.executable, __file__, '--library', str(script)]
    print('Lua:', program or 'the library, loaded by Python')
    return subprocess.run(command, env={**os.environ, **environment}, timeout=120, check=False).returncode


def main():
    with tempfile.TemporaryDirectory() as temporary, ThreadingHTTPServer(('127.0.0.1', 0), StandInTap) as server:
        assert server.server_port != LIVE_TAP_PORT
        bin_folder = Path(temporary, "bin é 'one'")
        identifiers = {name: str(uuid.uuid4()) for name in ('TAKE', 'UNFINISHED', 'TWO_AUDIOS', 'NOWHERE')}
        # 10:00:00.5 of the day.
        write_wave(bin_folder / 'take.wav', identifiers['TAKE'], 36000 * SAMPLE_RATE + SAMPLE_RATE // 2, 100)
        write_wave(bin_folder / 'unfinished.wav', identifiers['UNFINISHED'], 0, 200, finished=False)
        write_wave(bin_folder / 'one.wav', identifiers['TWO_AUDIOS'], 0, 300)
        write_wave(bin_folder / 'two.wav', identifiers['TWO_AUDIOS'], 0, 400)
        (bin_folder / 'later').mkdir()
        Path(temporary, 'project').mkdir()
        StandInTap.folder, StandInTap.newest = bin_folder, identifiers['TAKE']
        threading.Thread(target=server.serve_forever, daemon=True).start()
        environment = {**identifiers, 'WBS_PORT': str(server.server_port), 'TEST_BIN': str(bin_folder),
                       'TEST_PROJECT': str(Path(temporary, 'project')), 'TEST_SCRIPTS': str(TEST_FOLDER.parent)}
        before = {path.name: path.read_bytes() for path in bin_folder.rglob('*.wav')}
        status = run_script(TEST_FOLDER / 'test_spotting.lua', environment)
        server.shutdown()
        after = {path.name: path.read_bytes() for path in bin_folder.rglob('*.wav')}
        # The Lua test renames take.wav and puts another file in its place, so the contents are compared, not the names.
        untouched = all(content in after.values() for content in before.values())
        only_reads = bool(StandInTap.requests) and all(line.startswith('GET ') for line in StandInTap.requests)
        print('no recording was written to:', untouched, '| only GET requests:', only_reads, f'({len(StandInTap.requests)})')
        return 0 if status == 0 and untouched and only_reads else 1


if __name__ == '__main__':
    sys.exit(run_with_library(sys.argv[2]) if sys.argv[1:2] == ['--library'] else main())
