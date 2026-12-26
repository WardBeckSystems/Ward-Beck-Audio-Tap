#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""No new long source file, and the long ones do not grow without end (WardBeckSystems/WBSps.ca-Site-building-tools#51).

A source file may have LIMIT lines. A file that was longer when the check was made has its own ceiling in
file-length-baseline.json beside this script (its length then, rounded up to the next STEP lines). Split a file rather
than raise its ceiling.

    python3 -I file-length.py            exit 1: a file is over its limit
    python3 -I file-length.py --write    write the ceilings again (after files have been split)
"""
import json
import pathlib
import subprocess
import sys

LIMIT = 800
STEP = 200
HERE = pathlib.Path(__file__).resolve().parent
BASELINE = HERE / "file-length-baseline.json"
ROOT = pathlib.Path(subprocess.check_output(["git", "-C", str(HERE), "rev-parse", "--show-toplevel"], text=True).strip())
SOURCE = ["*.rs", "*.py", "*.ts", "*.js", "*.mjs"]

names = subprocess.check_output(["git", "-C", str(ROOT), "ls-files", "-z", *SOURCE], text=True).split("\0")
lengths = {name: (ROOT / name).read_bytes().count(b"\n") for name in sorted(names)
           if name and (ROOT / name).is_file() and not (ROOT / name).is_symlink() and "vendor" not in name.split("/")}

if "--write" in sys.argv[1:]:
    ceilings = {name: -(-length // STEP) * STEP for name, length in lengths.items() if length > LIMIT}
    BASELINE.write_text(json.dumps(ceilings, indent=2) + "\n")
    print(f"{len(ceilings)} long files written")
else:
    ceilings = json.loads(BASELINE.read_text())
    faults = [f"{name}: {length} lines, limit {ceilings.get(name, LIMIT)}" for name, length in lengths.items()
              if length > ceilings.get(name, LIMIT)]
    if faults:
        sys.exit("\n".join(faults) + "\nSplit the file (file-length-baseline.json holds the ceilings of the old long files).")
    print(f"file length: {len(lengths)} files within their limits")
