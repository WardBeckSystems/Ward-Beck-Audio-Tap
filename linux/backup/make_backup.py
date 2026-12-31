# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Makes one backup (WardBeckSystems/WBSps.ca-Site-building-tools#164).

Reads the source folders, writes into the store only (backup_store.py). A file that cannot be copied correctly now is
named in the manifest under "not_copied" with the reason and the last backup that has it; it is never stored half.
"""

import os
import re
import stat
import time

import secrets_in_settings
from backup_store import Refused, checksum_of_file, now
from database_copy import DatabaseNotCopied, copy_database
from source_files import (DATABASE_COMPANIONS, OpenFiles, SourceProblem, facts_of, is_database, open_source, read_source,
                          reason_not_settled, status_of, walk)

FORMAT = "wbs-tap-backup"
VERSION = 1
SETTINGS, MEDIA = "settings", "media"
SOURCE_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9-]{0,40}")
# A larger file in a settings folder that is not JSON (JavaScript Object Notation) is media: its text is not searched for secrets.
LARGEST_TEXT_BYTES = 64 << 20
SETTINGS_ATTEMPTS = 4
KEY_FILE_ENDINGS = (".key", ".pem", ".p12", ".pfx")
# At the top of the state folder: what the Tap makes again by itself.
MADE_AGAIN = {
    "models": "speech models: downloaded again when missing",
    "sdp": "stream descriptions that were heard: heard again",
    "cld.ring": "the audio inside the long delay: not a recording",
}
CHAT = "anc-chat.jsonl"
NOT_COVERED = [
    "what only the browser keeps: automation takes, carousel lists and page settings that are in no saved console",
    "secrets given in the environment or in a service file (WBS_API_TOKEN)",
    "the program itself, and folders that were not given as a source",
]


class Backup:
    """One backup while it is made."""

    def __init__(self, store, sources, choices):
        self.store = store
        self.sources = sources
        self.choices = choices
        self.open_files = OpenFiles()
        self.previous = {}
        self.previous_name = None
        self.new_bytes = 0
        self.files, self.folders, self.links = [], [], []
        self.not_copied, self.left_out, self.changed = [], [], []
        self.secrets_left_out, self.secrets_in_media, self.notes = [], [], []

    def run(self):
        """Makes the backup. Gives its manifest."""
        self.read_previous()
        found = {name: self.look_through(name) for name in self.sources}
        self.refuse_empty_sources(found)
        name, folder = self.store.begin()
        begun = now()
        for source, listing in found.items():
            self.take_source(source, listing)
        manifest = self.manifest(name, begun, found)
        self.store.finish(name, folder, manifest)
        return manifest

    def read_previous(self):
        """Reads the newest finished backup: the files that are the same need no second copy."""
        for name in reversed(self.store.finished()):
            try:
                manifest, _ = self.store.read_manifest(name)
            except Refused as problem:
                self.notes.append(str(problem))
                continue
            self.previous_name = name
            self.previous = {(entry["source"], entry["path"]): entry for entry in manifest["files"]}
            missing = sorted(set(manifest["sources"]) - set(self.sources))
            if missing:
                self.notes.append(f"the backup before this one also had: {', '.join(missing)}")
            return

    # What is taken, and what is not.

    def reason_to_leave_out(self, source, path):
        """Gives why the backup leaves out a file or a folder, or None."""
        name = path.rsplit("/", 1)[-1]
        if self.sources[source]["kind"] == MEDIA:
            return None
        if path == name and source == "state":
            if name.startswith("tap.log"):
                return "the log"
            if name == CHAT and not self.choices.include_chat:
                return "personal data that the Tap itself keeps for 30 days only (--include-chat takes it)"
            if name in MADE_AGAIN:
                return MADE_AGAIN[name]
        return "a half file of a program" if name.endswith(".tmp") else None

    def look_through(self, source):
        """Walks through one source folder."""
        folder = self.sources[source]["folder"]
        others = {other["folder"] for name, other in self.sources.items() if name != source}
        try:
            return walk(folder, lambda path: self.reason_to_leave_out(source, path), others)
        except OSError as error:
            raise Refused(f"the source {folder} cannot be read: {error.strerror}") from error

    def refuse_empty_sources(self, found):
        """Refuses a source that had files in the last backup and has none now: its disk is probably not mounted."""
        for source, listing in found.items():
            had_files = any(name == source for name, _ in self.previous)
            if had_files and not listing.files and not self.choices.allow_empty:
                raise Refused(f"{self.sources[source]['folder']} is empty and had files in {self.previous_name}: is its "
                              "disk mounted? (--allow-empty makes the backup all the same)")

    def take_source(self, source, listing):
        """Copies all of one source folder."""
        self.left_out += [{"source": source, "path": path, "reason": reason} for path, reason in listing.left_out]
        self.folders += [{"source": source, "path": path, "mode": mode} for path, mode in listing.folders]
        for path, target in listing.links:
            self.take_link(source, path, target)
        for path, reason in listing.problems:
            self.not_taken(source, path, reason)
        databases = {path for path in listing.files if self.looks_like_a_database(source, path)}
        companions = {path + ending for path in databases for ending in DATABASE_COMPANIONS}
        for path in listing.files:
            if path in companions:
                continue
            try:
                self.take_file(source, path, path in databases)
            except (SourceProblem, DatabaseNotCopied) as problem:
                self.not_taken(source, path, str(problem))

    def looks_like_a_database(self, source, path):
        """Tells if a file is a database. A file that cannot be read is not; take_file then says why."""
        try:
            return is_database(self.full_path(source, path))
        except SourceProblem:
            return False

    def full_path(self, source, path):
        """Gives the place of a file of the source."""
        return os.path.join(self.sources[source]["folder"], path)

    def not_taken(self, source, path, reason):
        """Notes a file that is not in this backup, and where its last good copy is."""
        before = self.previous.get((source, path))
        entry = {"source": source, "path": path, "reason": reason}
        if before:
            entry["last_good"] = {"backup": self.previous_name, "sha256": before["sha256"], "size": before["size"]}
        self.not_copied.append(entry)

    def take_link(self, source, path, target):
        """Notes a link as a link. What it points to is only in the backup when it is in a source folder itself."""
        place = os.path.realpath(self.full_path(source, path))
        inside = any(os.path.commonpath([place, other["folder"]]) == other["folder"] for other in self.sources.values())
        self.links.append({"source": source, "path": path, "target": target, "target_in_backup": inside})
        if not inside:
            self.notes.append(f"the link {source}/{path} points out of the source folders: what it points to is not copied")

    # The three ways of copying.

    def take_file(self, source, path, database):
        """Copies one file in the way that is right for it."""
        full_path = self.full_path(source, path)
        if database:
            self.take_database(source, path, full_path)
            return
        settings = self.sources[source]["kind"] == SETTINGS
        if settings and (path.endswith(".json") or status_of(full_path).st_size <= LARGEST_TEXT_BYTES):
            self.take_settings(source, path, full_path)
        else:
            self.take_media(source, path, full_path)

    def take_database(self, source, path, full_path):
        """Copies a database with the online backup of SQLite."""
        status = status_of(full_path)
        work_file = str(self.store.work / "database")
        copy_database(full_path, work_file, self.open_files)
        with open(work_file, "rb") as file:
            os.fsync(file.fileno())
        self.keep(source, path, "database", status, None, work_file)

    def take_settings(self, source, path, full_path):
        """Copies a settings file, without its secrets unless they were asked for."""
        name = path.rsplit("/", 1)[-1]
        structured = name.endswith(".json")
        if not self.choices.include_secrets and not structured and self.is_key_file(name):
            self.leave_out_secret_file(source, path)
            return
        contents, status, places = self.read_settings(name, full_path, structured)
        if not self.choices.include_secrets:
            if not structured and secrets_in_settings.text_holds_a_secret(contents):
                self.leave_out_secret_file(source, path)
                return
            if places:
                self.secrets_left_out.append({"source": source, "path": path, "places": places})
        work_file = self.store.work / "copy"
        with open(work_file, "wb") as file:
            file.write(contents)
            file.flush()
            os.fsync(file.fileno())
        self.keep(source, path, "settings", status, None, work_file)

    @staticmethod
    def is_key_file(name):
        """Tells from its name that a whole file is a secret."""
        return name.lower().endswith(KEY_FILE_ENDINGS) or secrets_in_settings.is_secret_name(name)

    def leave_out_secret_file(self, source, path):
        """Notes a file that is left out whole. Why whole: a secret cannot be cut out of a form that is not known."""
        self.secrets_left_out.append({"source": source, "path": path, "places": ["the whole file"]})

    def read_settings(self, name, full_path, structured):
        """Reads a settings file whole. Gives (contents to keep, status, places of the secrets).

        Why more than once: most settings are written in place, so a read can meet a half file.
        """
        reason = ""
        for attempt in range(SETTINGS_ATTEMPTS):
            if attempt:
                time.sleep(0.3)
            with open_source(full_path) as file:
                before = os.fstat(file.fileno())
                contents = read_source(file)
                after = os.fstat(file.fileno())
            if facts_of(before) != facts_of(after):
                reason = "it changed while it was read"
                continue
            if not structured:
                return contents, after, []
            try:
                clean, places = secrets_in_settings.clean_settings(name, contents)
            except ValueError:
                reason = "it is not whole JSON: half written, or damaged"
                continue
            return (contents if self.choices.include_secrets else clean), after, places
        raise SourceProblem(reason)

    def take_media(self, source, path, full_path):
        """Copies a recording, or a file beside one, exactly as it is; not while it is being written."""
        status = status_of(full_path)
        self.refuse_unsettled(status)
        before = self.previous.get((source, path))
        same = before is not None and before.get("from") == facts_of(status) and self.store.has(before["sha256"], before["size"])
        if same and not self.choices.read_everything:
            self.files.append(before)
            self.warn_of_secrets(before)
            return
        work_file, checksum, size, first, last = self.store.copy_in(full_path)
        if facts_of(first) != facts_of(last):
            raise SourceProblem("it changed while it was copied")
        self.refuse_unsettled(last)
        if before is not None and before["sha256"] != checksum:
            self.changed.append({"source": source, "path": path, "before": before["sha256"], "now": checksum,
                                 "without_a_trace": before.get("from") == facts_of(last)})
        entry = self.keep(source, path, "file", last, (checksum, size), work_file)
        self.look_for_secrets(entry)

    def refuse_unsettled(self, status):
        """Stops the copy of a file that is being written now."""
        reason = reason_not_settled(status, self.open_files, self.choices.settle_seconds)
        if reason:
            raise SourceProblem(reason)

    def repair(self, checksum, size):
        """Puts a stored file aside when it is damaged; the good copy from the source then takes its place."""
        if self.store.has(checksum, size) and self.store.check_object(checksum, size):
            self.store.put_aside(checksum)
            self.notes.append(f"the stored file {checksum} was damaged; it is stored again from the source")

    def keep(self, source, path, kind, status, sums, work_file):
        """Stores a whole copy and adds it to the manifest."""
        checksum, size = sums or checksum_of_file(work_file)
        if self.choices.read_everything:
            self.repair(checksum, size)
        self.new_bytes += self.store.keep(work_file, checksum, size)
        entry = {"source": source, "path": path, "kind": kind, "size": size, "sha256": checksum,
                 "mode": stat.S_IMODE(status.st_mode) & 0o777, "modified_nanoseconds": status.st_mtime_ns}
        if kind == "file":
            entry["from"] = facts_of(status)
        self.files.append(entry)
        return entry

    def look_for_secrets(self, entry):
        """Looks through a sidecar file or a journal that is new. It is evidence and is kept as it is, so this only warns."""
        if not entry["path"].endswith((".json", ".jsonl")):
            return
        with open(self.store.object_path(entry["sha256"]), "rb") as file:
            count = secrets_in_settings.lines_with_a_secret(file if entry["path"].endswith(".jsonl") else [file.read()])
        if count:
            entry["secrets_seen"] = count
        self.warn_of_secrets(entry)

    def warn_of_secrets(self, entry):
        """Notes a file of the recordings that shows a secret."""
        if entry.get("secrets_seen"):
            self.secrets_in_media.append({"source": entry["source"], "path": entry["path"], "count": entry["secrets_seen"]})

    def gone(self, found):
        """Gives the files that the last backup has and the source has not any more."""
        here = {(source, path) for source, listing in found.items() for path in listing.files}
        # A folder that cannot be read, or that this backup leaves out, tells nothing about the files in it.
        unknown = {(source, path) for source, listing in found.items() for path, _ in listing.problems + listing.left_out}

        def is_unknown(source, path):
            parts = path.split("/")
            return any((source, "/".join(parts[:length])) in unknown for length in range(1, len(parts) + 1))

        return [{"source": source, "path": path, "last_good": {"backup": self.previous_name, "sha256": entry["sha256"], "size": entry["size"]}}
                for (source, path), entry in self.previous.items() if source in self.sources and (source, path) not in here and not is_unknown(source, path)]

    def manifest(self, name, begun, found):
        """Gives the manifest."""
        return {
            "format": FORMAT, "version": VERSION, "name": name, "previous": self.previous_name,
            "begun": begun.isoformat(), "ended": now().isoformat(),
            "result": "with gaps" if self.not_copied else "complete",
            "sources": self.sources,
            "totals": {"files": len(self.files), "bytes": sum(entry["size"] for entry in self.files), "new_bytes": self.new_bytes},
            "files": self.files, "folders": self.folders, "links": self.links,
            "not_copied": self.not_copied, "left_out": self.left_out,
            "changed_since_previous": self.changed, "gone_since_previous": self.gone(found),
            "secrets": {"included": self.choices.include_secrets, "left_out": self.secrets_left_out, "seen_in_media": self.secrets_in_media},
            "open_files_were_checked": self.open_files.available,
            "notes": self.notes, "not_covered": NOT_COVERED,
        }


def check_sources(sources, store_folder):
    """Makes each source folder absolute. Refuses a missing one, two of the same, and a store inside a source."""
    store = os.path.realpath(store_folder)
    seen = {}
    for name, source in sources.items():
        folder = os.path.realpath(source["folder"])
        if not SOURCE_NAME.fullmatch(name):
            raise Refused(f"{name}: a name has letters, digits and dashes only")
        if not os.path.isdir(folder):
            raise Refused(f"the source {source['folder']} is not a folder (is its disk mounted?)")
        if folder in seen:
            raise Refused(f"{name} and {seen[folder]} are the same folder")
        if os.path.commonpath([folder, store]) in (folder, store):
            raise Refused(f"the store and the source {source['folder']} are inside one another")
        seen[folder] = name
        source["folder"] = folder
    return sources
