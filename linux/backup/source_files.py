# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Finds the files of a source folder, and tells which of them a program is writing now
(WardBeckSystems/WBSps.ca-Site-building-tools#164).

Reads the source only. It opens no file here, follows no link and keeps every name exactly, also one that is not UTF-8
(Unicode Transformation Format, 8 bits).
"""

import dataclasses
import os
import pathlib
import stat
import time

PROCESS_FOLDER = pathlib.Path("/proc")
# How long one look at the open files of all processes is used again.
LOOK_SECONDS = 2.0
DATABASE_MARK = b"SQLite format 3\0"
DATABASE_COMPANIONS = ("-wal", "-shm", "-journal")


class SourceProblem(Exception):
    """One file of the source cannot be copied now; the text says why. The backup goes on with the next file."""


@dataclasses.dataclass
class Found:
    """What one walk found. A path is relative to the source folder, with "/" between its parts."""

    files: list = dataclasses.field(default_factory=list)
    folders: list = dataclasses.field(default_factory=list)
    links: list = dataclasses.field(default_factory=list)
    problems: list = dataclasses.field(default_factory=list)
    left_out: list = dataclasses.field(default_factory=list)


def walk(source, reason_to_leave_out, other_sources=()):
    """Gives what is in the folder `source`. `reason_to_leave_out(path)` gives a text for what the backup leaves out.

    `other_sources` are folders with a place of their own in the backup: a walk does not enter them.
    """
    found = Found()
    waiting = [""]
    while waiting:
        folder = waiting.pop()
        try:
            with os.scandir(os.path.join(source, folder)) as listing:
                entries = sorted(listing, key=lambda entry: entry.name)
        except OSError as error:
            if not folder:
                raise
            found.problems.append((folder, f"the folder cannot be read: {error.strerror}"))
            continue
        for entry in entries:
            path = f"{folder}/{entry.name}" if folder else entry.name
            sort_entry(entry, path, reason_to_leave_out, other_sources, found, waiting)
    return found


def sort_entry(entry, path, reason_to_leave_out, other_sources, found, waiting):
    """Puts one entry of a folder into the list where it belongs."""
    reason = reason_to_leave_out(path)
    if reason:
        found.left_out.append((path, reason))
    elif entry.is_symlink():
        found.links.append((path, os.readlink(entry.path)))
    elif entry.is_dir(follow_symlinks=False):
        if os.path.realpath(entry.path) not in other_sources:
            found.folders.append((path, stat.S_IMODE(entry.stat(follow_symlinks=False).st_mode)))
            waiting.append(path)
    elif entry.is_file(follow_symlinks=False):
        found.files.append(path)
    else:
        found.left_out.append((path, "not a file: a socket, a pipe or a device"))


def open_plain_file(path):
    """Opens a file to read. Refuses a link that took the place of the file after the walk, and never waits on a pipe."""
    number = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    if not stat.S_ISREG(os.fstat(number).st_mode):
        os.close(number)
        raise OSError("it is not a plain file any more")
    return os.fdopen(number, "rb")


def open_source(path):
    """Opens a file of the source. A file that went away or that this user may not read is a problem of that file only."""
    try:
        return open_plain_file(path)
    except OSError as error:
        raise SourceProblem(f"it cannot be opened: {error.strerror or error}") from error


def read_source(file, most_bytes=-1):
    """Reads from a file of the source. Why apart from the writing: a full target ends the backup, a bad source file
    does not."""
    try:
        return file.read(most_bytes)
    except OSError as error:
        raise SourceProblem(f"it cannot be read: {error.strerror or error}") from error


def status_of(path):
    """Gives the size and the times of a file of the source."""
    try:
        return os.stat(path, follow_symlinks=False)
    except OSError as error:
        raise SourceProblem(f"it is not there any more: {error.strerror}") from error


def facts_of(status):
    """Gives what changes when a file is written to: the size, the times and the number of the file."""
    return {"size": status.st_size, "modified_nanoseconds": status.st_mtime_ns,
            "changed_nanoseconds": status.st_ctime_ns, "file_number": status.st_ino}


def is_database(path):
    """Tells if a file is a SQLite database, by its first bytes."""
    with open_source(path) as file:
        return read_source(file, len(DATABASE_MARK)) == DATABASE_MARK


class OpenFiles:
    """The files that the processes of this computer have open. Only those of this user can be seen (all, as root)."""

    def __init__(self):
        self.looked_at = None
        self.written = set()
        self.opened = set()
        self.available = PROCESS_FOLDER.joinpath("self", "fd").is_dir()

    def look(self, oldest=LOOK_SECONDS):
        """Reads the open files again when the last look is older than `oldest` seconds."""
        now = time.monotonic()
        if not self.available or (self.looked_at is not None and now - self.looked_at < oldest):
            return
        self.written, self.opened = set(), set()
        for process in PROCESS_FOLDER.iterdir():
            if process.name.isdigit() and int(process.name) != os.getpid():
                self.read_process(process)
        self.looked_at = now

    def read_process(self, process):
        """Adds the plain files that one process has open."""
        try:
            numbers = os.listdir(process / "fd")
        except OSError:
            return
        for number in numbers:
            try:
                status = os.stat(process / "fd" / number)
                if stat.S_ISREG(status.st_mode):
                    self.opened.add((status.st_dev, status.st_ino))
                    if self.is_for_writing((process / "fdinfo" / number).read_text()):
                        self.written.add((status.st_dev, status.st_ino))
            except OSError:
                continue

    @staticmethod
    def is_for_writing(text):
        """Tells from a file of /proc/<process>/fdinfo if the file is open to write."""
        flags = next((line.split()[1] for line in text.splitlines() if line.startswith("flags:")), "0")
        return int(flags, 8) & os.O_ACCMODE != os.O_RDONLY

    def is_written(self, status):
        """Tells if a process has the file of `status` open to write."""
        self.look()
        return (status.st_dev, status.st_ino) in self.written

    def is_open(self, status):
        """Tells if a process has the file of `status` open at all, by a look of this moment."""
        self.look(0)
        return (status.st_dev, status.st_ino) in self.opened


def reason_not_settled(status, open_files, settle_seconds):
    """Gives why a file counts as being written now, or None.

    A recorder writes once a second, so between two writes the file looks still: a file must have been still for
    `settle_seconds`, and no process may have it open to write.
    """
    if open_files.is_written(status):
        return "a program has it open to write: it is being recorded or changed"
    age = time.time() - max(status.st_mtime, status.st_ctime)
    if abs(age) < settle_seconds:
        return f"it changed less than {settle_seconds:g} seconds ago: it may still be recorded"
    return None
