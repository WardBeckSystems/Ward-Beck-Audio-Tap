# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Tests the backup and the restore on made-up files (WardBeckSystems/WBSps.ca-Site-building-tools#164).

Reads:  the migrations of utils/asset-catalogue, so that the test database has the real tables.
Writes: temporary folders only (TMPDIR). It never looks at the folders of an installed Tap.
Usage:  python3 linux/backup/test_tap_backup.py
        WBS_BACKUP_TEST_SMALL_DISK=FOLDER names an empty disk of about 8 megabytes for the test of a full disk (README.md).
"""

import configparser
import contextlib
import json
import os
import pathlib
import resource
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

import secrets_in_settings

HERE = pathlib.Path(__file__).resolve().parent
TOOL = HERE / "tap_backup.py"
MIGRATIONS = HERE.parents[1] / "utils" / "asset-catalogue" / "migrations"
WRITER = """
import sqlite3, sys
connection = sqlite3.connect(sys.argv[1], timeout=30)
connection.execute("PRAGMA journal_mode = WAL")
connection.execute("PRAGMA wal_autocheckpoint = " + sys.argv[2])
connection.execute("PRAGMA synchronous = OFF")
connection.execute("CREATE TABLE IF NOT EXISTS left_side (number INTEGER, filling BLOB)")
connection.execute("CREATE TABLE IF NOT EXISTS right_side (number INTEGER)")
number = 0
while True:
    with connection:
        connection.execute("INSERT INTO left_side VALUES (?, randomblob(3000))", (number,))
        connection.execute("UPDATE left_side SET filling = randomblob(3000) WHERE number = ?", (number // 2,))
        connection.execute("INSERT INTO right_side VALUES (?)", (number,))
    number += 1
    if number == 200:
        print("running", flush=True)
"""
RECORDER = """
import sys, time
with open(sys.argv[1], "wb") as file:
    while True:
        file.write(b"sound" * 1000)
        file.flush()
        print("running", flush=True)
        time.sleep(0.05)
"""
TELEPHONE_PASSWORD, BROKER_PASSWORD = "made-up-telephone-word", "made-up-broker-word"
SETTINGS = {
    "router.json": {"outputs": [{"label": "Studio \u00e9"}], "key": "side chain"},
    "telephone-accounts.json": {"passwords": [TELEPHONE_PASSWORD, "", "", ""]},
    "tally_lamps.json": [{"mqtt": {"host": "broker", "username": "u", "password": BROKER_PASSWORD}}],
    "vmix.json": {"link": {"base": "mixer", "token": "made-up-token"}},
    "x-encode.json": {"obs": "ws://studio", "obs_password": "made-up-one", "passphrase": "made-up-two"},
    "codec.json": {"links": [{"tx": {"password": "made-up-three"}, "rx": {"url": "https://me:made-up-four@radio.example/a?key=made-up-five"}}]},
    "snmp.json": {"community": "made-up-six", "sources": [{"name": "switch", "user": "made-up-seven", "password": "made-up-eight"}]},
}


def tool(*words, **choices):
    """Runs the tool. Gives its answer."""
    return subprocess.run([sys.executable, str(TOOL), *map(str, words)], capture_output=True, text=True, check=False, **choices)


def folders_word(word, folders):
    """Gives one word of the command of the unit with its ${NAME} filled in."""
    for name, folder in folders.items():
        word = word.replace("${" + name + "}", str(folder))
    return word


def contents_of(folder):
    """Gives each file and link of a folder with its contents and date."""
    found = {}
    for place, folders, files in os.walk(folder):
        for name in files + folders:
            path = os.path.join(place, name)
            status = os.lstat(path)
            if os.path.islink(path):
                found[os.path.relpath(path, folder)] = os.readlink(path)
            elif os.path.isfile(path):
                with open(path, "rb") as file:
                    found[os.path.relpath(path, folder)] = (file.read(), status.st_mtime_ns, status.st_mode)
    return found


def make_catalogue(path):
    """Makes a catalogue with the real tables and one asset in the log that is not yet in the main file."""
    connection = sqlite3.connect(path)
    connection.execute("PRAGMA journal_mode = WAL")
    for migration in sorted(MIGRATIONS.glob("*/1.sql"), key=lambda file: (file.parent.name != "core", file.parent.name)):
        connection.executescript(migration.read_text())
    return connection


class BackupTest(unittest.TestCase):
    """A made-up Tap in a temporary folder, and a store."""

    def setUp(self):
        self.base = pathlib.Path(tempfile.mkdtemp(prefix="wbs-backup-test-"))
        self.addCleanup(shutil.rmtree, self.base, True)
        self.state, self.configuration = self.base / "state", self.base / "configuration"
        self.recordings, self.store = self.base / "recordings", self.base / "store"
        for folder in (self.state / "consoles", self.configuration, self.recordings / "Day 1", self.store):
            folder.mkdir(parents=True)
        for name, value in SETTINGS.items():
            (self.state / name).write_text(json.dumps(value))
        (self.state / "consoles" / "MORNING SHOW.json").write_text(json.dumps({"name": "MORNING SHOW", "console": {"faders": [1, 2]}}))
        (self.state / "tap.log").write_text("a line of the log")
        (self.state / "anc-chat.jsonl").write_text('{"text": "hello"}\n')
        (self.configuration / "tap.json").write_text('{"profile": "local"}')
        make_catalogue(self.state / "catalogue.sqlite").close()
        self.take = self.recordings / "Day 1" / "take 1.wav"
        self.take.write_bytes(os.urandom(300_000))
        self.take.chmod(0o444)
        for ending in (".json", ".av.json"):
            pathlib.Path(str(self.take) + ending).write_text('{"mix": "main"}')
        self.journal = pathlib.Path(str(self.take) + ".edl.jsonl")
        self.journal.write_text('{"type": "header"}\n{"type": "event", "body": {"password": "[redacted]"}}\n')

    def back_up(self, *more, expect=0, settle=0, **choices):
        """Makes a backup. Gives (answer, manifest of the newest finished backup)."""
        new = () if (self.store / "store.json").exists() else ("--new-store",)
        answer = tool("backup", "--store", self.store, "--state", self.state, "--configuration", self.configuration,
                      "--recordings", self.recordings, "--settle-seconds", settle, *new, *more, **choices)
        self.assertEqual(answer.returncode, expect, answer.stdout + answer.stderr)
        return answer, self.newest_manifest()

    def finished(self):
        """Gives the folders of the finished backups."""
        folder = self.store / "backups"
        return sorted(path for path in folder.iterdir() if not path.name.endswith(".unfinished")) if folder.exists() else []

    def newest_manifest(self):
        """Gives the manifest of the newest finished backup, or None."""
        return json.loads((self.finished()[-1] / "manifest.json").read_text()) if self.finished() else None

    def restore(self, expect=0, backup="latest", into="restored"):
        """Restores a backup. Gives (answer, folder, report)."""
        folder = self.base / into
        answer = tool("restore", "--store", self.store, "--backup", backup, "--into", folder)
        self.assertEqual(answer.returncode, expect, answer.stdout + answer.stderr)
        reports = list(folder.glob("restore-report-*.json")) if folder.exists() else []
        return answer, folder, json.loads(reports[0].read_text()) if reports else None

    @contextlib.contextmanager
    def program(self, text, path, *more):
        """Runs a made-up program that writes to `path`, from its first writes on."""
        process = subprocess.Popen([sys.executable, "-c", text, str(path), *more], stdout=subprocess.PIPE, text=True)
        try:
            self.assertEqual(process.stdout.readline(), "running\n")
            yield process
        finally:
            process.kill()
            process.wait()
            process.stdout.close()

    def stored(self, manifest, path):
        """Gives the entry of a path in a manifest."""
        return next(entry for entry in manifest["files"] if entry["path"] == path)

    # The whole way there and back.

    def test_there_and_back(self):
        before = {name: contents_of(folder) for name, folder in (("state", self.state), ("configuration", self.configuration), ("recordings", self.recordings))}
        _, manifest = self.back_up("--include-secrets")
        self.assertEqual(manifest["result"], "complete")
        for name, folder in (("state", self.state), ("configuration", self.configuration), ("recordings", self.recordings)):
            self.assertEqual(contents_of(folder), before[name], "the source is as it was")
        _, folder, report = self.restore()
        self.assertEqual((report["result"], report["files_right"]), ("passed", manifest["totals"]["files"]))
        self.assertEqual(contents_of(folder / "recordings"), before["recordings"])
        self.assertEqual(contents_of(folder / "configuration"), before["configuration"])
        for name in SETTINGS:
            self.assertEqual((folder / "state" / name).read_bytes(), (self.state / name).read_bytes())
        self.assertTrue((folder / "state" / "consoles" / "MORNING SHOW.json").exists())
        self.assertFalse((folder / "state" / "tap.log").exists() or (folder / "state" / "anc-chat.jsonl").exists())
        self.assertEqual({entry["path"] for entry in manifest["left_out"]}, {"tap.log", "anc-chat.jsonl"})

    def test_a_later_backup_copies_only_what_is_new(self):
        _, first = self.back_up()
        _, second = self.back_up()
        self.assertEqual((second["totals"]["new_bytes"], second["previous"]), (0, first["name"]))
        (self.recordings / "take 2.wav").write_bytes(b"new" * 1000)
        self.take.chmod(0o644)
        self.take.write_bytes(b"other sound")
        pathlib.Path(str(self.take) + ".json").unlink()
        answer, third = self.back_up()
        self.assertEqual(third["totals"]["new_bytes"], 3000 + 11)
        self.assertEqual([entry["path"] for entry in third["changed_since_previous"]], ["Day 1/take 1.wav"])
        self.assertEqual([entry["path"] for entry in third["gone_since_previous"]], ["Day 1/take 1.wav.json"])
        self.assertIn("CHANGED recordings/Day 1/take 1.wav", answer.stdout)
        self.assertEqual(len(self.finished()), 3)
        _, folder, _ = self.restore(backup=first["name"])
        self.assertEqual((folder / "recordings/Day 1/take 1.wav").stat().st_size, 300_000)

    def test_the_ledger_the_roles_and_the_queues_go_there_and_back(self):
        ledger = self.state / "asset-ledger"
        ledger.mkdir()
        lines = '{"number": 1, "event": "made", "hash": "aa"}\n{"number": 2, "event": "override", "previous": "aa", "hash": "bb"}\n'
        (ledger / "ledger-000001.jsonl").write_text(lines)
        (ledger / "ledger.lock").write_text("")
        # The roles in the form of utils/asset-catalogue/roles.json. The name of one caller has the word "token" in it, and it is no secret.
        roles = {"roles": {"keeper": ["descriptive", "technical", "rights"]}, "callers": {"this-computer": "editor", "this-computer-with-token": "keeper"}}
        others = {"catalogue-roles.json": roles, "audio-profile-queue.json": {"waiting": []},
                  "import-watch.json": {"taken": {"/media/card/a.wav": {"length": 3}}}}
        for name, value in others.items():
            (self.state / name).write_text(json.dumps(value))
        # In another file the same name is taken for a secret, as every name with that word.
        (self.state / "other.json").write_text(json.dumps({"this-computer-with-token": "made-up-nine"}))
        _, manifest = self.back_up()
        self.assertEqual(manifest["result"], "complete")
        _, folder, report = self.restore()
        self.assertEqual(report["result"], "passed")
        self.assertEqual(json.loads((folder / "state/other.json").read_text()), {})
        self.assertEqual((folder / "state/asset-ledger/ledger-000001.jsonl").read_text(), lines, "each line as it is: the chain of the ledger holds")
        for name, value in others.items():
            self.assertEqual(json.loads((folder / "state" / name).read_text()), value)

    # The timer, which nothing installs.

    UNITS = ("ward-beck-audio-tap-backup.service", "ward-beck-audio-tap-backup.timer")

    def unit(self, name):
        """Reads a unit file as systemd does: sections with keys, the case of a key kept."""
        parser = configparser.ConfigParser(interpolation=None, strict=False)
        parser.optionxform = str
        parser.read_string((HERE / name).read_text())
        return parser

    def test_the_units_are_read_by_systemd(self):
        service, timer = (self.unit(name) for name in self.UNITS)
        self.assertEqual((service["Service"]["Type"], timer["Install"]["WantedBy"], timer["Timer"]["Persistent"]), ("oneshot", "timers.target", "true"))
        self.assertNotIn("Install", service, "only the timer starts it")
        if not shutil.which("systemd-analyze"):
            self.skipTest("no systemd-analyze on this computer")
        # In a folder of its own: systemd looks for the service of the timer beside it.
        folder = self.base / "units"
        folder.mkdir()
        for name in self.UNITS:
            shutil.copy(HERE / name, folder)
        answer = subprocess.run(["systemd-analyze", "verify", "--user", *(str(folder / name) for name in self.UNITS)], capture_output=True, text=True, check=False)
        about_these = [line for line in answer.stderr.splitlines() if "ward-beck-audio-tap-backup" in line]
        self.assertEqual((answer.returncode, about_these), (0, []), answer.stderr)
        calendar = subprocess.run(["systemd-analyze", "calendar", timer["Timer"]["OnCalendar"]], capture_output=True, text=True, check=False)
        self.assertEqual(calendar.returncode, 0, calendar.stderr)

    def test_the_command_of_the_unit_makes_a_backup(self):
        tool("backup", "--store", self.store, "--new-store", "--state", self.state, "--settle-seconds", 0)
        spaced = self.base / "recordings of the week"
        self.recordings.rename(spaced)
        folders = {"WBS_BACKUP_TOOL": TOOL, "WBS_BACKUP_STORE": self.store, "WBS_BACKUP_STATE": self.state,
                   "WBS_BACKUP_CONFIGURATION": self.configuration, "WBS_BACKUP_RECORDINGS": spaced}
        example = dict(line.split("=", 1) for line in (HERE / "backup.env.example").read_text().splitlines() if line and not line.startswith("#"))
        self.assertEqual(set(example), set(folders), "the example names what the unit reads")
        # systemd gives ${NAME} as one word, spaces and all.
        words = [folders_word(word, folders) for word in self.unit(self.UNITS[0])["Service"]["ExecStart"].split()]
        self.assertEqual(words[0], "/usr/bin/python3")
        answer = subprocess.run([sys.executable, *words[1:], "--settle-seconds", "0"], capture_output=True, text=True, check=False)
        self.assertEqual(answer.returncode, 0, answer.stdout + answer.stderr)
        self.assertEqual(len(self.finished()), 2)
        self.assertIn("Day 1/take 1.wav", [entry["path"] for entry in self.newest_manifest()["files"]])

    def test_no_installer_knows_the_units(self):
        for script in sorted(HERE.parent.glob("*.sh")):
            self.assertNotIn("ward-beck-audio-tap-backup", script.read_text(), script.name)

    # Secrets.

    def test_secrets_are_left_out_and_told(self):
        (self.configuration / "certificate.pem").write_text("-----BEGIN PRIVATE KEY-----\nabc")
        (self.configuration / "service.txt").write_text("WBS_API_TOKEN=made-up-nine\n")
        _, manifest = self.back_up()
        told = {entry["path"]: entry["places"] for entry in manifest["secrets"]["left_out"]}
        self.assertEqual(told, {
            "telephone-accounts.json": ["passwords"], "tally_lamps.json": ["0/mqtt/password"], "vmix.json": ["link/token"],
            "x-encode.json": ["obs_password", "passphrase"], "codec.json": ["links/0/tx/password", "links/0/rx/url (inside the text)"],
            "snmp.json": ["community", "sources/0/user", "sources/0/password"],
            "certificate.pem": ["the whole file"], "service.txt": ["the whole file"]})
        everything = b"".join(path.read_bytes() for path in self.store.rglob("*") if path.is_file())
        self.assertNotIn(b"made-up", everything)
        _, folder, report = self.restore()
        self.assertEqual(json.loads((folder / "state/codec.json").read_text())["links"][0]["rx"]["url"], "https://radio.example/a?key=")
        self.assertEqual((folder / "state/router.json").read_bytes(), (self.state / "router.json").read_bytes(), "a file without a secret is exact")
        self.assertEqual(len(report["secrets"]["left_out"]), 8)

    def test_a_secret_in_a_journal_is_told_and_the_journal_is_kept(self):
        with self.journal.open("a") as file:
            file.write('{"body": {"community": "made-up"}}\n')
        for _ in range(2):
            answer, manifest = self.back_up()
            self.assertIn("SECRET INSIDE recordings/Day 1/take 1.wav.edl.jsonl", answer.stdout)
        self.assertEqual(self.stored(manifest, "Day 1/take 1.wav.edl.jsonl")["size"], self.journal.stat().st_size)

    def test_secrets_inside_a_text(self):
        for text, clean in (
                ("open https://user:one@radio.example:8000/live?key=two&channel=1", "open https://radio.example:8000/live?key=&channel=1"),
                ("srtsink passphrase=three latency=120", "srtsink passphrase= latency=120"),
                ("Authorization: Bearer four", "Authorization: Bearer "),
                ('sent {"password": "five 5", "port": 9}', 'sent {"password": "", "port": 9}'),
                ('{\\"token\\":\\"six\\",\\"level\\":1}', '{\\"token\\":\\"\\",\\"level\\":1}'),
                ("the key: 29df, clock at 12:30", "the key: 29df, clock at 12:30"),
                ("community=public password=[redacted]", "community=public password=[redacted]")):
            self.assertEqual(secrets_in_settings.clean_text(text), clean)

    def test_a_long_text_is_searched_quickly(self):
        started = time.monotonic()
        text = json.dumps({"page": "a" * 3_000_000, "more": "a:" * 300_000}).encode()
        self.assertEqual(secrets_in_settings.clean_settings("x.json", text), (text, []))
        self.assertLess(time.monotonic() - started, 10)

    # The database.

    def check_sides(self, path):
        """Checks that a copy is one moment of the writer: each transaction is whole. Gives the count of its rows."""
        connection = sqlite3.connect(f"file:{path}?mode=ro&immutable=1", uri=True)
        left, right = (connection.execute(f"SELECT count(*), max(number) FROM {side}").fetchone() for side in ("left_side", "right_side"))
        self.assertEqual(connection.execute("PRAGMA integrity_check").fetchone()[0], "ok")
        connection.close()
        self.assertEqual(left, right)
        self.assertEqual(left[0], left[1] + 1)
        return left[0]

    def rows_now(self, path):
        """Gives how many rows a database has at this moment, as another program reads it."""
        connection = sqlite3.connect(path)
        rows = connection.execute("SELECT count(*) FROM right_side").fetchone()[0]
        connection.close()
        return rows

    def test_the_catalogue_while_a_program_writes(self):
        catalogue = self.state / "catalogue.sqlite"
        with self.program(WRITER, catalogue, "40") as writer:
            counts = []
            for number in range(5):
                rows = self.rows_now(catalogue)
                _, manifest = self.back_up()
                self.assertEqual(manifest["result"], "complete")
                _, folder, _ = self.restore(into=f"restored-{number}")
                counts.append(self.check_sides(folder / "state/catalogue.sqlite"))
                self.assertGreaterEqual(counts[-1], rows, "every edit that was answered before the backup is in it")
                self.assertFalse(list((folder / "state").glob("catalogue.sqlite-*")), "the copy is one file")
            self.assertIsNone(writer.poll(), "the writer was not disturbed")
        self.assertEqual(counts, sorted(set(counts)), "the writer went on between the backups")

    def test_the_catalogue_of_a_program_that_was_killed(self):
        catalogue = self.state / "catalogue.sqlite"
        # No checkpoint: every edit is in the log only.
        with self.program(WRITER, catalogue, "0"):
            pass
        copy = self.base / "copy.sqlite"
        for ending in ("", "-wal"):
            shutil.copyfile(f"{catalogue}{ending}", f"{copy}{ending}")
        rows = self.rows_now(copy)
        for remove_shared_memory in (False, True):
            if remove_shared_memory:
                (self.state / "catalogue.sqlite-shm").unlink()
            before = contents_of(self.state)
            self.assertGreater(len(before["catalogue.sqlite-wal"][0]), 0)
            self.back_up()
            self.assertEqual(contents_of(self.state), before, "not one byte of the source changed")
            _, folder, _ = self.restore(into=f"restored-{remove_shared_memory}")
            self.assertEqual(self.check_sides(folder / "state/catalogue.sqlite"), rows)

    def test_a_damaged_database_is_not_taken_for_a_good_one(self):
        _, first = self.back_up()
        catalogue = self.state / "catalogue.sqlite"
        contents = bytearray(catalogue.read_bytes())
        contents[4096:12288] = os.urandom(8192)
        catalogue.write_bytes(contents)
        _, second = self.back_up(expect=1)
        entry, = second["not_copied"]
        self.assertEqual((entry["path"], entry["last_good"]["backup"]), ("catalogue.sqlite", first["name"]))

    # Files that change.

    def test_a_recording_that_runs(self):
        running = self.recordings / "running.wav"
        with self.program(RECORDER, running):
            _, manifest = self.back_up(expect=1)
            entry, = manifest["not_copied"]
            self.assertEqual(entry["path"], "running.wav")
            self.assertIn("open to write", entry["reason"])
        _, manifest = self.back_up(expect=1, settle=30)
        self.assertIn("seconds ago", manifest["not_copied"][0]["reason"])
        _, manifest = self.back_up()
        self.assertEqual(self.stored(manifest, "running.wav")["size"], running.stat().st_size)

    def test_a_file_that_changes_under_the_copy(self):
        sys.path.insert(0, str(HERE))
        from backup_store import Store
        from make_backup import Backup
        store = Store.create(self.store)
        choices = type("Choices", (), {"settle_seconds": 0, "read_everything": False, "include_secrets": False, "include_chat": False, "allow_empty": False})
        copy_in = store.copy_in

        def copy_and_change(path):
            answer = copy_in(path)
            with open(path, "ab") as file:
                file.write(b"more")
            return (*answer[:4], os.stat(path))

        self.take.chmod(0o644)
        store.copy_in = copy_and_change
        with store.locked():
            manifest = Backup(store, {"recordings": {"folder": str(self.recordings), "kind": "media"}}, choices).run()
        self.assertEqual({entry["reason"] for entry in manifest["not_copied"]}, {"it changed while it was copied"})
        self.assertEqual(manifest["files"], [])

    def test_half_written_settings(self):
        _, first = self.back_up()
        (self.state / "router.json").write_text('{"outputs": [{"lab')
        _, second = self.back_up(expect=1)
        self.assertEqual(second["not_copied"][0]["last_good"]["backup"], first["name"])

    def test_a_silent_change_is_found_by_reading_everything(self):
        self.back_up()
        times = self.take.stat()
        self.take.chmod(0o644)
        with self.take.open("r+b") as file:
            file.write(b"flip")
        os.utime(self.take, ns=(times.st_atime_ns, times.st_mtime_ns))
        self.take.chmod(0o444)
        _, manifest = self.back_up("--read-everything")
        self.assertEqual(manifest["changed_since_previous"][0]["path"], "Day 1/take 1.wav")

    # Stops and full disks.

    def test_killed_in_the_middle(self):
        _, first = self.back_up()
        (self.recordings / "long.wav").write_bytes(os.urandom(1 << 20) * 200)
        words = [sys.executable, str(TOOL), "backup", "--store", self.store, "--state", self.state, "--recordings", self.recordings, "--settle-seconds", "0"]
        process = subprocess.Popen(words, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        work = self.store / "work" / "copy"
        deadline = time.monotonic() + 60
        while not (work.exists() and work.stat().st_size > 5_000_000) and time.monotonic() < deadline:
            time.sleep(0.001)
        process.send_signal(signal.SIGKILL)
        self.assertEqual(process.wait(), -signal.SIGKILL)
        self.assertGreater(work.stat().st_size, 5_000_000)
        self.assertEqual(self.newest_manifest()["name"], first["name"])
        self.assertEqual(len(list((self.store / "backups").glob("*.unfinished"))), 1)
        unfinished = next((self.store / "backups").glob("*.unfinished")).name
        self.restore(backup=unfinished, expect=2)
        self.restore()
        _, second = self.back_up()
        self.assertEqual((second["result"], second["previous"]), ("complete", first["name"]))
        self.assertGreater(second["name"][-6:], unfinished[17:23])
        self.assertEqual(tool("verify", "--store", self.store).returncode, 0)

    def test_killed_at_many_moments(self):
        self.back_up()
        words = [sys.executable, str(TOOL), "backup", "--store", self.store, "--recordings", self.recordings, "--settle-seconds", "0"]

        def number_of_stopped():
            return len(list((self.store / "backups").glob("*.unfinished")))

        for number in range(20):
            for part in range(10):
                (self.recordings / f"take {number} {part}.wav").write_bytes(os.urandom(100_000))
            process = subprocess.Popen(words, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            stopped_before = number_of_stopped()
            while number_of_stopped() == stopped_before and process.poll() is None:
                pass
            time.sleep(number * 0.001)
            process.kill()
            process.wait()
            self.assertEqual(tool("verify", "--store", self.store).returncode, 0)
        self.assertGreater(number_of_stopped(), 0)
        self.back_up()
        self.restore()

    def check_after_a_full_disk(self, answer, before):
        """Checks that a stopped backup says so and left the earlier one good."""
        self.assertIn("STOPPED, not finished", answer.stderr)
        self.assertEqual(self.finished(), before)
        self.assertEqual(list((self.store / "work").iterdir()), [], "nothing half keeps the disk full")
        self.assertEqual(tool("verify", "--store", self.store).returncode, 0)

    def test_a_write_error(self):
        self.back_up()
        (self.recordings / "long.wav").write_bytes(b"x" * 5_000_000)
        before = self.finished()
        answer, _ = self.back_up(expect=3, preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_FSIZE, (2_000_000, 2_000_000)))
        self.check_after_a_full_disk(answer, before)
        self.back_up()

    @unittest.skipUnless(os.environ.get("WBS_BACKUP_TEST_SMALL_DISK"), "no small disk was given")
    def test_a_full_disk(self):
        disk = pathlib.Path(os.environ["WBS_BACKUP_TEST_SMALL_DISK"])
        self.store = disk / "store"
        self.store.mkdir()
        self.back_up()
        long = self.recordings / "long.wav"
        long.write_bytes(os.urandom(1 << 20) * 20)
        before = self.finished()
        answer, _ = self.back_up(expect=3)
        self.assertIn("No space left", answer.stderr)
        self.check_after_a_full_disk(answer, before)
        answer = tool("restore", "--store", self.store, "--backup", "latest", "--into", self.base / "restored")
        self.assertEqual(answer.returncode, 0, answer.stderr)
        # The catalogue meets the full disk inside SQLite.
        long.unlink()
        connection = sqlite3.connect(self.state / "catalogue.sqlite")
        connection.execute("CREATE TABLE filling (bytes BLOB)")
        connection.execute("INSERT INTO filling VALUES (randomblob(20000000))")
        connection.commit()
        connection.close()
        answer, _ = self.back_up(expect=3)
        self.check_after_a_full_disk(answer, before)
        connection = sqlite3.connect(self.state / "catalogue.sqlite")
        connection.execute("DROP TABLE filling")
        connection.commit()
        connection.execute("VACUUM")
        connection.close()
        self.back_up()

    # The restore.

    def flip_a_bit(self, path):
        """Changes one bit in the middle of a stored file."""
        with open(path, "r+b") as file:
            file.seek(path.stat().st_size // 2)
            byte = file.read(1)[0]
            file.seek(-1, os.SEEK_CUR)
            file.write(bytes([byte ^ 1]))

    def test_a_flipped_bit(self):
        _, manifest = self.back_up()
        checksum = self.stored(manifest, "Day 1/take 1.wav")["sha256"]
        self.flip_a_bit(self.store / "objects" / checksum[:2] / checksum)
        self.assertEqual(tool("verify", "--store", self.store).returncode, 1)
        _, folder, report = self.restore(expect=1)
        self.assertEqual((report["result"], [fault["path"] for fault in report["faults"]]), ("failed", ["Day 1/take 1.wav"]))
        self.assertFalse((folder / "recordings/Day 1/take 1.wav").exists())
        self.assertEqual((folder / "DAMAGED/recordings/Day 1/take 1.wav").stat().st_size, 300_000)
        self.back_up("--read-everything")
        self.assertEqual(tool("verify", "--store", self.store).returncode, 0, "the good file is stored again")
        self.restore(into="again")

    def test_a_flipped_bit_in_the_manifest(self):
        self.back_up()
        self.flip_a_bit(self.finished()[0] / "manifest.json")
        answer, folder, _ = self.restore(expect=2)
        self.assertIn("damaged", answer.stderr)
        self.assertFalse(folder.exists())

    def test_a_missing_stored_file(self):
        _, manifest = self.back_up()
        checksum = self.stored(manifest, "Day 1/take 1.wav")["sha256"]
        (self.store / "objects" / checksum[:2] / checksum).unlink()
        _, _, report = self.restore(expect=1)
        self.assertEqual(report["faults"][0]["reason"], "the stored file is missing")

    def test_a_folder_that_is_not_empty(self):
        self.back_up()
        folder = self.base / "restored"
        folder.mkdir()
        (folder / ".hidden").write_text("mine")
        self.restore(expect=2)
        self.assertEqual([path.name for path in folder.iterdir()], [".hidden"])
        (self.base / "empty").mkdir()
        (self.base / "link").symlink_to("empty")
        self.restore(expect=2, into="link")
        self.restore(expect=2, into="store/new")
        self.restore(into="empty")

    def test_a_manifest_that_leaves_the_folder(self):
        import hashlib
        self.back_up()
        path = self.finished()[0] / "manifest.json"
        for bad in ("../../outside", "/outside", "a//b", "a/./b"):
            manifest = json.loads(path.read_text())
            manifest["files"][0]["path"] = bad
            contents = json.dumps(manifest).encode()
            path.write_bytes(contents)
            (path.parent / "manifest.json.sha256").write_text(hashlib.sha256(contents).hexdigest())
            answer, folder, _ = self.restore(expect=2)
            self.assertIn("not safe", answer.stderr)
            self.assertFalse(folder.exists())

    # Links and names.

    def test_links_and_odd_names(self):
        outside = self.base / "outside.wav"
        outside.write_bytes(b"outside")
        names = ["new\nline.wav", "-rf", "quote'\"$(id).wav", " space ", "caf\u00e9.wav", "cafe\u0301.wav", "percent%20?mode=rw#.wav", "back\\slash"]
        for name in names:
            (self.recordings / name).write_text(name)
        with open(os.path.join(os.fsencode(self.recordings), b"not-utf8-\xff.wav"), "wb") as file:
            file.write(b"odd")
        make_catalogue(self.recordings / "odd ?name#%41.sqlite").close()
        (self.recordings / "empty folder").mkdir()
        (self.recordings / "good link").symlink_to("Day 1/take 1.wav")
        (self.recordings / "outside link").symlink_to(outside)
        (self.recordings / "broken link").symlink_to("nowhere")
        (self.recordings / "loop").symlink_to(".")
        os.mkfifo(self.recordings / "pipe")
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(self.recordings / "socket"))
        answer, manifest = self.back_up()
        self.assertEqual({entry["path"] for entry in manifest["left_out"]} - {"tap.log", "anc-chat.jsonl"}, {"pipe", "socket"})
        self.assertIn("outside link points out", answer.stdout)
        everything = b"".join(path.read_bytes() for path in (self.store / "objects").rglob("*") if path.is_file())
        self.assertNotIn(b"outside", everything)
        for name in ("pipe", "socket"):
            (self.recordings / name).unlink()
        _, folder, _ = self.restore()
        restored, source = contents_of(folder / "recordings"), contents_of(self.recordings)
        self.assertEqual(set(restored), set(source))
        for name, value in source.items():
            if not name.endswith(".sqlite"):
                self.assertEqual(restored[name], value)
        self.assertTrue((folder / "recordings/empty folder").is_dir())

    # What is refused.

    def test_refusals(self):
        self.assertEqual(tool("backup", "--store", self.store, "--state", self.state).returncode, 2, "an empty folder needs --new-store")
        self.assertEqual(tool("backup", "--store", self.store).returncode, 2, "no source")
        self.assertEqual(tool("backup", "--state", self.state).returncode, 2, "no store")
        inside = self.recordings / "store"
        inside.mkdir()
        self.assertEqual(tool("backup", "--store", inside, "--recordings", self.recordings, "--new-store").returncode, 2)
        self.assertEqual(list(inside.iterdir()), [])
        inside.rmdir()
        self.back_up()
        self.assertEqual(tool("backup", "--store", self.store, "--recordings", self.base / "missing").returncode, 2)
        empty = self.base / "unmounted"
        empty.mkdir()
        self.assertEqual(tool("backup", "--store", self.store, "--recordings", empty).returncode, 2, "a disk that is not mounted")
        self.assertEqual(len(self.finished()), 1)

    def test_two_backups_at_once(self):
        self.back_up()
        import fcntl
        with open(self.store / "lock", "r+b") as file:
            fcntl.flock(file, fcntl.LOCK_EX)
            self.back_up(expect=2)


if __name__ == "__main__":
    unittest.main()
