# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Restores one backup into an empty folder and proves it (WardBeckSystems/WBSps.ca-Site-building-tools#164).

Writes into the new folder only. Each stored file is checked while it is copied, and each restored file is read again
from the new folder when all are written. A file that is damaged goes into DAMAGED/, so that it is not taken for a good
one and what is left of a recording is not lost. The report is a JSON (JavaScript Object Notation) file and a text, both with
the date in the name.
"""

import hashlib
import json
import os
import pathlib
import stat

from backup_store import BLOCK_BYTES, Refused, checksum_of_file, flush_folder, now, write_new_file
from database_copy import health_of
from source_files import open_plain_file

DAMAGED = "DAMAGED"


def safe_parts(source, path):
    """Gives the parts of a path of the manifest. Refuses one that leaves the folder of the restore."""
    parts = path.split("/")
    if source in ("", ".", "..", DAMAGED) or "/" in source or "\0" in source + path or any(part in ("", ".", "..") for part in parts):
        raise Refused(f"the manifest names a path that is not safe: {source}/{path}")
    return (source, *parts)


def empty_folder(into, store):
    """Gives the folder of the restore, made when it is not there. Refuses one that holds anything."""
    folder = pathlib.Path(into)
    if folder.is_symlink():
        raise Refused(f"{into} is a link: name the folder itself")
    place, inside = os.path.realpath(folder), os.path.realpath(store.folder)
    if os.path.commonpath([place, inside]) == inside:
        raise Refused("a restore cannot go into the backup store")
    if folder.exists():
        if not folder.is_dir() or os.listdir(folder):
            raise Refused(f"{into} is not empty: a restore goes into an empty folder only")
    else:
        try:
            folder.mkdir(mode=0o700)
        except FileNotFoundError as error:
            raise Refused(f"the folder that should hold {into} is not there") from error
    return pathlib.Path(place)


class Restore:
    """One restore while it runs."""

    def __init__(self, store, name, into):
        self.store = store
        self.manifest, self.manifest_checksum = store.read_manifest(name)
        for entry in self.manifest["files"] + self.manifest["folders"] + self.manifest["links"]:
            safe_parts(entry["source"], entry["path"])
        self.folder = empty_folder(into, store)
        self.faults = []

    def place(self, entry):
        """Gives where an entry of the manifest goes."""
        return self.folder.joinpath(*safe_parts(entry["source"], entry["path"]))

    def fault(self, entry, reason):
        """Notes what is not as the manifest says."""
        self.faults.append({"source": entry["source"], "path": entry["path"], "reason": reason})

    def run(self):
        """Restores and checks everything. Gives the report."""
        begun = now()
        for source in self.manifest["sources"]:
            (self.folder / source).mkdir(mode=0o700)
        for entry in self.manifest["folders"]:
            self.place(entry).mkdir(mode=0o700, parents=True, exist_ok=True)
        good = [entry for entry in self.manifest["files"] if self.restore_file(entry)]
        # Links last: no file of the restore can then be written through one.
        for entry in self.manifest["links"]:
            os.symlink(entry["target"], self.place(entry))
        checked = sum(self.check_file(entry) for entry in good)
        self.check_nothing_else()
        self.set_folder_modes()
        return self.report(begun, checked)

    def restore_file(self, entry):
        """Copies one stored file. Tells if it is the file of the manifest."""
        target = self.place(entry)
        target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        checksum, size = hashlib.sha256(), 0
        try:
            stored = open_plain_file(self.store.object_path(entry["sha256"]))
        except FileNotFoundError:
            self.fault(entry, "the stored file is missing")
            return False
        number = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        problem = None
        with stored, os.fdopen(number, "wb") as file:
            while True:
                try:
                    block = stored.read(BLOCK_BYTES)
                except OSError as error:
                    problem = f"the stored file cannot be read to its end: {error.strerror}"
                    break
                if not block:
                    break
                checksum.update(block)
                size += len(block)
                file.write(block)
            file.flush()
            os.fsync(file.fileno())
        if problem is None and (checksum.hexdigest(), size) != (entry["sha256"], entry["size"]):
            problem = f"the stored file is damaged: {size} bytes with SHA-256 {checksum.hexdigest()}"
        if problem:
            self.fault(entry, problem)
            self.put_aside(entry, target)
            return False
        os.chmod(target, entry["mode"] & 0o777)
        os.utime(target, ns=(entry["modified_nanoseconds"], entry["modified_nanoseconds"]))
        return True

    def put_aside(self, entry, target):
        """Moves a damaged file out of the way of the good ones."""
        aside = self.folder.joinpath(DAMAGED, *safe_parts(entry["source"], entry["path"]))
        aside.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        os.rename(target, aside)

    def check_file(self, entry):
        """Reads one restored file from the new folder. Gives 1 when it is right, else 0."""
        target = self.place(entry)
        try:
            if (stat.S_IMODE(target.stat().st_mode) & 0o400) == 0:
                self.fault(entry, "restored, and not checked again: its own mode forbids reading")
                return 0
            forget_in_memory(target)
            sums = checksum_of_file(target)
        except OSError as error:
            self.fault(entry, f"the restored file cannot be read: {error.strerror}")
            return 0
        if sums != (entry["sha256"], entry["size"]):
            self.fault(entry, "the restored file is not the stored one")
            return 0
        if entry["kind"] == "database" and (health := health_of(str(target))) != "ok":
            self.fault(entry, f"the database is damaged: {health}")
            return 0
        return 1

    def check_nothing_else(self):
        """Checks that the new folder holds the files and links of the manifest and no other."""
        expected = {str(self.place(entry)) for entry in self.manifest["files"] + self.manifest["links"]}
        for source in self.manifest["sources"]:
            for folder, folders, files in os.walk(self.folder / source):
                links = [name for name in folders if os.path.islink(os.path.join(folder, name))]
                for path in (os.path.join(folder, name) for name in files + links):
                    if path not in expected:
                        self.fault({"source": source, "path": os.path.relpath(path, self.folder / source)}, "this file is not in the manifest")

    def set_folder_modes(self):
        """Gives each folder its mode, the deepest first. Why at the end: a folder can forbid writing."""
        for entry in sorted(self.manifest["folders"], key=lambda entry: -entry["path"].count("/")):
            os.chmod(self.place(entry), entry["mode"] & 0o777)

    def report(self, begun, checked):
        """Writes the dated report into the new folder. Gives it."""
        manifest = self.manifest
        report = {
            "format": "wbs-tap-restore-report", "version": 1, "result": "failed" if self.faults else "passed",
            "begun": begun.isoformat(), "ended": now().isoformat(),
            "backup": manifest["name"], "backup_made": manifest["ended"], "backup_result": manifest["result"],
            "manifest_sha256": self.manifest_checksum,
            "files_in_manifest": len(manifest["files"]), "files_right": checked,
            "bytes_in_manifest": sum(entry["size"] for entry in manifest["files"]),
            "links": len(manifest["links"]), "faults": self.faults,
            "not_in_this_backup": manifest["not_copied"], "secrets": manifest["secrets"], "not_covered": manifest["not_covered"],
        }
        name = f"restore-report-{begun:%Y%m%dT%H%M%SZ}"
        write_new_file(self.folder / (name + ".json"), (json.dumps(report, indent=1) + "\n").encode("ascii"))
        write_new_file(self.folder / (name + ".txt"), report_text(report).encode("utf-8", "backslashreplace"))
        flush_folder(self.folder)
        report["file"] = str(self.folder / (name + ".txt"))
        return report


def forget_in_memory(path):
    """Asks the system to read a file from the disk again, not from its memory."""
    if hasattr(os, "posix_fadvise"):
        with open_plain_file(path) as file:
            os.posix_fadvise(file.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)


def report_text(report):
    """Gives the report for a person."""
    secrets = report["secrets"]
    lines = [
        f"RESTORE TEST {report['result'].upper()}  {report['ended']}",
        f"Backup {report['backup']}, made {report['backup_made']} ({report['backup_result']})",
        f"Files right: {report['files_right']} of {report['files_in_manifest']} ({report['bytes_in_manifest']} bytes); links: {report['links']}",
        f"SHA-256 of the manifest: {report['manifest_sha256']}",
    ]
    sections = (
        ("Faults", [f"{entry['source']}/{entry['path']}: {entry['reason']}" for entry in report["faults"]]),
        ("Not in this backup", [f"{entry['source']}/{entry['path']}: {entry['reason']}" + (f" (last good: {entry['last_good']['backup']})" if "last_good" in entry else "")
                                for entry in report["not_in_this_backup"]]),
        ("Secrets that were left out, to be entered again", [f"{entry['source']}/{entry['path']}: {', '.join(entry['places'])}" for entry in secrets["left_out"]]),
        ("Never in a backup of this tool", report["not_covered"]),
    )
    for title, items in sections:
        if items:
            lines += ["", title + ":"] + [f"- {item}" for item in items]
    if secrets["included"]:
        lines += ["", "This backup HOLDS the passwords and tokens: keep the restored folder private."]
    return "\n".join(lines) + "\n"
