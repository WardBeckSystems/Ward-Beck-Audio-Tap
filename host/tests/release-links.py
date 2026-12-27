#!/usr/bin/env python3
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
"""Checks every release download link of the read-mes and the manual (Ward-Beck-Audio-Tap#130).

Why: the pages named a Windows file that release.yml no longer made, and a link to a file that no release held.

Reads: every .md and .html file of the repository (submodules are not read); with --assets, the names in that folder.
Writes: nothing.
Usage: python3 -I host/tests/release-links.py          names only, no network
       python3 -I host/tests/release-links.py --live   also asks each link; every one must answer 200
       python3 -I host/tests/release-links.py --assets FOLDER   every linked name must be a file in FOLDER: the files
           that a release run is about to publish (job publish of release.yml)
Exit: 0 when every link passes, 1 otherwise.
"""
import argparse
import pathlib
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

# The download files that .github/workflows/release.yml makes. A new or renamed file there goes here too; job publish
# also holds the links to the files it built (--assets), so that a rename that forgets this list publishes nothing.
RELEASE_FILES = {
    "ward-beck-audio-tap-linux.tar.gz",
    "ward-beck-audio-tap-linux-site.tar.gz",
    "ward-beck-audio-tap-dos.zip",
    "ward-beck-audio-tap-dos-site.zip",
    "ward-beck-audio-tap-macos.zip",
    "ward-beck-audio-tap-macos-site.zip",
}

LINK = re.compile(
    r"https://github\.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/"
    r"(?:latest/download|download/[A-Za-z0-9._-]+)/[A-Za-z0-9._-]*[A-Za-z0-9_-]"
)


def find_links(root):
    """Gives each link with the files that hold it. Why: a failure must say where to repair it."""
    listed = subprocess.run(["git", "-C", str(root), "ls-files", "*.md", "*.html"], check=True, capture_output=True, text=True)
    links = {}
    for name in listed.stdout.splitlines():
        for link in LINK.findall((root / name).read_text(encoding="utf-8", errors="replace")):
            links.setdefault(link, set()).add(name)
    return links


def answer(link, attempts=3):
    """Gives the status of a link after its redirects. Why: the nightly is replaced while a new one publishes."""
    status = "no answer"
    for attempt in range(attempts):
        try:
            with urllib.request.urlopen(urllib.request.Request(link, method="HEAD"), timeout=30) as response:
                return response.status
        except urllib.error.HTTPError as failure:
            status = failure.code
        except urllib.error.URLError as failure:
            status = str(failure.reason)
        if attempt + 1 < attempts:
            time.sleep(10)
    return status


def check(links, assets=None, live=False):
    """Prints each failed link and gives their number. `assets` is the folder of the built files, or None."""
    failures = 0
    for link, holders in sorted(links.items()):
        name = link.rsplit("/", 1)[1]
        problem = None
        if name not in RELEASE_FILES:
            problem = "release.yml makes no file of this name"
        elif assets is not None and not (assets / name).is_file():
            problem = f"no built file of this name in {assets}"
        elif live:
            status = answer(link)
            if status != 200:
                problem = f"answers {status}"
        if problem:
            failures += 1
            print(f"FAIL {link}: {problem} (in {', '.join(sorted(holders))})")
        elif live:
            print(f"  ok {link}")
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--live", action="store_true", help="also ask each link over the network")
    parser.add_argument("--assets", type=pathlib.Path, help="the folder of the built files: each linked name must be in it")
    arguments = parser.parse_args()
    links = find_links(pathlib.Path(__file__).resolve().parents[2])
    if not links:
        print("release links: none found, the check reads nothing")
        return 1
    failures = check(links, arguments.assets, arguments.live)
    print(f"release links: {len(links)} checked, {failures} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
