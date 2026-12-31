# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Backs up a Ward-Beck Audio Tap, and restores a backup as a test (WardBeckSystems/WBSps.ca-Site-building-tools#164).

Function: copies the settings, the saved consoles, the asset catalogue and the recordings with their sidecar files and
          journals into a backup store, while the Tap runs. `restore` puts one backup into an empty folder, checks each
          file and writes a dated report.
Reads:    only the folders that are given. It knows no default place and does not ask the Tap.
Writes:   only the store (backup, new store) or the new folder (restore). It never deletes a backup.
Needs:    Python 3.8 or later, Linux; no other package. No network.
Usage:    see README.md beside this file, or --help.
Exit:     0 good; 1 finished, and something needs a look (a file not copied, a damaged file); 2 refused, nothing done;
          3 stopped before the end (a full disk): there is no new backup.
"""

import argparse
import sys

from backup_store import Refused, Store
from make_backup import MEDIA, SETTINGS, Backup, check_sources
from restore_backup import Restore

GOOD, LOOK, REFUSED, STOPPED = 0, 1, 2, 3


def sources_of(choices):
    """Gives the source folders by their names in the backup."""
    sources = {}
    for name, kind in (("state", SETTINGS), ("configuration", SETTINGS), ("recordings", MEDIA)):
        folder = getattr(choices, name)
        if folder:
            sources[name] = {"folder": folder, "kind": kind}
    for text in choices.media:
        name, equals, folder = text.partition("=")
        if not equals or not folder or name in sources or name in ("state", "configuration", "recordings"):
            raise Refused(f"--media {text}: write NAME=FOLDER, each name once")
        sources[name] = {"folder": folder, "kind": MEDIA}
    if not sources:
        raise Refused("name at least one source: --state, --configuration, --recordings or --media")
    return check_sources(sources, choices.store)


def backup(choices):
    """Makes one backup."""
    sources = sources_of(choices)
    store = Store.create(choices.store) if choices.new_store else Store.open(choices.store)
    with store.locked():
        manifest = Backup(store, sources, choices).run()
    totals = manifest["totals"]
    print(f"backup {manifest['name']}: {manifest['result']}, {totals['files']} files, {totals['bytes']} bytes, {totals['new_bytes']} of them new")
    for entry in manifest["not_copied"]:
        print(f"NOT COPIED {entry['source']}/{entry['path']}: {entry['reason']}")
    for entry in manifest["changed_since_previous"]:
        trace = " and its date did not: is the disk of the source damaged?" if entry["without_a_trace"] else ""
        print(f"CHANGED {entry['source']}/{entry['path']}: its contents changed since the last backup{trace}")
    for entry in manifest["gone_since_previous"]:
        print(f"GONE {entry['source']}/{entry['path']}: the last backup has it")
    for entry in manifest["secrets"]["left_out"]:
        print(f"SECRET LEFT OUT {entry['source']}/{entry['path']}: {', '.join(entry['places'])}")
    for entry in manifest["secrets"]["seen_in_media"]:
        print(f"SECRET INSIDE {entry['source']}/{entry['path']}: it is kept as it is, {entry['count']} places")
    for note in manifest["notes"]:
        print(f"NOTE {note}")
    silent = any(entry["without_a_trace"] for entry in manifest["changed_since_previous"])
    return LOOK if manifest["not_copied"] or silent else GOOD


def show_list(choices):
    """Lists the backups of a store."""
    store = Store.open(choices.store)
    worst = GOOD
    for name in store.finished():
        try:
            manifest, _ = store.read_manifest(name)
            print(f"{name}  {manifest['result']}  {manifest['totals']['files']} files  {manifest['totals']['bytes']} bytes")
        except Refused as problem:
            print(f"{name}  DAMAGED: {problem}")
            worst = LOOK
    for name in store.unfinished():
        print(f"{name}  not a backup: it was stopped")
    return worst


def verify(choices):
    """Reads each stored file of one backup, or of all."""
    store = Store.open(choices.store)
    checked, worst = {}, GOOD
    for name in store.finished() if choices.backup == "all" else [choices.backup]:
        try:
            manifest, _ = store.read_manifest(name)
        except Refused as problem:
            if choices.backup != "all":
                raise
            print(f"DAMAGED {problem}")
            worst = LOOK
            continue
        for entry in manifest["files"]:
            key = (entry["sha256"], entry["size"])
            if key not in checked:
                checked[key] = store.check_object(*key)
            if checked[key]:
                print(f"DAMAGED {manifest['name']} {entry['source']}/{entry['path']}: {checked[key]}")
                worst = LOOK
    print(f"{len(checked)} stored files read, {sum(1 for fault in checked.values() if fault)} damaged")
    return worst


def restore(choices):
    """Restores one backup into an empty folder."""
    report = Restore(Store.open(choices.store), choices.backup, choices.into).run()
    with open(report["file"], encoding="utf-8") as file:
        print(file.read(), end="")
    print(f"\nReport: {report['file']}")
    return LOOK if report["faults"] else GOOD


def parser():
    """Gives the reader of the command line."""
    commands = argparse.ArgumentParser(description="Backs up a Ward-Beck Audio Tap, and restores a backup as a test.", allow_abbrev=False)
    choices = commands.add_subparsers(dest="command", required=True)
    make = choices.add_parser("backup", help="make a backup", allow_abbrev=False)
    make.add_argument("--state", metavar="FOLDER", help="the folder with tap.log: settings, consoles/, catalogue.sqlite")
    make.add_argument("--configuration", metavar="FOLDER", help="the folder with tap.json")
    make.add_argument("--recordings", metavar="FOLDER", help="the folder of the recordings, their sidecar files and journals")
    make.add_argument("--media", metavar="NAME=FOLDER", action="append", default=[], help="one more folder of media, such as carts=FOLDER")
    make.add_argument("--new-store", action="store_true", help="make the store, in an empty folder that exists")
    make.add_argument("--include-secrets", action="store_true", help="keep passwords, tokens and key files; the store is not encrypted")
    make.add_argument("--include-chat", action="store_true", help="keep the chat record (personal data)")
    make.add_argument("--read-everything", action="store_true", help="read each recording again, also when its size and date are the same")
    make.add_argument("--settle-seconds", type=float, default=30, metavar="SECONDS", help="how long a recording must have been still (30)")
    make.add_argument("--allow-empty", action="store_true", help="go on when a source that had files is empty now")
    make.set_defaults(work=backup)
    choices.add_parser("list", help="list the backups").set_defaults(work=show_list)
    check = choices.add_parser("verify", help="read the stored files and check them")
    check.add_argument("--backup", default="all", metavar="NAME", help="the name of one backup, or latest (all)")
    check.set_defaults(work=verify)
    back = choices.add_parser("restore", help="restore a backup into an empty folder and check it")
    back.add_argument("--backup", required=True, metavar="NAME", help="the name of the backup, or latest")
    back.add_argument("--into", required=True, metavar="FOLDER", help="an empty folder, or one that does not exist yet")
    back.set_defaults(work=restore)
    for command in choices.choices.values():
        command.add_argument("--store", required=True, metavar="FOLDER", help="the folder of the backups")
    return commands


def main():
    """Runs one command. Gives the exit code."""
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(errors="backslashreplace")
    choices = parser().parse_args()
    try:
        return choices.work(choices)
    except Refused as problem:
        print(f"refused: {problem}", file=sys.stderr)
        return REFUSED
    except OSError as error:
        print(f"STOPPED, not finished: {error}", file=sys.stderr)
        return STOPPED


if __name__ == "__main__":
    sys.exit(main())
