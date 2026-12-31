# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Copies a SQLite database while a program writes to it (WardBeckSystems/WBSps.ca-Site-building-tools#164).

Why not a file copy: in the WAL (Write-Ahead Log) mode the newest edits are in a second file, and a page can change
between two reads. The online backup of SQLite reads the database as it was at one moment, and the writer never waits.

The source is never changed. SQLite itself makes helper files beside a WAL database that it opens, so there are three
ways in:

- A program has the database open: read only, through the helper files that are there. The one thing that changes is
  the reader's mark in the shared memory file `-shm`, as for every reader.
- Nobody has it open and there is a `-wal` file (the program was killed): the two files are copied into the work folder
  and opened there.
- Nobody has it open and there is no `-wal` file: opened as a file that does not change (`immutable`).

The last two are checked afterwards: when the source changed in the meantime, the copy is made again.
"""

import os
import shutil
import sqlite3
import time
import urllib.parse

from source_files import DATABASE_COMPANIONS, SourceProblem, facts_of, open_source, status_of

ATTEMPTS = 5
MOST_SECONDS = 600
WRITE_AHEAD_MODE = 2


class DatabaseNotCopied(Exception):
    """The database could not be copied; the text says why."""


def address_of(path, choices):
    """Gives the address of a database for SQLite: any file name is safe in it."""
    return f"file:{urllib.parse.quote(os.fsencode(os.path.abspath(path)))}?{choices}"


def facts_of_all(path):
    """Gives the facts of the database and its log, None for one that is not there."""
    facts = []
    for name in (path, path + "-wal"):
        try:
            facts.append(facts_of(os.stat(name, follow_symlinks=False)))
        except FileNotFoundError:
            facts.append(None)
    return facts


def online_backup(address, target):
    """Copies the database at `address` into the new file `target` with the online backup of SQLite, in one step."""
    deadline = time.monotonic() + MOST_SECONDS

    def stop_when_late(_status, _remaining, _total):
        if time.monotonic() > deadline:
            raise DatabaseNotCopied(f"the database stayed locked for {MOST_SECONDS} seconds")

    source = sqlite3.connect(address, uri=True, timeout=30)
    try:
        copy = sqlite3.connect(target)
        try:
            source.backup(copy, pages=-1, progress=stop_when_late, sleep=0.1)
            # The copy must be one file: without this, whoever opens it gets helper files beside it.
            copy.execute("PRAGMA journal_mode = DELETE").fetchone()
        finally:
            copy.close()
    finally:
        source.close()


def health_of(path):
    """Gives "ok", or what is wrong with a database that nobody writes to. Nothing is written beside it."""
    try:
        connection = sqlite3.connect(address_of(path, "mode=ro&immutable=1"), uri=True)
        try:
            return connection.execute("PRAGMA integrity_check(5)").fetchone()[0]
        finally:
            connection.close()
    except sqlite3.Error as error:
        return str(error)


def uses_a_log(path):
    """Tells if a database is in the WAL mode, by byte 18 of its header."""
    with open_source(path) as file:
        header = file.read(20)
    return len(header) == 20 and header[18] == WRITE_AHEAD_MODE


def remove_work_files(*names):
    """Removes copies of this tool's own from the work folder, with the helper files of SQLite beside them."""
    for name in names:
        for ending in ("", *DATABASE_COMPANIONS):
            if os.path.lexists(name + ending):
                os.remove(name + ending)


def copy_once(path, target, open_files):
    """Makes one attempt. Gives False when the source changed under a way in that does not allow it."""
    if not uses_a_log(path) or open_files.is_open(status_of(path)):
        online_backup(address_of(path, "mode=ro"), target)
        return True
    before = facts_of_all(path)
    if before[1] is None:
        online_backup(address_of(path, "mode=ro&immutable=1"), target)
    else:
        for ending in ("", "-wal"):
            with open_source(path + ending) as file, open(target + ".source" + ending, "xb") as copy:
                shutil.copyfileobj(file, copy, 1 << 20)
        online_backup(address_of(target + ".source", "mode=rw"), target)
    return facts_of_all(path) == before


def copy_database(path, target, open_files):
    """Copies the database `path` into the new file `target`. Raises DatabaseNotCopied, or OSError for the disk."""
    reason = "it kept changing"
    for attempt in range(ATTEMPTS):
        remove_work_files(target, target + ".source")
        try:
            if copy_once(path, target, open_files):
                health = health_of(target)
                if health != "ok":
                    raise DatabaseNotCopied(f"the database is damaged: {health}")
                return
        except SourceProblem as problem:
            reason = str(problem)
        except sqlite3.Error as error:
            if "full" in str(error) or "disk I/O" in str(error):
                raise OSError(f"the copy of the database could not be written: {error}") from error
            reason = str(error)
        finally:
            remove_work_files(target + ".source")
        time.sleep(0.2 * (attempt + 1))
    raise DatabaseNotCopied(reason)
