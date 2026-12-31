# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""The folder that holds the backups (WardBeckSystems/WBSps.ca-Site-building-tools#164).

    <store>/store.json                       marks the folder as a store of this tool
    <store>/README.txt                       how to read the store without this tool
    <store>/objects/ab/abcd...               one stored file; its name is its SHA-256 (Secure Hash Algorithm, 256 bits)
    <store>/backups/<date>-<number>/         one finished backup: manifest.json and manifest.json.sha256
    <store>/backups/<date>-<number>.unfinished/   a backup that was stopped; it is never read as a backup
    <store>/work/                            files on their way into objects/

Why files by their checksum: a later backup writes only what is new, two equal files are stored once, and a damaged
file is found by its own name. A file gets its name in objects/ only when it is whole and on the disk, and a backup
gets its name only when its manifest is: a power cut leaves nothing that looks good and is not.

Nothing here deletes a backup or a stored file.
"""

import contextlib
import datetime
import errno
import fcntl
import hashlib
import json
import os
import pathlib
import re

from source_files import open_plain_file, open_source, read_source

FORMAT = "wbs-tap-backup-store"
VERSION = 1
BLOCK_BYTES = 1 << 20
FINISHED_NAME = re.compile(r"\d{8}T\d{6}Z-\d{6}")
CHECKSUM = re.compile(r"[0-9a-f]{64}")
README = """This folder holds backups of a Ward-Beck Audio Tap, made by linux/backup/tap_backup.py.

It can be read without that program. Each folder in backups/ is one backup; ignore a name that ends in ".unfinished".
Its manifest.json lists every file: "path", "size" and "sha256". The contents of a file are in objects/, in the file
whose name is that sha256, in the folder of its first two characters. To check one: sha256sum objects/ab/abcd...

The contents are not encrypted. Do not delete anything in objects/ by hand: later backups use the files of earlier ones.
"""


class Refused(Exception):
    """The tool does not start: what was asked for is not safe or not possible. Nothing was changed."""


def now():
    """Gives the time as UTC (Coordinated Universal Time), in whole seconds."""
    return datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)


def flush_folder(folder):
    """Makes sure that the names in a folder are on the disk."""
    number = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(number)
    except OSError as error:
        # Some network and removable file systems cannot do this for a folder.
        if error.errno not in (errno.EINVAL, errno.ENOTSUP):
            raise
    finally:
        os.close(number)


def write_new_file(path, contents):
    """Writes a file that does not exist yet, for this user alone, down to the disk."""
    number = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(number, "wb") as file:
        file.write(contents)
        file.flush()
        os.fsync(file.fileno())


def checksum_of_file(path):
    """Gives (SHA-256, size) of a file."""
    checksum, size = hashlib.sha256(), 0
    with open_plain_file(path) as file:
        while block := file.read(BLOCK_BYTES):
            checksum.update(block)
            size += len(block)
    return checksum.hexdigest(), size


def manifest_bytes(manifest):
    """Gives the text of a manifest. A name that is not UTF-8 stays exact: Python's form for it is written as \\udcXX."""
    return (json.dumps(manifest, indent=1, sort_keys=True) + "\n").encode("ascii")


class Store:
    """An open store."""

    def __init__(self, folder):
        self.folder = pathlib.Path(folder)
        self.objects = self.folder / "objects"
        self.backups = self.folder / "backups"
        self.work = self.folder / "work"

    @staticmethod
    def open(folder):
        """Opens a store that exists. Refuses any other folder."""
        store = Store(folder)
        try:
            mark = json.loads((store.folder / "store.json").read_text())
        except (OSError, ValueError) as error:
            raise Refused(f"{folder} is not a backup store (is its disk mounted?). --new-store makes one in an empty "
                          "folder") from error
        if mark.get("format") != FORMAT or mark.get("version") != VERSION:
            raise Refused(f"{folder} is a store of another version")
        return store

    @staticmethod
    def create(folder):
        """Makes a store in an empty folder that exists. Why it must exist: the folder of a disk that is not mounted
        would fill the disk of the computer."""
        if not os.path.isdir(folder):
            raise Refused(f"{folder} is not a folder: make it first")
        if os.listdir(folder):
            raise Refused(f"{folder} is not empty: a new store needs an empty folder")
        store = Store(folder)
        for part in (store.objects, store.backups, store.work):
            part.mkdir(mode=0o700)
        write_new_file(store.folder / "README.txt", README.encode())
        write_new_file(store.folder / "store.json", manifest_bytes({"format": FORMAT, "version": VERSION}))
        flush_folder(store.folder)
        return store

    @contextlib.contextmanager
    def locked(self):
        """Holds the store for one backup, and clears what an attempt that was stopped left in the work folder."""
        number = os.open(self.folder / "lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
        try:
            try:
                fcntl.flock(number, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError as error:
                raise Refused("another backup into this store is running") from error
            self.clear_work()
            try:
                yield
            finally:
                # Also after a full disk: what is half must not keep the disk full.
                self.clear_work()
        finally:
            os.close(number)

    def clear_work(self):
        """Removes the half files of this tool from the work folder. No backup names them."""
        for path in self.work.iterdir():
            path.unlink()

    def object_path(self, checksum):
        """Gives the place of a stored file."""
        if not CHECKSUM.fullmatch(checksum):
            raise ValueError("not a SHA-256")
        return self.objects / checksum[:2] / checksum

    def has(self, checksum, size):
        """Tells if a file is stored with the right size. Its contents are read by `verify` and by a restore."""
        try:
            return self.object_path(checksum).lstat().st_size == size
        except FileNotFoundError:
            return False

    def keep(self, work_file, checksum, size):
        """Gives a whole file of the work folder its place in objects/. Gives the bytes that are new in the store.

        A stored file of the wrong size is damaged: it is put aside (never deleted) and the good one takes its place.
        """
        place = self.object_path(checksum)
        if self.has(checksum, size):
            os.unlink(work_file)
            return 0
        place.parent.mkdir(mode=0o700, exist_ok=True)
        if os.path.lexists(place):
            self.put_aside(checksum)
        os.rename(work_file, place)
        flush_folder(place.parent)
        flush_folder(self.objects)
        return size

    def put_aside(self, checksum):
        """Renames a damaged stored file, so that the next copy of it is stored again."""
        place = self.object_path(checksum)
        os.rename(place, place.with_name(f"{checksum}.damaged-{now():%Y%m%dT%H%M%SZ}"))

    def copy_in(self, path):
        """Copies a file into the work folder. Gives (work file, SHA-256, size, status before, status after)."""
        work_file = self.work / "copy"
        checksum, size = hashlib.sha256(), 0
        with open_source(path) as file:
            before = os.fstat(file.fileno())
            number = os.open(work_file, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
            with os.fdopen(number, "wb") as copy:
                while block := read_source(file, BLOCK_BYTES):
                    checksum.update(block)
                    size += len(block)
                    copy.write(block)
                copy.flush()
                os.fsync(copy.fileno())
            after = os.fstat(file.fileno())
        return work_file, checksum.hexdigest(), size, before, after

    def finished(self):
        """Gives the names of the finished backups, the newest last. Why by number: a clock can be set back."""
        names = [path.name for path in self.backups.iterdir() if FINISHED_NAME.fullmatch(path.name)]
        return sorted(names, key=lambda name: name[-6:])

    def unfinished(self):
        """Gives the names of the backups that were stopped."""
        return sorted(path.name for path in self.backups.iterdir() if path.name.endswith(".unfinished"))

    def read_manifest(self, name):
        """Gives (manifest, its SHA-256). Refuses one that is not finished or that changed since it was written."""
        if name == "latest":
            name = (self.finished() or ["none"])[-1]
        if not FINISHED_NAME.fullmatch(name) or not (self.backups / name).is_dir():
            raise Refused(f"there is no finished backup {name}")
        try:
            contents = (self.backups / name / "manifest.json").read_bytes()
            expected = (self.backups / name / "manifest.json.sha256").read_text().split()[0]
        except (OSError, IndexError) as error:
            raise Refused(f"the manifest of {name} cannot be read") from error
        checksum = hashlib.sha256(contents).hexdigest()
        if checksum != expected:
            raise Refused(f"the manifest of {name} is damaged: its checksum is wrong")
        return json.loads(contents), checksum

    def begin(self):
        """Makes the folder of a new backup. Gives (its final name, the folder)."""
        numbers = [int(name[17:23]) for name in self.finished() + self.unfinished() if name[17:23].isdigit()]
        name = f"{now():%Y%m%dT%H%M%SZ}-{max(numbers, default=0) + 1:06d}"
        folder = self.backups / (name + ".unfinished")
        folder.mkdir(mode=0o700)
        return name, folder

    def finish(self, name, folder, manifest):
        """Writes the manifest, then gives the backup its name. This rename is the moment that makes it a backup."""
        contents = manifest_bytes(manifest)
        write_new_file(folder / "manifest.json", contents)
        checksum = hashlib.sha256(contents).hexdigest()
        write_new_file(folder / "manifest.json.sha256", f"{checksum}  manifest.json\n".encode())
        flush_folder(folder)
        os.rename(folder, self.backups / name)
        flush_folder(self.backups)

    def check_object(self, checksum, size):
        """Reads a stored file. Gives None when it is right, else what is wrong."""
        try:
            read, length = checksum_of_file(self.object_path(checksum))
        except FileNotFoundError:
            return "missing"
        except OSError as error:
            return f"cannot be read: {error.strerror or error}"
        if (read, length) != (checksum, size):
            return f"damaged: {length} bytes with SHA-256 {read}"
        return None
